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
        let info = snaptern_media::probe(&out);
        let _ = info;
        assert!(std::fs::metadata(&out).unwrap().len() > 1000);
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
