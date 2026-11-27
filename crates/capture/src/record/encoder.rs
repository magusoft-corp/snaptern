//! H.264 encoder selection: the first hardware encoder that actually works, else libx264.

use snaptern_media::process::FfmpegProcess;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct VideoEncoder {
    pub name: String,
    /// Placed before the inputs (e.g. `-vaapi_device`).
    pub global_args: Vec<String>,
    /// Appended to the video filter chain (e.g. upload to a hardware surface).
    pub filter: Option<String>,
    pub codec: Vec<String>,
    /// Whether to add a `-b:v` target sized to the frame.
    pub bitrate: bool,
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

impl VideoEncoder {
    pub fn software() -> VideoEncoder {
        VideoEncoder {
            name: "libx264".into(),
            global_args: Vec::new(),
            filter: None,
            codec: strings(&[
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "23",
                "-pix_fmt",
                "yuv420p",
            ]),
            bitrate: false,
        }
    }

    pub fn codec_args(&self, width: u32, height: u32, fps: u32) -> Vec<String> {
        let mut args = self.codec.clone();
        if self.bitrate {
            let bits =
                (width as u64 * height as u64 * fps as u64 / 10).clamp(2_000_000, 50_000_000);
            args.extend(["-b:v".to_string(), bits.to_string()]);
        }
        args
    }
}

fn candidates() -> Vec<VideoEncoder> {
    let hw = |name: &str, codec: &[&str], bitrate: bool| VideoEncoder {
        name: name.into(),
        global_args: Vec::new(),
        filter: None,
        codec: strings(codec),
        bitrate,
    };
    let nvenc = hw(
        "h264_nvenc",
        &[
            "-c:v",
            "h264_nvenc",
            "-preset",
            "p2",
            "-tune",
            "ll",
            "-rc",
            "vbr",
            "-cq",
            "24",
            "-b:v",
            "0",
            "-pix_fmt",
            "yuv420p",
        ],
        false,
    );
    let mut list = Vec::new();
    if cfg!(target_os = "macos") {
        list.push(hw(
            "h264_videotoolbox",
            &[
                "-c:v",
                "h264_videotoolbox",
                "-realtime",
                "1",
                "-allow_sw",
                "1",
                "-pix_fmt",
                "yuv420p",
            ],
            true,
        ));
    } else if cfg!(target_os = "windows") {
        list.push(nvenc);
        list.push(hw(
            "h264_qsv",
            &[
                "-c:v",
                "h264_qsv",
                "-preset",
                "veryfast",
                "-global_quality",
                "24",
                "-pix_fmt",
                "nv12",
            ],
            false,
        ));
        list.push(hw(
            "h264_amf",
            &[
                "-c:v",
                "h264_amf",
                "-usage",
                "lowlatency",
                "-quality",
                "speed",
                "-rc",
                "cqp",
                "-qp_i",
                "22",
                "-qp_p",
                "24",
                "-pix_fmt",
                "nv12",
            ],
            false,
        ));
    } else {
        let device = "/dev/dri/renderD128";
        if std::path::Path::new(device).exists() {
            list.push(VideoEncoder {
                name: "h264_vaapi".into(),
                global_args: strings(&["-vaapi_device", device]),
                filter: Some("format=nv12,hwupload".into()),
                codec: strings(&["-c:v", "h264_vaapi", "-qp", "24"]),
                bitrate: false,
            });
        }
        list.push(nvenc);
    }
    list
}

fn listed_encoders() -> String {
    let Some(ffmpeg) = snaptern_media::ffmpeg_path() else {
        return String::new();
    };
    let mut cmd = std::process::Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-nostdin", "-encoders"]);
    cmd.stdin(std::process::Stdio::null());
    cmd.stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Encodes a few synthetic frames to check the encoder works on this machine.
fn probe(enc: &VideoEncoder) -> bool {
    let mut args = enc.global_args.clone();
    args.extend(strings(&[
        "-f",
        "lavfi",
        "-i",
        "color=c=gray:s=256x144:r=30",
        "-frames:v",
        "8",
    ]));
    if let Some(f) = &enc.filter {
        args.extend(["-vf".to_string(), f.clone()]);
    }
    args.extend(enc.codec_args(256, 144, 30));
    args.extend(strings(&["-f", "null", "-"]));
    let Ok(mut p) = FfmpegProcess::spawn(&args, false) else {
        return false;
    };
    let deadline = Instant::now() + Duration::from_secs(6);
    while p.is_running() {
        if Instant::now() > deadline {
            p.kill();
            return false;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    p.wait().is_ok()
}

fn detect() -> VideoEncoder {
    let listed = listed_encoders();
    let has = |name: &str| {
        listed
            .lines()
            .any(|l| l.split_whitespace().nth(1) == Some(name))
    };
    if let Ok(forced) = std::env::var("SNAPTERN_VIDEO_ENCODER") {
        if forced == "libx264" {
            return VideoEncoder::software();
        }
        if let Some(c) = candidates().into_iter().find(|c| c.name == forced) {
            return c;
        }
        log::warn!("SNAPTERN_VIDEO_ENCODER={forced} is unknown; detecting");
    }
    for c in candidates() {
        if has(&c.name) && probe(&c) {
            log::info!("recording with hardware encoder {}", c.name);
            return c;
        }
    }
    if !has("libx264") && has("libopenh264") {
        return VideoEncoder {
            name: "libopenh264".into(),
            global_args: Vec::new(),
            filter: None,
            codec: strings(&["-c:v", "libopenh264", "-pix_fmt", "yuv420p"]),
            bitrate: true,
        };
    }
    VideoEncoder::software()
}

/// The encoder used for recordings (detected once per process, ~0.1–1 s the first time).
pub(crate) fn select() -> &'static VideoEncoder {
    static ENCODER: OnceLock<VideoEncoder> = OnceLock::new();
    ENCODER.get_or_init(detect)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitrate_scales_with_frame() {
        let mut e = VideoEncoder::software();
        e.bitrate = true;
        let a = e.codec_args(3840, 2160, 30);
        assert_eq!(a[a.len() - 1], "24883200");
        let b = e.codec_args(320, 240, 10);
        assert_eq!(b[b.len() - 1], "2000000");
    }
}
