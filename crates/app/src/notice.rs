//! After-capture notification: "Screenshot copied — click to edit".
//!
//! * Linux: a desktop notification (org.freedesktop.Notifications) with a thumbnail; a
//!   click (default action) or "Edit" opens the editor, "Save" saves the capture.
//! * macOS, Windows, and Linux without a notification server: a floating card in the
//!   bottom-right screen corner (like the macOS screenshot thumbnail).
//!
//! The same channels announce a new Snaptern release ([`update_available`]).
//!
//! The newest capture stays in memory so a click opens it instantly; every capture that
//! isn't saved yet is also written to the cache folder so older notifications still work.

use crate::CaptureNotice;
use crate::app::App;
use crate::clipboard::CaptureImage;
use crate::window_flags::{Flags, with_flags};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

const CARD_VISIBLE_FOR: Duration = Duration::from_secs(6);
const UPDATE_CARD_VISIBLE_FOR: Duration = Duration::from_secs(15);
const KEEP_PENDING: usize = 20;
const CACHE_MAX_AGE: Duration = Duration::from_secs(24 * 3600);

struct Pending {
    id: u32,
    /// Only the newest capture keeps its pixels in memory.
    image: Option<CaptureImage>,
    scale: f32,
    /// The file the user saved, if any.
    saved: Option<PathBuf>,
    /// Lossless copy in the cache folder (written in the background).
    cached: PathBuf,
}

#[derive(Default)]
struct State {
    app: Weak<App>,
    next_id: u32,
    pending: VecDeque<Pending>,
    card: Option<(CaptureNotice, slint::Timer)>,
    update_card: Option<(CaptureNotice, slint::Timer)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn captures_dir() -> PathBuf {
    snaptern_core::settings::cache_dir().join("captures")
}

fn thumb_path(cached: &Path) -> PathBuf {
    cached.with_extension("thumb.png")
}

/// Captures from the last day that were never saved (kept in the cache folder), newest
/// first. Home lists them in Recent with a "Not saved" badge.
pub fn unsaved_captures() -> Vec<PathBuf> {
    unsaved_in(&captures_dir())
}

fn unsaved_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let name = path.file_name()?.to_str()?;
            if !name.ends_with(".png") || name.ends_with(".thumb.png") {
                return None;
            }
            let modified = e.metadata().and_then(|m| m.modified()).ok()?;
            let fresh = modified.elapsed().map_or(true, |age| age <= CACHE_MAX_AGE);
            fresh.then_some((modified, path))
        })
        .collect();
    found.sort_by_key(|a| std::cmp::Reverse(a.0));
    found.into_iter().map(|(_, p)| p).collect()
}

/// Keeps a capture that wasn't saved (copied from quick markup, opened in the editor) in
/// Recent for a day, like the ones announced by the capture card.
pub fn keep_unsaved(app: &Rc<App>, image: &image::RgbaImage) {
    let id = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.app = Rc::downgrade(app);
        s.next_id += 1;
        s.next_id
    });
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let cached = captures_dir().join(format!("{stamp}-{}-{id}.png", std::process::id()));
    let image = image.clone();
    std::thread::spawn(move || {
        let _ = std::fs::create_dir_all(captures_dir());
        let _ = thumbnail(&image, 360).save(thumb_path(&cached));
        match image.save(&cached) {
            Ok(()) => {
                let _ = slint::invoke_from_event_loop(|| {
                    if let Some(app) = STATE.with(|s| s.borrow().app.upgrade()) {
                        crate::home::refresh(&app);
                    }
                });
            }
            Err(e) => log::warn!("caching the capture failed: {e}"),
        }
    });
}

/// Whether `path` is an unsaved capture in the cache folder.
pub fn is_unsaved_capture(path: &Path) -> bool {
    path.parent() == Some(captures_dir().as_path())
}

/// Removes an unsaved capture from the cache folder.
pub fn forget_capture(cached: &Path) {
    let _ = std::fs::remove_file(cached);
    let _ = std::fs::remove_file(thumb_path(cached));
}

/// Saves an unsaved capture with the usual name and folder; it then leaves the cache.
pub fn save_cached(app: &Rc<App>, cached: &Path) -> anyhow::Result<PathBuf> {
    let image = image::open(cached)?.to_rgba8();
    // Named after when it was taken, as Recent shows it.
    let taken = std::fs::metadata(cached)
        .and_then(|m| m.modified())
        .map(chrono::DateTime::<chrono::Local>::from)
        .unwrap_or_else(|_| chrono::Local::now());
    let path = crate::capture_flow::save_image_taken(app, &image, taken)?;
    mark_saved(cached, &path);
    Ok(path)
}

