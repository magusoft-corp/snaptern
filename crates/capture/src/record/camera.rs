//! Webcam recorded next to a screen recording (`<stem>.camera.mp4`), so the video editor can
//! show it as a bubble. Records in segments like the screen, so pausing pauses both.

use super::{CaptureError, finalize};
use snaptern_media::process::FfmpegProcess;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The webcam as ffmpeg input arguments, or `None` when this system has none.
pub fn camera_input() -> Option<Vec<String>> {
    let s = |v: &str| v.to_string();
    #[cfg(target_os = "linux")]
    {
        let device = linux_capture_device()?;
        Some(vec![
            s("-f"),
            s("v4l2"),
            s("-framerate"),
            s("30"),
            s("-i"),
            device.to_string_lossy().into_owned(),
        ])
    }
    #[cfg(target_os = "macos")]
    {
        let devices =
            super::devices::parse_avfoundation(&super::devices::list_devices("avfoundation"));
        let index = first_camera_avfoundation(&devices.video)?;
        Some(vec![
            s("-f"),
            s("avfoundation"),
            s("-framerate"),
            s("30"),
            s("-i"),
            format!("{index}:none"),
        ])
    }
    #[cfg(target_os = "windows")]
    {
        let names = parse_dshow_video(&super::devices::list_devices("dshow"));
        let name = names.into_iter().next()?;
        Some(vec![s("-f"), s("dshow"), s("-i"), format!("video={name}")])
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = s;
        None
    }
}

/// First V4L2 node that captures video (`index` 0 of a device; other indexes are metadata).
#[cfg(target_os = "linux")]
fn linux_capture_device() -> Option<PathBuf> {
    let mut nodes: Vec<String> = std::fs::read_dir("/sys/class/video4linux")
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("video"))
        .collect();
    nodes.sort_by_key(|n| n[5..].parse::<u32>().unwrap_or(u32::MAX));
    nodes
        .into_iter()
        .find(|n| {
            std::fs::read_to_string(format!("/sys/class/video4linux/{n}/index"))
                .is_ok_and(|i| i.trim() == "0")
        })
        .map(|n| PathBuf::from("/dev").join(n))
}

/// avfoundation index of the first camera (not a "Capture screen N" entry).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn first_camera_avfoundation(video: &[(usize, String)]) -> Option<usize> {
    video
        .iter()
        .find(|(_, name)| !name.starts_with("Capture screen"))
        .map(|(i, _)| *i)
}

/// DirectShow video capture device names, in listing order.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn parse_dshow_video(stderr: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut legacy_video_section = false;
    for line in stderr.lines() {
        let body = line.split_once("] ").map_or(line, |(_, b)| b).trim();
        if body.contains("DirectShow video devices") {
            legacy_video_section = true;
            continue;
        }
        if body.contains("DirectShow audio devices") {
            legacy_video_section = false;
            continue;
        }
        if body.starts_with("Alternative name") {
            continue;
        }
        let Some(rest) = body.strip_prefix('"') else {
            continue;
        };
        let Some((name, tail)) = rest.split_once('"') else {
            continue;
        };
        let tail = tail.trim();
        if tail == "(video)" || (tail.is_empty() && legacy_video_section) {
            out.push(name.to_string());
        }
    }
    out
}

/// ffmpeg arguments recording `input` into a fragmented MP4 `segment` (small, fast H.264).
fn camera_args(input: &[String], segment: &Path) -> Vec<String> {
    let mut args: Vec<String> = vec!["-y".into(), "-thread_queue_size".into(), "64".into()];
    args.extend(input.iter().cloned());
    args.extend(
        [
            "-vf",
            "scale='min(1280,iw)':-2",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "26",
            "-pix_fmt",
            "yuv420p",
            "-an",
            "-movflags",
            "+frag_keyframe+empty_moov",
        ]
        .map(String::from),
    );
    args.push(segment.to_string_lossy().into_owned());
    args
}

/// How long a webcam may take to deliver its first frame.
pub const CAMERA_START_TIMEOUT: Duration = Duration::from_secs(10);

