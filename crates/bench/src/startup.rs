use std::collections::HashSet;
use std::process::Command;
use std::time::{Duration, Instant};

use snaptern_media::process::FfmpegProcess;

use crate::input::hash;
use crate::resources::ffmpeg_missing;
use crate::runner::{BenchDef, Runner};

const GROUP: &str = "startup";

pub const BENCHES: &[BenchDef] = &[
    BenchDef {
        name: "startup/encoder-list",
        group: GROUP,
        about: "Replica of crates/media/src/encoders.rs available_encoders (ffmpeg -hide_banner -encoders, parsed), which the first export or save-format check pays once per process",
        run: encoder_list,
    },
    BenchDef {
        name: "startup/encoder-probe",
        group: GROUP,
        about: "Replica of crates/media/src/encoders.rs works(): a 5-frame 320x240 test encode with each hardware H.264 candidate of this OS that ffmpeg lists, as h264_encoder() runs before the first MP4 export",
        run: encoder_probe,
    },
    BenchDef {
        name: "startup/capture-warm-up",
        group: GROUP,
        about: "snaptern_capture::warm_up",
        run: |r| {
            r.skip("warm_up() starts a detached thread and returns nothing to wait on, so its cost cannot be timed from outside");
        },
    },
];

/// `available_encoders` minus the OnceLock: the same command and the same parse.
fn list_encoders(exe: &std::path::Path) -> HashSet<String> {
    let out = Command::new(exe)
        .args(["-hide_banner", "-encoders"])
        .output()
        .expect("ffmpeg ran");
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
}

fn encoder_list(r: &mut Runner) {
    if let Some(reason) = ffmpeg_missing() {
        return r.skip(reason);
    }
    let exe = snaptern_media::ffmpeg_path().expect("ffmpeg");
    let n = list_encoders(&exe).len();
    r.work(format!("{n} encoders listed"));
    r.measure(1, 20, |_| {
        let set = list_encoders(&exe);
        assert!(
            set.contains("libx264") || set.contains("aac"),
            "a real encoder list"
        );
        hash(set.len() as u64) | 1
    });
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

const VAAPI_DEVICE: &str = "/dev/dri/renderD128";

/// `H264Encoder::global_args`, `upload_filter` and `codec_args(320, 240, 30.0)`, which are
/// crate-private, for the probe size only (bitrate clamps to 2 Mb/s there).
fn probe_args(name: &str) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    if name == "h264_vaapi" {
        args.extend(["-vaapi_device".into(), VAAPI_DEVICE.into()]);
    }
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
    args.push(
        if name == "h264_vaapi" {
            "format=nv12,hwupload"
        } else {
            "format=nv12"
        }
        .into(),
    );
    let codec: &[&str] = match name {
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
        _ => &["-profile:v", "high", "-allow_sw", "0", "-b:v", "2000000"],
    };
    args.extend(["-c:v".into(), name.into()]);
    args.extend(codec.iter().map(|s| s.to_string()));
    args.extend(["-f", "null", "-"].map(String::from));
    args
}

/// `works()`: the same spawn, the same 10 ms poll and 10 s deadline.
fn works(name: &str) -> bool {
    if name == "h264_vaapi" && !std::path::Path::new(VAAPI_DEVICE).exists() {
        return false;
    }
    let Ok(mut p) = FfmpegProcess::spawn(&probe_args(name), false) else {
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

fn encoder_probe(r: &mut Runner) {
    if let Some(reason) = ffmpeg_missing() {
        return r.skip(reason);
    }
    let exe = snaptern_media::ffmpeg_path().expect("ffmpeg");
    let listed = list_encoders(&exe);
    let present: Vec<&str> = candidates()
        .iter()
        .copied()
        .filter(|c| listed.contains(*c))
        .collect();
    if present.is_empty() {
        return r.skip("ffmpeg lists none of this OS's hardware H.264 encoders");
    }
    let expected: Vec<bool> = present.iter().map(|c| works(c)).collect();
    r.work(format!(
        "{} probed: {}",
        present.len(),
        present
            .iter()
            .zip(&expected)
            .map(|(c, ok)| format!("{c} {}", if *ok { "works" } else { "fails" }))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    r.measure(1, 10, |_| {
        let got: Vec<bool> = present.iter().map(|c| works(c)).collect();
        assert_eq!(got, expected, "the probe result is stable");
        hash(
            got.iter()
                .fold(present.len() as u64, |a, &b| a << 1 | u64::from(b)),
        ) | 1
    });
}