/// Records that the capture cached at `cached` was saved as `path`.
fn mark_saved(cached: &Path, path: &Path) {
    STATE.with(|s| {
        if let Some(p) = s
            .borrow_mut()
            .pending
            .iter_mut()
            .find(|p| p.cached == cached)
        {
            p.saved = Some(path.to_path_buf());
        }
    });
    forget_capture(cached);
    if let Some(app) = STATE.with(|s| s.borrow().app.upgrade()) {
        crate::home::refresh(&app);
    }
}

/// Removes cached captures older than a day (call once at startup, off the UI thread).
pub fn cleanup_cache() {
    let Ok(entries) = std::fs::read_dir(captures_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > CACHE_MAX_AGE);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Shows the notification for a fresh capture.
pub fn capture_taken(
    app: &Rc<App>,
    image: CaptureImage,
    scale: f32,
    copied: bool,
    saved: Option<PathBuf>,
) {
    let id = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.app = Rc::downgrade(app);
        s.next_id += 1;
        s.next_id
    });
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let cached = captures_dir().join(format!("{stamp}-{}-{id}.png", std::process::id()));
    let heading = if copied {
        "Screenshot copied"
    } else {
        "Screenshot taken"
    };
    let detail = match saved.as_deref().and_then(Path::file_name) {
        Some(name) => format!("Saved as {}", name.to_string_lossy()),
        None => "Click to edit and annotate".to_string(),
    };
    let thumb = thumbnail(&image, 360);

    // Background: thumbnail + lossless cache copy, then the desktop notification.
    {
        let full = saved.is_none().then(|| image.clone());
        let cached = cached.clone();
        let thumb = thumb.clone();
        let heading = heading.to_string();
        let can_save = saved.is_none();
        let linux_body = match saved.as_deref().and_then(Path::file_name) {
            Some(name) => format!("Saved as {}. Click to edit.", name.to_string_lossy()),
            None => "Click to edit and annotate.".to_string(),
        };
        std::thread::spawn(move || {
            let _ = std::fs::create_dir_all(captures_dir());
            let thumb_path = thumb_path(&cached);
            let have_thumb = thumb.save(&thumb_path).is_ok();
            #[cfg(target_os = "linux")]
            let shown = linux::notify(
                id,
                &heading,
                &linux_body,
                have_thumb.then_some(thumb_path.as_path()),
                can_save,
            );
            #[cfg(not(target_os = "linux"))]
            let shown = {
                let _ = (have_thumb, &heading, can_save, &linux_body);
                false
            };
            if !shown {
                let _ = slint::invoke_from_event_loop(move || show_card(id));
            }
            if let Some(full) = full {
                match full.save(&cached) {
                    // Home lists it under Recent as "Not saved".
                    Ok(()) => {
                        let _ = slint::invoke_from_event_loop(|| {
                            if let Some(app) = STATE.with(|s| s.borrow().app.upgrade()) {
                                crate::home::refresh(&app);
                            }
                        });
                    }
                    Err(e) => log::warn!("caching the capture failed: {e}"),
                }
            }
        });
    }

    STATE.with(|s| {
        let mut s = s.borrow_mut();
        for p in s.pending.iter_mut() {
            p.image = None;
        }
        s.pending.push_back(Pending {
            id,
            image: Some(image),
            scale,
            saved,
            cached,
        });
        while s.pending.len() > KEEP_PENDING {
            s.pending.pop_front();
        }
        let card = s.card.get_or_insert_with(|| new_card(app));
        let w = &card.0;
        w.set_heading(heading.into());
        w.set_detail(detail.as_str().into());
        w.set_thumbnail(crate::imaging::to_slint(&thumb));
    });
}

fn thumbnail(image: &image::RgbaImage, max: u32) -> image::RgbaImage {
    let (w, h) = image.dimensions();
    let scale = (max as f32 / w.max(h).max(1) as f32).min(1.0);
    let (tw, th) = (
        ((w as f32 * scale) as u32).max(1),
        ((h as f32 * scale) as u32).max(1),
    );
    image::imageops::thumbnail(image, tw, th)
}

fn new_card(app: &Rc<App>) -> (CaptureNotice, slint::Timer) {
    let w = with_flags(Flags::TOAST, CaptureNotice::new).expect("capture notice");
    crate::settings_window::track_appearance(app, &w);
    (w, slint::Timer::default())
}

