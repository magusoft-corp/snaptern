//! Wayland screenshots through xdg-desktop-portal (one non-interactive desktop screenshot,
//! cropped per display), with xcap as a fallback for compositors without the portal.

use crate::{CaptureError, DisplayCapture, DisplayInfo, gnome_shell, xcap_backend};
use image::RgbaImage;
use std::path::PathBuf;

pub(crate) fn portal_err(e: ashpd::Error) -> CaptureError {
    match e {
        // Cancelled by the user, or (GNOME) refused because the one-time permission
        // dialog could only be shown while Snaptern has focus.
        ashpd::Error::Response(
            ashpd::desktop::ResponseError::Cancelled | ashpd::desktop::ResponseError::Other,
        ) => CaptureError::PermissionDenied,
        other => CaptureError::Other(format!("xdg-desktop-portal: {other}")),
    }
}

// ----- app identity ------------------------------------------------------------------

/// Registration of a fixed app id with xdg-desktop-portal: `None` = not started,
/// `Some(false)` = in progress, `Some(true)` = finished (successfully or not).
static REGISTRATION: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);
static REGISTERED: std::sync::Condvar = std::sync::Condvar::new();

/// Registers `app_id` (which needs an installed `<app_id>.desktop`) as this process'
/// identity for every portal request on ashpd's shared connection: screenshots, screen
/// casts and global shortcuts. Portals remember permissions per app id, and a host app's
/// id is otherwise guessed from how it was launched, so grants got lost.
///
/// Returns at once; the registration runs on a thread (retrying for up to ~10 s while the
/// portal discovers a just-written desktop entry) and portal requests wait for it. Call
/// once at startup, before any other portal request. `prepare` runs first on that thread
/// (e.g. writing the desktop entry) and decides whether to register at all.
pub fn start_portal_registration(app_id: String, prepare: impl FnOnce() -> bool + Send + 'static) {
    {
        let mut state = REGISTRATION.lock().unwrap_or_else(|e| e.into_inner());
        if state.is_some() {
            return;
        }
        *state = Some(false);
    }
    let spawned = std::thread::Builder::new()
        .name("portal-identity".into())
        .spawn(move || {
            if prepare() {
                register(&app_id);
            } else {
                log::info!("no desktop entry for {app_id}; the portal guesses the app id");
            }
            *REGISTRATION.lock().unwrap_or_else(|e| e.into_inner()) = Some(true);
            REGISTERED.notify_all();
        });
    if spawned.is_err() {
        *REGISTRATION.lock().unwrap_or_else(|e| e.into_inner()) = Some(true);
    }
}