/// Records the webcam into `<stem>.camera.mp4` next to a screen recording.
///
/// Webcams take a moment to open, so the app opens the camera as soon as a recording with
/// it is requested ([`Self::open`]), starts the screen once [`Self::is_ready`], and then ties
/// the two together with [`Self::attach`]. The camera video then covers the whole recording.
pub struct CameraRecorder {
    input: Vec<String>,
    /// The screen recording this camera belongs to (`None` while warming up).
    screen_output: Option<PathBuf>,
    /// Seconds of the screen recording that had passed when the camera video began
    /// (negative when the camera began first).
    offset: f64,
    /// Where the first segment goes while there is no screen recording yet.
    staging: PathBuf,
    segments: Vec<PathBuf>,
    /// The current segment's ffmpeg, shared with the thread that notes its first frame.
    process: Arc<Mutex<Option<FfmpegProcess>>>,
    /// When the current segment's first frame arrived.
    began: Arc<OnceLock<Instant>>,
    /// When the first segment's first frame arrived (the camera video's time 0). Noted as it
    /// happens: the app does not poll while the user picks an area and the countdown runs.
    first_began: Arc<OnceLock<Instant>>,
}

impl CameraRecorder {
    /// Opens the webcam now, before the screen recording exists; call [`Self::attach`] once
    /// the screen starts. Dropped without attaching, it leaves no files behind.
    pub fn open() -> Result<CameraRecorder, CaptureError> {
        let input = cached_input().ok_or_else(|| CaptureError::Other("no camera found".into()))?;
        Self::open_with_input(input.clone())
    }

    /// Like [`Self::open`] with explicit ffmpeg input arguments (tests use a test pattern).
    pub fn open_with_input(input: Vec<String>) -> Result<CameraRecorder, CaptureError> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let staging = std::env::temp_dir().join(format!(
            "snaptern-camera-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut recorder = CameraRecorder {
            input,
            screen_output: None,
            offset: 0.0,
            staging,
            segments: Vec::new(),
            process: Arc::new(Mutex::new(None)),
            began: Arc::new(OnceLock::new()),
            first_began: Arc::new(OnceLock::new()),
        };
        recorder.start_segment()?;
        Ok(recorder)
    }

    /// Opens the webcam and waits for its first frame; then the screen may start.
    pub fn open_and_wait(timeout: Duration) -> Result<CameraRecorder, CaptureError> {
        let mut rec = Self::open()?;
        rec.wait_ready(timeout)?;
        Ok(rec)
    }

    /// Whether the camera delivers frames (checks without blocking). Errors when the camera
    /// stopped (unplugged, used by another app…).
    pub fn is_ready(&mut self) -> Result<bool, CaptureError> {
        if self.began.get().is_some() {
            return Ok(true);
        }
        let mut guard = lock(&self.process);
        let Some(p) = guard.as_mut() else {
            return Ok(false);
        };
        if note_first_frame(p, &self.began, &self.first_began) {
            return Ok(true);
        }
        if !p.is_running() {
            let tail = p.stderr_tail();
            *guard = None;
            return Err(CaptureError::Other(format!(
                "the camera stopped right away:\n{}",
                super::last_lines(&tail, 6)
            )));
        }
        Ok(false)
    }