/// Shows the corner card for capture `id` (non-Linux, or no notification server).
fn show_card(id: u32) {
    STATE.with(|s| {
        let s = s.borrow();
        let Some((w, timer)) = s.card.as_ref() else {
            return;
        };
        if s.pending.back().map(|p| p.id) != Some(id) {
            return;
        }
        let can_save = s.pending.back().is_some_and(|p| p.saved.is_none());
        w.set_can_save(can_save);
        w.on_open(move || {
            hide_card();
            activate(id, "default");
        });
        w.on_save(move || {
            hide_card();
            activate(id, "save");
        });
        w.on_copy(move || {
            hide_card();
            activate(id, "copy");
        });
        w.on_pin(move || {
            hide_card();
            activate(id, "pin");
        });
        w.on_dismiss(hide_card);
        show_in_corner(w, timer, CARD_VISIBLE_FOR, hide_card);
    });
}

/// Shows a card in the bottom-right corner of the primary display and hides it after
/// `visible_for` unless the pointer rests on it.
fn show_in_corner(w: &CaptureNotice, timer: &slint::Timer, visible_for: Duration, hide: fn()) {
    w.set_shown(true);
    if let Err(e) = with_flags(Flags::TOAST, || w.show()) {
        log::warn!("notice card: {e}");
        return;
    }
    if let Some(d) = crate::capture_flow::primary_display() {
        let win = w.window();
        let size = win.size().to_logical(win.scale_factor());
        let (x, y) = (
            d.x as f32 + d.width as f32 - size.width - 12.0,
            d.y as f32 + d.height as f32 - size.height - 56.0,
        );
        win.set_position(slint::LogicalPosition::new(x, y));
        log::info!(
            "notice card shown at {x},{y} size {}x{} scale {}",
            size.width,
            size.height,
            win.scale_factor()
        );
    }
    let weak = w.as_weak();
    timer.start(slint::TimerMode::Repeated, visible_for, move || {
        if weak.upgrade().is_some_and(|w| !w.get_hovered()) {
            hide();
        }
    });
}

/// Announces a new release (`ready`: downloaded and ready to install): a desktop
/// notification on Linux, the corner card elsewhere. Clicking it shows the offer on Home;
/// the button updates (or restarts into the ready update).
pub fn update_available(heading: &str, ready: bool) {
    let heading = heading.to_string();
    std::thread::spawn(move || {
        #[cfg(target_os = "linux")]
        let shown = linux::notify_update(&heading, ready);
        #[cfg(not(target_os = "linux"))]
        let shown = false;
        if !shown {
            let _ = slint::invoke_from_event_loop(move || show_update_card(&heading, ready));
        }
    });
}

fn update_card(heading: &str, ready: bool) -> Option<CaptureNotice> {
    let w = with_flags(Flags::TOAST, CaptureNotice::new)
        .map_err(|e| log::warn!("update notice: {e}"))
        .ok()?;
    w.set_heading(heading.into());
    w.set_detail(
        if ready {
            "Restart Snaptern to start using it"
        } else {
            "Click to see what's new"
        }
        .into(),
    );
    w.set_thumbnail(app_icon());
    w.set_badge(false);
    w.set_update_mode(true);
    w.set_action_text(if ready { "Restart" } else { "Update" }.into());
    w.set_action_icon(slint::Image::default());
    w.set_open_label("Show the update in Snaptern".into());
    Some(w)
}

fn app_icon() -> slint::Image {
    image::load_from_memory(include_bytes!("../../../assets/icons/snaptern-128.png"))
        .map(|i| crate::imaging::to_slint(&i.to_rgba8()))
        .unwrap_or_default()
}

fn show_update_card(heading: &str, ready: bool) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.update_card.is_none() {
            s.update_card = update_card(heading, ready).map(|w| (w, slint::Timer::default()));
        }
        let Some((w, timer)) = s.update_card.as_ref() else {
            return;
        };
        w.set_heading(heading.into());
        w.on_open(|| {
            hide_update_card();
            crate::update::action("show");
        });
        w.on_save(|| {
            hide_update_card();
            crate::update::primary_action();
        });
        w.on_dismiss(hide_update_card);
        show_in_corner(w, timer, UPDATE_CARD_VISIBLE_FOR, hide_update_card);
    });
}

fn hide_update_card() {
    STATE.with(|s| {
        if let Some((w, timer)) = s.borrow().update_card.as_ref() {
            timer.stop();
            let _ = w.hide();
        }
    });
    // Shown at most once per release: free it, outside of its own callback.
    slint::Timer::single_shot(Duration::ZERO, || {
        let card = STATE.with(|s| s.borrow_mut().update_card.take());
        drop(card);
    });
}

fn hide_card() {
    STATE.with(|s| {
        if let Some((w, timer)) = s.borrow().card.as_ref() {
            timer.stop();
            let _ = w.hide();
        }
    });
}

