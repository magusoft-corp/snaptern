//! Composed export against the system ffmpeg; each test is skipped when ffmpeg is missing.

use image::RgbaImage;
use snaptern_core::video::{ExportOptions, SpeedSegment, VideoFormat, VideoProject};
use snaptern_media::{
    AudioReader, ExportMethod, FrameReader, FrameReaderOptions, MediaError, export_composed,
    export_method, extract_frame, probe,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn have_ffmpeg() -> bool {
    snaptern_media::ffmpeg_path().is_some() && snaptern_media::ffprobe_path().is_some()
}

fn ffmpeg(args: &[&str]) {
    let st = Command::new(snaptern_media::ffmpeg_path().unwrap())
        .args(["-v", "error", "-y"])
        .args(args)
        .status()
        .unwrap();
    assert!(st.success(), "ffmpeg {args:?}");
}

/// testsrc2 video + sine audio, H.264/AAC MP4 with a keyframe every second.
fn clip(dir: &Path, name: &str, size: &str, secs: f64) -> PathBuf {
    let out = dir.join(name);
    let d = secs.to_string();
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        &format!("testsrc2=size={size}:rate=30"),
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000",
        "-t",
        &d,
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-g",
        "30",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-shortest",
        out.to_str().unwrap(),
    ]);
    out
}

/// Black video that flashes white for one frame at every whole second, with a 1 kHz beep
/// starting at the same instants: lets a test find matching events in picture and sound.
fn marker_clip(dir: &Path, secs: u32) -> PathBuf {
    let out = dir.join("markers.mp4");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=320x240:r=30,drawbox=c=white:t=fill:enable='lt(mod(t\\,1)\\,0.02)'",
        "-f",
        "lavfi",
        "-i",
        "aevalsrc='if(lt(mod(t\\,1)\\,0.08)\\,0.8*sin(2*PI*1000*t)\\,0)':s=48000",
        "-t",
        &secs.to_string(),
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-g",
        "30",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-b:a",
        "192k",
        out.to_str().unwrap(),
    ]);
    out
}

fn project_for(path: &Path) -> VideoProject {
    let i = probe(path).unwrap();
    VideoProject::new(path.to_path_buf(), i.duration, i.width, i.height)
}

fn identity(_src: f64, _out: f64, frame: RgbaImage, out: &mut [u8]) {
    out.copy_from_slice(frame.as_raw());
}

fn frame_count(path: &Path) -> u64 {
    let out = Command::new(snaptern_media::ffprobe_path().unwrap())
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-count_packets",
            "-show_entries",
            "stream=nb_read_packets",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

fn mean_abs_diff(a: &RgbaImage, b: &RgbaImage) -> f64 {
    let sum: u64 = a
        .as_raw()
        .iter()
        .zip(b.as_raw())
        .map(|(x, y)| x.abs_diff(*y) as u64)
        .sum();
    sum as f64 / a.as_raw().len() as f64
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[cfg(target_os = "linux")]
mod rss {
    //! Samples resident memory of this process and of its ffmpeg children.
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn status_kb(pid: &str, key: &str) -> Option<u64> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        s.lines()
            .find(|l| l.starts_with(key))?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()
    }

    fn children_kb() -> u64 {
        let me = std::process::id().to_string();
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return 0;
        };
        dir.filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|p| p.bytes().all(|b| b.is_ascii_digit()))
            .filter(|p| {
                std::fs::read_to_string(format!("/proc/{p}/status"))
                    .ok()
                    .and_then(|s| {
                        s.lines()
                            .find(|l| l.starts_with("PPid:"))
                            .map(|l| l.split_whitespace().nth(1) == Some(me.as_str()))
                    })
                    .unwrap_or(false)
            })
            .filter_map(|p| status_kb(&p, "VmRSS:"))
            .sum()
    }

    pub fn current_kb() -> u64 {
        status_kb("self", "VmRSS:").unwrap_or(0)
    }

    pub struct Sampler {
        stop: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<(u64, u64)>>,
    }

    impl Sampler {
        pub fn start() -> Sampler {
            let stop = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&stop);
            let handle = std::thread::spawn(move || {
                let (mut me, mut kids) = (0, 0);
                while !flag.load(Ordering::Relaxed) {
                    me = me.max(current_kb());
                    kids = kids.max(children_kb());
                    std::thread::sleep(Duration::from_millis(50));
                }
                (me, kids)
            });
            Sampler {
                stop,
                handle: Some(handle),
            }
        }

        /// Peak RSS of this process and peak summed RSS of its children, in MB.
        pub fn finish(mut self) -> (f64, f64) {
            self.stop.store(true, Ordering::Relaxed);
            let (me, kids) = self.handle.take().unwrap().join().unwrap();
            (me as f64 / 1024.0, kids as f64 / 1024.0)
        }
    }
}

