//! Cursor track recorded next to a video so the editor can restyle or smooth the cursor.

use super::Clock;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// Cursor positions in video pixels, timestamps in seconds on the recording timeline
/// (paused time excluded). Samples are taken at ~60 Hz and stored only when something changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CursorTrack {
    pub version: u32,
    /// Size of the captured area in video pixels.
    pub width: u32,
    pub height: u32,
    pub samples: Vec<CursorSample>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CursorSample {
    pub t: f64,
    pub x: f32,
    pub y: f32,
    /// Bit 0 left, bit 1 right, bit 2 middle.
    pub buttons: u8,
}

impl CursorTrack {
    pub fn load(path: &Path) -> std::io::Result<CursorTrack> {
        let data = std::fs::read(path)?;
        serde_json::from_slice(&data).map_err(std::io::Error::other)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let data = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        std::fs::write(path, data)
    }
}

/// `<output stem>.cursor.json` next to the recording.
pub fn cursor_track_path(output: &Path) -> PathBuf {
    output.with_extension("cursor.json")
}

/// Maps pointer coordinates (platform pointer space) into video pixels.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CursorMapping {
    pub origin_x: f64,
    pub origin_y: f64,
    pub scale: f64,
    pub width: u32,
    pub height: u32,
}

pub(crate) struct Tracker {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<Vec<CursorSample>>,
    mapping: CursorMapping,
}

impl Tracker {
    /// Starts polling, or returns `None` where the pointer can't be read without extra
    /// permissions (Wayland).
    pub fn start(mapping: CursorMapping, clock: Arc<Clock>) -> Option<Tracker> {
        let mut source = PointerSource::open()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("cursor-track".into())
            .spawn(move || {
                let mut samples: Vec<CursorSample> = Vec::new();
                let mut last_t = -1.0f64;
                while !stop_flag.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_micros(16_667));
                    if clock.is_paused() {
                        continue;
                    }
                    let Some((px, py, buttons)) = source.query() else {
                        continue;
                    };
                    let t = clock.elapsed().as_secs_f64();
                    let x = ((px - mapping.origin_x) * mapping.scale) as f32;
                    let y = ((py - mapping.origin_y) * mapping.scale) as f32;
                    let changed = samples
                        .last()
                        .is_none_or(|s| s.x != x || s.y != y || s.buttons != buttons);
                    if changed || t - last_t >= 1.0 {
                        samples.push(CursorSample { t, x, y, buttons });
                        last_t = t;
                    }
                }
                samples
            })
            .ok()?;
        Some(Tracker {
            stop,
            handle,
            mapping,
        })
    }

    pub fn finish(self) -> CursorTrack {
        self.stop.store(true, Ordering::Relaxed);
        let samples = self.handle.join().unwrap_or_default();
        CursorTrack {
            version: 1,
            width: self.mapping.width,
            height: self.mapping.height,
            samples,
        }
    }
}

#[cfg(target_os = "linux")]
struct PointerSource(crate::x11::X11);

#[cfg(target_os = "linux")]
impl PointerSource {
    fn open() -> Option<PointerSource> {
        if crate::is_wayland() {
            return None;
        }
        crate::x11::X11::connect().ok().map(PointerSource)
    }

    fn query(&mut self) -> Option<(f64, f64, u8)> {
        self.0.pointer().map(|(x, y, b)| (x as f64, y as f64, b))
    }
}

#[cfg(target_os = "macos")]
struct PointerSource;

#[cfg(target_os = "macos")]
impl PointerSource {
    fn open() -> Option<PointerSource> {
        Some(PointerSource)
    }

    /// Global position in points (top-left origin) and button state; needs no permission.
    fn query(&mut self) -> Option<(f64, f64, u8)> {
        use objc2_core_graphics::{CGEvent, CGEventSource, CGEventSourceStateID, CGMouseButton};
        let event = CGEvent::new(None)?;
        let p = CGEvent::location(Some(&event));
        let state = CGEventSourceStateID::CombinedSessionState;
        let mut buttons = 0u8;
        if CGEventSource::button_state(state, CGMouseButton::Left) {
            buttons |= 1;
        }
        if CGEventSource::button_state(state, CGMouseButton::Right) {
            buttons |= 2;
        }
        if CGEventSource::button_state(state, CGMouseButton::Center) {
            buttons |= 4;
        }
        Some((p.x, p.y, buttons))
    }
}

#[cfg(target_os = "windows")]
struct PointerSource;

#[cfg(target_os = "windows")]
impl PointerSource {
    fn open() -> Option<PointerSource> {
        Some(PointerSource)
    }

    /// Virtual-desktop position in physical pixels (the app is per-monitor DPI aware).
    fn query(&mut self) -> Option<(f64, f64, u8)> {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
        };
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut p = POINT::default();
        // SAFETY: GetCursorPos writes into a valid POINT.
        unsafe { GetCursorPos(&mut p) }.ok()?;
        let down = |vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| {
            // SAFETY: plain state query.
            (unsafe { GetAsyncKeyState(vk.0 as i32) } as u16 & 0x8000) != 0
        };
        let mut buttons = 0u8;
        if down(VK_LBUTTON) {
            buttons |= 1;
        }
        if down(VK_RBUTTON) {
            buttons |= 2;
        }
        if down(VK_MBUTTON) {
            buttons |= 4;
        }
        Some((p.x as f64, p.y as f64, buttons))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
struct PointerSource;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
impl PointerSource {
    fn open() -> Option<PointerSource> {
        None
    }
    fn query(&mut self) -> Option<(f64, f64, u8)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_round_trips() {
        let dir = std::env::temp_dir().join(format!("snaptern-cursor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = cursor_track_path(&dir.join("rec.mp4"));
        assert!(path.ends_with("rec.cursor.json"));
        let track = CursorTrack {
            version: 1,
            width: 640,
            height: 480,
            samples: vec![CursorSample {
                t: 0.5,
                x: 10.0,
                y: 20.5,
                buttons: 1,
            }],
        };
        track.save(&path).unwrap();
        assert_eq!(CursorTrack::load(&path).unwrap(), track);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
