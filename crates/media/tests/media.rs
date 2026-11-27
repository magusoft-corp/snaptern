//! Integration tests against the system ffmpeg; each test is skipped when ffmpeg is missing.

use image::{Rgba, RgbaImage};
use snaptern_core::video::{ExportOptions, VideoFormat, VideoProject};
use snaptern_core::{Annotation, Rect, Shape, Style, TimeRange};
use snaptern_media::{
    ExportMethod, FrameReader, FrameReaderOptions, MediaError, export, export_method,
    extract_frame, keyframes, probe, thumbnails,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

fn have_ffmpeg() -> bool {
    snaptern_media::ffmpeg_path().is_some()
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

/// Solid black video with audio, for pixel checks.
fn black_clip(dir: &Path, secs: f64) -> PathBuf {
    let out = dir.join("black.mp4");
    let d = secs.to_string();
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=320x240:r=30",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=300:sample_rate=48000",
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
        out.to_str().unwrap(),
    ]);
    out
}

fn markup(id: u64, rect: Rect, time: Option<(f64, f64)>) -> Annotation {
    let mut a = Annotation::new(
        id,
        Shape::Rect {
            rect,
            corner_radius: 0.0,
        },
        Style::default(),
    );
    a.time = time.map(|(start, end)| TimeRange { start, end });
    a
}

/// Test renderer: each markup visible at `t` becomes a filled white rectangle.
fn renderer(project: &VideoProject) -> impl Fn(f64) -> RgbaImage + Sync + '_ {
    move |t| {
        let mut img = RgbaImage::new(project.width, project.height);
        for m in &project.markups {
            if m.hidden || m.time.is_some_and(|r| !r.contains(t)) {
                continue;
            }
            if let Shape::Rect { rect, .. } = m.shape {
                for y in rect.y as u32..(rect.y + rect.height) as u32 {
                    for x in rect.x as u32..(rect.x + rect.width) as u32 {
                        img.put_pixel(x, y, Rgba([255, 255, 255, 255]));
                    }
                }
            }
        }
        img
    }
}

fn no_overlay(_: f64) -> RgbaImage {
    RgbaImage::new(1, 1)
}

fn luma(img: &RgbaImage, x: u32, y: u32) -> u32 {
    let p = img.get_pixel(x, y).0;
    (p[0] as u32 + p[1] as u32 + p[2] as u32) / 3
}

fn project_for(path: &Path) -> VideoProject {
    let i = probe(path).unwrap();
    VideoProject::new(path.to_path_buf(), i.duration, i.width, i.height)
}

#[test]
fn probe_and_keyframes() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = clip(dir.path(), "a.mp4", "320x240", 4.0);
    let i = probe(&src).unwrap();
    assert_eq!((i.width, i.height), (320, 240));
    assert!((i.duration - 4.0).abs() < 0.1, "{}", i.duration);
    assert!((i.fps - 30.0).abs() < 0.5);
    assert!(i.has_audio);
    assert_eq!(i.video_codec, "h264");
    assert_eq!(i.audio_codec.as_deref(), Some("aac"));
    let k = keyframes(&src).unwrap();
    assert_eq!(k.len(), 4, "{k:?}");
    assert!(
        k.iter()
            .zip([0.0, 1.0, 2.0, 3.0])
            .all(|(a, b)| (a - b).abs() < 0.05)
    );
    assert!(probe(&dir.path().join("missing.mp4")).is_err());
}

#[test]
fn frames_and_thumbnails() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("rb.mp4");
    // Red for one second, then blue.
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "color=c=red:s=640x360:r=30:d=1",
        "-f",
        "lavfi",
        "-i",
        "color=c=blue:s=640x360:r=30:d=1",
        "-filter_complex",
        "[0][1]concat=n=2:v=1",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-g",
        "60",
        "-pix_fmt",
        "yuv420p",
        src.to_str().unwrap(),
    ]);
    let f = extract_frame(&src, 0.5, 320).unwrap();
    assert_eq!(f.dimensions(), (320, 180));
    let p = f.get_pixel(160, 90).0;
    assert!(p[0] > 200 && p[2] < 60, "{p:?}");
    let f = extract_frame(&src, 1.5, 0).unwrap();
    assert_eq!(f.dimensions(), (640, 360));
    let p = f.get_pixel(320, 180).0;
    assert!(p[2] > 200 && p[0] < 60, "{p:?}");
    // Past the end returns the last frame.
    let f = extract_frame(&src, 10.0, 100).unwrap();
    assert!(f.get_pixel(50, 28).0[2] > 200);
    let k = snaptern_media::extract_keyframe(&src, 1.5, 160).unwrap();
    assert_eq!(k.width(), 160);

    let thumbs = thumbnails(&src, 6, 48).unwrap();
    assert_eq!(thumbs.len(), 6);
    assert!(
        thumbs
            .iter()
            .all(|t| t.height() == 48 && t.width() == 86 || t.width() == 85)
    );
    assert!(thumbs[0].get_pixel(40, 24).0[0] > 200);
    assert!(thumbs[5].get_pixel(40, 24).0[2] > 200);
}

