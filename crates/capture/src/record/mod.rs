//! Screen recording through an FFmpeg subprocess.
//!
//! Each run of ffmpeg writes one fragmented-MP4 segment (playable even after a crash).
//! Pause ends the current segment, resume starts a new one, and `stop` joins the segments
//! with the concat demuxer (stream copy) into the final file.

mod args;
pub(crate) mod camera;
#[cfg(target_os = "linux")]
pub(crate) mod clicks;
pub(crate) mod cursor;
pub(crate) mod keys;
// Parsers for every platform are kept (and unit-tested) everywhere; each OS uses one.
#[allow(dead_code)]
mod devices;
mod encoder;
#[cfg(target_os = "linux")]
pub(crate) mod mutter;
#[cfg(any(test, target_os = "macos", target_os = "windows"))]
mod native_audio;
#[cfg(target_os = "linux")]
mod pulse;
#[cfg(target_os = "linux")]
mod wayland_cast;

use crate::{CaptureError, RecordConfig, RecordCursor, RecordTarget};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use args::Crop;
use args::{AudioDevice, AudioInput, AudioKind, VideoInput};
use cursor::{CursorFeed, CursorMapping, Tracker};
use snaptern_media::MediaError;
use snaptern_media::process::FfmpegProcess;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub(crate) type SharedProcess = Arc<Mutex<Option<FfmpegProcess>>>;

/// How long a new segment may take to report its output before we assume it is running.
const START_TIMEOUT: Duration = Duration::from_secs(4);
/// A piped segment finishing after its input closed is killed only when its output stops
/// growing for `stall` (a fragment is written every keyframe interval, 2 s of video), or
/// when it is still busy after `limit`.
#[derive(Debug, Clone, Copy)]
struct DrainLimits {
    stall: Duration,
    limit: Duration,
}

/// When the recording stops (the app finishes it off the UI thread).
const STOP_DRAIN: DrainLimits = DrainLimits {
    stall: Duration::from_secs(10),
    limit: Duration::from_secs(120),
};
/// When the recording pauses (the UI waits for it).
const PAUSE_DRAIN: DrainLimits = DrainLimits {
    stall: Duration::from_secs(3),
    limit: Duration::from_secs(10),
};

/// `args` as the installed ffmpeg takes them: without the input queue sizes it rejects.
pub(crate) fn for_this_ffmpeg(args: Vec<String>) -> Vec<String> {
    if input_queues_supported() {
        args
    } else {
        args::without_input_queues(args)
    }
}

/// Whether `-thread_queue_size` may come before an input (ffmpeg 8 and older). Checked once.
fn input_queues_supported() -> bool {
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        let Some(ffmpeg) = snaptern_media::ffmpeg_path() else {
            return true;
        };
        let mut cmd = std::process::Command::new(ffmpeg);
        cmd.args([
            "-hide_banner",
            "-nostdin",
            "-thread_queue_size",
            "8",
            "-f",
            "lavfi",
            "-i",
            "color=s=16x16:d=0.1",
            "-frames:v",
            "1",
            "-f",
            "null",
            "-",
        ]);
        cmd.stdin(std::process::Stdio::null());
        cmd.stdout(std::process::Stdio::null());
        cmd.stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        cmd.status().is_ok_and(|s| s.success())
    })
}

/// Whether the platform provides a system audio capture backend.
pub fn system_audio_supported() -> bool {
    cfg!(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows"
    ))
}

/// Whether recordings get a cursor track (pointer and clicks). Wayland doesn't let apps read
/// the global pointer.
pub fn cursor_tracking_supported() -> bool {
    !(cfg!(target_os = "linux") && crate::is_wayland())
}

/// Detects the video encoder in the background so the first recording starts instantly.
pub fn warm_up() {
    let _ = std::thread::Builder::new()
        .name("encoder-probe".into())
        .spawn(|| {
            encoder::select();
        });
}

