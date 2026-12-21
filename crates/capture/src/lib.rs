//! Screenshots and recordings using each OS's capture APIs.
//! CONTRACT (owned by the capture agent — keep these signatures stable):
//!
//! Backends: X11 via xcb (RandR, XShm) on Linux/X11; xdg-desktop-portal on Wayland;
//! `xcap` on macOS and Windows. Recording runs a bundled FFmpeg subprocess
//! (`x11grab`, `avfoundation`, `ddagrab`/`gdigrab`, or PipeWire frames piped as rawvideo).
//! Wayland recordings of screens and regions on GNOME (unsandboxed) use Mutter's ScreenCast
//! D-Bus API without a dialog; windows, other compositors and sandboxes use the portal.
//!
//! Recording: `Recorder::start(RecordConfig) -> Result<Recorder, CaptureError>`, or in two
//! steps `Recorder::prepare(RecordConfig) -> Result<PreparedRecording, CaptureError>` (opens
//! the source, e.g. the portal dialog, before a countdown) then
//! `PreparedRecording::start(self) -> Result<Recorder, CaptureError>`.
//! `Recorder`: `pause`, `end_capture` (pause with stop's patience), `resume`, `is_paused`,
//! `elapsed`, `warnings`, `refresh_audio_warnings`, `encoder_name`, `source_ended` (Wayland
//! session stopped from outside), `stop -> PathBuf`.
//!
//! [`CursorTrack`], [`CursorSample`], [`cursor_track_path`] and [`RecordCursor`] are defined
//! in `snaptern_core::cursor` and re-exported here; [`RecordConfig::cursor`] selects
//! editable / baked / hidden cursor recording.

#[cfg(target_os = "linux")]
mod convert;
mod record;
mod shadow;
mod stitch;
#[cfg_attr(target_os = "linux", allow(dead_code))]
mod xcap_backend;

#[cfg(target_os = "linux")]
pub mod gnome_shell;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
mod x11;

use image::RgbaImage;
use std::path::PathBuf;

/// Process-local identity for clipboard deduplication. Include every channel,
/// even for large captures where two images may differ by only one pixel.
#[cfg(windows)]
pub fn clipboard_fingerprint(image: &RgbaImage) -> u64 {
    use std::hash::BuildHasher;
    use std::sync::LazyLock;
    static HASHER: LazyLock<foldhash::fast::RandomState> = LazyLock::new(Default::default);
    HASHER.hash_one((image.dimensions(), image.as_raw()))
}

#[cfg(all(test, windows))]
#[test]
fn clipboard_identity_includes_dimensions_and_every_channel() {
    let original = RgbaImage::new(13, 7);
    let expected = clipboard_fingerprint(&original);
    assert_eq!(expected, clipboard_fingerprint(&original.clone()));
    assert_ne!(expected, clipboard_fingerprint(&RgbaImage::new(7, 13)));
    let mut changed = original.clone();
    for i in 0..changed.as_raw().len() {
        changed.as_mut()[i] = 1;
        assert_ne!(expected, clipboard_fingerprint(&changed));
        changed.as_mut()[i] = 0;
    }
}

pub use record::camera::{CAMERA_START_TIMEOUT, CameraRecorder, camera_supported};
pub use record::cursor::{CursorSample, CursorTrack, cursor_track_path};
pub use record::keys::{KeyRecorder, keystrokes_supported};
pub use record::{
    PreparedRecording, Recorder, cursor_tracking_supported, set_wayland_restore_token,
    set_wayland_window_restore_token, system_audio_supported, warm_up, wayland_restore_token,
    wayland_window_restore_token,
};
pub use shadow::{ShadowPadding, add_window_shadow, shadow_padding};
pub use snaptern_core::cursor::{CURSOR_TRACK_VERSION, RecordCursor, shape};
pub use stitch::Stitcher;
#[cfg(target_os = "linux")]
pub use wayland::{
    reset_denied_screenshot_permission, screenshot_permission, start_portal_registration,
    wait_for_registration,
};

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("screen recording permission denied")]
    PermissionDenied,
    #[error("not supported on this platform: {0}")]
    Unsupported(String),
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DisplayInfo {
    pub id: u32,
    pub name: String,
    /// Position and size in logical (desktop) coordinates.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
    pub primary: bool,
}