#[test]
fn identity_mp4_matches_source() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = clip(dir.path(), "src.mp4", "320x240", 4.0);
    let mut p = project_for(&src);
    p.set_trim(0.5, 3.5);
    p.backdrop.enabled = true;
    let out = dir.path().join("out.mp4");
    let mut times = Vec::new();
    let mut last = 0.0;
    export_composed(
        &p,
        &ExportOptions::default(),
        (320, 240),
        &mut |s, o, f, buf| {
            times.push((s, o));
            identity(s, o, f, buf)
        },
        &out,
        &mut |f| {
            last = f;
            true
        },
    )
    .unwrap();
    assert_eq!(last, 1.0);
    assert_eq!(times.len(), 90);
    for (k, &(s, o)) in times.iter().enumerate() {
        assert!((o - k as f64 / 30.0).abs() < 1e-9);
        assert!((s - (0.5 + k as f64 / 30.0)).abs() < 1e-6, "{k}: {s}");
    }
    let o = probe(&out).unwrap();
    assert_eq!((o.width, o.height), (320, 240));
    assert_eq!(o.video_codec, "h264");
    assert!(o.has_audio);
    assert!((o.duration - 3.0).abs() < 0.05, "{}", o.duration);
    assert_eq!(frame_count(&out), 90);
    for t in [0.0, 1.0, 2.5] {
        let a = extract_frame(&out, t, 0).unwrap();
        let b = extract_frame(&src, 0.5 + t, 0).unwrap();
        let d = mean_abs_diff(&a, &b);
        assert!(d < 4.0, "frame at {t}: mean diff {d}");
    }
    assert_eq!(files_in(dir.path()), ["out.mp4", "src.mp4"]);
}

/// Output times of the source's whole-second markers in the exported video and audio.
fn detect_markers(path: &Path) -> (Vec<f64>, Vec<f64>) {
    let fps = 30.0;
    let reader = FrameReader::open(
        path,
        &FrameReaderOptions {
            fps,
            max_width: 32,
            ..Default::default()
        },
    )
    .unwrap();
    let mut video = Vec::new();
    let mut prev_bright = false;
    for (i, (_, img)) in reader.enumerate() {
        let mean = img.as_raw().iter().map(|&v| v as u64).sum::<u64>() / img.as_raw().len() as u64;
        let bright = mean > 128;
        if bright && !prev_bright {
            video.push(i as f64 / fps);
        }
        prev_bright = bright;
    }
    let rate = 48000;
    let mut audio_reader = AudioReader::open(path, 0.0, None, rate, 1).unwrap();
    let mut audio = Vec::new();
    let mut buf = vec![0f32; 4800];
    let mut index = 0usize;
    let mut quiet = usize::MAX / 2;
    loop {
        let n = audio_reader.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        for &x in &buf[..n] {
            if x.abs() > 0.2 {
                if quiet > rate as usize / 5 {
                    audio.push(index as f64 / rate as f64);
                }
                quiet = 0;
            } else {
                quiet += 1;
            }
            index += 1;
        }
    }
    (video, audio)
}

#[test]
fn audio_stays_in_sync_after_two_cuts_and_a_speed_change() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = marker_clip(dir.path(), 11);
    let mut p = project_for(&src);
    p.set_trim(0.0, 11.0);
    p.add_cut(2.5, 3.7);
    p.add_cut(6.2, 7.4);
    p.speeds.push(SpeedSegment {
        start: 7.6,
        end: 9.6,
        rate: 2.0,
    });
    assert!(p.is_styled());
    let out = dir.path().join("out.mp4");
    export_composed(
        &p,
        &ExportOptions::default(),
        (320, 240),
        &mut identity,
        &out,
        &mut |_| true,
    )
    .unwrap();
    let o = probe(&out).unwrap();
    assert!((o.duration - 7.6).abs() < 0.06, "duration {}", o.duration);
    // Source markers 0,1,2 | 4,5,6 | 8,9 (2x) | 10 mapped to output time.
    let expected = [0.0, 1.0, 2.0, 2.8, 3.8, 4.8, 5.4, 5.9, 6.6];
    let (video, audio) = detect_markers(&out);
    eprintln!("video {video:?}\naudio {audio:?}");
    let frame = 1.0 / 30.0;
    assert_eq!(video.len(), expected.len(), "video markers {video:?}");
    assert_eq!(audio.len(), expected.len(), "audio markers {audio:?}");
    for ((v, a), e) in video.iter().zip(&audio).zip(expected) {
        assert!((v - e).abs() < frame / 2.0, "video marker {v} vs {e}");
        assert!((a - e).abs() <= frame, "audio marker {a} vs {e}");
        assert!((a - v).abs() <= frame, "out of sync: audio {a} video {v}");
    }
}

