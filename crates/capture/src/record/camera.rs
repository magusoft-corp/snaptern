//! Webcam recorded next to a screen recording (`<stem>.camera.mp4`), so the video editor can
//! show it as a bubble. Records in segments like the screen, so pausing pauses both.

use super::{CaptureError, finalize};
use snaptern_media::process::FfmpegProcess;
use std::path::{Path, PathBuf};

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

/// Records the webcam into `<stem>.camera.mp4` next to a screen recording.
pub struct CameraRecorder {
    input: Vec<String>,
    screen_output: PathBuf,
    /// Screen-recording seconds that had passed when the camera started.
    offset: f64,
    output: PathBuf,
    segments: Vec<PathBuf>,
    process: Option<FfmpegProcess>,
}

impl CameraRecorder {
    /// Starts the webcam for the screen recording `screen_output`, `screen_elapsed` seconds
    /// after the screen started (saved so the editor lines the two up).
    pub fn start(
        screen_output: &Path,
        screen_elapsed: f64,
    ) -> Result<CameraRecorder, CaptureError> {
        let input = camera_input().ok_or_else(|| CaptureError::Other("no camera found".into()))?;
        let mut rec = Self::start_with_input(input, screen_output)?;
        rec.offset = screen_elapsed.max(0.0);
        Ok(rec)
    }

    /// Like [`Self::start`] with explicit ffmpeg input arguments (tests use a test pattern).
    pub(crate) fn start_with_input(
        input: Vec<String>,
        screen_output: &Path,
    ) -> Result<CameraRecorder, CaptureError> {
        let mut recorder = CameraRecorder {
            input,
            screen_output: screen_output.to_path_buf(),
            offset: 0.0,
            output: snaptern_core::video::camera_path(screen_output),
            segments: Vec::new(),
            process: None,
        };
        recorder.start_segment()?;
        Ok(recorder)
    }

    fn start_segment(&mut self) -> Result<(), CaptureError> {
        let segment = self
            .output
            .with_extension(format!("part{}.mp4", self.segments.len()));
        let process = FfmpegProcess::spawn(&camera_args(&self.input, &segment), true)
            .map_err(|e| CaptureError::Other(format!("camera: {e}")))?;
        self.segments.push(segment);
        self.process = Some(process);
        Ok(())
    }

    fn end_segment(&mut self) {
        if let Some(mut p) = self.process.take()
            && let Err(e) = p.quit()
        {
            log::warn!("camera: {e}");
        }
    }

    pub fn pause(&mut self) {
        self.end_segment();
    }

    pub fn resume(&mut self) {
        if self.process.is_none()
            && let Err(e) = self.start_segment()
        {
            log::warn!("{e}");
        }
    }

    /// Stops and joins the camera video; returns its path.
    pub fn stop(mut self) -> Result<PathBuf, CaptureError> {
        self.end_segment();
        let segments: Vec<PathBuf> = std::mem::take(&mut self.segments)
            .into_iter()
            .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > 0))
            .collect();
        if segments.is_empty() {
            return Err(CaptureError::Other("the camera recorded nothing".into()));
        }
        finalize(&segments, &self.output)?;
        if let Err(e) = snaptern_core::video::save_camera_offset(&self.screen_output, self.offset) {
            log::warn!("camera timing: {e}");
        }
        Ok(self.output.clone())
    }
}

impl Drop for CameraRecorder {
    fn drop(&mut self) {
        self.end_segment();
    }
}

/// Whether a webcam is available for recording (looked up once; on macOS and Windows the
/// lookup runs ffmpeg).
pub fn camera_supported() -> bool {
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| camera_input().is_some())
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
        let mut cam = CameraRecorder::start_with_input(input, &screen).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1200));
        cam.pause();
        let paused = std::time::Duration::from_millis(2000);
        std::thread::sleep(paused);
        cam.resume();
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