/// Handles a click on notification `id`: `"default"`/`"edit"` opens the editor, `"save"`
/// saves the capture, `"copy"` copies it and `"pin"` pins it to the screen.
fn activate(id: u32, action: &str) {
    log::info!("notification {id} activated: {action}");
    let found = STATE.with(|s| {
        let s = s.borrow();
        let app = s.app.upgrade()?;
        let p = s.pending.iter().find(|p| p.id == id)?;
        Some((
            app,
            p.image.clone(),
            p.scale,
            p.saved.clone(),
            p.cached.clone(),
        ))
    });
    let gone = || crate::toast::show_error("That screenshot is no longer available");
    let Some((app, image, scale, saved, cached)) = found else {
        gone();
        return;
    };
    let image = || {
        image.or_else(|| {
            let img = image::open(saved.as_deref().unwrap_or(&cached))
                .ok()?
                .into_rgba8();
            #[cfg(windows)]
            let img = CaptureImage::new(img);
            Some(img)
        })
    };
    let owned = |img: CaptureImage| {
        #[cfg(windows)]
        let img = std::sync::Arc::unwrap_or_clone(img);
        img
    };
    match action {
        "save" => match image() {
            Some(img) => match crate::capture_flow::save_image(&app, &img) {
                Ok(path) => {
                    mark_saved(&cached, &path);
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    crate::toast::show(&format!("Saved {name}"));
                }
                Err(e) => crate::toast::show_error(&crate::capture_flow::save_failed(&app, &e)),
            },
            None => gone(),
        },
        "copy" => match image() {
            Some(img) => match crate::clipboard::copy_capture(&img) {
                Ok(()) => crate::toast::show("Copied to clipboard"),
                Err(e) => crate::toast::show_error(&format!("Couldn't copy the screenshot: {e}")),
            },
            None => gone(),
        },
        "pin" => match image().map(owned) {
            Some(img) => crate::pin::pin_image(&app, img),
            None => gone(),
        },
        _ => match &saved {
            Some(path) if path.is_file() => crate::editor::open_file(&app, path),
            _ => match image().map(owned) {
                Some(img) => crate::editor::open_image(&app, img, scale),
                None => gone(),
            },
        },
    }
}

