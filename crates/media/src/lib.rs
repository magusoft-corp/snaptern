//! Video via a bundled FFmpeg binary run as a subprocess.
//!
//! Frames come back over stdout pipes (PAM for RGBA frames, f32le for audio); nothing decodes a
//! whole video into memory. Export picks a stream copy for plain trims and one filter graph
//! otherwise (see [`export_method`]).
//!
//! Required in the bundled ffmpeg build:
//! - decoders: h264, hevc, vp8, vp9, av1 (libdav1d), aac, opus, vorbis, mp3, flac, pcm_s16le
//!   (and the other WAV PCM formats), png, gif, rawvideo, subrip (subtitle track input)
//! - encoders: libx264, libx264rgb (lossless GIF intermediate; ffv1 as fallback), libvpx-vp9,
//!   aac, libopus, gif, png, pam, mov_text and webvtt (soft subtitles) (+ h264_videotoolbox /
//!   nvenc / qsv / amf / vaapi where the platform has them)
//! - demuxers: mov/mp4, matroska/webm, image2, png_pipe, gif, rawvideo (composed export input),
//!   lavfi (hardware-encoder probe), mp3, ogg, flac, wav (music; M4A goes through mov), srt
//!   (subtitle track input)
//! - muxers: mp4, webm, matroska (GIF intermediate), gif, image2, image2pipe, f32le, null
//!   (also the loudness measuring pass), framecrc
//! - filters: setpts, asetpts, concat, overlay, scale, crop, fps, format, null, palettegen,
//!   paletteuse, showinfo, aresample, atempo, apad, atrim, color (lavfi source), hwupload
//!   (vaapi); for the soundtrack mix aformat, volume, afade, adelay, amix, asetnsamples,
//!   asplit, sidechaincompress, afftdn, alimiter, loudnorm, anullsrc
//! - protocols: file, pipe
//! - FFmpeg ≥ 7: filter graphs longer than 8 KiB are read from a file (`-/filter_complex`),
//!   which keeps the command under the Windows command-line limit
//!
//! CONTRACT (owned by the media agent — keep these signatures stable):
//!
//! * [`probe`], [`audio_duration`], [`extract_frame`], [`thumbnails`], [`FrameReader`],
//!   [`AudioReader`].
//! * [`voice_track`]: pieces of a recording's voice for a voice service, and the new voice
//!   assembled on the source timeline (`VideoProject::sound_path`, which both exports and
//!   the preview read in place of the recording's sound).
//! * [`export`] for unstyled projects (stream copy or one filter graph with markups).
//! * [`export_composed`] for styled projects (`VideoProject::is_styled`): every output frame
//!   is produced by a [`ComposeFn`] (the app passes `snaptern_render::Compositor`).
//! * [`image_codec`]: still images in every format (`open_image`, `decode_image`,
//!   `encode_image`, `write_image`, `can_encode`, `register_image_hooks`, `OPEN_EXTENSIONS`).
//!   AVIF and HEIC go through ffmpeg (encoders: libaom-av1 or libsvtav1, libx265; decoders:
//!   libdav1d, hevc; muxer: avif; demuxer: mov with HEIF stream groups, FFmpeg ≥ 7.1), JPEG XL
//!   through ffmpeg's libjxl or, with the `libjxl` feature, a statically linked libjxl.

use image::RgbaImage;
use snaptern_core::video::{ExportOptions, VideoProject};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

mod audio_mix;
mod compose_export;
pub mod encoders;
mod export;
mod frames;
mod heif;
pub mod image_codec;
#[cfg(feature = "libjxl")]
mod jxl_native;
mod probe;
pub mod process;
mod subtitle_track;
pub mod voice_track;

pub use encoders::{H264Encoder, h264_encoder, webm_encoder};
pub use export::{
    ExportMethod, GIF_DEFAULT_FPS, GIF_DEFAULT_MAX_WIDTH, click_ripple, export_method,
};
pub use frames::{
    AudioReader, CameraFeed, FrameReader, FrameReaderOptions, ReaderStopper, extract_keyframe,
    preview_hwaccel,
};
pub use probe::keyframes;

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
    /// A still image could not be decoded or encoded.
    #[error("{0}")]
    Image(String),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MediaInfo {
    pub duration: f64,
    /// Display size (rotation applied).
    pub width: u32,
    pub height: u32,
    /// Average frame rate.
    pub fps: f64,
    pub has_audio: bool,
    /// ffmpeg codec names, e.g. `h264`, `vp9`, `aac`.
    pub video_codec: String,
    pub audio_codec: Option<String>,
    /// ffmpeg demuxer names, e.g. `mov,mp4,m4a,3gp,3g2,mj2` or `matroska,webm`.
    pub container: String,
    pub pix_fmt: String,
    /// Overall bit rate in bits per second.
    pub bit_rate: Option<u64>,
    /// Name of each sound track in stream order (`handler_name`, empty when unnamed). A
    /// recording with the microphone and the computer's sound has [`separate_tracks`]
    /// (`snaptern_core::video::separate_tracks`).
    pub audio_tracks: Vec<String>,
}

