//! Snaptern's GNOME Shell extension ("Snaptern Capture Helper", `gnome-extension/`): on GNOME
//! Wayland it lists windows, screenshots a window or an area without a dialog and reports the
//! pointer's buttons. GNOME keeps these from ordinary apps; the extension serves only
//! processes whose executable is Snaptern's.
//!
//! The extension is installed per user. GNOME Shell on Wayland loads newly installed
//! extensions only at the next login, so [`install`] reports when that is still needed.

use crate::CaptureError;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use zbus::blocking::{Connection, Proxy};

pub const EXTENSION_UUID: &str = "snaptern@magusoft.com";
/// The extension's API version this build speaks (`Version` property).
pub const API_VERSION: u32 = 1;
const BUS: &str = "com.magusoft.snaptern.Shell";
const PATH: &str = "/com/magusoft/snaptern/Shell";
const IFACE: &str = "com.magusoft.snaptern.Shell";

const METADATA: &str = include_str!("../gnome-extension/snaptern@magusoft.com/metadata.json");
const EXTENSION_JS: &str = include_str!("../gnome-extension/snaptern@magusoft.com/extension.js");

/// A window as GNOME Shell sees it; geometry is the frame in stage (logical) pixels.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ShellWindow {
    pub id: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub wm_class: String,
    #[serde(default)]
    pub pid: i32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// The window's buffer (frame plus client-side shadows), what a screen cast of it shows.
    #[serde(default)]
    pub buffer_x: Option<i32>,
    #[serde(default)]
    pub buffer_y: Option<i32>,
    #[serde(default)]
    pub buffer_width: Option<i32>,
    #[serde(default)]
    pub buffer_height: Option<i32>,
    #[serde(default)]
    pub monitor: i32,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub minimized: bool,
}

/// One button change seen by the extension (bit 0 left, bit 1 right, bit 2 middle).
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct ButtonEdge {
    pub bit: u8,
    pub down: bool,
    pub x: f64,
    pub y: f64,
    /// CLOCK_MONOTONIC microseconds.
    pub t_us: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PointerState {
    pub x: f64,
    pub y: f64,
    pub buttons: u8,
    #[serde(default)]
    pub edges: Vec<ButtonEdge>,
    pub now_us: i64,
}

impl ButtonEdge {
    /// When the edge happened, given the state it arrived with.
    pub fn instant(&self, state: &PointerState) -> Instant {
        let age = Duration::from_micros((state.now_us - self.t_us).max(0) as u64);
        Instant::now().checked_sub(age).unwrap_or_else(Instant::now)
    }
}

/// Where the extension stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionStatus {
    /// Not a GNOME Shell session.
    NotGnome,
    NotInstalled,
    /// Installed (and enabled) but GNOME Shell hasn't loaded it yet: log out and back in.
    NeedsLogin,
    /// Installed but switched off in GNOME's extension settings.
    Disabled,
    /// Running, but an older API than this build needs (reinstall, then log in again).
    Outdated(u32),
    Active(u32),
}

impl ExtensionStatus {
    pub fn is_active(self) -> bool {
        matches!(self, ExtensionStatus::Active(_))
    }
}

fn err(e: impl std::fmt::Display) -> CaptureError {
    CaptureError::Other(format!("Snaptern GNOME Shell helper: {e}"))
}

fn connection() -> Result<Connection, CaptureError> {
    static CONN: std::sync::Mutex<Option<Connection>> = std::sync::Mutex::new(None);
    let mut guard = CONN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(conn) = guard.as_ref() {
        return Ok(conn.clone());
    }
    let conn = Connection::session().map_err(err)?;
    *guard = Some(conn.clone());
    Ok(conn)
}

fn proxy(conn: &Connection) -> Result<Proxy<'static>, CaptureError> {
    Proxy::new(conn, BUS, PATH, IFACE).map_err(err)
}

fn is_gnome() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .map(|d| d.split(':').any(|p| p.eq_ignore_ascii_case("gnome")))
        .unwrap_or(false)
        || name_has_owner("org.gnome.Shell")
}

fn name_has_owner(name: &str) -> bool {
    let Ok(conn) = connection() else { return false };
    let Ok(dbus) = zbus::blocking::fdo::DBusProxy::new(&conn) else {
        return false;
    };
    zbus::names::BusName::try_from(name)
        .ok()
        .and_then(|n| dbus.name_has_owner(n).ok())
        .unwrap_or(false)
}

/// The running extension's API version, if it serves this session.
pub fn version() -> Option<u32> {
    if !crate::is_wayland() || !name_has_owner(BUS) {
        return None;
    }
    let conn = connection().ok()?;
    proxy(&conn).ok()?.get_property::<u32>("Version").ok()
}

