use snaptern_media::process::FfmpegProcess;
use std::time::{Duration, Instant};

fn args(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

#[test]
fn quit_with_q_and_sigint() {
    if snaptern_media::ffmpeg_path().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    for pipe in [true, false] {
        let out = dir.path().join(format!("rec-{pipe}.mp4"));
        let mut a = args(
            "-y -re -f lavfi -i testsrc2=size=320x240:rate=30 -c:v libx264 -preset ultrafast -movflags +frag_keyframe+empty_moov",
        );
        a.push(out.to_string_lossy().into());
        let mut p = FfmpegProcess::spawn(&a, pipe).unwrap();
        std::thread::sleep(Duration::from_millis(800));
        assert!(p.is_running(), "{}", p.stderr_tail());
        let t = Instant::now();
        p.quit().unwrap();
        assert!(t.elapsed() < Duration::from_secs(3));
        assert!(!p.is_running());
        p.wait().unwrap();
        let info = snaptern_media::probe(&out).unwrap();
        assert!(info.duration > 0.3, "{info:?}");
    }
}

#[test]
fn failure_reports_stderr() {
    if snaptern_media::ffmpeg_path().is_none() {
        return;
    }
    let p = FfmpegProcess::spawn(&args("-i /nonexistent/file.mp4 -f null -"), false).unwrap();
    let err = p.wait().unwrap_err().to_string();
    assert!(err.contains("No such file"), "{err}");
}

/// Filter graphs longer than a Windows command line holds still reach ffmpeg (through a file).
/// The length sits in a link label: FFmpeg links a chain recursively on a thread whose stack
/// is 512 KB on macOS, which a chain of thousands of filters overflows.
#[test]
fn long_filter_graphs_reach_ffmpeg() {
    if snaptern_media::ffmpeg_path().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.f32");
    let label = "x".repeat(17_000);
    let graph = format!("anull[{label}];[{label}]volume=0.5");
    assert!(graph.len() > 32_767);
    for option in ["-filter_complex", "-af"] {
        let mut a = args("-y -f lavfi -i aevalsrc=0.5:s=8000:d=0.1");
        a.extend([option.into(), graph.clone(), "-f".into(), "f32le".into()]);
        a.push(out.to_string_lossy().into());
        FfmpegProcess::spawn(&a, false).unwrap().wait().unwrap();
        let bytes = std::fs::read(&out).unwrap();
        let samples: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        assert_eq!(samples.len(), 800, "{option}");
        assert!(samples.iter().all(|&v| (v - 0.25).abs() < 1e-6), "{option}");
    }
}