impl MediaInfo {
    /// `(voice, other)` sound track indices when the voice is on a track of its own.
    pub fn separate_tracks(&self) -> Option<(usize, usize)> {
        snaptern_core::video::separate_tracks(&self.audio_tracks)
    }

    /// The sound track that holds the voice: the microphone's own track, else the first.
    pub fn voice_track(&self) -> usize {
        self.separate_tracks().map_or(0, |(voice, _)| voice)
    }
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
    probe::probe(path)
}

/// Length in seconds of a sound file (music: MP3, M4A, OGG, FLAC, WAV…) or of a video with
/// sound. [`probe`] needs a video stream; this needs an audio stream.
pub fn audio_duration(path: &Path) -> Result<f64, MediaError> {
    probe::audio_duration(path)
}

/// One frame at `time` seconds, scaled to fit `max_width`.
pub fn extract_frame(path: &Path, time: f64, max_width: u32) -> Result<RgbaImage, MediaError> {
    frames::extract_frame(path, time, max_width)
}

/// `count` evenly spaced thumbnails for the timeline filmstrip.
pub fn thumbnails(path: &Path, count: usize, height: u32) -> Result<Vec<RgbaImage>, MediaError> {
    frames::thumbnails(path, count, height)
}

/// Renders markups for a given time; the app passes `snaptern_render::render_overlay`.
pub type OverlayFn<'a> = &'a (dyn Fn(f64) -> RgbaImage + Sync);

/// Progress callback (0.0–1.0); return `false` to cancel.
pub type ProgressFn<'a> = &'a mut dyn FnMut(f32) -> bool;

/// Exports the project. Plain trims are stream-copied; markups are burned in.
///
/// An active `project.soundtrack` (unless `options.mute`) re-encodes the sound: music clips
/// mixed under the recording, ducked while someone speaks (or, without speech ranges, by the
/// voice itself), voice gain and noise reduction, a peak limiter at -1 dBFS, and, with a
/// loudness target, a measuring pass (the first 10% of `progress`) before the final encode.
/// The video then has sound when the recording or a music clip has any. With
/// `options.subtitles` and captions left on the output timeline, MP4 and WebM get a soft
/// subtitle track and `<stem>.srt` / `<stem>.vtt` are written next to `output` (GIF: only the
/// files) once the export succeeds.
pub fn export(
    project: &VideoProject,
    options: &ExportOptions,
    overlay: OverlayFn,
    output: &Path,
    progress: ProgressFn,
) -> Result<(), MediaError> {
    export::export(project, options, overlay, output, progress)
}

/// Called once per output frame with the source time, the output time and the decoded
/// source frame (full source resolution, RGBA); fills `out` with the canvas
/// (`canvas.0 × canvas.1 × 4` bytes, straight-alpha RGBA).
pub type ComposeFn<'a> = &'a mut dyn FnMut(f64, f64, RgbaImage, &mut [u8]);

/// Exports a styled project to MP4, WebM or GIF at `canvas` size (`options.height` is ignored;
/// the caller sizes the canvas). Opens one [`FrameReader`] per kept segment (reader fps =
/// output fps / segment speed), calls `compose` for each output frame and writes the result
/// to ffmpeg as `-f rawvideo -pix_fmt rgba`. Audio comes from the source with the same
/// trim/cut graph plus `atempo` for speed segments (unless `options.mute`), mixed with the
/// soundtrack and given subtitles as in [`export`]. GIF goes through a lossless temporary
/// file for `palettegen`/`paletteuse`. Memory stays bounded (a couple of frames). Cancelling
/// via `progress` returns [`MediaError::Cancelled`] and removes the partial output.
pub fn export_composed(
    project: &VideoProject,
    options: &ExportOptions,
    canvas: (u32, u32),
    compose: ComposeFn,
    output: &Path,
    progress: ProgressFn,
) -> Result<(), MediaError> {
    compose_export::export_composed(project, options, canvas, compose, output, progress)
}
