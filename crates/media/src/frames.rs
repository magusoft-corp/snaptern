//! Decoding frames to RGBA: single frames, filmstrip thumbnails and a streaming reader for playback.
//! Frames travel over a stdout pipe as PAM images (self-describing size, no temp files).

use crate::process::{FfmpegProcess, KillHandle, SpawnOptions};
use crate::{MediaError, probe};
use image::RgbaImage;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::ChildStdout;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

fn s(v: impl ToString) -> String {
    v.to_string()
}

fn input_args(path: &Path, start: f64) -> Vec<String> {
    let mut a = Vec::new();
    if start > 0.0 {
        a.extend([s("-ss"), format!("{start:.6}")]);
    }
    a.extend([s("-i"), path.to_string_lossy().into_owned()]);
    a
}

fn pam_out() -> [String; 8] {
    [
        s("-an"),
        s("-sn"),
        s("-dn"),
        s("-c:v"),
        s("pam"),
        s("-f"),
        s("image2pipe"),
        s("pipe:1"),
    ]
}

/// Scale filter fitting the frame into `max_w` x `max_h` (0 = unbounded), never upscaling.
fn fit_filter(max_w: u32, max_h: u32) -> Option<String> {
    fit_filter_with(max_w, max_h, "area")
}

/// [`fit_filter`] with another swscale algorithm (`bilinear` is several times cheaper than
/// `area` when shrinking, and looks the same in a moving preview).
fn fit_filter_with(max_w: u32, max_h: u32, flags: &str) -> Option<String> {
    let w = if max_w > 0 {
        format!("min(iw\\,{max_w})")
    } else {
        s("iw")
    };
    let h = if max_h > 0 {
        format!("min(ih\\,{max_h})")
    } else {
        s("ih")
    };
    (max_w > 0 || max_h > 0).then(|| {
        format!(
            "scale=w='{w}':h='{h}':force_original_aspect_ratio=decrease:flags={flags},format=rgba"
        )
    })
}

/// Reads one PAM image from the stream; `Ok(None)` on a clean end of stream.
pub(crate) fn read_pam(r: &mut impl BufRead) -> Result<Option<RgbaImage>, MediaError> {
    let (mut w, mut h, mut depth) = (0u32, 0u32, 0u32);
    let mut line = String::new();
    let mut first = true;
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 {
            return if first {
                Ok(None)
            } else {
                Err(MediaError::Ffmpeg("truncated PAM header".into()))
            };
        }
        let l = line.trim();
        if first {
            if l != "P7" {
                return Err(MediaError::Ffmpeg(format!("unexpected frame header {l:?}")));
            }
            first = false;
            continue;
        }
        let mut it = l.split_whitespace();
        match (it.next(), it.next()) {
            (Some("WIDTH"), Some(v)) => w = v.parse().unwrap_or(0),
            (Some("HEIGHT"), Some(v)) => h = v.parse().unwrap_or(0),
            (Some("DEPTH"), Some(v)) => depth = v.parse().unwrap_or(0),
            (Some("ENDHDR"), _) => break,
            _ => {}
        }
    }
    if w == 0 || h == 0 || !(3..=4).contains(&depth) {
        return Err(MediaError::Ffmpeg(format!(
            "unsupported PAM frame {w}x{h}x{depth}"
        )));
    }
    let mut buf = vec![0u8; (w * h * depth) as usize];
    r.read_exact(&mut buf)?;
    if depth == 3 {
        buf = buf
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();
    }
    Ok(RgbaImage::from_raw(w, h, buf))
}