    /// Blocks until the camera delivers frames, at most `timeout`.
    pub fn wait_ready(&mut self, timeout: Duration) -> Result<(), CaptureError> {
        let deadline = Instant::now() + timeout;
        while !self.is_ready()? {
            if Instant::now() > deadline {
                return Err(CaptureError::Other(
                    "the camera didn't start in time".into(),
                ));
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        Ok(())
    }

    /// Ties the camera to the screen recording `screen_output`, whose time 0 was
    /// `screen_started` (saved so the editor lines the two up).
    pub fn attach(&mut self, screen_output: &Path, screen_started: Instant) {
        let _ = self.is_ready();
        let camera_started = self.first_began.get().copied().unwrap_or_else(Instant::now);
        self.offset = signed_secs(screen_started, camera_started);
        self.screen_output = Some(screen_output.to_path_buf());
    }

    /// Starts the webcam for the screen recording `screen_output`, `screen_elapsed` seconds
    /// after the screen started. Prefer [`Self::open`] before the screen starts, so the camera
    /// is live from the first frame.
    pub fn start(
        screen_output: &Path,
        screen_elapsed: f64,
    ) -> Result<CameraRecorder, CaptureError> {
        let screen_started = Instant::now()
            .checked_sub(Duration::from_secs_f64(screen_elapsed.max(0.0)))
            .unwrap_or_else(Instant::now);
        let mut rec = Self::open()?;
        if let Err(e) = rec.wait_ready(CAMERA_START_TIMEOUT) {
            log::warn!("{e}");
        }
        rec.attach(screen_output, screen_started);
        Ok(rec)
    }

    /// The camera video's offset in the screen recording (see [`Self::attach`]).
    pub fn offset(&self) -> f64 {
        self.offset
    }

    fn segment_path(&self) -> PathBuf {
        let base = match &self.screen_output {
            Some(screen) => snaptern_core::video::camera_path(screen),
            None => self.staging.clone(),
        };
        base.with_extension(format!("part{}.mp4", self.segments.len()))
    }

    fn start_segment(&mut self) -> Result<(), CaptureError> {
        let segment = self.segment_path();
        let args = super::for_this_ffmpeg(camera_args(&self.input, &segment));
        let process = FfmpegProcess::spawn(&args, true)
            .map_err(|e| CaptureError::Other(format!("camera: {e}")))?;
        self.segments.push(segment);
        self.process = Arc::new(Mutex::new(Some(process)));
        self.began = Arc::new(OnceLock::new());
        watch_first_frame(
            Arc::clone(&self.process),
            Arc::clone(&self.began),
            Arc::clone(&self.first_began),
        );
        Ok(())
    }

    fn end_segment(&mut self) {
        let process = lock(&self.process).take();
        if let Some(mut p) = process
            && let Err(e) = p.quit()
        {
            log::warn!("camera: {e}");
        }
    }

    pub fn pause(&mut self) {
        self.end_segment();
    }

    /// Starts a new segment (returns right away; see [`Self::is_ready`]).
    pub fn resume(&mut self) {
        if lock(&self.process).is_none()
            && let Err(e) = self.start_segment()
        {
            log::warn!("{e}");
        }
    }

    /// Stops and joins the camera video; returns its path.
    pub fn stop(mut self) -> Result<PathBuf, CaptureError> {
        self.end_segment();
        let Some(screen_output) = self.screen_output.clone() else {
            return Err(CaptureError::Other(
                "the camera wasn't attached to a recording".into(),
            ));
        };
        let segments: Vec<PathBuf> = std::mem::take(&mut self.segments)
            .into_iter()
            .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > 0))
            .collect();
        if segments.is_empty() {
            return Err(CaptureError::Other("the camera recorded nothing".into()));
        }
        let output = snaptern_core::video::camera_path(&screen_output);
        finalize(&segments, &output)?;
        if let Err(e) = snaptern_core::video::save_camera_offset(&screen_output, self.offset) {
            log::warn!("camera timing: {e}");
        }
        Ok(output)
    }
}

impl Drop for CameraRecorder {
    fn drop(&mut self) {
        self.end_segment();
        // Not stopped: a warm-up that was cancelled, or a discarded recording.
        for s in &self.segments {
            let _ = std::fs::remove_file(s);
        }
    }
}

fn lock(
    process: &Mutex<Option<FfmpegProcess>>,
) -> std::sync::MutexGuard<'_, Option<FfmpegProcess>> {
    process.lock().unwrap_or_else(|e| e.into_inner())
}

/// Notes when the segment's first frame arrived; ffmpeg writes the output header once the
/// encoder got it.
fn note_first_frame(
    p: &FfmpegProcess,
    began: &OnceLock<Instant>,
    first_began: &OnceLock<Instant>,
) -> bool {
    if !p.stderr_tail().contains("Output #0") {
        return false;
    }
    let now = *began.get_or_init(Instant::now);
    first_began.get_or_init(|| now);
    true
}