/// Demo state for `--screenshots`.
pub fn shots(app: &Rc<App>, shot: crate::shots::Shot) {
    if let Ok(w) = CaptureNotice::new() {
        crate::settings_window::track_appearance(app, &w);
        w.set_stage_width(440.0);
        w.set_stage_height(130.0);
        w.set_backdrop(crate::imaging::to_slint(&crate::shots::demo_image(
            880, 260,
        )));
        let demo = crate::shots::demo_image(1280, 800);
        w.set_thumbnail(crate::imaging::to_slint(&thumbnail(&demo, 360)));
        shot("capture-notice", w.window(), 440, 130);
    }
    for (name, heading, ready) in [
        (
            "update-notice",
            crate::update::available_text("0.6.0"),
            false,
        ),
        (
            "update-notice-ready",
            "Snaptern 0.6.0 is ready".to_string(),
            true,
        ),
    ] {
        if let Some(w) = update_card(&heading, ready) {
            w.set_stage_width(440.0);
            w.set_stage_height(130.0);
            w.set_backdrop(crate::imaging::to_slint(&crate::shots::demo_image(
                880, 260,
            )));
            shot(name, w.window(), 440, 130);
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    //! org.freedesktop.Notifications over the session bus (works on X11 and Wayland).

    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::{Mutex, OnceLock};
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::Value;

    const DEST: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";

    struct Bus {
        conn: Connection,
        /// Server notification id → what it is about.
        ids: Mutex<HashMap<u32, Target>>,
    }

    #[derive(Clone, Copy)]
    enum Target {
        Capture(u32),
        Update,
    }

    static BUS: OnceLock<Option<Bus>> = OnceLock::new();

    fn bus() -> Option<&'static Bus> {
        BUS.get_or_init(|| {
            if std::env::var_os("SNAPTERN_NO_NOTIFICATIONS").is_some() {
                return None;
            }
            let conn = Connection::session()
                .map_err(|e| log::info!("no session bus for notifications: {e}"))
                .ok()?;
            // Is anyone serving notifications?
            let proxy = Proxy::new(&conn, DEST, PATH, DEST).ok()?;
            let caps: Result<Vec<String>, _> = proxy.call("GetCapabilities", &());
            let caps = caps
                .map_err(|e| log::info!("no notification server: {e}"))
                .ok()?;
            log::debug!("notification server capabilities: {caps:?}");
            let listener = conn.clone();
            std::thread::spawn(move || listen(listener));
            Some(Bus {
                conn,
                ids: Mutex::new(HashMap::new()),
            })
        })
        .as_ref()
    }

    fn listen(conn: Connection) {
        let Ok(proxy) = Proxy::new(&conn, DEST, PATH, DEST) else {
            return;
        };
        let Ok(signals) = proxy.receive_signal("ActionInvoked") else {
            return;
        };
        for msg in signals {
            let Ok((nid, action)) = msg.body().deserialize::<(u32, String)>() else {
                continue;
            };
            let target = BUS
                .get()
                .and_then(|b| b.as_ref())
                .and_then(|b| b.ids.lock().ok()?.get(&nid).copied());
            let _ = match target {
                Some(Target::Capture(id)) => {
                    slint::invoke_from_event_loop(move || super::activate(id, &action))
                }
                Some(Target::Update) => {
                    slint::invoke_from_event_loop(move || match action.as_str() {
                        "skip" => crate::update::skip(),
                        "update" => crate::update::primary_action(),
                        _ => crate::update::action("show"),
                    })
                }
                None => Ok(()),
            };
        }
    }

    /// Sends the notification; `false` when there is no notification server.
    pub fn notify(
        id: u32,
        summary: &str,
        body: &str,
        thumb: Option<&Path>,
        can_save: bool,
    ) -> bool {
        let Some(bus) = bus() else {
            return false;
        };
        let mut actions = vec!["default", "Edit", "edit", "Edit"];
        if can_save {
            actions.extend(["save", "Save"]);
        }
        let mut hints: HashMap<&str, Value> = HashMap::new();
        hints.insert("desktop-entry", Value::from("com.magusoft.snaptern"));
        hints.insert("category", Value::from("transfer.complete"));
        hints.insert("urgency", Value::U8(1));
        let uri;
        if let Some(t) = thumb {
            uri = format!("file://{}", t.display());
            hints.insert("image-path", Value::from(uri.as_str()));
        }
        send(bus, summary, body, actions, hints, Target::Capture(id))
    }

    /// "Snaptern X is available" with Update Now / Skip This Version, or "… is ready to
    /// install" with Restart to Update.
    pub fn notify_update(summary: &str, ready: bool) -> bool {
        let Some(bus) = bus() else {
            return false;
        };
        let actions = if ready {
            vec!["default", "Show", "update", "Restart to Update"]
        } else {
            vec![
                "default",
                "Show",
                "update",
                "Update Now",
                "skip",
                "Skip This Version",
            ]
        };
        let mut hints: HashMap<&str, Value> = HashMap::new();
        hints.insert("desktop-entry", Value::from("com.magusoft.snaptern"));
        hints.insert("urgency", Value::U8(1));
        let body = if ready {
            "The new version is downloaded. Restart Snaptern to start using it."
        } else {
            "A new version of Snaptern is available."
        };
        send(bus, summary, body, actions, hints, Target::Update)
    }

    fn send(
        bus: &Bus,
        summary: &str,
        body: &str,
        actions: Vec<&str>,
        hints: HashMap<&str, Value>,
        target: Target,
    ) -> bool {
        let Ok(proxy) = Proxy::new(&bus.conn, DEST, PATH, DEST) else {
            return false;
        };
        let reply: Result<u32, _> = proxy.call(
            "Notify",
            &(
                "Snaptern",
                0u32,
                "com.magusoft.snaptern",
                summary,
                body,
                actions,
                hints,
                -1i32,
            ),
        );
        match reply {
            Ok(nid) => {
                log::info!("desktop notification {nid} sent");
                if let Ok(mut ids) = bus.ids.lock() {
                    ids.insert(nid, target);
                    if ids.len() > 64 {
                        let min = ids.keys().min().copied();
                        if let Some(min) = min {
                            ids.remove(&min);
                        }
                    }
                }
                true
            }
            Err(e) => {
                log::warn!("notification failed: {e}");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_unsaved_captures_newest_first_without_thumbnails() {
        let dir = tempfile::tempdir().unwrap();
        let older = dir.path().join("20261128-090000-1-1.png");
        let newer = dir.path().join("20261128-100000-1-2.png");
        std::fs::write(&older, b"x").unwrap();
        std::fs::write(dir.path().join("20261128-090000-1-1.thumb.png"), b"x").unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"x").unwrap();
        let earlier = std::time::SystemTime::now() - Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(&older)
            .unwrap()
            .set_modified(earlier)
            .unwrap();
        std::fs::write(&newer, b"x").unwrap();
        assert_eq!(unsaved_in(dir.path()), vec![newer, older]);
    }
}