fn decode_all(args: Vec<String>) -> Result<Vec<RgbaImage>, MediaError> {
    let mut p = FfmpegProcess::spawn_with(
        &args,
        SpawnOptions {
            pipe_stdin: false,
            pipe_stdout: true,
            ..Default::default()
        },
    )?;
    let mut out = BufReader::with_capacity(1 << 20, p.take_stdout().expect("stdout piped"));
    let mut frames = Vec::new();
    let read = loop {
        match read_pam(&mut out) {
            Ok(Some(f)) => frames.push(f),
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    drop(out);
    let waited = p.wait();
    read?;
    waited?;
    Ok(frames)
}

/// Input and output arguments that decode only the keyframe at or before `time`.
///
/// `-copyts` keeps that keyframe: its timestamp is before the seek target, so without it ffmpeg
/// drops the frame and waits for the next keyframe, or returns nothing in the last GOP.
/// Slice threads decode a single frame without the start-up delay of frame threads.
fn keyframe_args(path: &Path, time: f64) -> Vec<String> {
    let decode = ["-thread_type", "slice", "-skip_frame", "nokey"];
    let mut a: Vec<String> = decode.map(s).into();
    a.push(s("-noaccurate_seek"));
    a.extend(input_args(path, time));
    a.push(s("-copyts"));
    a
}

fn single_frame_args(path: &Path, time: f64, max_width: u32, keyframe_only: bool) -> Vec<String> {
    let mut a = if keyframe_only {
        keyframe_args(path, time)
    } else {
        input_args(path, time)
    };
    a.extend([s("-frames:v"), s("1")]);
    a.extend([
        "-vf".into(),
        fit_filter(max_width, 0).unwrap_or(s("format=rgba")),
    ]);
    a.extend(pam_out());
    a
}

/// One frame at `time` seconds (frame-accurate), scaled to fit `max_width` (0 = original size).
pub fn extract_frame(path: &Path, time: f64, max_width: u32) -> Result<RgbaImage, MediaError> {
    let time = time.max(0.0);
    if let Some(f) = decode_all(single_frame_args(path, time, max_width, false))?.pop() {
        return Ok(f);
    }
    // Past the last frame: return the final one.
    let mut a = vec![s("-sseof"), s("-1")];
    a.extend(input_args(path, 0.0));
    a.extend([
        "-vf".into(),
        fit_filter(max_width, 0).unwrap_or(s("format=rgba")),
    ]);
    a.extend(pam_out());
    decode_all(a)?
        .pop()
        .ok_or_else(|| MediaError::Ffmpeg(format!("no video frame at {time:.3}s")))
}

/// The keyframe at or before `time`: much faster than [`extract_frame`], for coarse scrubbing.
pub fn extract_keyframe(path: &Path, time: f64, max_width: u32) -> Result<RgbaImage, MediaError> {
    match decode_all(single_frame_args(path, time.max(0.0), max_width, true))?.pop() {
        Some(f) => Ok(f),
        None => extract_frame(path, time, max_width),
    }
}

/// `count` evenly spaced thumbnails (at the middle of each slot) for the timeline filmstrip,
/// each `height` pixels tall. Seeks run in parallel processes; on long clips each thumbnail is the
/// keyframe at or before its slot time.
pub fn thumbnails(path: &Path, count: usize, height: u32) -> Result<Vec<RgbaImage>, MediaError> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let info = probe(path)?;
    let times: Vec<f64> = (0..count)
        .map(|i| info.duration * (i as f64 + 0.5) / count as f64)
        .collect();
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(2, 8)
        .min(count);
    let height = if height == 0 { info.height } else { height };
    let flags = if height < info.height {
        "area"
    } else {
        "bicubic"
    };
    let filter = format!("scale=-2:{height}:flags={flags},format=rgba");
    // With slots this far apart the nearest preceding keyframe is close enough, and decoding a
    // single keyframe instead of a whole GOP makes long clips ~3x faster.
    let keyframe_only = info.duration / count as f64 >= 2.0;
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut results: Vec<Option<Result<RgbaImage, MediaError>>> =
        (0..count).map(|_| None).collect();
    let slots = std::sync::Mutex::new(&mut results);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= count {
                        break;
                    }
                    let mut a = vec![s("-threads"), s("2")];
                    if keyframe_only {
                        a.extend(keyframe_args(path, times[i]));
                    } else {
                        a.extend(input_args(path, times[i]));
                    }
                    a.extend([s("-frames:v"), s("1"), s("-vf"), filter.clone()]);
                    a.extend(pam_out());
                    let r = decode_all(a).and_then(|mut f| {
                        f.pop().ok_or_else(|| {
                            MediaError::Ffmpeg(format!("no frame at {:.3}s", times[i]))
                        })
                    });
                    slots.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
                }
            });
        }
    });
    // A slot past the end of a variable-length stream may come back empty; reuse its neighbour.
    let mut out: Vec<RgbaImage> = Vec::with_capacity(count);
    let mut first_err = None;
    for r in results.into_iter().flatten() {
        match r {
            Ok(img) => out.push(img),
            Err(e) => match out.last() {
                Some(prev) => out.push(prev.clone()),
                None => {
                    first_err.get_or_insert(e);
                }
            },
        }
    }
    if out.is_empty() {
        return Err(first_err.unwrap_or(MediaError::Ffmpeg("no thumbnails".into())));
    }
    while out.len() < count {
        out.insert(0, out[0].clone());
    }
    Ok(out)
}