/// Watches a new segment until its first frame arrives or its ffmpeg ends.
fn watch_first_frame(
    process: Arc<Mutex<Option<FfmpegProcess>>>,
    began: Arc<OnceLock<Instant>>,
    first_began: Arc<OnceLock<Instant>>,
) {
    let watch = move || loop {
        {
            let mut guard = lock(&process);
            let Some(p) = guard.as_mut() else { return };
            if note_first_frame(p, &began, &first_began) || !p.is_running() {
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    if let Err(e) = std::thread::Builder::new()
        .name("camera-start".into())
        .spawn(watch)
    {
        log::warn!("camera: {e}");
    }
}

/// `later - earlier` in seconds, negative when `later` is before `earlier`.
fn signed_secs(earlier: Instant, later: Instant) -> f64 {
    match later.checked_duration_since(earlier) {
        Some(d) => d.as_secs_f64(),
        None => -earlier.duration_since(later).as_secs_f64(),
    }
}

/// Whether a webcam is available for recording (looked up once; on macOS and Windows the
/// lookup runs ffmpeg).
pub fn camera_supported() -> bool {
    cached_input().is_some()
}

/// [`camera_input`], looked up once (on macOS and Windows that runs ffmpeg).
fn cached_input() -> Option<&'static Vec<String>> {
    static INPUT: std::sync::OnceLock<Option<Vec<String>>> = std::sync::OnceLock::new();
    INPUT.get_or_init(camera_input).as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dshow_video_listing() {
        let listing = r#"
[dshow @ 0001] "Integrated Camera" (video)
[dshow @ 0001]   Alternative name "@device_pnp_..."
[dshow @ 0001] "Microphone (Realtek)" (audio)
[dshow @ 0001] "OBS Virtual Camera" (video)
"#;
        assert_eq!(
            parse_dshow_video(listing),
            vec!["Integrated Camera".to_string(), "OBS Virtual Camera".into()]
        );
    }

    #[test]
    fn avfoundation_skips_screens() {
        let video = vec![
            (0, "Capture screen 0".to_string()),
            (1, "FaceTime HD Camera".to_string()),
        ];
        assert_eq!(first_camera_avfoundation(&video), Some(1));
        assert_eq!(first_camera_avfoundation(&video[..1]), None);
    }

    /// A synthetic camera (lavfi test pattern), paused once: one finished camera video.
    #[test]
    fn records_pauses_and_joins_segments() {
        if snaptern_media::ffmpeg_path().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let screen = dir.path().join("rec.mp4");
        let input: Vec<String> = ["-re", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=30"]
            .map(String::from)
            .to_vec();
        let started = std::time::Instant::now();
        let mut cam = CameraRecorder::open_with_input(input).unwrap();
        // On a busy Windows runner FFmpeg startup can consume the whole
        // recording interval. Wait for the first frame of each new process.
        #[cfg(windows)]
        cam.wait_ready(CAMERA_START_TIMEOUT).unwrap();
        cam.attach(&screen, started);
        std::thread::sleep(std::time::Duration::from_millis(1200));
        cam.pause();
        let paused = std::time::Duration::from_millis(2000);
        std::thread::sleep(paused);
        cam.resume();
        #[cfg(windows)]
        cam.wait_ready(CAMERA_START_TIMEOUT).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let out = cam.stop().unwrap();
        let wall = started.elapsed().as_secs_f64();
        assert_eq!(out, snaptern_core::video::camera_path(&screen));
        let info = snaptern_media::probe(&out).unwrap();
        // Each segment also keeps what ffmpeg wrote while quitting (slow on CI runners), and
        // newer ffmpeg reads the first 0.5 s of a `-re` input at once, so the bound is the
        // wall-clock time minus the pause plus that burst per segment, not a fixed length.
        assert!(
            info.duration > 1.5 && info.duration < wall - paused.as_secs_f64() + 1.5,
            "{} of {wall}",
            info.duration
        );
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("part"))
            .collect();
        assert!(left.is_empty(), "segments are removed");
    }

    fn test_pattern() -> Vec<String> {
        ["-re", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=30"]
            .map(String::from)
            .to_vec()
    }

    /// The camera is opened before the screen starts and nobody asks whether it is ready
    /// while the user picks an area and the countdown runs (as in the app). The saved offset
    /// still counts from the camera's first frame, so the editor skips exactly the warm-up.
    #[test]
    fn warm_camera_covers_the_start_of_the_screen() {
        if snaptern_media::ffmpeg_path().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let screen = dir.path().join("rec.mp4");
        let opened = Instant::now();
        let mut cam = CameraRecorder::open_with_input(test_pattern()).unwrap();
        // Long next to ffmpeg's own start-up, which takes up to about 1.7 s on Windows runners.
        std::thread::sleep(Duration::from_millis(3000));
        let screen_started = Instant::now();
        cam.attach(&screen, screen_started);
        let warm_up = screen_started.duration_since(opened).as_secs_f64();
        let attached = cam.offset();
        assert!(
            attached < -0.5 && attached > -warm_up,
            "offset {attached} after {warm_up} s"
        );
        std::thread::sleep(Duration::from_millis(1000));
        let out = cam.stop().unwrap();
        let offset = snaptern_core::video::camera_offset(&screen);
        assert!((offset - attached).abs() < 0.001, "saved offset {offset}");
        let info = snaptern_media::probe(&out).unwrap();
        let screen_secs = screen_started.elapsed().as_secs_f64();
        assert!(
            info.duration + offset > 0.9 && info.duration + offset < screen_secs + 1.5,
            "the camera after the offset lines up with the {screen_secs} s screen: {} {offset}",
            info.duration
        );
    }

    /// A warm-up that ends without a recording (overlay cancelled) leaves no files.
    #[test]
    fn cancelled_warm_up_leaves_nothing() {
        if snaptern_media::ffmpeg_path().is_none() {
            return;
        }
        let mut cam = CameraRecorder::open_with_input(test_pattern()).unwrap();
        cam.wait_ready(CAMERA_START_TIMEOUT).unwrap();
        let staged = cam.segments.clone();
        drop(cam);
        assert!(staged.iter().all(|p| !p.exists()), "{staged:?}");
    }

    /// A camera that can't open is an error, not a hang.
    #[test]
    fn broken_camera_is_reported() {
        if snaptern_media::ffmpeg_path().is_none() {
            return;
        }
        let input = ["-f", "v4l2", "-i", "/dev/snaptern-no-such-camera"]
            .map(String::from)
            .to_vec();
        let mut cam = CameraRecorder::open_with_input(input).unwrap();
        assert!(cam.wait_ready(CAMERA_START_TIMEOUT).is_err());
    }

    /// The real webcam: it is live before the screen would start, and covers its start.
    /// `cargo test -p snaptern-capture -- --ignored real_webcam --nocapture`
    #[test]
    #[ignore = "uses the webcam"]
    fn real_webcam_is_live_before_the_screen_starts() {
        let dir = tempfile::tempdir().unwrap();
        let screen = dir.path().join("rec.mp4");
        let requested = Instant::now();
        let mut cam = CameraRecorder::open().unwrap();
        cam.wait_ready(CAMERA_START_TIMEOUT).unwrap();
        let ready = requested.elapsed();
        let screen_started = Instant::now();
        cam.attach(&screen, screen_started);
        std::thread::sleep(Duration::from_secs(2));
        let out = cam.stop().unwrap();
        let info = snaptern_media::probe(&out).unwrap();
        println!(
            "camera live after {:.3} s; screen started after it; offset {:.3} s; camera video {:.3} s",
            ready.as_secs_f64(),
            cam_offset(&screen),
            info.duration
        );
        assert!(cam_offset(&screen) <= 0.0);
    }

    fn cam_offset(screen: &Path) -> f64 {
        snaptern_core::video::camera_offset(screen)
    }

    #[test]
    fn records_a_small_fragmented_mp4() {
        let args = camera_args(
            &[
                "-f".into(),
                "v4l2".into(),
                "-i".into(),
                "/dev/video0".into(),
            ],
            Path::new("/tmp/a.camera.part0.mp4"),
        );
        let joined = args.join(" ");
        assert!(joined.contains("-f v4l2 -framerate") || joined.contains("-f v4l2 -i /dev/video0"));
        assert!(joined.contains("+frag_keyframe+empty_moov"));
        assert!(joined.ends_with("/tmp/a.camera.part0.mp4"));
        assert!(joined.contains("-an"));
    }
}
