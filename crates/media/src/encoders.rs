//! Encoder discovery: picks a working hardware H.264 encoder, falling back to libx264.

use crate::ffmpeg_path;
use crate::process::FfmpegProcess;
use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const VAAPI_DEVICE: &str = "/dev/dri/renderD128";

/// An H.264 encoder and the arguments it needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct H264Encoder {
    pub name: &'static str,
}

impl H264Encoder {
    pub const SOFTWARE: H264Encoder = H264Encoder { name: "libx264" };

    pub fn is_hardware(self) -> bool {
        self.name != "libx264"
    }

    /// Global arguments placed before the inputs.
    pub(crate) fn global_args(self) -> Vec<String> {
        match self.name {
            "h264_vaapi" => vec!["-vaapi_device".into(), VAAPI_DEVICE.into()],
            _ => Vec::new(),
        }
    }

    /// Filter appended to the video chain to convert into the encoder's input format.
    pub(crate) fn upload_filter(self) -> &'static str {
        match self.name {
            "libx264" => "format=yuv420p",
            "h264_vaapi" => "format=nv12,hwupload",
            _ => "format=nv12",
        }
    }

    pub(crate) fn codec_args(self, width: u32, height: u32, fps: f64) -> Vec<String> {
        let bitrate = ((width as f64 * height as f64 * fps.max(1.0) * 0.12) as u64)
            .clamp(2_000_000, 40_000_000);
        let a: &[&str] = match self.name {
            "h264_nvenc" => &[
                "-preset",
                "p4",
                "-tune",
                "hq",
                "-rc",
                "vbr",
                "-cq",
                "21",
                "-b:v",
                "0",
                "-profile:v",
                "high",
            ],
            "h264_qsv" => &[
                "-preset",
                "faster",
                "-global_quality",
                "21",
                "-profile:v",
                "high",
            ],
            "h264_amf" => &[
                "-quality",
                "balanced",
                "-rc",
                "cqp",
                "-qp_i",
                "20",
                "-qp_p",
                "22",
                "-qp_b",
                "24",
                "-profile:v",
                "high",
            ],
            "h264_vaapi" => &[
                "-rc_mode",
                "CQP",
                "-global_quality",
                "21",
                "-profile:v",
                "high",
            ],
            "h264_videotoolbox" => &["-profile:v", "high", "-allow_sw", "0"],
            _ => &["-preset", "veryfast", "-crf", "20", "-profile:v", "high"],
        };
        let mut v: Vec<String> = vec!["-c:v".into(), self.name.into()];
        v.extend(a.iter().map(|s| s.to_string()));
        if self.name == "h264_videotoolbox" {
            v.extend(["-b:v".into(), bitrate.to_string()]);
        }
        if !self.is_hardware() {
            // libx264's automatic thread count scales memory with the core count
            // (about 1 GB at 1080p on 16 cores); 8 threads keep the speed at about 2/3.
            v.extend(["-threads".into(), encoder_threads().to_string()]);
        }
        v
    }
}

/// Encoders compiled into the ffmpeg binary.
pub fn available_encoders() -> &'static HashSet<String> {
    static SET: OnceLock<HashSet<String>> = OnceLock::new();
    SET.get_or_init(|| {
        let Some(exe) = ffmpeg_path() else {
            return HashSet::new();
        };
        let Ok(out) = crate::probe::run(&exe, &["-hide_banner".as_ref(), "-encoders".as_ref()])
        else {
            return HashSet::new();
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                let flags = it.next()?;
                let name = it.next()?;
                (flags.len() == 6 && flags.chars().next().is_some_and(|c| "VAS".contains(c)))
                    .then(|| name.to_string())
            })
            .collect()
    })
}

pub fn has_encoder(name: &str) -> bool {
    available_encoders().contains(name)
}

fn candidates() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        &["h264_videotoolbox"]
    } else if cfg!(windows) {
        &["h264_nvenc", "h264_qsv", "h264_amf"]
    } else {
        &["h264_nvenc", "h264_vaapi", "h264_qsv"]
    }
}

/// Encodes a few frames to check the encoder really works on this machine (driver, GPU, device).
fn works(enc: H264Encoder) -> bool {
    if enc.name == "h264_vaapi" && !std::path::Path::new(VAAPI_DEVICE).exists() {
        return false;
    }
    let mut args = enc.global_args();
    args.extend(
        [
            "-f",
            "lavfi",
            "-i",
            "color=c=gray:s=320x240:r=30",
            "-frames:v",
            "5",
            "-vf",
        ]
        .map(String::from),
    );
    args.push(enc.upload_filter().into());
    args.extend(enc.codec_args(320, 240, 30.0));
    args.extend(["-f", "null", "-"].map(String::from));
    let Ok(mut p) = FfmpegProcess::spawn(&args, false) else {
        return false;
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while p.is_running() {
        if Instant::now() > deadline {
            p.kill();
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    p.wait().is_ok()
}

/// The H.264 encoder used for MP4 export: the first working hardware encoder, else libx264.
/// `SNAPTERN_H264_ENCODER=<name>` forces one (`libx264` disables hardware encoding).
/// Probed once (a short test encode per candidate) and cached.
pub fn h264_encoder() -> H264Encoder {
    static ENC: OnceLock<H264Encoder> = OnceLock::new();
    *ENC.get_or_init(|| {
        let forced = std::env::var("SNAPTERN_H264_ENCODER").ok();
        let list: Vec<&'static str> = match forced.as_deref() {
            Some(f) => candidates()
                .iter()
                .chain(["libx264"].iter())
                .copied()
                .filter(|c| *c == f)
                .collect(),
            None => candidates().to_vec(),
        };
        list.into_iter()
            .map(|name| H264Encoder { name })
            .find(|e| !e.is_hardware() || (has_encoder(e.name) && works(*e)))
            .unwrap_or(H264Encoder::SOFTWARE)
    })
}

/// WebM video encoder: VP9 when the bundled ffmpeg has libvpx, else AV1 (SVT-AV1 / libaom).
/// Encoder threads for software encoders: the core count, at most 8.
pub(crate) fn encoder_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8)
}

pub fn webm_encoder() -> &'static str {
    ["libvpx-vp9", "libsvtav1", "libaom-av1"]
        .into_iter()
        .find(|e| has_encoder(e))
        .unwrap_or("libvpx-vp9")
}

/// Codec arguments for [`webm_encoder`], tuned for speed.
pub fn webm_codec_args() -> Vec<String> {
    let args: &[&str] = match webm_encoder() {
        "libsvtav1" => &["-c:v", "libsvtav1", "-preset", "10", "-crf", "38"],
        "libaom-av1" => &[
            "-c:v",
            "libaom-av1",
            "-cpu-used",
            "8",
            "-row-mt",
            "1",
            "-crf",
            "38",
            "-b:v",
            "0",
        ],
        _ => &[
            "-c:v",
            "libvpx-vp9",
            "-b:v",
            "0",
            "-crf",
            "32",
            "-row-mt",
            "1",
            "-deadline",
            "realtime",
            "-cpu-used",
            "8",
        ],
    };
    args.iter().map(|s| s.to_string()).collect()
}