/// Options for [`FrameReader`].
#[derive(Debug, Clone, PartialEq)]
pub struct FrameReaderOptions {
    /// Source time of the first frame, in seconds.
    pub start: f64,
    /// Stop at this source time (exclusive); `None` reads to the end.
    pub end: Option<f64>,
    /// Output frame rate; frames are resampled (duplicated/dropped) to this rate.
    pub fps: f64,
    /// Fit frames into this box (0 = unbounded); never upscales.
    pub max_width: u32,
    pub max_height: u32,
    /// Interactive playback: decode on the GPU where that is dependable (see
    /// [`preview_hwaccel`]) and scale with a cheaper filter. Export keeps exact software
    /// decoding.
    pub preview: bool,
}

/// The hardware decoder preview playback asks ffmpeg for: VideoToolbox on macOS and
/// Direct3D 11 on Windows (present on every supported system; ffmpeg decodes in software
/// when a stream is not supported). On Linux the drivers vary too much, so it is opt-in:
/// `SNAPTERN_HWACCEL=<ffmpeg -hwaccel name>` (e.g. `vaapi`, `cuda`, `auto`).
/// `SNAPTERN_HWACCEL=none` turns it off everywhere.
pub fn preview_hwaccel() -> Option<String> {
    let chosen = std::env::var("SNAPTERN_HWACCEL").ok();
    match chosen.as_deref().map(str::trim) {
        Some("" | "none" | "off" | "0") => None,
        Some(name) => Some(name.to_owned()),
        None if cfg!(target_os = "macos") => Some(s("videotoolbox")),
        None if cfg!(windows) => Some(s("d3d11va")),
        None => None,
    }
}

impl Default for FrameReaderOptions {
    fn default() -> Self {
        Self {
            start: 0.0,
            end: None,
            fps: 30.0,
            max_width: 0,
            max_height: 0,
            preview: false,
        }
    }
}

/// Streams decoded RGBA frames from a running ffmpeg, starting at `start`, at a fixed rate.
/// Memory stays bounded: ffmpeg blocks on the pipe until the next frame is read.
/// Dropping the reader stops ffmpeg.
pub struct FrameReader {
    process: Option<FfmpegProcess>,
    stdout: BufReader<ChildStdout>,
    start: f64,
    fps: f64,
    index: u64,
    error: Option<MediaError>,
    /// Hardware decoding: how to start again in software if it fails before a frame.
    retry: Option<(PathBuf, FrameReaderOptions)>,
    /// Stops this reader from another thread, whichever ffmpeg it runs by then.
    stopper: ReaderStopper,
}

/// Stops a [`FrameReader`] from another thread: its ffmpeg is killed (a blocked read then
/// ends) and it never starts another one.
#[derive(Clone, Default)]
pub struct ReaderStopper(Arc<ReaderStopperState>);

#[derive(Default)]
struct ReaderStopperState {
    stopped: AtomicBool,
    process: Mutex<Option<KillHandle>>,
}

impl ReaderStopper {
    pub fn stop(&self) {
        self.0.stopped.store(true, Ordering::SeqCst);
        if let Some(process) = &*self.0.process.lock().unwrap() {
            process.kill();
        }
    }

    fn stopped(&self) -> bool {
        self.0.stopped.load(Ordering::SeqCst)
    }

