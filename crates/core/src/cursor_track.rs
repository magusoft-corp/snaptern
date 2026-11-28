//! Cursor track: pointer positions and button state recorded next to a screen recording.
//!
//! The recorder writes `<video stem>.cursor.json` beside the video (see [`path_for`]):
//!
//! ```json
//! { "version": 2, "width": 1920, "height": 1080,
//!   "samples": [ { "t_ms": 500, "x": 812.0, "y": 431.5, "pressed": 1 } ] }
//! ```
//!
//! - `width`/`height`: size of the captured area in video pixels.
//! - `t_ms`: milliseconds on the recording timeline (paused time excluded), so it matches video time.
//! - `x`/`y`: pointer position in video pixels (may be outside the frame when the pointer is).
//! - `pressed`: mouse buttons held, as bits: 1 left, 2 right, 4 middle; 0 when none.
//!
//! Samples are taken at about 60 Hz and stored only when something changed (and at least once a
//! second). Version 1 files (`t` in seconds, `buttons` instead of `pressed`) still load.
//! The editor derives click ripples from it ([`CursorTrack::clicks`]); cursor restyling and
//! smoothing can build on the same samples.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const VERSION: u32 = 2;

/// How long a click ripple stays on screen, in seconds.
pub const RIPPLE_SECONDS: f64 = 0.45;
/// Exports draw the ripple in this many discrete steps.
pub const RIPPLE_STEPS: usize = 8;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CursorTrack {
    pub version: u32,
    pub width: u32,
    pub height: u32,
    pub samples: Vec<CursorSample>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct CursorSample {
    pub t_ms: u64,
    pub x: f32,
    pub y: f32,
    pub pressed: u8,
}

/// A button press at `t` seconds, at `(x, y)` in video pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Click {
    pub t: f64,
    pub x: f32,
    pub y: f32,
}

/// `<video stem>.cursor.json` next to the recording.
pub fn path_for(video: &Path) -> PathBuf {
    video.with_extension("cursor.json")
}

impl CursorTrack {
    pub fn new(width: u32, height: u32) -> CursorTrack {
        CursorTrack {
            version: VERSION,
            width,
            height,
            samples: Vec::new(),
        }
    }

    pub fn load(path: &Path) -> std::io::Result<CursorTrack> {
        let data = std::fs::read(path)?;
        let raw: RawTrack = serde_json::from_slice(&data).map_err(std::io::Error::other)?;
        Ok(raw.into())
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let data = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        std::fs::write(path, data)
    }

    /// Every moment a button went down (a press while another button is held counts too).
    pub fn clicks(&self) -> Vec<Click> {
        let mut out = Vec::new();
        let mut held = 0u8;
        for s in &self.samples {
            if s.pressed & !held != 0 {
                out.push(Click {
                    t: s.t_ms as f64 / 1000.0,
                    x: s.x,
                    y: s.y,
                });
            }
            held = s.pressed;
        }
        out
    }
}

/// Ripple shape `progress` (0–1) into the animation: (radius as a fraction of the largest
/// radius, opacity).
pub fn ripple(progress: f64) -> (f32, f32) {
    let p = progress.clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - p).powi(3);
    ((0.35 + 0.65 * eased) as f32, (1.0 - p).powf(1.5) as f32)
}

/// Largest ripple radius for a video of this height, in video pixels.
pub fn ripple_radius(video_height: u32) -> f32 {
    (video_height as f32 / 30.0).clamp(14.0, 72.0)
}

#[derive(Deserialize)]
struct RawTrack {
    #[serde(default)]
    version: u32,
    width: u32,
    height: u32,
    #[serde(default)]
    samples: Vec<RawSample>,
}

#[derive(Deserialize)]
struct RawSample {
    t_ms: Option<f64>,
    /// Version 1: seconds.
    t: Option<f64>,
    x: f32,
    y: f32,
    pressed: Option<u8>,
    /// Version 1 name of `pressed`.
    buttons: Option<u8>,
}

impl From<RawTrack> for CursorTrack {
    fn from(raw: RawTrack) -> CursorTrack {
        let _ = raw.version;
        CursorTrack {
            version: VERSION,
            width: raw.width,
            height: raw.height,
            samples: raw
                .samples
                .into_iter()
                .map(|s| CursorSample {
                    t_ms: s
                        .t_ms
                        .or(s.t.map(|t| t * 1000.0))
                        .unwrap_or(0.0)
                        .max(0.0)
                        .round() as u64,
                    x: s.x,
                    y: s.y,
                    pressed: s.pressed.or(s.buttons).unwrap_or(0),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(t_ms: u64, pressed: u8) -> CursorSample {
        CursorSample {
            t_ms,
            x: t_ms as f32,
            y: 5.0,
            pressed,
        }
    }

    #[test]
    fn round_trips_and_documents_the_format() {
        let dir = tempfile::tempdir().unwrap();
        let path = path_for(&dir.path().join("rec.mp4"));
        assert!(path.ends_with("rec.cursor.json"));
        let mut track = CursorTrack::new(640, 480);
        track.samples.push(sample(500, 1));
        track.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            r#"{"version":2,"width":640,"height":480,"samples":[{"t_ms":500,"x":500.0,"y":5.0,"pressed":1}]}"#
        );
        assert_eq!(CursorTrack::load(&path).unwrap(), track);
    }

    #[test]
    fn loads_version_1() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.cursor.json");
        std::fs::write(
            &path,
            r#"{"version":1,"width":10,"height":10,"samples":[{"t":0.25,"x":1.0,"y":2.0,"buttons":2}]}"#,
        )
        .unwrap();
        let track = CursorTrack::load(&path).unwrap();
        assert_eq!(
            track.samples,
            vec![CursorSample {
                t_ms: 250,
                x: 1.0,
                y: 2.0,
                pressed: 2
            }]
        );
    }

    #[test]
    fn clicks_are_presses() {
        let mut track = CursorTrack::new(10, 10);
        track.samples = vec![
            sample(0, 0),
            sample(100, 1),
            sample(116, 1),
            sample(133, 0),
            sample(400, 1),
            sample(420, 3),
            sample(500, 0),
        ];
        let times: Vec<f64> = track.clicks().iter().map(|c| c.t).collect();
        assert_eq!(times, vec![0.1, 0.4, 0.42]);
    }

    #[test]
    fn ripple_grows_and_fades() {
        let (r0, a0) = ripple(0.0);
        let (r1, a1) = ripple(1.0);
        assert!(r0 < r1 && (r1 - 1.0).abs() < 1e-6);
        assert!(a0 > 0.99 && a1 < 1e-6);
    }
}