impl ShellWindow {
    /// Where the frame sits in the window's buffer, as fractions of the buffer
    /// `(x, y, width, height)`; `None` when the helper doesn't report the buffer.
    pub fn frame_in_buffer(&self) -> Option<(f64, f64, f64, f64)> {
        let (bx, by) = (self.buffer_x?, self.buffer_y?);
        let (bw, bh) = (self.buffer_width? as f64, self.buffer_height? as f64);
        if bw <= 0.0 || bh <= 0.0 || self.width <= 0 || self.height <= 0 {
            return None;
        }
        Some((
            (self.x - bx) as f64 / bw,
            (self.y - by) as f64 / bh,
            self.width as f64 / bw,
            self.height as f64 / bh,
        ))
    }
}

/// Whether the extension can serve requests right now.
pub fn available() -> bool {
    version().is_some_and(|v| v >= API_VERSION)
}

fn call<T>(method: &str, body: &T) -> Result<String, CaptureError>
where
    T: serde::ser::Serialize + zbus::zvariant::DynamicType,
{
    let conn = connection()?;
    let reply = proxy(&conn)?
        .call_method(method, body)
        .map_err(|e| match e {
            zbus::Error::MethodError(name, Some(msg), _) if name.ends_with("AccessDenied") => {
                CaptureError::PermissionDenied.with_log(&msg)
            }
            zbus::Error::MethodError(_, Some(msg), _) => CaptureError::Other(msg),
            other => err(other),
        })?;
    reply.body().deserialize::<String>().map_err(err)
}

trait WithLog {
    fn with_log(self, msg: &str) -> Self;
}

impl WithLog for CaptureError {
    fn with_log(self, msg: &str) -> Self {
        log::warn!("GNOME Shell helper refused: {msg}");
        self
    }
}

pub fn list_windows() -> Result<Vec<ShellWindow>, CaptureError> {
    let json = call("ListWindows", &())?;
    serde_json::from_str(&json).map_err(err)
}

/// Saves the window's content (frame without the shadow) as PNG at `path`.
pub fn screenshot_window(id: u64, path: &Path) -> Result<(), CaptureError> {
    call("ScreenshotWindow", &(id, false, path_str(path)?)).map(drop)
}

/// Saves a stage area (logical pixels) as PNG at `path`.
pub fn screenshot_area(x: i32, y: i32, w: i32, h: i32, path: &Path) -> Result<(), CaptureError> {
    call("ScreenshotArea", &(x, y, w, h, path_str(path)?)).map(drop)
}

/// Saves the whole stage as PNG at `path`.
pub fn screenshot(path: &Path) -> Result<(), CaptureError> {
    call("Screenshot", &(path_str(path)?,)).map(drop)
}

/// The pointer and the button changes since the previous call. Calling it keeps the
/// extension sampling the buttons (every 8 ms) for 3 s.
pub fn pointer() -> Result<PointerState, CaptureError> {
    let json = call("Pointer", &())?;
    serde_json::from_str(&json).map_err(err)
}

fn path_str(path: &Path) -> Result<&str, CaptureError> {
    path.to_str()
        .ok_or_else(|| CaptureError::Other("path is not UTF-8".into()))
}

/// Reads a PNG the shell wrote, then removes it.
pub(crate) fn read_and_remove(path: &Path) -> Result<image::RgbaImage, CaptureError> {
    let img = image::open(path)
        .map_err(|e| CaptureError::Other(format!("reading the shell's screenshot: {e}")))?
        .into_rgba8();
    let _ = std::fs::remove_file(path);
    Ok(img)
}

pub(crate) fn temp_png() -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join(format!("snaptern-shot-{}-{n}.png", std::process::id()))
}

// ----- installation ----------------------------------------------------------------------

fn data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
}

/// Where the extension is installed for this user.
pub fn install_dir() -> Option<PathBuf> {
    data_home().map(|d| d.join("gnome-shell/extensions").join(EXTENSION_UUID))
}