    fn follow(&self, process: &FfmpegProcess) {
        *self.0.process.lock().unwrap() = Some(process.kill_handle());
        // Stopped while the new process started.
        if self.stopped() {
            process.kill_handle().kill();
        }
    }
}

impl FrameReader {
    /// Starts ffmpeg. With `options.preview` and a hardware decoder, a decoder that fails
    /// before the first frame is retried in software, so the first [`Iterator::next`] may
    /// take a little longer then.
    pub fn open(path: &Path, options: &FrameReaderOptions) -> Result<FrameReader, MediaError> {
        let hwaccel = if options.preview {
            preview_hwaccel()
        } else {
            None
        };
        Self::spawn(path, options, hwaccel)
    }

    fn spawn(
        path: &Path,
        options: &FrameReaderOptions,
        hwaccel: Option<String>,
    ) -> Result<FrameReader, MediaError> {
        if !path.is_file() {
            return Err(MediaError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("{} not found", path.display()),
            )));
        }
        let fps = if options.fps > 0.0 { options.fps } else { 30.0 };
        let start = options.start.max(0.0);
        let mut a = Vec::new();
        if let Some(hw) = &hwaccel {
            a.extend([s("-hwaccel"), hw.clone()]);
        }
        a.extend(input_args(path, start));
        if let Some(end) = options.end {
            a.extend([s("-t"), format!("{:.6}", (end - start).max(0.0))]);
        }
        let mut vf = format!("fps={fps}");
        vf.push(',');
        let flags = if options.preview { "bilinear" } else { "area" };
        vf.push_str(
            &fit_filter_with(options.max_width, options.max_height, flags)
                .unwrap_or(s("format=rgba")),
        );
        a.extend([s("-vf"), vf]);
        a.extend(pam_out());
        let mut process = FfmpegProcess::spawn_with(
            &a,
            SpawnOptions {
                pipe_stdin: false,
                pipe_stdout: true,
                ..Default::default()
            },
        )?;
        let stdout = BufReader::with_capacity(1 << 20, process.take_stdout().expect("stdout"));
        let stopper = ReaderStopper::default();
        stopper.follow(&process);
        Ok(FrameReader {
            stopper,
            process: Some(process),
            stdout,
            start,
            fps,
            index: 0,
            error: None,
            retry: hwaccel.map(|_| (path.to_path_buf(), options.clone())),
        })
    }

    /// Source timestamp of the next frame.
    pub fn next_timestamp(&self) -> f64 {
        self.start + self.index as f64 / self.fps
    }

    /// Stops this reader from another thread; a blocked read then ends.
    pub fn stopper(&self) -> ReaderStopper {
        self.stopper.clone()
    }

    /// The error that ended iteration early, if any.
    pub fn error(&self) -> Option<&MediaError> {
        self.error.as_ref()
    }

    /// Stops decoding now.
    pub fn stop(&mut self) {
        if let Some(mut p) = self.process.take() {
            p.kill();
        }
    }

    fn finish(&mut self) {
        if let Some(mut p) = self.process.take()
            && let Err(e) = p.finish()
        {
            self.error.get_or_insert(e);
        }
    }
}

impl Iterator for FrameReader {
    type Item = (f64, RgbaImage);

    fn next(&mut self) -> Option<Self::Item> {
        self.process.as_ref()?;
        match read_pam(&mut self.stdout) {
            Ok(Some(img)) => {
                let t = self.next_timestamp();
                self.index += 1;
                Some((t, img))
            }
            Ok(None) => {
                self.finish();
                // Nothing at all, or an error: a hardware decoder may have given up.
                let failed = self.index == 0 || self.error.is_some();
                if failed && self.software() {
                    return self.next();
                }
                None
            }
            Err(e) => {
                self.stop();
                if self.software() {
                    return self.next();
                }
                self.error = Some(e);
                None
            }
        }
    }
}