#[test]
fn webm_with_a_synthetic_canvas() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = clip(dir.path(), "src.mp4", "320x240", 2.0);
    let mut p = project_for(&src);
    p.add_cut(0.5, 1.0);
    p.backdrop.enabled = true;
    let out = dir.path().join("out.webm");
    // Odd canvas: blue background with the frame pasted at (40, 30).
    let (cw, ch) = (401u32, 301u32);
    export_composed(
        &p,
        &ExportOptions {
            format: VideoFormat::Webm,
            fps: Some(20),
            ..Default::default()
        },
        (cw, ch),
        &mut |_, _, frame, buf| {
            for px in buf.as_chunks_mut::<4>().0 {
                *px = [0, 0, 255, 255];
            }
            for (y, row) in frame
                .as_raw()
                .as_chunks::<{ 320 * 4 }>()
                .0
                .iter()
                .enumerate()
            {
                let at = ((y + 30) * cw as usize + 40) * 4;
                buf[at..at + row.len()].copy_from_slice(row);
            }
        },
        &out,
        &mut |_| true,
    )
    .unwrap();
    let o = probe(&out).unwrap();
    assert_eq!((o.width, o.height), (400, 300));
    assert!(["vp9", "av1", "vp8"].contains(&o.video_codec.as_str()));
    assert!(o.audio_codec.as_deref() == Some("opus"));
    assert!((o.duration - 1.5).abs() < 0.08, "{}", o.duration);
    assert_eq!(frame_count(&out), 30);
    let f = extract_frame(&out, 0.5, 0).unwrap();
    let corner = f.get_pixel(5, 5).0;
    assert!(corner[2] > 200 && corner[0] < 40, "{corner:?}");
}

#[test]
fn cancel_leaves_no_file() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = clip(dir.path(), "src.mp4", "640x360", 6.0);
    let p = project_for(&src);
    for format in [VideoFormat::Mp4, VideoFormat::Gif] {
        let out = dir.path().join(format!("out.{}", format.extension()));
        let t = Instant::now();
        let r = export_composed(
            &p,
            &ExportOptions {
                format,
                ..Default::default()
            },
            (640, 360),
            &mut identity,
            &out,
            &mut |f| f < 0.3,
        );
        assert!(matches!(r, Err(MediaError::Cancelled)), "{r:?}");
        assert!(t.elapsed() < Duration::from_secs(10));
        assert_eq!(files_in(dir.path()), ["src.mp4"]);
    }
    let out = dir.path().join("out.mp4");
    let r = export_composed(
        &p,
        &ExportOptions::default(),
        (640, 360),
        &mut identity,
        &out,
        &mut |_| false,
    );
    assert!(matches!(r, Err(MediaError::Cancelled)));
    assert_eq!(files_in(dir.path()), ["src.mp4"]);
}

#[test]
fn encoder_failure_leaves_no_file() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = clip(dir.path(), "src.mp4", "320x240", 1.0);
    let p = project_for(&src);
    // A missing output directory makes the encoder fail at start.
    let out = dir.path().join("missing").join("out.mp4");
    let r = export_composed(
        &p,
        &ExportOptions::default(),
        (320, 240),
        &mut identity,
        &out,
        &mut |_| true,
    );
    assert!(r.is_err());
    assert_eq!(files_in(dir.path()), ["src.mp4"]);
}

#[test]
fn gif_of_a_long_clip_keeps_memory_flat() {
    // Only Linux measures the memory, so only Linux needs the full length.
    let secs = if cfg!(target_os = "linux") {
        60_u32
    } else {
        10
    };
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = clip(dir.path(), "src.mp4", "640x360", f64::from(secs));
    let p = project_for(&src);
    let out = dir.path().join("out.gif");
    #[cfg(target_os = "linux")]
    let (before, sampler) = (rss::current_kb() as f64 / 1024.0, rss::Sampler::start());
    let mut calls = 0u64;
    export_composed(
        &p,
        &ExportOptions {
            format: VideoFormat::Gif,
            ..Default::default()
        },
        (640, 360),
        &mut |s, o, f, buf| {
            calls += 1;
            identity(s, o, f, buf)
        },
        &out,
        &mut |_| true,
    )
    .unwrap();
    assert_eq!(calls, u64::from(secs) * 15);
    let o = probe(&out).unwrap();
    assert_eq!((o.width, o.height), (640, 360));
    assert!((o.duration - f64::from(secs)).abs() < 0.2, "{}", o.duration);
    assert_eq!(files_in(dir.path()), ["out.gif", "src.mp4"]);
    #[cfg(target_os = "linux")]
    {
        let (peak, kids) = sampler.finish();
        eprintln!(
            "gif 60 s: rss before {before:.0} MB, peak {peak:.0} MB, ffmpeg peak {kids:.0} MB"
        );
        // A 640x360 frame is 0.9 MB; a handful in flight plus test-harness noise.
        assert!(
            peak - before < 60.0,
            "peak {peak:.0} MB vs {before:.0} MB before"
        );
    }
}