#[test]
fn frame_reader_streams_at_fixed_rate() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = clip(dir.path(), "a.mp4", "320x240", 3.0);
    let opts = FrameReaderOptions {
        start: 0.5,
        end: Some(2.5),
        fps: 10.0,
        max_width: 160,
        max_height: 0,
    };
    let mut reader = FrameReader::open(&src, &opts).unwrap();
    let frames: Vec<_> = reader.by_ref().collect();
    assert!(reader.error().is_none(), "{:?}", reader.error());
    assert_eq!(frames.len(), 20);
    assert!((frames[0].0 - 0.5).abs() < 1e-9);
    assert!((frames[19].0 - 2.4).abs() < 1e-9);
    assert!(frames.iter().all(|(_, f)| f.dimensions() == (160, 120)));

    // Dropping mid-stream stops ffmpeg.
    let mut reader = FrameReader::open(&src, &FrameReaderOptions::default()).unwrap();
    assert!(reader.next().is_some());
    drop(reader);
}

#[test]
fn plain_trim_is_stream_copied() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = clip(dir.path(), "big.mp4", "1920x1080", 6.0);
    let info = probe(&src).unwrap();
    let mut p = project_for(&src);
    p.set_trim(1.5, 4.5);
    // A hidden markup and one outside the trimmed range do not force a re-encode.
    let mut hidden = markup(1, Rect::new(0.0, 0.0, 10.0, 10.0), None);
    hidden.hidden = true;
    p.markups.push(hidden);
    p.markups
        .push(markup(2, Rect::new(0.0, 0.0, 10.0, 10.0), Some((5.0, 6.0))));
    let opts = ExportOptions::default();
    assert_eq!(
        export_method(&p, &opts, &info, None),
        ExportMethod::StreamCopy
    );
    let out = dir.path().join("trim.mp4");
    let t = Instant::now();
    let mut last = 0.0;
    export(&p, &opts, &no_overlay, &out, &mut |f| {
        last = f;
        true
    })
    .unwrap();
    let elapsed = t.elapsed();
    assert!(elapsed.as_millis() < 1500, "stream copy took {elapsed:?}");
    assert_eq!(last, 1.0);
    let o = probe(&out).unwrap();
    assert!((o.duration - 3.0).abs() < 0.1, "{}", o.duration);
    assert_eq!(o.video_codec, "h264");
    assert_eq!((o.width, o.height), (1920, 1080));
    let (a, b) = (info.bit_rate.unwrap() as f64, o.bit_rate.unwrap() as f64);
    assert!((a - b).abs() / a < 0.2, "bitrate {a} vs {b}");
    // Frame-accurate start (edit list): output's first frame equals source frame at 1.5 s.
    let first = extract_frame(&out, 0.0, 320).unwrap();
    let want = extract_frame(&src, 1.5, 320).unwrap();
    let diff: u64 = first
        .as_raw()
        .iter()
        .zip(want.as_raw())
        .map(|(x, y)| x.abs_diff(*y) as u64)
        .sum();
    assert!(diff / (first.as_raw().len() as u64) < 3, "mean diff {diff}");
    // No partial files left behind.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn cuts_and_markups_are_mapped_to_output_time() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = black_clip(dir.path(), 6.0);
    let mut p = project_for(&src);
    p.add_cut(1.0, 3.0);
    // Source 3.5..4.5 maps to output 1.5..2.5; the second one spans the cut (0.5..1 and 3..3.25).
    p.markups.push(markup(
        1,
        Rect::new(20.0, 20.0, 60.0, 60.0),
        Some((3.5, 4.5)),
    ));
    p.markups.push(markup(
        2,
        Rect::new(200.0, 20.0, 60.0, 60.0),
        Some((0.5, 3.25)),
    ));
    let info = probe(&src).unwrap();
    let opts = ExportOptions::default();
    assert!(matches!(
        export_method(&p, &opts, &info, None),
        ExportMethod::Reencode { .. }
    ));
    let out = dir.path().join("out.mp4");
    let render = renderer(&p);
    eprintln!("H.264 encoder: {}", snaptern_media::h264_encoder().name);
    export(&p, &opts, &render, &out, &mut |_| true).unwrap();
    let o = probe(&out).unwrap();
    assert!((o.duration - 4.0).abs() < 0.1, "{}", o.duration);
    assert!(o.has_audio);
    let at = |t: f64| extract_frame(&out, t, 0).unwrap();
    let (f0, f1, f2, f3) = (at(0.25), at(0.75), at(2.0), at(3.0));
    assert!(luma(&f0, 50, 50) < 40 && luma(&f0, 230, 50) < 40);
    assert!(luma(&f1, 50, 50) < 40 && luma(&f1, 230, 50) > 200);
    assert!(luma(&f2, 50, 50) > 200 && luma(&f2, 230, 50) < 40);
    assert!(luma(&f3, 50, 50) < 40 && luma(&f3, 230, 50) < 40);
    let f = at(1.1);
    assert!(luma(&f, 230, 50) > 200, "markup 2 continues after the cut");
}

