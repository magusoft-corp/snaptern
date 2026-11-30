//! Cursor track recorded next to a video so the editor can restyle or smooth the cursor.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Current track format version written by the recorder.
pub const CURSOR_TRACK_VERSION: u32 = 2;

/// Cursor positions in video pixels, timestamps in seconds on the recording timeline
/// (paused time excluded). Samples are taken at ~60 Hz and stored only when something changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CursorTrack {
    pub version: u32,
    /// Size of the captured area in video pixels.
    pub width: u32,
    pub height: u32,
    pub samples: Vec<CursorSample>,
    /// Whether the system cursor is baked into the video frames. Version 1 tracks lack the
    /// field and load as `true`, which keeps `CursorMode::Styled` off (no double cursor).
    #[serde(default = "baked_by_default")]
    pub cursor_in_video: bool,
}

fn baked_by_default() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(from = "RawCursorSample")]
pub struct CursorSample {
    pub t: f64,
    pub x: f32,
    pub y: f32,
    /// Bit 0 left, bit 1 right, bit 2 middle.
    pub buttons: u8,
    /// One of the [`shape`] ids; 0 (arrow) in version 1 tracks.
    #[serde(default)]
    pub shape: u8,
}

/// Accepts the canonical fields plus `t_ms`/`pressed`, written by development builds of the
/// video editor before the formats were unified.
#[derive(Deserialize)]
struct RawCursorSample {
    t: Option<f64>,
    t_ms: Option<f64>,
    x: f32,
    y: f32,
    buttons: Option<u8>,
    pressed: Option<u8>,
    #[serde(default)]
    shape: u8,
}

impl From<RawCursorSample> for CursorSample {
    fn from(raw: RawCursorSample) -> Self {
        CursorSample {
            t: raw.t.or(raw.t_ms.map(|ms| ms / 1000.0)).unwrap_or(0.0),
            x: raw.x,
            y: raw.y,
            buttons: raw.buttons.or(raw.pressed).unwrap_or(0),
            shape: raw.shape,
        }
    }
}

/// A button press at `t` seconds, at `(x, y)` in video pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Click {
    pub t: f64,
    pub x: f32,
    pub y: f32,
}

/// How long a click ripple stays on screen, in seconds.
pub const RIPPLE_SECONDS: f64 = 0.45;
/// Exports draw the ripple in this many discrete steps.
pub const RIPPLE_STEPS: usize = 8;

/// Ripple shape at `progress` (0–1) of the animation: (radius as a fraction of the largest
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

/// Cursor shape ids stored in [`CursorSample::shape`]. Unknown values draw the arrow.
pub mod shape {
    pub const ARROW: u8 = 0;
    pub const POINTER: u8 = 1;
    pub const TEXT: u8 = 2;
    pub const CROSSHAIR: u8 = 3;
    pub const GRAB: u8 = 4;
    pub const GRABBING: u8 = 5;
    pub const RESIZE_H: u8 = 6;
    pub const RESIZE_V: u8 = 7;
    pub const NOT_ALLOWED: u8 = 8;
    pub const WAIT: u8 = 9;
    /// Number of known shapes.
    pub const COUNT: u8 = 10;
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

    /// True when any sample has a button down (auto zoom then uses clicks, not dwell).
    pub fn has_clicks(&self) -> bool {
        self.samples.iter().any(|s| s.buttons != 0)
    }

    /// [`Self::clicks`] in the pixels of a `width` × `height` video.
    pub fn clicks_in(&self, width: u32, height: u32) -> Vec<Click> {
        let sx = width as f32 / self.width.max(1) as f32;
        let sy = height as f32 / self.height.max(1) as f32;
        self.clicks()
            .into_iter()
            .map(|c| Click {
                x: c.x * sx,
                y: c.y * sy,
                ..c
            })
            .collect()
    }

    /// Every moment a button went down (a press while another button is held counts too).
    pub fn clicks(&self) -> Vec<Click> {
        let mut out = Vec::new();
        let mut held = 0u8;
        for s in &self.samples {
            if s.buttons & !held != 0 {
                out.push(Click {
                    t: s.t,
                    x: s.x,
                    y: s.y,
                });
            }
            held = s.buttons;
        }
        out
    }
}

/// `<output stem>.cursor.json` next to the recording.
pub fn cursor_track_path(output: &Path) -> PathBuf {
    output.with_extension("cursor.json")
}

/// How a screen recording treats the cursor (setting `record_cursor`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordCursor {
    /// Frames without the system cursor plus a track, so the editor draws it (styled).
    #[default]
    Editable,
    /// System cursor drawn into the frames (track still written, `cursor_in_video: true`).
    Baked,
    /// No cursor in the frames; track still written.
    Hidden,
}

impl RecordCursor {
    /// Mapping for a `RecordConfig` without `cursor` (callers that only know the old
    /// boolean, e.g. the CLI's `show_cursor`).
    pub fn from_show_cursor(show_cursor: bool) -> Self {
        if show_cursor {
            RecordCursor::Baked
        } else {
            RecordCursor::Hidden
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_1_track_loads_unchanged() {
        let json = r#"{"version":1,"width":640,"height":480,
            "samples":[{"t":0.5,"x":10.0,"y":20.5,"buttons":1}]}"#;
        let track: CursorTrack = serde_json::from_str(json).unwrap();
        assert_eq!(track.version, 1);
        assert!(track.cursor_in_video);
        assert_eq!(
            track.samples,
            vec![CursorSample {
                t: 0.5,
                x: 10.0,
                y: 20.5,
                buttons: 1,
                shape: shape::ARROW,
            }]
        );
        assert!(track.has_clicks());
    }

    #[test]
    fn version_2_track_round_trips() {
        let track = CursorTrack {
            version: CURSOR_TRACK_VERSION,
            width: 1920,
            height: 1080,
            samples: vec![CursorSample {
                t: 1.0,
                x: 5.0,
                y: 6.0,
                buttons: 0,
                shape: shape::TEXT,
            }],
            cursor_in_video: false,
        };
        let back: CursorTrack =
            serde_json::from_str(&serde_json::to_string(&track).unwrap()).unwrap();
        assert_eq!(back, track);
        assert!(cursor_track_path(Path::new("/x/rec.mp4")).ends_with("rec.cursor.json"));
    }

    #[test]
    fn dev_build_track_with_t_ms_and_pressed_loads() {
        let json = r#"{"version":2,"width":10,"height":10,
            "samples":[{"t_ms":250,"x":1.0,"y":2.0,"pressed":2}]}"#;
        let track: CursorTrack = serde_json::from_str(json).unwrap();
        assert_eq!(track.samples[0].t, 0.25);
        assert_eq!(track.samples[0].buttons, 2);
    }

    fn sample(t: f64, buttons: u8) -> CursorSample {
        CursorSample {
            t,
            x: 0.0,
            y: 0.0,
            buttons,
            shape: shape::ARROW,
        }
    }

    #[test]
    fn clicks_are_presses() {
        let track = CursorTrack {
            version: CURSOR_TRACK_VERSION,
            width: 10,
            height: 10,
            samples: vec![
                sample(0.0, 0),
                sample(0.1, 1),
                sample(0.116, 1),
                sample(0.133, 0),
                sample(0.4, 1),
                sample(0.42, 3),
                sample(0.5, 0),
            ],
            cursor_in_video: true,
        };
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
