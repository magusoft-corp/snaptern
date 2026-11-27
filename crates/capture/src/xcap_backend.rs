//! `xcap` backend: macOS and Windows screenshots and window lists; display info on Wayland.

use crate::{CaptureError, DisplayCapture, DisplayInfo, WindowInfo};
use image::RgbaImage;
use xcap::{Monitor, Window, XCapError};

pub(crate) fn map_err(e: XCapError) -> CaptureError {
    match e {
        XCapError::NotSupported => CaptureError::Unsupported("capture".into()),
        other => CaptureError::Other(other.to_string()),
    }
}

/// xcap reports physical pixels on Windows and logical units elsewhere.
fn logical(v: f32, scale: f32) -> f32 {
    if cfg!(target_os = "windows") {
        v / scale
    } else {
        v
    }
}

pub(crate) fn monitor_info(m: &Monitor) -> Result<DisplayInfo, CaptureError> {
    let scale = m.scale_factor().map_err(map_err)?.max(0.1);
    let name = m
        .friendly_name()
        .ok()
        .filter(|n| !n.trim().is_empty())
        .or_else(|| m.name().ok())
        .unwrap_or_default();
    Ok(DisplayInfo {
        id: m.id().map_err(map_err)?,
        name,
        x: logical(m.x().map_err(map_err)? as f32, scale).round() as i32,
        y: logical(m.y().map_err(map_err)? as f32, scale).round() as i32,
        width: logical(m.width().map_err(map_err)? as f32, scale).round() as u32,
        height: logical(m.height().map_err(map_err)? as f32, scale).round() as u32,
        scale_factor: scale,
        primary: m.is_primary().unwrap_or(false),
    })
}

pub(crate) fn displays() -> Result<Vec<DisplayInfo>, CaptureError> {
    Monitor::all()
        .map_err(map_err)?
        .iter()
        .map(monitor_info)
        .collect()
}

pub(crate) fn monitor_by_id(id: u32) -> Result<Monitor, CaptureError> {
    Monitor::all()
        .map_err(map_err)?
        .into_iter()
        .find(|m| m.id().ok() == Some(id))
        .ok_or_else(|| CaptureError::Other(format!("display {id} not found")))
}

pub(crate) fn capture_monitor(m: &Monitor) -> Result<DisplayCapture, CaptureError> {
    let info = monitor_info(m)?;
    let image = m.capture_image().map_err(map_err)?;
    Ok(DisplayCapture { info, image })
}

pub(crate) fn capture_display(id: u32) -> Result<DisplayCapture, CaptureError> {
    capture_monitor(&monitor_by_id(id)?)
}

/// Captures every display on its own thread so the frames are as simultaneous as possible.
/// Monitor handles are not `Send` on every platform, so each thread looks its display up.
pub(crate) fn capture_all() -> Result<Vec<DisplayCapture>, CaptureError> {
    let count = Monitor::all().map_err(map_err)?.len();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..count)
            .map(|i| {
                scope.spawn(move || {
                    let m = Monitor::all()
                        .map_err(map_err)?
                        .into_iter()
                        .nth(i)
                        .ok_or_else(|| CaptureError::Other("display disappeared".into()))?;
                    capture_monitor(&m)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err(CaptureError::Other("capture thread panicked".into())))
            })
            .collect()
    })
}

/// System surfaces that are never useful as window-capture targets.
const SYSTEM_APPS: &[&str] = &[
    "Window Server",
    "Dock",
    "Control Center",
    "Notification Center",
    "SystemUIServer",
    "Spotlight",
    "WindowManager",
    "TextInputMenuAgent",
    "Program Manager",
];

pub(crate) fn windows() -> Result<Vec<WindowInfo>, CaptureError> {
    let own_pid = std::process::id();
    let mut out = Vec::new();
    for w in Window::all().map_err(map_err)? {
        if w.is_minimized().unwrap_or(false) || w.pid().ok() == Some(own_pid) {
            continue;
        }
        let app_name = w.app_name().unwrap_or_default();
        let title = w.title().unwrap_or_default();
        if crate::is_own_app(&app_name) || SYSTEM_APPS.contains(&app_name.as_str()) {
            continue;
        }
        if cfg!(target_os = "macos") && title.is_empty() {
            continue;
        }
        let scale = w
            .current_monitor()
            .and_then(|m| m.scale_factor())
            .unwrap_or(1.0)
            .max(0.1);
        let info = WindowInfo {
            id: w.id().map_err(map_err)?,
            title,
            app_name,
            x: logical(w.x().unwrap_or(0) as f32, scale).round() as i32,
            y: logical(w.y().unwrap_or(0) as f32, scale).round() as i32,
            width: logical(w.width().unwrap_or(0) as f32, scale).round() as u32,
            height: logical(w.height().unwrap_or(0) as f32, scale).round() as u32,
        };
        if crate::is_tiny(info.width, info.height) {
            continue;
        }
        out.push(info);
    }
    Ok(out)
}

pub(crate) fn window_by_id(id: u32) -> Result<Window, CaptureError> {
    Window::all()
        .map_err(map_err)?
        .into_iter()
        .find(|w| w.id().ok() == Some(id))
        .ok_or_else(|| CaptureError::Other(format!("window {id} not found")))
}

/// Window pixels plus the scale factor of the display it is on.
pub(crate) fn capture_window(id: u32) -> Result<(RgbaImage, f32), CaptureError> {
    let w = window_by_id(id)?;
    let scale = w
        .current_monitor()
        .and_then(|m| m.scale_factor())
        .unwrap_or(1.0);
    let img = w.capture_image().map_err(map_err)?;
    Ok((img, scale))
}