/// A window; position and size are logical (desktop) coordinates and include decorations.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowInfo {
    pub id: u32,
    pub title: String,
    pub app_name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// A captured display: pixels are physical, `info` is logical.
#[derive(Debug, Clone)]
pub struct DisplayCapture {
    pub info: DisplayInfo,
    pub image: RgbaImage,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Backend {
    #[cfg(target_os = "linux")]
    X11,
    #[cfg(target_os = "linux")]
    Wayland,
    #[cfg(not(target_os = "linux"))]
    Native,
}

fn backend() -> Result<Backend, CaptureError> {
    #[cfg(target_os = "linux")]
    {
        if is_wayland() {
            Ok(Backend::Wayland)
        } else if std::env::var_os("DISPLAY").is_some() {
            Ok(Backend::X11)
        } else {
            Err(CaptureError::Unsupported(
                "no graphical session (neither WAYLAND_DISPLAY nor DISPLAY is set)".into(),
            ))
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(Backend::Native)
    }
}

#[cfg(not(target_os = "linux"))]
fn ensure_permission() -> Result<(), CaptureError> {
    if has_permission() {
        Ok(())
    } else {
        Err(CaptureError::PermissionDenied)
    }
}

/// Windows smaller than this (logical px) are skipped in [`windows`].
const MIN_WINDOW_SIZE: u32 = 24;

pub(crate) fn is_tiny(width: u32, height: u32) -> bool {
    width < MIN_WINDOW_SIZE || height < MIN_WINDOW_SIZE
}

pub(crate) fn is_own_app(app_name: &str) -> bool {
    app_name.eq_ignore_ascii_case("snaptern")
}

pub fn displays() -> Result<Vec<DisplayInfo>, CaptureError> {
    match backend()? {
        #[cfg(target_os = "linux")]
        Backend::X11 => {
            let x = x11::X11::connect()?;
            let scale = x.scale_factor();
            Ok(x.displays()?
                .iter()
                .map(|d| x11::to_display_info(d, scale))
                .collect())
        }
        #[cfg(target_os = "linux")]
        Backend::Wayland => wayland::displays(),
        #[cfg(not(target_os = "linux"))]
        Backend::Native => xcap_backend::displays(),
    }
}

/// Windows in front-to-back order (excluding Snaptern's own windows). On Wayland only GNOME
/// with Snaptern's Shell extension lists windows ([`gnome_shell`]); elsewhere it is empty.
pub fn windows() -> Result<Vec<WindowInfo>, CaptureError> {
    match backend()? {
        #[cfg(target_os = "linux")]
        Backend::X11 => x11::with_x11(|x| {
            let scale = x.scale_factor();
            let own_pid = std::process::id();
            Ok(x.windows()?
                .iter()
                .filter(|w| w.pid != Some(own_pid) && !is_own_app(&w.app_name))
                .map(|w| x11::to_window_info(w, scale))
                .filter(|w| !is_tiny(w.width, w.height))
                .collect())
        }),
        #[cfg(target_os = "linux")]
        Backend::Wayland => Ok(wayland::windows()),
        #[cfg(not(target_os = "linux"))]
        Backend::Native => xcap_backend::windows(),
    }
}

/// Every display, frozen at the same moment (used by the region-selection overlay).
/// Displays are captured on parallel threads (one portal screenshot on Wayland).
pub fn capture_all_displays() -> Result<Vec<DisplayCapture>, CaptureError> {
    match backend()? {
        #[cfg(target_os = "linux")]
        Backend::X11 => x11::with_x11(|x| {
            let scale = x.scale_factor();
            let list = x.displays()?;
            let images = x.capture_roots(&list)?;
            Ok(list
                .iter()
                .zip(images)
                .map(|(d, image)| DisplayCapture {
                    info: x11::to_display_info(d, scale),
                    image,
                })
                .collect())
        }),
        #[cfg(target_os = "linux")]
        Backend::Wayland => wayland::capture_all(),
        #[cfg(not(target_os = "linux"))]
        Backend::Native => {
            ensure_permission()?;
            xcap_backend::capture_all()
        }
    }
}

pub fn capture_display(id: u32) -> Result<DisplayCapture, CaptureError> {
    match backend()? {
        #[cfg(target_os = "linux")]
        Backend::X11 => x11::with_x11(|x| {
            let d = x
                .displays()?
                .into_iter()
                .find(|d| d.id == id)
                .ok_or_else(|| CaptureError::Other(format!("display {id} not found")))?;
            Ok(DisplayCapture {
                info: x11::to_display_info(&d, x.scale_factor()),
                image: x.capture_root(&d)?,
            })
        }),
        #[cfg(target_os = "linux")]
        Backend::Wayland => wayland::capture_all()?
            .into_iter()
            .find(|c| c.info.id == id)
            .ok_or_else(|| CaptureError::Other(format!("display {id} not found"))),
        #[cfg(not(target_os = "linux"))]
        Backend::Native => {
            ensure_permission()?;
            xcap_backend::capture_display(id)
        }
    }
}

/// `shadow` adds a macOS-style drop shadow around the window image (see [`add_window_shadow`]).
pub fn capture_window(id: u32, shadow: bool) -> Result<RgbaImage, CaptureError> {
    let (img, scale) = match backend()? {
        #[cfg(target_os = "linux")]
        Backend::X11 => x11::with_x11(|x| {
            let w = x
                .windows()?
                .into_iter()
                .find(|w| w.id == id)
                .ok_or_else(|| CaptureError::Other(format!("window {id} not found")))?;
            Ok((x.capture_window(&w)?, x.scale_factor()))
        })?,
        #[cfg(target_os = "linux")]
        Backend::Wayland => wayland::capture_window(id)?,
        #[cfg(not(target_os = "linux"))]
        Backend::Native => {
            ensure_permission()?;
            xcap_backend::capture_window(id)?
        }
    };
    Ok(if shadow {
        add_window_shadow(&img, scale)
    } else {
        img
    })
}

/// Stitches frames captured while scrolling into one tall image.
/// Fixed headers/footers are kept once; frames that don't overlap are appended.
/// [`Stitcher`] does the same as the frames arrive.
pub fn stitch_vertical(frames: &[RgbaImage]) -> Option<RgbaImage> {
    stitch::stitch_vertical(frames)
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecordTarget {
    Display(u32),
    Window(u32),
    /// Region in logical coordinates relative to the top-left corner of `display`.
    Region {
        display: u32,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordConfig {
    pub target: RecordTarget,
    pub fps: u32,
    pub microphone: bool,
    pub system_audio: bool,
    pub show_cursor: bool,
    /// Cursor handling; `None` = derived from `show_cursor`
    /// (`RecordCursor::from_show_cursor`), the behaviour before this field existed.
    pub cursor: Option<RecordCursor>,
    pub output: PathBuf,
    /// Draw a ring at every click into the video (Wayland; elsewhere the cursor track keeps
    /// the clicks for the editor).
    pub click_highlights: bool,
    /// Fail with [`CaptureError::PermissionDenied`] instead of showing a system dialog
    /// (portal pickers), for callers nobody watches (AI agents, scripts).
    pub no_dialogs: bool,
}

/// True when running under a Wayland session (portal-only capture; no global window list).
pub fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// Whether the app may capture the screen. Only macOS gates this (Screen Recording);
/// on Wayland the portal asks per session instead.
pub fn has_permission() -> bool {
    #[cfg(target_os = "macos")]
    {
        objc2_core_graphics::CGPreflightScreenCaptureAccess()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// Asks for screen-capture permission. On macOS this shows the system prompt the first time
/// (later calls only return the current state; the user must enable Snaptern in System
/// Settings › Privacy & Security › Screen Recording and restart the app).
pub fn request_permission() -> bool {
    #[cfg(target_os = "macos")]
    {
        objc2_core_graphics::CGRequestScreenCaptureAccess()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}
