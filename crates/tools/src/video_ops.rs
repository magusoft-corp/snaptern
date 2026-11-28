//! Video operations (video agent). CONTRACT: signatures and serde shapes are stable.

use crate::spec::OverlaySpec;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct RecordParams {
    /// "screen" (primary or `display`), "window" (`window` id) or "region".
    pub target: String,
    #[serde(default)]
    pub display: Option<u32>,
    #[serde(default)]
    pub window: Option<u32>,
    #[serde(default)]
    pub region: Option<[i32; 4]>,
    /// Seconds to record (required for agents; recording stops by itself).
    pub duration: f64,
    #[serde(default)]
    pub fps: Option<u32>,
    #[serde(default)]
    pub microphone: bool,
    #[serde(default)]
    pub system_audio: bool,
    #[serde(default)]
    pub show_cursor: Option<bool>,
    /// .mp4 (default) — convert with `export` for WebM/GIF.
    #[serde(default)]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VideoResult {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub duration: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

pub fn record(params: &RecordParams) -> anyhow::Result<VideoResult> {
    let _ = params;
    todo!()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VideoInfo {
    pub path: PathBuf,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
    pub codec: String,
}

pub fn info(input: &std::path::Path) -> anyhow::Result<VideoInfo> {
    let _ = input;
    todo!()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EditParams {
    pub input: PathBuf,
    /// Keep from this second (default 0).
    #[serde(default)]
    pub start: Option<f64>,
    /// Keep until this second (default: end).
    #[serde(default)]
    pub end: Option<f64>,
    /// `[start, end]` ranges (source seconds) to remove.
    #[serde(default)]
    pub cuts: Vec<[f64; 2]>,
    /// Annotations shown during time ranges (arrows, boxes, text, blur…).
    #[serde(default)]
    pub overlays: Vec<OverlaySpec>,
    /// "mp4" (default), "webm" or "gif"; or taken from `output`'s extension.
    #[serde(default)]
    pub format: Option<String>,
    /// Output height: "source" (default), "2160", "1080", "720", "480".
    #[serde(default)]
    pub size: Option<String>,
    /// Frames per second for GIF (default 15) or to resample video.
    #[serde(default)]
    pub fps: Option<u32>,
    /// Drop the audio track.
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

/// Trims, cuts, burns in timed overlays and exports MP4/WebM/GIF in one pass (stream copy
/// for plain trims).
pub fn edit(params: &EditParams) -> anyhow::Result<VideoResult> {
    let _ = params;
    todo!()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FrameParams {
    pub input: PathBuf,
    /// Seconds.
    pub time: f64,
    /// Longest side in px (default: source size).
    #[serde(default)]
    pub max_width: Option<u32>,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

/// One frame as an image (poster images, thumbnails).
pub fn frame(params: &FrameParams) -> anyhow::Result<crate::image_ops::ImageResult> {
    let _ = params;
    todo!()
}