fn register(app_id: &str) -> bool {
    pollster::block_on(async {
        let id = match ashpd::AppID::try_from(app_id) {
            Ok(id) => id,
            Err(e) => {
                log::warn!("invalid app id {app_id}: {e}");
                return false;
            }
        };
        for attempt in 1..=20 {
            match ashpd::register_host_app(id.clone()).await {
                Ok(()) => {
                    log::info!("registered portal app id {app_id} (attempt {attempt})");
                    return true;
                }
                Err(e) if attempt == 20 => log::warn!("registering portal app id {app_id}: {e}"),
                Err(e) => log::debug!("registering portal app id: {e}"),
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        false
    })
}

/// Waits (bounded) until a started registration has finished, so no portal request goes
/// out under a guessed identity.
pub fn wait_for_registration() {
    let state = REGISTRATION.lock().unwrap_or_else(|e| e.into_inner());
    let _ = REGISTERED.wait_timeout_while(state, std::time::Duration::from_secs(12), |s| {
        *s == Some(false)
    });
}

/// Whether the screenshot permission was granted to `app_id` (GNOME's permission store).
/// `None` when the store can't be read (other desktops).
pub fn screenshot_permission(app_id: &str) -> Option<bool> {
    pollster::block_on(async {
        let conn = ashpd::zbus::Connection::session().await.ok()?;
        let reply = conn
            .call_method(
                Some("org.freedesktop.impl.portal.PermissionStore"),
                "/org/freedesktop/impl/portal/PermissionStore",
                Some("org.freedesktop.impl.portal.PermissionStore"),
                "Lookup",
                &("screenshot", "screenshot"),
            )
            .await;
        let reply = match reply {
            Ok(r) => r,
            // No entry yet: nothing was granted.
            Err(ashpd::zbus::Error::MethodError(name, _, _))
                if name.as_str().ends_with("NotFound") =>
            {
                return Some(false);
            }
            Err(_) => return None,
        };
        let (apps, _data): (
            std::collections::HashMap<String, Vec<String>>,
            ashpd::zbus::zvariant::OwnedVariant,
        ) = reply.body().deserialize().ok()?;
        Some(
            apps.get(app_id)
                .is_some_and(|v| v.iter().any(|p| p == "yes")),
        )
    })
}

/// Forgets a stored "deny" for `app_id`'s screenshots so the desktop asks again on the
/// next request (used when the user explicitly chooses Allow Screenshots in Snaptern).
pub fn reset_denied_screenshot_permission(app_id: &str) {
    let result = pollster::block_on(async {
        let conn = ashpd::zbus::Connection::session().await?;
        let reply = conn
            .call_method(
                Some("org.freedesktop.impl.portal.PermissionStore"),
                "/org/freedesktop/impl/portal/PermissionStore",
                Some("org.freedesktop.impl.portal.PermissionStore"),
                "Lookup",
                &("screenshot", "screenshot"),
            )
            .await?;
        let (apps, _): (
            std::collections::HashMap<String, Vec<String>>,
            ashpd::zbus::zvariant::OwnedVariant,
        ) = reply.body().deserialize()?;
        if apps
            .get(app_id)
            .is_some_and(|v| v.iter().any(|p| p == "no"))
        {
            conn.call_method(
                Some("org.freedesktop.impl.portal.PermissionStore"),
                "/org/freedesktop/impl/portal/PermissionStore",
                Some("org.freedesktop.impl.portal.PermissionStore"),
                "DeletePermission",
                &("screenshot", "screenshot", app_id),
            )
            .await?;
            log::info!("cleared the denied screenshot permission for {app_id}");
        }
        Ok::<_, ashpd::zbus::Error>(())
    });
    if let Err(e) = result {
        log::debug!("screenshot permission reset: {e}");
    }
}

/// One full-desktop screenshot via the Screenshot portal (may show a permission prompt once).
fn portal_screenshot() -> Result<RgbaImage, CaptureError> {
    use ashpd::desktop::screenshot::Screenshot;
    wait_for_registration();
    let uri = pollster::block_on(async {
        let request = Screenshot::request()
            .interactive(false)
            .modal(false)
            .send()
            .await
            .map_err(portal_err)?;
        let response = request.response().map_err(portal_err)?;
        Ok::<_, CaptureError>(response.uri().as_str().to_owned())
    })?;
    let path = file_uri_to_path(&uri)
        .ok_or_else(|| CaptureError::Other(format!("unexpected screenshot URI {uri}")))?;
    let img = image::open(&path)
        .map_err(|e| CaptureError::Other(format!("reading portal screenshot: {e}")))?
        .into_rgba8();
    let _ = std::fs::remove_file(&path);
    Ok(img)
}

pub(crate) fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = rest.find('/').map(|i| &rest[i..])?;
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?, 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

/// Splits a full-desktop image into per-display captures. The image may be larger than the
/// logical desktop (HiDPI); the ratio becomes each display's effective scale.
pub(crate) fn split_desktop(desktop: &RgbaImage, displays: &[DisplayInfo]) -> Vec<DisplayCapture> {
    let min_x = displays.iter().map(|d| d.x).min().unwrap_or(0);
    let min_y = displays.iter().map(|d| d.y).min().unwrap_or(0);
    let max_x = displays
        .iter()
        .map(|d| d.x + d.width as i32)
        .max()
        .unwrap_or(1);
    let max_y = displays
        .iter()
        .map(|d| d.y + d.height as i32)
        .max()
        .unwrap_or(1);
    let rx = desktop.width() as f32 / (max_x - min_x).max(1) as f32;
    let ry = desktop.height() as f32 / (max_y - min_y).max(1) as f32;
    displays
        .iter()
        .map(|d| {
            let x = (((d.x - min_x) as f32) * rx).round() as u32;
            let y = (((d.y - min_y) as f32) * ry).round() as u32;
            let w = ((d.width as f32 * rx).round() as u32).min(desktop.width().saturating_sub(x));
            let h = ((d.height as f32 * ry).round() as u32).min(desktop.height().saturating_sub(y));
            let image = image::imageops::crop_imm(desktop, x, y, w, h).to_image();
            let mut info = d.clone();
            info.scale_factor = rx;
            DisplayCapture { info, image }
        })
        .collect()
}

/// Windows from Snaptern's GNOME Shell extension (front to back); empty without it.
pub(crate) fn windows() -> Vec<crate::WindowInfo> {
    if !gnome_shell::available() {
        return Vec::new();
    }
    let own_pid = std::process::id() as i32;
    match gnome_shell::list_windows() {
        Ok(list) => list
            .into_iter()
            .filter(|w| !w.minimized && w.pid != own_pid && !crate::is_own_app(&w.app_name))
            .filter(|w| !crate::is_tiny(w.width.max(0) as u32, w.height.max(0) as u32))
            .map(|w| crate::WindowInfo {
                id: w.id as u32,
                title: w.title,
                app_name: if w.app_name.is_empty() {
                    w.wm_class
                } else {
                    w.app_name
                },
                x: w.x,
                y: w.y,
                width: w.width.max(0) as u32,
                height: w.height.max(0) as u32,
            })
            .collect(),
        Err(e) => {
            log::warn!("listing windows: {e}");
            Vec::new()
        }
    }
}

/// A window's content through the GNOME Shell extension, with the scale of its pixels.
pub(crate) fn capture_window(id: u32) -> Result<(RgbaImage, f32), CaptureError> {
    if !gnome_shell::available() {
        return Err(CaptureError::Unsupported(
            "window capture on Wayland needs Snaptern's GNOME Shell extension (run `snaptern grant`)"
                .into(),
        ));
    }
    let window = gnome_shell::list_windows()?
        .into_iter()
        .find(|w| w.id as u32 == id)
        .ok_or_else(|| CaptureError::Other(format!("window {id} not found")))?;
    let path = gnome_shell::temp_png();
    gnome_shell::screenshot_window(window.id, &path)?;
    let img = gnome_shell::read_and_remove(&path)?;
    let scale = img.width() as f32 / window.width.max(1) as f32;
    Ok((img, scale))
}

/// The whole desktop from the GNOME Shell extension (no permission prompt).
/// Displays from XWayland (xcap), else from Mutter's display configuration (GNOME without
/// XWayland, or a process started without `DISPLAY`).
pub(crate) fn displays() -> Result<Vec<DisplayInfo>, CaptureError> {
    match xcap_backend::displays() {
        Ok(d) if !d.is_empty() => Ok(d),
        other => mutter_displays().or_else(|e| {
            log::debug!("no displays from Mutter either: {e}");
            other
        }),
    }
}

fn mutter_displays() -> Result<Vec<DisplayInfo>, CaptureError> {
    let conn = zbus::blocking::Connection::session()
        .map_err(|e| CaptureError::Other(format!("session bus: {e}")))?;
    let layout = crate::record::mutter::layout(&conn)?;
    if layout.monitors.is_empty() {
        return Err(CaptureError::Other("Mutter reports no monitors".into()));
    }
    let any_primary = layout.monitors.iter().any(|m| m.primary);
    Ok(layout
        .monitors
        .iter()
        .enumerate()
        .map(|(i, m)| DisplayInfo {
            id: i as u32,
            name: m
                .connectors
                .first()
                .cloned()
                .unwrap_or_else(|| format!("Display {}", i + 1)),
            x: m.x,
            y: m.y,
            width: m.width,
            height: m.height,
            scale_factor: if layout.physical { 1.0 } else { m.scale as f32 },
            primary: m.primary || (!any_primary && i == 0),
        })
        .collect())
}

fn shell_screenshot() -> Result<RgbaImage, CaptureError> {
    let path = gnome_shell::temp_png();
    gnome_shell::screenshot(&path)?;
    gnome_shell::read_and_remove(&path)
}

pub(crate) fn capture_all() -> Result<Vec<DisplayCapture>, CaptureError> {
    // Display geometry comes from XWayland/wlr-output; without it the whole desktop
    // becomes a single display.
    let displays = displays().ok().filter(|d| !d.is_empty());
    let shot = if gnome_shell::available() {
        shell_screenshot().or_else(|e| {
            log::warn!("GNOME Shell helper screenshot failed ({e}); using the portal");
            portal_screenshot()
        })
    } else {
        portal_screenshot()
    };
    match shot {
        Ok(desktop) => Ok(match displays {
            Some(displays) => split_desktop(&desktop, &displays),
            None => vec![DisplayCapture {
                info: DisplayInfo {
                    id: 0,
                    name: "Screen".into(),
                    x: 0,
                    y: 0,
                    width: desktop.width(),
                    height: desktop.height(),
                    scale_factor: 1.0,
                    primary: true,
                },
                image: desktop,
            }],
        }),
        Err(CaptureError::PermissionDenied) => Err(CaptureError::PermissionDenied),
        Err(e) => {
            log::warn!("portal screenshot failed ({e}); trying compositor-specific capture");
            // wlroots compositors (Sway, Hyprland) capture without the portal; elsewhere
            // the portal's error is the one that explains what went wrong.
            xcap_backend::capture_all().map_err(|_| e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_file_uris() {
        assert_eq!(
            file_uri_to_path("file:///home/u/Pictures/Screenshot%20from%202024.png"),
            Some(PathBuf::from("/home/u/Pictures/Screenshot from 2024.png"))
        );
        assert_eq!(file_uri_to_path("https://x/y"), None);
    }

    #[test]
    fn splits_hidpi_desktop() {
        let desktop =
            RgbaImage::from_fn(600, 200, |x, _| image::Rgba([(x / 200) as u8, 0, 0, 255]));
        let d = |id, x| DisplayInfo {
            id,
            name: String::new(),
            x,
            y: 0,
            width: 150,
            height: 100,
            scale_factor: 1.0,
            primary: id == 1,
        };
        let parts = split_desktop(&desktop, &[d(1, 0), d(2, 150)]);
        assert_eq!(parts[0].image.dimensions(), (300, 200));
        assert_eq!(parts[1].image.get_pixel(0, 0).0[0], 1);
        assert_eq!(parts[1].info.scale_factor, 2.0);
    }
}
