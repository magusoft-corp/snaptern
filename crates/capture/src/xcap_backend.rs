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
    Ok(listed_windows()?
        .into_iter()
        .filter(|(pid, w)| {
            *pid != Some(own_pid)
                && !crate::is_own_app(&w.app_name)
                && !SYSTEM_APPS.contains(&w.app_name.as_str())
                && !(cfg!(target_os = "macos") && w.title.is_empty())
                && !crate::is_tiny(w.width, w.height)
        })
        .map(|(_, w)| w)
        .collect())
}

/// On-screen windows with their owner's pid, front to back.
///
/// One WindowServer query for the whole list: xcap's getters each copy the full window
/// list again (about ten copies per window), which made opening the overlay quadratic
/// in the number of windows.
#[cfg(target_os = "macos")]
fn listed_windows() -> Result<Vec<(Option<u32>, WindowInfo)>, CaptureError> {
    use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType, CGRect};
    use objc2_core_graphics::{
        CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    };

    type Entry = CFDictionary<CFString, CFType>;
    fn value(d: &Entry, key: &str) -> Option<objc2_core_foundation::CFRetained<CFType>> {
        d.get(&CFString::from_str(key))
    }
    fn number(d: &Entry, key: &str) -> Option<i64> {
        value(d, key)?.downcast::<CFNumber>().ok()?.as_i64()
    }
    fn string(d: &Entry, key: &str) -> Option<String> {
        Some(value(d, key)?.downcast::<CFString>().ok()?.to_string())
    }
    fn bounds(d: &Entry) -> Option<CGRect> {
        let dict = value(d, "kCGWindowBounds")?
            .downcast::<CFDictionary>()
            .ok()?;
        let mut rect = CGRect::default();
        // SAFETY: `rect` is a valid out-pointer and `dict` is a CGRect dictionary.
        unsafe { CGRectMakeWithDictionaryRepresentation(Some(&dict), &mut rect) }.then_some(rect)
    }

    let Some(list) = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    ) else {
        return Ok(Vec::new());
    };
    // SAFETY: the window list is an array of dictionaries keyed by CFString.
    let list = unsafe { list.cast_unchecked::<Entry>() };
    Ok(list
        .iter()
        .filter_map(|d| {
            // Same exclusions as xcap's `Window::all`, so ids stay capturable.
            let title = string(&d, "kCGWindowName")?;
            let app_name = string(&d, "kCGWindowOwnerName")?;
            if (title == "StatusIndicator" && app_name == "Window Server")
                || number(&d, "kCGWindowSharingState")? == 0
            {
                return None;
            }
            let rect = bounds(&d)?;
            let info = WindowInfo {
                id: number(&d, "kCGWindowNumber")? as u32,
                title,
                app_name,
                x: rect.origin.x as i32,
                y: rect.origin.y as i32,
                width: rect.size.width as u32,
                height: rect.size.height as u32,
            };
            Some((number(&d, "kCGWindowOwnerPID").map(|p| p as u32), info))
        })
        .collect())
}

#[cfg(not(target_os = "macos"))]
fn listed_windows() -> Result<Vec<(Option<u32>, WindowInfo)>, CaptureError> {
    let mut out = Vec::new();
    for w in Window::all().map_err(map_err)? {
        if w.is_minimized().unwrap_or(false) {
            continue;
        }
        let scale = w
            .current_monitor()
            .and_then(|m| m.scale_factor())
            .unwrap_or(1.0)
            .max(0.1);
        let info = WindowInfo {
            id: w.id().map_err(map_err)?,
            title: w.title().unwrap_or_default(),
            app_name: w.app_name().unwrap_or_default(),
            x: logical(w.x().unwrap_or(0) as f32, scale).round() as i32,
            y: logical(w.y().unwrap_or(0) as f32, scale).round() as i32,
            width: logical(w.width().unwrap_or(0) as f32, scale).round() as u32,
            height: logical(w.height().unwrap_or(0) as f32, scale).round() as u32,
        };
        out.push((w.pid().ok(), info));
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