fn installed_version(dir: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(dir.join("metadata.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("version")?.as_u64().map(|v| v as u32)
}

fn bundled_version() -> u32 {
    serde_json::from_str::<serde_json::Value>(METADATA)
        .ok()
        .and_then(|v| v.get("version")?.as_u64())
        .unwrap_or(1) as u32
}

fn gsettings(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("gsettings")
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Parses a GVariant string array as gsettings prints it (`@as []`, `['a', 'b']`).
fn parse_strv(text: &str) -> Vec<String> {
    let inner = text
        .trim()
        .trim_start_matches("@as")
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    inner
        .split(',')
        .map(|s| s.trim().trim_matches('\'').trim_matches('"').to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn format_strv(items: &[String]) -> String {
    let quoted: Vec<String> = items.iter().map(|s| format!("'{s}'")).collect();
    format!("[{}]", quoted.join(", "))
}

fn set_enabled(enable: bool) -> bool {
    let key = |k: &str| gsettings(&["get", "org.gnome.shell", k]).map(|v| parse_strv(&v));
    let (Some(mut enabled), disabled) = (key("enabled-extensions"), key("disabled-extensions"))
    else {
        return false;
    };
    let uuid = EXTENSION_UUID.to_string();
    let mut ok = true;
    if enable && !enabled.contains(&uuid) {
        enabled.push(uuid.clone());
        ok &= gsettings(&[
            "set",
            "org.gnome.shell",
            "enabled-extensions",
            &format_strv(&enabled),
        ])
        .is_some();
    } else if !enable && enabled.contains(&uuid) {
        enabled.retain(|u| u != &uuid);
        ok &= gsettings(&[
            "set",
            "org.gnome.shell",
            "enabled-extensions",
            &format_strv(&enabled),
        ])
        .is_some();
    }
    if enable
        && let Some(mut disabled) = disabled
        && disabled.contains(&uuid)
    {
        disabled.retain(|u| u != &uuid);
        ok &= gsettings(&[
            "set",
            "org.gnome.shell",
            "disabled-extensions",
            &format_strv(&disabled),
        ])
        .is_some();
    }
    if enable
        && gsettings(&["get", "org.gnome.shell", "disable-user-extensions"]).as_deref()
            == Some("true")
    {
        ok &= gsettings(&["set", "org.gnome.shell", "disable-user-extensions", "false"]).is_some();
    }
    ok
}

fn is_enabled() -> bool {
    gsettings(&["get", "org.gnome.shell", "enabled-extensions"])
        .map(|v| parse_strv(&v).iter().any(|u| u == EXTENSION_UUID))
        .unwrap_or(false)
}

pub fn status() -> ExtensionStatus {
    if !is_gnome() {
        return ExtensionStatus::NotGnome;
    }
    match version() {
        Some(v) if v >= API_VERSION => return ExtensionStatus::Active(v),
        Some(v) => return ExtensionStatus::Outdated(v),
        None => {}
    }
    let installed = install_dir().is_some_and(|d| d.join("extension.js").exists());
    if !installed {
        ExtensionStatus::NotInstalled
    } else if !is_enabled() {
        ExtensionStatus::Disabled
    } else {
        ExtensionStatus::NeedsLogin
    }
}

/// Installs (or updates) the extension and enables it. Returns the status afterwards:
/// [`ExtensionStatus::NeedsLogin`] when GNOME Shell loads it only after the next login.
pub fn install() -> Result<ExtensionStatus, CaptureError> {
    if !is_gnome() {
        return Ok(ExtensionStatus::NotGnome);
    }
    let dir = install_dir().ok_or_else(|| err("no home directory"))?;
    let current = installed_version(&dir);
    let fresh = current != Some(bundled_version())
        || std::fs::read_to_string(dir.join("extension.js"))
            .ok()
            .as_deref()
            != Some(EXTENSION_JS);
    if fresh {
        std::fs::create_dir_all(&dir).map_err(err)?;
        std::fs::write(dir.join("metadata.json"), METADATA).map_err(err)?;
        std::fs::write(dir.join("extension.js"), EXTENSION_JS).map_err(err)?;
    }
    if !set_enabled(true) {
        return Err(err("could not enable it (gsettings failed)"));
    }
    Ok(status())
}

/// Switches the extension off (it stays installed; [`install`] switches it on again).
pub fn disable() -> bool {
    set_enabled(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strv_roundtrip() {
        assert!(parse_strv("@as []").is_empty());
        let v = parse_strv("['a@b', 'snaptern@magusoft.com']");
        assert_eq!(v, vec!["a@b".to_string(), EXTENSION_UUID.to_string()]);
        assert_eq!(format_strv(&v), "['a@b', 'snaptern@magusoft.com']");
    }

    #[test]
    fn parses_windows_and_pointer() {
        let w: Vec<ShellWindow> = serde_json::from_str(
            r#"[{"id":7,"title":"T","app_id":"google-chrome.desktop","app_name":"Google Chrome",
                "wm_class":"Google-chrome","pid":4,"x":1,"y":2,"width":30,"height":40,
                "monitor":0,"focused":true,"minimized":false,"sandboxed_app_id":"","stacking":0}]"#,
        )
        .unwrap();
        assert_eq!(w[0].id, 7);
        assert_eq!(w[0].app_name, "Google Chrome");
        let p: PointerState = serde_json::from_str(
            r#"{"x":5,"y":6,"buttons":1,"edges":[{"bit":1,"down":true,"x":5,"y":6,"t_us":90}],"now_us":100}"#,
        )
        .unwrap();
        assert_eq!(p.edges.len(), 1);
        assert!(p.edges[0].instant(&p) <= Instant::now());
    }

    #[test]
    fn bundled_metadata_matches_the_uuid() {
        let v: serde_json::Value = serde_json::from_str(METADATA).unwrap();
        assert_eq!(v["uuid"], EXTENSION_UUID);
        assert_eq!(bundled_version(), 1);
    }
}