impl FrameReader {
    /// After hardware decoding failed: goes on in software from the next frame. `false`
    /// when this reader already decodes in software (or ffmpeg can't start again).
    fn software(&mut self) -> bool {
        let Some((path, mut options)) = self.retry.take() else {
            return false;
        };
        self.stop();
        // Killed on purpose, not a failing decoder.
        if self.stopper.stopped() {
            return false;
        }
        options.start = self.next_timestamp();
        match Self::spawn(&path, &options, None) {
            Ok(mut software) => {
                if let Some(process) = &software.process {
                    self.stopper.follow(process);
                }
                software.stopper = self.stopper.clone();
                *self = software;
                true
            }
            Err(e) => {
                self.error = Some(e);
                false
            }
        }
    }
}

impl Drop for FrameReader {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Streams decoded audio as interleaved `f32` PCM, for playback alongside a [`FrameReader`].
pub struct AudioReader {
    process: FfmpegProcess,
    stdout: BufReader<ChildStdout>,
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioReader {
    /// `end` limits decoding to that source time.
    pub fn open(
        path: &Path,
        start: f64,
        end: Option<f64>,
        sample_rate: u32,
        channels: u16,
    ) -> Result<AudioReader, MediaError> {
        Self::open_at_speed(path, start, end, sample_rate, channels, 1.0)
    }

    /// Like [`AudioReader::open`] for sound track `track` (0 = the first) of the file.
    pub fn open_track(
        path: &Path,
        track: usize,
        start: f64,
        end: Option<f64>,
        sample_rate: u32,
        channels: u16,
    ) -> Result<AudioReader, MediaError> {
        Self::open_inner(path, track, start, end, sample_rate, channels, 1.0)
    }

    /// Like [`AudioReader::open`], played `speed` times faster (0.5–4) at the original pitch.
    pub fn open_at_speed(
        path: &Path,
        start: f64,
        end: Option<f64>,
        sample_rate: u32,
        channels: u16,
        speed: f64,
    ) -> Result<AudioReader, MediaError> {
        Self::open_inner(path, 0, start, end, sample_rate, channels, speed)
    }

    fn open_inner(
        path: &Path,
        track: usize,
        start: f64,
        end: Option<f64>,
        sample_rate: u32,
        channels: u16,
        speed: f64,
    ) -> Result<AudioReader, MediaError> {
        let mut a = input_args(path, start.max(0.0));
        // The first track is the mix players play; ffmpeg's own pick could be another one.
        a.extend([s("-map"), format!("0:a:{track}?")]);
        let speed = speed.clamp(0.5, 4.0);
        if let Some(end) = end {
            // `-t` limits the output, which atempo has already sped up.
            let length = (end - start.max(0.0)).max(0.0) / speed;
            a.extend([s("-t"), format!("{length:.6}")]);
        }
        if (speed - 1.0).abs() > 1e-3 {
            // atempo takes 0.5–2 per instance; chain two for 4×.
            let filter = if speed > 2.0 {
                format!("atempo=2,atempo={:.4}", speed / 2.0)
            } else {
                format!("atempo={speed:.4}")
            };
            a.extend([s("-af"), filter]);
        }
        a.extend([
            s("-vn"),
            s("-sn"),
            s("-dn"),
            s("-ac"),
            s(channels),
            s("-ar"),
            s(sample_rate),
            s("-f"),
            s("f32le"),
            s("pipe:1"),
        ]);
        let mut process = FfmpegProcess::spawn_with(
            &a,
            SpawnOptions {
                pipe_stdin: false,
                pipe_stdout: true,
                ..Default::default()
            },
        )?;
        let stdout = BufReader::with_capacity(1 << 16, process.take_stdout().expect("stdout"));
        Ok(AudioReader {
            process,
            stdout,
            sample_rate,
            channels,
        })
    }

    /// Fills `out` with samples; returns how many were written (0 = end of stream).
    pub fn read(&mut self, out: &mut [f32]) -> Result<usize, MediaError> {
        let mut bytes = vec![0u8; out.len() * 4];
        let mut filled = 0;
        while filled < bytes.len() {
            let n = self.stdout.read(&mut bytes[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        let samples = filled / 4;
        for (o, c) in out.iter_mut().zip(bytes[..samples * 4].as_chunks::<4>().0) {
            *o = f32::from_le_bytes(*c);
        }
        if samples == 0 {
            self.process.finish()?;
        }
        Ok(samples)
    }
}

impl Drop for AudioReader {
    fn drop(&mut self) {
        self.process.kill();
    }
}

/// Frames of a second video (the webcam) looked up by time while another video plays or
/// exports. Reading forward streams; jumping back or far ahead reopens the reader. Holds at
/// most two frames.
pub struct CameraFeed {
    path: PathBuf,
    fps: f64,
    max_side: u32,
    reader: Option<FrameReader>,
    current: Option<(f64, RgbaImage)>,
    next: Option<(f64, RgbaImage)>,
    failed: bool,
    /// Camera time at which the video was found to end (no frames from here on).
    ends_at: Option<f64>,
}

impl CameraFeed {
    pub fn new(path: &Path, fps: f64, max_side: u32) -> CameraFeed {
        CameraFeed {
            path: path.to_path_buf(),
            fps: if fps > 1.0 { fps.min(60.0) } else { 30.0 },
            max_side,
            reader: None,
            current: None,
            next: None,
            failed: false,
            ends_at: None,
        }
    }

    /// The camera frame shown at `t` (camera seconds), or `None` before its start, after its
    /// end, or when the file can't be read.
    pub fn frame_at(&mut self, t: f64) -> Option<&RgbaImage> {
        if self.failed || t < 0.0 {
            return None;
        }
        // Past the end of a camera video that stopped early: no frames, and no new reader.
        if self.ends_at.is_some_and(|end| t >= end) {
            return None;
        }
        let step = 1.0 / self.fps;
        let behind = self.current.as_ref().is_some_and(|(ct, _)| t + step < *ct);
        let far = self.current.as_ref().is_none_or(|(ct, _)| t > ct + 1.0);
        if self.reader.is_none() || behind || far {
            self.reopen(t);
        }
        loop {
            match &self.next {
                Some((nt, _)) if *nt <= t + step * 0.5 => {
                    self.current = self.next.take();
                    self.next = self.reader.as_mut().and_then(Iterator::next);
                    if self.next.is_none()
                        && let Some((ct, _)) = &self.current
                    {
                        self.ends_at = Some(ct + step);
                    }
                }
                _ => break,
            }
        }
        self.current.as_ref().map(|(_, image)| image)
    }

    fn reopen(&mut self, t: f64) {
        let options = FrameReaderOptions {
            start: t.max(0.0),
            end: None,
            fps: self.fps,
            max_width: self.max_side,
            max_height: self.max_side,
            preview: false,
        };
        match FrameReader::open(&self.path, &options) {
            Ok(mut reader) => {
                self.current = reader.next();
                self.next = reader.next();
                match (&self.current, &self.next) {
                    (None, _) => self.ends_at = Some(t.max(0.0)),
                    (Some((ct, _)), None) => self.ends_at = Some(ct + 1.0 / self.fps),
                    _ => {}
                }
                self.reader = Some(reader);
            }
            Err(_) => {
                // A missing or broken camera file just shows no bubble.
                self.failed = true;
                self.reader = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_reader_does_not_restart_in_software() {
        let Some(ffmpeg) = crate::ffmpeg_path() else {
            eprintln!("skipped: ffmpeg not found");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mp4");
        let made = std::process::Command::new(ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc=duration=20:size=64x64:rate=30")
            .args(["-pix_fmt", "yuv420p"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(made.success());
        let options = FrameReaderOptions {
            fps: 30.0,
            preview: true,
            ..Default::default()
        };
        let mut reader = FrameReader::spawn(&clip, &options, Some("auto".into())).unwrap();
        assert!(reader.next().is_some());
        // Where the hardware decoder failed at once, the reader already went to software;
        // arm the retry again so stopping is tested on every machine.
        reader.retry = Some((clip.clone(), options.clone()));
        reader.stopper().stop();
        let rest = reader.by_ref().count();
        assert!(rest < 300, "{rest} frames after stopping");
        assert!(reader.process.is_none(), "no software restart");
    }
}
