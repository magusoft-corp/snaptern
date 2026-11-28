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
}