/// The Wayland screen-cast restore token from the last session (persist it in settings so
/// the portal can skip its picker next time). Always `None` off Linux.
pub fn wayland_restore_token() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        wayland_cast::restore_token(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

pub fn set_wayland_restore_token(token: Option<String>) {
    #[cfg(target_os = "linux")]
    wayland_cast::set_restore_token(false, token);
    #[cfg(not(target_os = "linux"))]
    let _ = token;
}

/// Like [`wayland_restore_token`], for window sources (the portal keeps them apart from
/// monitor sources).
pub fn wayland_window_restore_token() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        wayland_cast::restore_token(true)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

pub fn set_wayland_window_restore_token(token: Option<String>) {
    #[cfg(target_os = "linux")]
    wayland_cast::set_restore_token(true, token);
    #[cfg(not(target_os = "linux"))]
    let _ = token;
}

/// Recording timeline: wall time minus paused time.
pub(crate) struct Clock {
    state: Mutex<(Duration, Option<Instant>)>,
}

impl Clock {
    fn new() -> Clock {
        Clock {
            state: Mutex::new((Duration::ZERO, None)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, (Duration, Option<Instant>)> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts (or resumes) the timeline at `since`, the moment capture actually began.
    fn run_from(&self, since: Instant) {
        let mut s = self.lock();
        if s.1.is_none() {
            s.1 = Some(since.min(Instant::now()));
        }
    }

    fn pause(&self) {
        let mut s = self.lock();
        if let Some(since) = s.1.take() {
            s.0 += since.elapsed();
        }
    }

    pub(crate) fn is_paused(&self) -> bool {
        self.lock().1.is_none()
    }

    pub(crate) fn elapsed(&self) -> Duration {
        let s = self.lock();
        s.0 + s.1.map_or(Duration::ZERO, |t| t.elapsed())
    }
}

/// The cursor mode of `config` (`show_cursor` decides for configs without `cursor`).
pub(crate) fn record_cursor(config: &RecordConfig) -> RecordCursor {
    config
        .cursor
        .unwrap_or_else(|| RecordCursor::from_show_cursor(config.show_cursor))
}

fn media_err(e: MediaError) -> CaptureError {
    match e {
        MediaError::FfmpegMissing => {
            CaptureError::Other("ffmpeg was not found (bundle it next to the app)".into())
        }
        other => CaptureError::Other(other.to_string()),
    }
}

/// What a platform resolved the target into.
struct Plan {
    video: VideoInput,
    fallback: Option<VideoInput>,
    audio: Vec<AudioKind>,
    cursor: Option<CursorMapping>,
    /// Wayland: cursor positions come from the stream metadata instead of the system.
    cursor_feed: Option<CursorFeed>,
    /// The system cursor is drawn into the frames.
    cursor_in_video: bool,
    warnings: Vec<String>,
    #[cfg(target_os = "linux")]
    cast: Option<wayland_cast::Cast>,
}

impl Plan {
    fn new(video: VideoInput) -> Plan {
        Plan {
            video,
            fallback: None,
            audio: Vec::new(),
            cursor: None,
            cursor_feed: None,
            cursor_in_video: false,
            warnings: Vec::new(),
            #[cfg(target_os = "linux")]
            cast: None,
        }
    }
}

/// A running recording (fragmented MP4, playable even after a crash).
pub struct Recorder {
    output: PathBuf,
    fps: u32,
    video: VideoInput,
    audio: Vec<AudioKind>,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    native_audio: Vec<native_audio::NativeAudio>,
    encoder: &'static encoder::VideoEncoder,
    process: SharedProcess,
    segments: Vec<PathBuf>,
    next_segment: usize,
    clock: Arc<Clock>,
    paused: bool,
    cursor: Option<Tracker>,
    warnings: Vec<String>,
    #[cfg(target_os = "linux")]
    cast: Option<wayland_cast::Cast>,
}

/// A recording whose source is open (portal or compositor session, stream format known) but
/// whose encoder has not started: open it before a countdown so the recording starts on time.
/// Dropping it closes the session.
pub struct PreparedRecording {
    output: PathBuf,
    fps: u32,
    process: SharedProcess,
    plan: Plan,
    encoder: &'static encoder::VideoEncoder,
}

impl PreparedRecording {
    /// Starts capturing into the first segment.
    pub fn start(self) -> Result<Recorder, CaptureError> {
        let PreparedRecording {
            output,
            fps,
            process,
            plan,
            encoder,
        } = self;
        let mut rec = Recorder {
            output,
            fps,
            video: plan.video.clone(),
            audio: plan.audio.clone(),
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            native_audio: Vec::new(),
            encoder,
            process,
            segments: Vec::new(),
            next_segment: 0,
            clock: Arc::new(Clock::new()),
            paused: false,
            cursor: None,
            warnings: plan.warnings,
            #[cfg(target_os = "linux")]
            cast: plan.cast,
        };

        // Keep the other source if one fails to start. Try the fallback video grabber before
        // dropping audio, and keep the first successful track layout for every segment.
        let mut audio_options = vec![plan.audio.clone()];
        if plan.audio.len() == 2 {
            audio_options.extend(plan.audio.iter().map(|&kind| vec![kind]));
        }
        if !plan.audio.is_empty() {
            audio_options.push(Vec::new());
        }
        let attempts = audio_options.into_iter().flat_map(|audio| {
            std::iter::once(&plan.video)
                .chain(plan.fallback.iter())
                .map(move |video| (video.clone(), audio.clone()))
        });
        let mut last_err = None;
        for (video, audio) in attempts {
            rec.video = video;
            rec.audio = audio;
            match rec.start_segment() {
                Ok(()) => {
                    last_err = None;
                    break;
                }
                Err(e) => {
                    log::warn!("recording attempt failed: {e}");
                    last_err = Some(e);
                }
            }
        }
        if let Some(e) = last_err {
            return Err(e);
        }
        for kind in plan.audio {
            if !rec.audio.contains(&kind) {
                rec.warnings
                    .push(format!("{} failed to start", kind.label()));
            }
        }
        if rec.video != plan.video {
            rec.warnings
                .push("desktop duplication failed; using GDI capture".into());
        }
        if let Some(mapping) = plan.cursor {
            rec.cursor = Tracker::start(
                mapping,
                Arc::clone(&rec.clock),
                plan.cursor_feed,
                plan.cursor_in_video,
            );
        }
        rec.refresh_audio_warnings();
        Ok(rec)
    }

    /// Whether the source ended before the recording started (e.g. sharing stopped from the
    /// system's indicator).
    pub fn source_ended(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.plan.cast.as_ref().is_some_and(|c| c.ended())
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }
}

impl Recorder {
    /// [`prepare`](Self::prepare) and [`PreparedRecording::start`] in one step.
    pub fn start(config: RecordConfig) -> Result<Recorder, CaptureError> {
        Recorder::prepare(config)?.start()
    }

    /// Validates `config` and opens the capture source (on Wayland the screen-cast session,
    /// which may show the portal's dialog), without starting the encoder.
    pub fn prepare(config: RecordConfig) -> Result<PreparedRecording, CaptureError> {
        if config.fps == 0 || config.fps > 240 {
            return Err(CaptureError::Other(format!(
                "invalid frame rate {}",
                config.fps
            )));
        }
        if snaptern_media::ffmpeg_path().is_none() {
            return Err(media_err(MediaError::FfmpegMissing));
        }
        if !crate::has_permission() {
            return Err(CaptureError::PermissionDenied);
        }
        if let Some(dir) = config.output.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| CaptureError::Other(e.to_string()))?;
        }
        let process: SharedProcess = Arc::new(Mutex::new(None));
        let plan = resolve(&config, &process)?;
        Ok(PreparedRecording {
            output: config.output,
            fps: config.fps,
            process,
            plan,
            encoder: encoder::select(),
        })
    }

    fn segment_path(&self, n: usize) -> PathBuf {
        let stem = self
            .output
            .file_stem()
            .map_or_else(|| "recording".into(), |s| s.to_string_lossy().into_owned());
        self.output.with_file_name(format!("{stem}.part{n}.mp4"))
    }

    /// Runs the timeline from when FFmpeg opened the video input, which may be after the
    /// startup wait (e.g. a Wayland stream whose first frame is late).
    fn start_clock(&self, origin: Arc<OnceLock<Instant>>) {
        if let Some(&began) = origin.get() {
            self.clock.run_from(began);
            return;
        }
        let (process, clock) = (Arc::clone(&self.process), Arc::clone(&self.clock));
        let segment_origin = Arc::clone(&origin);
        let watch = move || loop {
            {
                let mut guard = process.lock().unwrap_or_else(|e| e.into_inner());
                let Some(p) = guard.as_mut() else { return };
                if !p.is_running() {
                    return;
                }
                if let Some(began) = video_began(&p.stderr_tail()) {
                    clock.run_from(*segment_origin.get_or_init(|| began));
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        };
        if let Err(e) = std::thread::Builder::new()
            .name("record-start".into())
            .spawn(watch)
        {
            log::warn!("{e}");
            self.clock.run_from(*origin.get_or_init(Instant::now));
        }
    }

    /// Spawns FFmpeg for the next segment and waits up to [`START_TIMEOUT`] for output.
    fn start_segment(&mut self) -> Result<(), CaptureError> {
        let path = self.segment_path(self.next_segment);
        self.next_segment += 1;
        // Native audio writers use the same video-start observation as the recording clock.
        let origin = Arc::new(OnceLock::new());
        let mut audio = Vec::new();
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        let mut native = Vec::new();
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        let mut open_native = |kind: AudioKind| -> Result<AudioDevice, CaptureError> {
            let (capture, device) = native_audio::NativeAudio::start(kind, Arc::clone(&origin))
                .map_err(|e| CaptureError::Other(format!("{}: {e}", kind.label())))?;
            native.push(capture);
            Ok(device)
        };
        for &kind in &self.audio {
            let device = match kind {
                #[cfg(target_os = "linux")]
                AudioKind::Microphone => {
                    // Devices and the default source can change while a recording is paused.
                    match pulse::microphone(&mut self.warnings) {
                        Some(source) => AudioDevice::Pulse(source),
                        None if self.paused => AudioDevice::Silence,
                        None => return Err(CaptureError::Other("microphone unavailable".into())),
                    }
                }
                #[cfg(target_os = "linux")]
                AudioKind::System => AudioDevice::Pulse("@DEFAULT_MONITOR@".into()),
                // FFmpeg's AVFoundation microphone drops audio whenever another input
                // stalls the reader, so the microphone comes in as native PCM too.
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                AudioKind::Microphone | AudioKind::System => open_native(kind)?,
                #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
                _ => return Err(CaptureError::Unsupported(kind.label().into())),
            };
            audio.push(AudioInput { kind, device });
        }
        let args = for_this_ffmpeg(args::segment_args(
            &self.video,
            &audio,
            self.encoder,
            self.fps,
            &path,
        ));
        log::debug!("ffmpeg -hide_banner -nostats {args:?}");
        let p = FfmpegProcess::spawn(&args, true).map_err(media_err)?;
        *self.lock_process() = Some(p);
        let spawned = Instant::now();
        let deadline = spawned + START_TIMEOUT;
        loop {
            {
                let mut guard = self.lock_process();
                let p = guard.as_mut().expect("segment process");
                if !p.is_running() {
                    let tail = p.stderr_tail();
                    let mut p = guard.take().expect("segment process");
                    p.kill();
                    drop(guard);
                    let _ = std::fs::remove_file(&path);
                    return Err(CaptureError::Other(format!(
                        "ffmpeg stopped right away:\n{}",
                        last_lines(&tail, 8)
                    )));
                }
                let tail = p.stderr_tail();
                if origin.get().is_none()
                    && let Some(began) = video_began(&tail)
                {
                    origin.get_or_init(|| began);
                }
                if tail.contains("Output #0") {
                    break;
                }
            }
            if Instant::now() > deadline {
                log::warn!("ffmpeg has not reported its output yet; assuming it is recording");
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            self.native_audio = native;
        }
        self.segments.push(path);
        self.start_clock(origin);
        Ok(())
    }

    fn lock_process(&self) -> std::sync::MutexGuard<'_, Option<FfmpegProcess>> {
        self.process.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn stop_segment(&mut self, limits: DrainLimits) {
        let Some(mut p) = self.lock_process().take() else {
            return;
        };
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        for audio in &self.native_audio {
            // FFmpeg closes its PCM inputs when it quits. Keep feeding them until then.
            audio.begin_shutdown();
        }
        let result = if self.video.reads_stdin() {
            // Frames arrive on stdin, so end of input (not `q`) finishes the file.
            drain(&mut p, self.segments.last().map(PathBuf::as_path), limits);
            p.wait()
        } else {
            p.quit()
        };
        self.refresh_audio_warnings();
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        self.native_audio.clear();
        if let Err(e) = result {
            log::warn!("recording segment ended with an error: {e}");
            self.warnings.push(format!("segment error: {e}"));
        }
    }

    pub fn pause(&mut self) {
        self.pause_with(PAUSE_DRAIN);
    }

    /// Ends capturing like [`pause`](Self::pause), but gives the encoder as long to finish
    /// as [`stop`](Self::stop) does. Lets other tracks (e.g. a camera) end before `stop`.
    pub fn end_capture(&mut self) {
        self.pause_with(STOP_DRAIN);
    }

    fn pause_with(&mut self, limits: DrainLimits) {
        if self.paused {
            return;
        }
        // The segment stops capturing as soon as ffmpeg sees `q`, so pause the clock first.
        self.clock.pause();
        self.stop_segment(limits);
        self.paused = true;
    }

    pub fn resume(&mut self) {
        if !self.paused {
            return;
        }
        match self.start_segment() {
            Ok(()) => {
                self.paused = false;
            }
            Err(e) => {
                log::error!("could not resume recording: {e}");
                self.warnings.push(format!("resume failed: {e}"));
            }
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Recorded time, excluding pauses.
    pub fn elapsed(&self) -> Duration {
        self.clock.elapsed()
    }

    /// Non-fatal problems so far (audio unavailable, fallback capture used, …).
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Collects warnings reported by audio capture since the last poll.
    pub fn refresh_audio_warnings(&mut self) {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        for audio in &self.native_audio {
            self.warnings.extend(audio.drain_warnings());
        }
    }

    /// Whether the capture source ended on its own (Wayland: the screen-cast session was
    /// stopped from outside, e.g. GNOME's top bar). Nothing more is recorded; call
    /// [`stop`](Self::stop) to keep what was captured. Always `false` elsewhere.
    pub fn source_ended(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.cast.as_ref().is_some_and(|c| c.ended())
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    /// The H.264 encoder in use (e.g. `h264_vaapi`, `libx264`).
    pub fn encoder_name(&self) -> &str {
        &self.encoder.name
    }

    /// Ends capture threads and the current segment. Idempotent.
    fn shutdown(&mut self) -> Option<cursor::CursorTrack> {
        self.clock.pause();
        self.stop_segment(STOP_DRAIN);
        #[cfg(target_os = "linux")]
        if let Some(mut cast) = self.cast.take() {
            cast.stop();
        }
        self.cursor.take().map(Tracker::finish)
    }

    /// Stops and finalizes the file; returns its path.
    pub fn stop(mut self) -> Result<PathBuf, CaptureError> {
        if let Some(track) = self.shutdown()
            && let Err(e) = track.save(&cursor::cursor_track_path(&self.output))
        {
            log::warn!("could not write cursor track: {e}");
        }
        let segments: Vec<PathBuf> = std::mem::take(&mut self.segments)
            .into_iter()
            .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > 0))
            .collect();
        if segments.is_empty() {
            return Err(CaptureError::Other(
                "the recording produced no video".into(),
            ));
        }
        finalize(&segments, &self.output)?;
        Ok(self.output.clone())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // Leaves playable fragmented segments behind if `stop` was never called.
        self.shutdown();
    }
}

/// Lets a segment whose stdin is closed finish encoding what it has queued. A healthy encoder
/// keeps writing fragments; killing it would lose everything after the last one.
fn drain(p: &mut FfmpegProcess, output: Option<&Path>, limits: DrainLimits) {
    p.close_stdin();
    let size = || {
        output
            .and_then(|o| std::fs::metadata(o).ok())
            .map_or(0, |m| m.len())
    };
    let started = Instant::now();
    let mut last = (size(), started);
    while p.is_running() {
        let now = Instant::now();
        let s = size();
        if s != last.0 {
            last = (s, now);
        }
        if drain_expired(started, last.1, now, limits) {
            log::warn!(
                "ffmpeg did not finish the segment within {:.1} s; stopping it",
                now.duration_since(started).as_secs_f64()
            );
            p.kill();
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    log::debug!(
        "segment finished {:.2} s after its input closed",
        started.elapsed().as_secs_f64()
    );
}

fn drain_expired(started: Instant, progress: Instant, now: Instant, limits: DrainLimits) -> bool {
    now.duration_since(progress) > limits.stall || now.duration_since(started) > limits.limit
}

fn last_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Joins the segments into `output` (stream copy, index up front) and deletes them.
fn finalize(segments: &[PathBuf], output: &Path) -> Result<(), CaptureError> {
    let list = output.with_extension("segments.txt");
    std::fs::write(&list, args::concat_list(segments))
        .map_err(|e| CaptureError::Other(e.to_string()))?;
    let result = FfmpegProcess::spawn(&args::concat_args(&list, output), false)
        .and_then(FfmpegProcess::wait);
    let _ = std::fs::remove_file(&list);
    match result {
        Ok(()) => {
            for s in segments {
                let _ = std::fs::remove_file(s);
            }
            Ok(())
        }
        Err(e) if segments.len() == 1 => {
            log::warn!("remux failed ({e}); keeping the fragmented segment");
            std::fs::rename(&segments[0], output).map_err(|e| CaptureError::Other(e.to_string()))
        }
        Err(e) => Err(CaptureError::Other(format!(
            "joining recording segments failed (segments kept next to the output): {e}"
        ))),
    }
}

fn even(v: u32) -> u32 {
    (v & !1).max(2)
}

fn scaled(v: i32, scale: f32) -> i32 {
    (v as f32 * scale).round() as i32
}

/// Clips `(x, y, w, h)` to `(0, 0, bw, bh)`.
fn clip_to(x: i32, y: i32, w: u32, h: u32, bw: u32, bh: u32) -> Option<(u32, u32, u32, u32)> {
    let x0 = x.clamp(0, bw as i32);
    let y0 = y.clamp(0, bh as i32);
    let x1 = (x + w as i32).clamp(0, bw as i32);
    let y1 = (y + h as i32).clamp(0, bh as i32);
    (x1 - x0 >= 2 && y1 - y0 >= 2)
        .then(|| (x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))
}

fn outside() -> CaptureError {
    CaptureError::Other("the recording area is outside the display".into())
}

fn resolve_audio(config: &RecordConfig, plan: &mut Plan) {
    if config.microphone {
        plan.audio.push(AudioKind::Microphone);
    }
    if config.system_audio && system_audio_supported() {
        plan.audio.push(AudioKind::System);
    }
}

#[allow(unused_variables)]
fn resolve(config: &RecordConfig, process: &SharedProcess) -> Result<Plan, CaptureError> {
    #[cfg(target_os = "linux")]
    {
        if crate::is_wayland() {
            resolve_wayland(config, process)
        } else {
            resolve_x11(config)
        }
    }
    #[cfg(target_os = "macos")]
    {
        resolve_macos(config)
    }
    #[cfg(target_os = "windows")]
    {
        resolve_windows(config)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Err(CaptureError::Unsupported("screen recording".into()))
    }
}

#[cfg(target_os = "linux")]
fn resolve_x11(config: &RecordConfig) -> Result<Plan, CaptureError> {
    let display =
        std::env::var("DISPLAY").map_err(|_| CaptureError::Unsupported("no X11 display".into()))?;
    crate::x11::with_x11(|x| resolve_x11_with(x, display, config))
}

#[cfg(target_os = "linux")]
fn resolve_x11_with(
    x: &crate::x11::X11,
    display: String,
    config: &RecordConfig,
) -> Result<Plan, CaptureError> {
    let scale = x.scale_factor();
    let (sw, sh) = x.root_size();
    let find_display = |id: u32| -> Result<crate::x11::PhysDisplay, CaptureError> {
        x.displays()?
            .into_iter()
            .find(|d| d.id == id)
            .ok_or_else(|| CaptureError::Other(format!("display {id} not found")))
    };
    let (rx, ry, rw, rh) = match &config.target {
        RecordTarget::Display(id) => {
            let d = find_display(*id)?;
            (d.x, d.y, d.width, d.height)
        }
        RecordTarget::Window(id) => {
            let w = x
                .windows()?
                .into_iter()
                .find(|w| w.id == *id)
                .ok_or_else(|| CaptureError::Other(format!("window {id} not found")))?;
            (w.x, w.y, w.width, w.height)
        }
        RecordTarget::Region {
            display,
            x: lx,
            y: ly,
            width,
            height,
        } => {
            let d = find_display(*display)?;
            let (cx, cy, cw, ch) = clip_to(
                scaled(*lx, scale),
                scaled(*ly, scale),
                (*width as f32 * scale).round() as u32,
                (*height as f32 * scale).round() as u32,
                d.width,
                d.height,
            )
            .ok_or_else(outside)?;
            (d.x + cx as i32, d.y + cy as i32, cw, ch)
        }
    };
    let (cx, cy, cw, ch) = clip_to(rx, ry, rw, rh, sw, sh).ok_or_else(outside)?;
    let (w, h) = (even(cw), even(ch));
    let baked = record_cursor(config) == RecordCursor::Baked;
    let mut plan = Plan::new(VideoInput::X11Grab {
        display,
        x: cx as i32,
        y: cy as i32,
        width: w,
        height: h,
        cursor: baked,
    });
    plan.cursor_in_video = baked;
    resolve_audio(config, &mut plan);
    plan.cursor = Some(CursorMapping {
        origin_x: cx as f64,
        origin_y: cy as f64,
        scale: 1.0,
        width: w,
        height: h,
    });
    Ok(plan)
}

/// GNOME without a sandbox records screens and regions through Mutter directly; everything
/// else (and any Mutter failure) goes through the portal.
/// GNOME without a sandbox records screens, regions and (with Snaptern's Shell extension)
/// windows through Mutter directly; everything else (and any Mutter failure) goes through the
/// portal. Also returns the recorded stage rect when known (for click highlights).
/// A started cast, its stream, and the recorded stage rect when known.
#[cfg(target_os = "linux")]
type OpenedCast = (
    wayland_cast::Cast,
    wayland_cast::CastInfo,
    Option<(i32, i32, i32, i32)>,
);

#[cfg(target_os = "linux")]
fn open_cast(
    config: &RecordConfig,
    mode: RecordCursor,
    process: &SharedProcess,
    marks: Option<&clicks::ClickMarks>,
) -> Result<OpenedCast, CaptureError> {
    let window = matches!(config.target, RecordTarget::Window(_));
    if mutter::wanted_here(window) {
        match open_mutter(config, mode, process, marks) {
            Ok(cast) => return Ok(cast),
            Err(e @ CaptureError::Unsupported(_)) => log::debug!("{e}; using the portal"),
            Err(e) => log::warn!("{e}; using the portal"),
        }
    }
    if config.no_dialogs && (window || wayland_cast::restore_token(false).is_none()) {
        // The portal would ask the user to pick the source: never block on a dialog.
        return Err(CaptureError::PermissionDenied);
    }
    log::info!("recording through the xdg-desktop-portal screen cast");
    let source = wayland_cast::CastSource::Portal { window };
    let (cast, info) = wayland_cast::Cast::start(
        source,
        mode,
        config.fps,
        Arc::clone(process),
        marks.cloned(),
    )?;
    let rect = match (info.position, info.logical_size) {
        (Some((x, y)), Some((w, h))) if !window => Some((x, y, w, h)),
        _ => None,
    };
    Ok((cast, info, rect))
}

#[cfg(target_os = "linux")]
fn open_mutter(
    config: &RecordConfig,
    mode: RecordCursor,
    process: &SharedProcess,
    marks: Option<&clicks::ClickMarks>,
) -> Result<OpenedCast, CaptureError> {
    let conn = mutter::connect()?;
    let mut inner = None;
    let (source, rect) = match &config.target {
        RecordTarget::Window(id) => {
            let w = crate::gnome_shell::list_windows()?
                .into_iter()
                .find(|w| w.id as u32 == *id)
                .ok_or_else(|| CaptureError::Other(format!("window {id} not found")))?;
            // The stream shows the window's buffer, shadows included: keep only the frame.
            inner = w.frame_in_buffer();
            (mutter::Source::Window(w.id), (w.x, w.y, w.width, w.height))
        }
        target => {
            let (display, region) = match target {
                RecordTarget::Display(id) => (*id, None),
                RecordTarget::Region {
                    display,
                    x,
                    y,
                    width,
                    height,
                } => (*display, Some((*x, *y, *width, *height))),
                RecordTarget::Window(_) => unreachable!(),
            };
            let layout = mutter::layout(&conn)?;
            let d = crate::wayland::displays()?
                .into_iter()
                .find(|d| d.id == display)
                .ok_or_else(|| CaptureError::Other(format!("display {display} not found")))?;
            let source = mutter::source_for(&layout, &d, region)?;
            let rect = match &source {
                mutter::Source::Area {
                    x,
                    y,
                    width,
                    height,
                } => (*x, *y, *width, *height),
                mutter::Source::Monitor(c) => layout
                    .monitors
                    .iter()
                    .find(|m| m.connectors.contains(c))
                    .map(|m| (m.x, m.y, m.width as i32, m.height as i32))
                    .unwrap_or((0, 0, 0, 0)),
                mutter::Source::Window(_) => unreachable!(),
            };
            (source, rect)
        }
    };
    log::info!("recording {source:?} through Mutter's screen cast");
    let source = wayland_cast::CastSource::Mutter {
        conn,
        source,
        inner,
    };
    let (cast, info) = wayland_cast::Cast::start(
        source,
        mode,
        config.fps,
        Arc::clone(process),
        marks.cloned(),
    )?;
    Ok((cast, info, (rect.2 > 0).then_some(rect)))
}

#[cfg(target_os = "linux")]
fn resolve_wayland(config: &RecordConfig, process: &SharedProcess) -> Result<Plan, CaptureError> {
    let mode = record_cursor(config);
    let marks = config.click_highlights.then(clicks::ClickMarks::default);
    let (mut cast, info, stage_rect) = open_cast(config, mode, process, marks.as_ref())?;
    if let Some(marks) = marks {
        let map = stage_rect.map(|r| clicks::StageMap::for_rect(r, info.width, info.height));
        cast.clicks = clicks::ClickPoller::source(map, cast.feed.as_ref())
            .and_then(|source| clicks::ClickPoller::start(source, marks));
    }
    let clicks_missing = config.click_highlights && cast.clicks.is_none();
    let mut crop = None;
    if let RecordTarget::Region {
        display,
        x,
        y,
        width,
        height,
    } = &config.target
        && !info.exact
    {
        let d = crate::wayland::displays()?
            .into_iter()
            .find(|d| d.id == *display);
        // Region offset relative to the captured monitor, in logical units.
        let (ox, oy, logical_w) = match (d, info.position, info.logical_size) {
            (Some(d), Some((sx, sy)), Some((lw, _))) => {
                (d.x + x - sx, d.y + y - sy, lw.max(1) as f32)
            }
            (Some(d), _, _) => (*x, *y, d.width.max(1) as f32),
            (None, _, Some((lw, _))) => (*x, *y, lw.max(1) as f32),
            (None, _, None) => (*x, *y, info.width as f32),
        };
        let k = info.width as f32 / logical_w;
        let (cx, cy, cw, ch) = clip_to(
            scaled(ox, k),
            scaled(oy, k),
            (*width as f32 * k).round() as u32,
            (*height as f32 * k).round() as u32,
            info.width,
            info.height,
        )
        .ok_or_else(outside)?;
        crop = Some(Crop {
            x: cx,
            y: cy,
            width: cw,
            height: ch,
        });
    }
    let mut plan = Plan::new(VideoInput::RawPipe {
        width: info.width,
        height: info.height,
        pix_fmt: info.pix_fmt,
        crop,
    });
    plan.cursor_in_video = info.cursor == wayland_cast::CastCursor::Embedded;
    if clicks_missing {
        plan.warnings.push(
            "clicks are not highlighted: no click source (install Snaptern's GNOME Shell \
             extension with `snaptern grant`, or add the user to the input group)"
                .into(),
        );
    }
    if mode == RecordCursor::Editable && info.cursor != wayland_cast::CastCursor::Metadata {
        plan.warnings.push(
            "this compositor doesn't report the cursor separately; it is recorded into the video"
                .into(),
        );
    }
    if let Some(feed) = &cast.feed {
        let (x, y, w, h) = crop.map_or((0, 0, info.width, info.height), |c| {
            (c.x, c.y, c.width, c.height)
        });
        plan.cursor = Some(CursorMapping {
            origin_x: x as f64,
            origin_y: y as f64,
            scale: 1.0,
            width: even(w),
            height: even(h),
        });
        plan.cursor_feed = Some(Arc::clone(feed));
    }
    plan.cast = Some(cast);
    resolve_audio(config, &mut plan);
    Ok(plan)
}

#[cfg(target_os = "macos")]
fn resolve_macos(config: &RecordConfig) -> Result<Plan, CaptureError> {
    use crate::xcap_backend::{map_err, monitor_info, window_by_id};
    let monitors = xcap::Monitor::all().map_err(map_err)?;
    let index_of = |id: u32| monitors.iter().position(|m| m.id().ok() == Some(id));
    let (index, region) = match &config.target {
        RecordTarget::Display(id) => (index_of(*id), None),
        RecordTarget::Region {
            display,
            x,
            y,
            width,
            height,
        } => (index_of(*display), Some((*x, *y, *width, *height))),
        RecordTarget::Window(id) => {
            let w = window_by_id(*id)?;
            let mon_id = w.current_monitor().and_then(|m| m.id()).map_err(map_err)?;
            let i = index_of(mon_id);
            let info = monitor_info(&monitors[i.ok_or_else(outside)?])?;
            let rect = (
                w.x().map_err(map_err)? - info.x,
                w.y().map_err(map_err)? - info.y,
                w.width().map_err(map_err)?,
                w.height().map_err(map_err)?,
            );
            (i, Some(rect))
        }
    };
    let index = index.ok_or_else(|| CaptureError::Other("display not found".into()))?;
    let info = monitor_info(&monitors[index])?;
    let scale = info.scale_factor;
    let devs = devices::parse_avfoundation(&devices::list_devices("avfoundation"));
    let screen = devs.screen(index).ok_or_else(|| {
        CaptureError::Other(format!(
            "\"Capture screen {index}\" is not an avfoundation device"
        ))
    })?;
    let (pw, ph) = (
        (info.width as f32 * scale).round() as u32,
        (info.height as f32 * scale).round() as u32,
    );
    let (crop, origin, (w, h)) = match region {
        None => (None, (info.x as f64, info.y as f64), (pw, ph)),
        Some((x, y, rw, rh)) => {
            let (cx, cy, cw, ch) = clip_to(
                scaled(x, scale),
                scaled(y, scale),
                (rw as f32 * scale).round() as u32,
                (rh as f32 * scale).round() as u32,
                pw,
                ph,
            )
            .ok_or_else(outside)?;
            let crop = Crop {
                x: cx,
                y: cy,
                width: cw,
                height: ch,
            };
            let origin = (
                info.x as f64 + cx as f64 / scale as f64,
                info.y as f64 + cy as f64 / scale as f64,
            );
            (Some(crop), origin, (cw, ch))
        }
    };
    let baked = record_cursor(config) == RecordCursor::Baked;
    let mut plan = Plan::new(VideoInput::AvFoundation {
        screen,
        cursor: baked,
        width: pw,
        height: ph,
        crop,
    });
    plan.cursor_in_video = baked;
    resolve_audio(config, &mut plan);
    plan.cursor = Some(CursorMapping {
        origin_x: origin.0,
        origin_y: origin.1,
        scale: scale as f64,
        width: even(w),
        height: even(h),
    });
    Ok(plan)
}

#[cfg(target_os = "windows")]
fn resolve_windows(config: &RecordConfig) -> Result<Plan, CaptureError> {
    use crate::xcap_backend::{map_err, window_by_id};
    let monitors = xcap::Monitor::all().map_err(map_err)?;
    let index_of = |id: u32| monitors.iter().position(|m| m.id().ok() == Some(id));
    let phys = |i: usize| -> Result<(i32, i32, u32, u32, f32), CaptureError> {
        let m = &monitors[i];
        Ok((
            m.x().map_err(map_err)?,
            m.y().map_err(map_err)?,
            m.width().map_err(map_err)?,
            m.height().map_err(map_err)?,
            m.scale_factor().map_err(map_err)?,
        ))
    };
    // Rectangle relative to the monitor, in physical pixels.
    let (index, rel) = match &config.target {
        RecordTarget::Display(id) => {
            let i = index_of(*id).ok_or_else(outside)?;
            let (_, _, w, h, _) = phys(i)?;
            (i, (0, 0, w, h))
        }
        RecordTarget::Region {
            display,
            x,
            y,
            width,
            height,
        } => {
            let i = index_of(*display).ok_or_else(outside)?;
            let (_, _, _, _, s) = phys(i)?;
            (
                i,
                (
                    scaled(*x, s),
                    scaled(*y, s),
                    (*width as f32 * s).round() as u32,
                    (*height as f32 * s).round() as u32,
                ),
            )
        }
        RecordTarget::Window(id) => {
            let w = window_by_id(*id)?;
            let mon_id = w.current_monitor().and_then(|m| m.id()).map_err(map_err)?;
            let i = index_of(mon_id).ok_or_else(outside)?;
            let (mx, my, _, _, _) = phys(i)?;
            (
                i,
                (
                    w.x().map_err(map_err)? - mx,
                    w.y().map_err(map_err)? - my,
                    w.width().map_err(map_err)?,
                    w.height().map_err(map_err)?,
                ),
            )
        }
    };
    let (mx, my, mw, mh, _) = phys(index)?;
    let (cx, cy, cw, ch) = clip_to(rel.0, rel.1, rel.2, rel.3, mw, mh).ok_or_else(outside)?;
    let (w, h) = (even(cw), even(ch));
    let baked = record_cursor(config) == RecordCursor::Baked;
    let mut plan = Plan::new(VideoInput::DdaGrab {
        output_idx: index,
        x: cx as i32,
        y: cy as i32,
        width: w,
        height: h,
        cursor: baked,
    });
    plan.cursor_in_video = baked;
    plan.fallback = Some(VideoInput::GdiGrab {
        x: mx + cx as i32,
        y: my + cy as i32,
        width: w,
        height: h,
        cursor: baked,
    });
    resolve_audio(config, &mut plan);
    plan.cursor = Some(CursorMapping {
        origin_x: (mx + cx as i32) as f64,
        origin_y: (my + cy as i32) as f64,
        scale: 1.0,
        width: w,
        height: h,
    });
    Ok(plan)
}

/// When the video's first frame was captured, once FFmpeg reported its input (`None` before).
/// The audio and the cursor track count from that frame. FFmpeg reports the input only after
/// probing the frame, about 0.1 s later on macOS, where AVFoundation stamps frames with the
/// host clock and the report carries the first stamp.
fn video_began(tail: &str) -> Option<Instant> {
    if !tail.contains("Input #0") {
        return None;
    }
    let now = Instant::now();
    #[cfg(target_os = "macos")]
    if let Some(start) = input_start(tail) {
        let host_now = unsafe {
            objc2_core_media::CMClock::host_time_clock()
                .time()
                .seconds()
        };
        if let Ok(age) = Duration::try_from_secs_f64(host_now - start)
            && age < Duration::from_secs(1)
        {
            return Some(now.checked_sub(age).unwrap_or(now));
        }
    }
    Some(now)
}

/// The `start:` time FFmpeg reports for its first input, in seconds of the input's clock.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn input_start(tail: &str) -> Option<f64> {
    let input = &tail[tail.find("Input #0")?..];
    let input = input.find("Input #1").map_or(input, |end| &input[..end]);
    input
        .split("start: ")
        .nth(1)?
        .split(|c: char| c == ',' || c.is_whitespace())
        .next()?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorder_can_move_across_threads() {
        fn assert_send<T: Send>() {}
        assert_send::<Recorder>();
    }

    #[test]
    fn reads_the_first_input_start_time() {
        let tail = "Input #0, avfoundation, from '2:none':\n  Duration: N/A, start: 187832.911667, bitrate: N/A\n  Stream #0:0: Video: rawvideo\nInput #1, f32le, from 'tcp://127.0.0.1:5000':\n  Duration: N/A, start: 0.000000, bitrate: 3072 kb/s";
        assert_eq!(input_start(tail), Some(187832.911667));
        assert_eq!(input_start("Input #0, avfoundation, from '2:none':"), None);
        assert_eq!(
            input_start("Input #1, f32le\n  Duration: N/A, start: 0.000000,"),
            None
        );
        assert!(video_began("[avfoundation @ 0x1] Configuration of video device done").is_none());
        assert!(video_began(tail).is_some());
    }

    /// The real screen grabber: the recording's time 0 is the first frame's capture time, not
    /// the later moment FFmpeg reports its input (about 0.1 s apart on Apple silicon).
    /// `cargo test -p snaptern-capture -- --ignored origin_is_the_first --nocapture`
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "records the screen"]
    fn origin_is_the_first_frame() {
        use objc2_core_media::CMClock;
        let host_now = || unsafe { CMClock::host_time_clock().time().seconds() };
        let devs = devices::parse_avfoundation(&devices::list_devices("avfoundation"));
        let screen = devs.screen(0).expect("Capture screen 0");
        let (tx, rx) = std::sync::mpsc::channel();
        let args: Vec<String> = [
            "-probesize",
            "32",
            "-analyzeduration",
            "0",
            "-f",
            "avfoundation",
            "-framerate",
            "30",
            "-capture_cursor",
            "0",
            "-i",
            &format!("{screen}:none"),
            "-copyts",
            "-vf",
            "showinfo",
            "-frames:v",
            "5",
            "-f",
            "null",
            "-",
        ]
        .map(String::from)
        .to_vec();
        let mut p = FfmpegProcess::spawn_with(
            &args,
            snaptern_media::process::SpawnOptions {
                frame_times: Some(tx),
                ..Default::default()
            },
        )
        .unwrap();
        let (origin, seen) = loop {
            if let Some(began) = video_began(&p.stderr_tail()) {
                break (began, Instant::now());
            }
            assert!(p.is_running(), "{}", p.stderr_tail());
            std::thread::sleep(Duration::from_millis(15));
        };
        let origin_host = host_now() - origin.elapsed().as_secs_f64();
        let seen_host = host_now() - seen.elapsed().as_secs_f64();
        let first = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let _ = p.wait();
        println!(
            "origin {:+.1} ms from the first frame; FFmpeg reported the input {:+.1} ms after it",
            (origin_host - first) * 1000.0,
            (seen_host - first) * 1000.0
        );
        assert!((origin_host - first).abs() < 0.02);
    }

    #[test]
    fn clock_excludes_pauses() {
        let c = Clock::new();
        assert!(c.is_paused());
        c.run_from(Instant::now());
        std::thread::sleep(Duration::from_millis(30));
        c.pause();
        let a = c.elapsed();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(c.elapsed(), a);
        c.run_from(Instant::now());
        std::thread::sleep(Duration::from_millis(10));
        assert!(c.elapsed() > a);
    }

    #[test]
    fn prepared_recording_can_move_across_threads() {
        fn assert_send<T: Send>() {}
        assert_send::<PreparedRecording>();
    }

    #[test]
    fn drain_waits_while_the_encoder_makes_progress() {
        let t0 = Instant::now();
        let s = |secs| t0 + Duration::from_secs(secs);
        // Busy for 30 s but writing fragments: keep waiting.
        assert!(!drain_expired(t0, s(28), s(30), STOP_DRAIN));
        // No new output for longer than the stall limit.
        assert!(drain_expired(t0, s(5), s(16), STOP_DRAIN));
        // Still writing, but past the hard limit.
        assert!(drain_expired(
            t0,
            s(121),
            s(121) + Duration::from_millis(1),
            STOP_DRAIN
        ));
        // A pause gives up sooner.
        assert!(drain_expired(t0, s(1), s(5), PAUSE_DRAIN));
        assert!(!drain_expired(t0, s(4), s(5), PAUSE_DRAIN));
    }

    #[test]
    fn clipping_and_even_sizes() {
        assert_eq!(clip_to(-5, 10, 100, 100, 50, 50), Some((0, 10, 50, 40)));
        assert_eq!(clip_to(60, 0, 10, 10, 50, 50), None);
        assert_eq!(even(641), 640);
        assert_eq!(even(1), 2);
    }
}
