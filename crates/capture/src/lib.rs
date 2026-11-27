//! Screenshots and recordings using each OS's capture APIs.
//! CONTRACT (owned by the capture agent — keep these signatures stable):

use image::RgbaImage;
use std::path::PathBuf;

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

pub fn displays() -> Result<Vec<DisplayInfo>, CaptureError> {
    Err(CaptureError::Unsupported("stub".into()))
}

/// Windows in front-to-back order (excluding Snaptern's own windows).
pub fn windows() -> Result<Vec<WindowInfo>, CaptureError> {
    Ok(Vec::new())
}

/// Every display, frozen at the same moment (used by the region-selection overlay).
pub fn capture_all_displays() -> Result<Vec<DisplayCapture>, CaptureError> {
    Err(CaptureError::Unsupported("stub".into()))
}

pub fn capture_display(id: u32) -> Result<DisplayCapture, CaptureError> {
    let _ = id;
    Err(CaptureError::Unsupported("stub".into()))
}

/// `shadow` adds a macOS-style drop shadow around the window image.
pub fn capture_window(id: u32, shadow: bool) -> Result<RgbaImage, CaptureError> {
    let _ = (id, shadow);
    Err(CaptureError::Unsupported("stub".into()))
}

/// Stitches frames captured while scrolling into one tall image.
pub fn stitch_vertical(frames: &[RgbaImage]) -> Option<RgbaImage> {
    frames.first().cloned()
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecordTarget {
    Display(u32),
    Window(u32),
    /// Region in logical desktop coordinates on a display.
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
    pub output: PathBuf,
}

/// A running recording (fragmented MP4, playable even after a crash).
pub struct Recorder {}

impl Recorder {
    pub fn start(config: RecordConfig) -> Result<Recorder, CaptureError> {
        let _ = config;
        Err(CaptureError::Unsupported("stub".into()))
    }
    pub fn pause(&mut self) {}
    pub fn resume(&mut self) {}
    pub fn is_paused(&self) -> bool {
        false
    }
    pub fn elapsed(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }
    /// Stops and finalizes the file; returns its path.
    pub fn stop(self) -> Result<PathBuf, CaptureError> {
        Err(CaptureError::Unsupported("stub".into()))
    }
}

/// True when running under a Wayland session (portal-only capture; no global window list).
pub fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}