#[test]
fn styled_projects_never_stream_copy() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = clip(dir.path(), "src.mp4", "320x240", 2.0);
    let info = probe(&src).unwrap();
    let mut p = project_for(&src);
    p.set_trim(0.5, 1.5);
    let opts = ExportOptions::default();
    assert_eq!(
        export_method(&p, &opts, &info, None),
        ExportMethod::StreamCopy
    );
    p.speeds.push(SpeedSegment {
        start: 0.0,
        end: 1.0,
        rate: 2.0,
    });
    assert!(matches!(
        export_method(&p, &opts, &info, None),
        ExportMethod::Reencode { .. }
    ));
    p.speeds.clear();
    p.backdrop.enabled = true;
    assert!(matches!(
        export_method(&p, &opts, &info, None),
        ExportMethod::Reencode { .. }
    ));
}

/// Peak memory of a 5-minute 1080p composed export. Slow (several minutes); run alone:
/// `cargo test -p snaptern-media --test compose_export five_minute -- --ignored --nocapture`
#[cfg(target_os = "linux")]
#[test]
#[ignore]
fn five_minute_1080p_export_peak_rss() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let t = Instant::now();
    let src = dir.path().join("src.mp4");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=1920x1080:rate=30",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000",
        "-t",
        "300",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-g",
        "60",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        src.to_str().unwrap(),
    ]);
    eprintln!("source generated in {:.0} s", t.elapsed().as_secs_f64());
    let mut p = project_for(&src);
    p.add_cut(100.0, 110.0);
    p.add_cut(200.0, 205.0);
    p.backdrop.enabled = true;
    let out = dir.path().join("out.mp4");
    let before = rss::current_kb() as f64 / 1024.0;
    let sampler = rss::Sampler::start();
    let t = Instant::now();
    export_composed(
        &p,
        &ExportOptions::default(),
        (1920, 1080),
        &mut identity,
        &out,
        &mut |_| true,
    )
    .unwrap();
    let secs = t.elapsed().as_secs_f64();
    let (peak, kids) = sampler.finish();
    eprintln!(
        "5 min 1080p export: {secs:.0} s ({:.2}x real time), rss before {before:.0} MB, \
         peak {peak:.0} MB, ffmpeg children peak {kids:.0} MB, encoder {}",
        285.0 / secs,
        snaptern_media::h264_encoder().name
    );
    let o = probe(&out).unwrap();
    assert!((o.duration - 285.0).abs() < 0.1, "{}", o.duration);
    assert_eq!(frame_count(&out), 285 * 30);
    assert!(peak < 300.0, "peak RSS {peak:.0} MB");
    drop(dir);
}

#[test]
fn camera_feed_streams_forward_and_reopens_on_jumps() {
    let Some(ffmpeg) = snaptern_media::ffmpeg_path() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cam.mp4");
    let ok = std::process::Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc=duration=3:size=160x120:rate=30")
        .args(["-pix_fmt", "yuv420p"])
        .arg(&path)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let mut feed = snaptern_media::CameraFeed::new(&path, 30.0, 100);
    let first = feed.frame_at(0.0).expect("first frame").clone();
    assert!(first.width() <= 100 && first.height() <= 100);
    for i in 1..20 {
        assert!(feed.frame_at(f64::from(i) / 30.0).is_some());
    }
    let later = feed.frame_at(2.5).expect("after a jump").clone();
    assert_ne!(first.as_raw(), later.as_raw(), "a different moment");
    assert!(feed.frame_at(0.2).is_some(), "jumping back reopens");
    assert!(feed.frame_at(-1.0).is_none());
    // Past the end: nothing, quickly (no new ffmpeg for every frame).
    let started = std::time::Instant::now();
    for i in 0..60 {
        assert!(feed.frame_at(4.0 + f64::from(i) / 30.0).is_none());
    }
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert!(
        feed.frame_at(1.0).is_some(),
        "earlier frames still come back"
    );
    let mut missing = snaptern_media::CameraFeed::new(&dir.path().join("none.mp4"), 30.0, 100);
    assert!(missing.frame_at(0.0).is_none());
}
