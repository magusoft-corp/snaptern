//! Video via a bundled FFmpeg binary run as a subprocess.
//! CONTRACT (owned by the media agent — keep these signatures stable):

use image::RgbaImage;
use snaptern_core::video::{ExportOptions, VideoProject};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub mod process;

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
/// The result is cached for the process lifetime.
pub fn ffmpeg_path() -> Option<PathBuf> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| find_tool("ffmpeg", "SNAPTERN_FFMPEG"))
        .clone()
}

/// Path of ffprobe: bundled locations, `SNAPTERN_FFPROBE`, next to the resolved ffmpeg, then PATH.
pub fn ffprobe_path() -> Option<PathBuf> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        bundled_tool("ffprobe")
            .or_else(|| env_tool("SNAPTERN_FFPROBE"))
            .or_else(|| {
                let dir = ffmpeg_path()?.parent()?.to_path_buf();
                is_file(dir.join(exe_name("ffprobe")))
            })
            .or_else(|| path_tool("ffprobe"))
    })
    .clone()
}

fn find_tool(name: &str, env: &str) -> Option<PathBuf> {
    bundled_tool(name)
        .or_else(|| env_tool(env))
        .or_else(|| path_tool(name))
}

fn exe_name(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

fn is_file(p: PathBuf) -> Option<PathBuf> {
    p.is_file().then_some(p)
}

fn bundled_tool(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let file = exe_name(name);
    let mut candidates = vec![dir.join(&file)];
    if cfg!(target_os = "macos") {
        candidates.push(dir.join("../Resources").join(&file));
    }
    if cfg!(target_os = "linux") {
        candidates.push(dir.join("../lib/snaptern").join(&file));
    }
    candidates.into_iter().find_map(is_file)
}

fn env_tool(env: &str) -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os(env)?);
    is_file(p)
}

fn path_tool(name: &str) -> Option<PathBuf> {
    let file = exe_name(name);
    std::env::split_paths(&std::env::var_os("PATH")?).find_map(|d| is_file(d.join(&file)))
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