#[test]
fn webm_gif_and_mute() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = clip(dir.path(), "wide.mp4", "1280x720", 2.0);
    let mut p = project_for(&src);
    p.set_trim(0.5, 2.0);

    let webm = dir.path().join("a.webm");
    let opts = ExportOptions {
        format: VideoFormat::Webm,
        height: Some(360),
        ..Default::default()
    };
    export(&p, &opts, &no_overlay, &webm, &mut |_| true).unwrap();
    let o = probe(&webm).unwrap();
    assert_eq!(
        (o.video_codec.as_str(), o.width, o.height),
        ("vp9", 640, 360)
    );
    assert_eq!(o.audio_codec.as_deref(), Some("opus"));
    assert!((o.duration - 1.5).abs() < 0.1);

    for hq in [true, false] {
        let gif = dir.path().join(format!("a-{hq}.gif"));
        let opts = ExportOptions {
            format: VideoFormat::Gif,
            gif_high_quality: hq,
            ..Default::default()
        };
        export(&p, &opts, &no_overlay, &gif, &mut |_| true).unwrap();
        let o = probe(&gif).unwrap();
        assert_eq!(o.video_codec, "gif");
        assert_eq!((o.width, o.height), (960, 540));
        assert!(!o.has_audio);
        let size = std::fs::metadata(&gif).unwrap().len();
        assert!(size < 4_000_000, "gif is {size} bytes");
        let frames = FrameReader::open(
            &gif,
            &FrameReaderOptions {
                fps: 15.0,
                ..Default::default()
            },
        )
        .unwrap()
        .count();
        assert!((21..=24).contains(&frames), "{frames} frames");
    }

    let muted = dir.path().join("muted.mp4");
    let opts = ExportOptions {
        mute: true,
        height: Some(480),
        fps: Some(15),
        ..Default::default()
    };
    export(&p, &opts, &no_overlay, &muted, &mut |_| true).unwrap();
    let o = probe(&muted).unwrap();
    assert!(!o.has_audio);
    assert_eq!((o.width, o.height), (854, 480));
    assert!((o.fps - 15.0).abs() < 0.5);
}

#[test]
fn cancel_removes_partial_output() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = clip(dir.path(), "big.mp4", "1920x1080", 6.0);
    let mut p = project_for(&src);
    p.add_cut(1.0, 2.0);
    let out = dir.path().join("out.mp4");
    let mut calls = 0;
    let t = Instant::now();
    let r = export(&p, &ExportOptions::default(), &no_overlay, &out, &mut |f| {
        calls += 1;
        f <= 0.0
    });
    assert!(matches!(r, Err(MediaError::Cancelled)), "{r:?}");
    assert!(t.elapsed().as_secs() < 5);
    assert!(!out.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    assert!(calls >= 2);

    // Cancelling before anything starts.
    let r = export(
        &p,
        &ExportOptions::default(),
        &no_overlay,
        &out,
        &mut |_| false,
    );
    assert!(matches!(r, Err(MediaError::Cancelled)));
}

#[test]
fn odd_sized_source_exports() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("odd.mkv");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=321x241:rate=30",
        "-t",
        "1",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv444p",
        src.to_str().unwrap(),
    ]);
    let mut p = project_for(&src);
    p.markups
        .push(markup(1, Rect::new(0.0, 0.0, 30.0, 30.0), None));
    let out = dir.path().join("odd.mp4");
    let render = renderer(&p);
    export(&p, &ExportOptions::default(), &render, &out, &mut |_| true).unwrap();
    let o = probe(&out).unwrap();
    assert_eq!(
        (o.width, o.height, o.pix_fmt.as_str()),
        (320, 240, "yuv420p")
    );
}
