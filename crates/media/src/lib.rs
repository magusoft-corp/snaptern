//! Video via a bundled FFmpeg binary run as a subprocess.
//! CONTRACT (owned by the media agent — keep these signatures stable):

use image::RgbaImage;
use snaptern_core::video::{ExportOptions, VideoProject};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("ffmpeg not found")]
    FfmpegMissing,
    #[error("ffmpeg failed: {0}")]
    Ffmpeg(String),
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("cancelled")]
    Cancelled,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
}

/// Path of the ffmpeg binary: next to the executable, then `SNAPTERN_FFMPEG`, then PATH.
pub fn ffmpeg_path() -> Option<PathBuf> {
    None
}

pub fn probe(path: &Path) -> Result<MediaInfo, MediaError> {
    let _ = path;
    Err(MediaError::FfmpegMissing)
}

/// One frame at `time` seconds, scaled to fit `max_width`.
pub fn extract_frame(path: &Path, time: f64, max_width: u32) -> Result<RgbaImage, MediaError> {
    let _ = (path, time, max_width);
    Err(MediaError::FfmpegMissing)
}

/// `count` evenly spaced thumbnails for the timeline filmstrip.
pub fn thumbnails(path: &Path, count: usize, height: u32) -> Result<Vec<RgbaImage>, MediaError> {
    let _ = (path, count, height);
    Err(MediaError::FfmpegMissing)
}

/// Renders markups for a given time; the app passes `snaptern_render::render_overlay`.
pub type OverlayFn<'a> = &'a (dyn Fn(f64) -> RgbaImage + Sync);

/// Progress callback (0.0–1.0); return `false` to cancel.
pub type ProgressFn<'a> = &'a mut dyn FnMut(f32) -> bool;

/// Exports the project. Plain trims are stream-copied; markups are burned in.
pub fn export(
    project: &VideoProject,
    options: &ExportOptions,
    overlay: OverlayFn,
    output: &Path,
    progress: ProgressFn,
) -> Result<(), MediaError> {
    let _ = (project, options, overlay, output, progress);
    Err(MediaError::FfmpegMissing)
}
