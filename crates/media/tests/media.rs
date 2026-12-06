//! Integration tests against the system ffmpeg; each test is skipped when ffmpeg is missing.

use image::{Rgba, RgbaImage};
use snaptern_core::cursor::Click;
use snaptern_core::video::{ExportOptions, VideoFormat, VideoProject};
use snaptern_core::{Annotation, Rect, Shape, Style, TimeRange};
use snaptern_media::{
    ExportMethod, FrameReader, FrameReaderOptions, MediaError, audio_duration, export,
    export_method, extract_frame, keyframes, probe, thumbnails,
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
fn sound_files_have_a_length() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("pad.wav");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=220:sample_rate=48000:duration=3",
        wav.to_str().unwrap(),
    ]);
    assert!(probe(&wav).is_err(), "probe is for videos");
    assert!((audio_duration(&wav).unwrap() - 3.0).abs() < 0.05);
    let video = clip(dir.path(), "a.mp4", "320x240", 2.0);
    assert!((audio_duration(&video).unwrap() - 2.0).abs() < 0.1);
    let silent = dir.path().join("silent.mp4");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=64x64:r=10",
        "-t",
        "1",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        silent.to_str().unwrap(),
    ]);
    assert!(audio_duration(&silent).is_err(), "no sound");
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
fn keyframe_is_the_one_at_or_before_the_time() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("rgb.mp4");
    // One second each of red, green and blue, with a keyframe at the start of each colour.
    let colour = |name: &str| format!("color=c={name}:s=320x180:r=30:d=1");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        &colour("red"),
        "-f",
        "lavfi",
        "-i",
        &colour("lime"),
        "-f",
        "lavfi",
        "-i",
        &colour("blue"),
        "-filter_complex",
        "[0][1][2]concat=n=3:v=1",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-g",
        "30",
        "-pix_fmt",
        "yuv420p",
        src.to_str().unwrap(),
    ]);
    let k = keyframes(&src).unwrap();
    assert_eq!(k.len(), 3, "{k:?}");
    let brightest = |time: f64| {
        let frame = snaptern_media::extract_keyframe(&src, time, 0).unwrap();
        let pixel = frame.get_pixel(160, 90).0;
        (0..3).max_by_key(|&channel| pixel[channel]).unwrap()
    };
    for (time, channel) in [
        (0.0, 0),
        (0.5, 0),
        (0.97, 0),
        (1.0, 1),
        (1.5, 1),
        (1.97, 1),
        (2.5, 2),
        (2.97, 2),
    ] {
        assert_eq!(brightest(time), channel, "keyframe for {time} s");
    }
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
        preview: false,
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

/// Brightest pixel in the square of half-size `r` around (cx, cy).
fn max_luma(img: &RgbaImage, cx: u32, cy: u32, r: u32) -> u32 {
    let mut best = 0;
    for y in cy.saturating_sub(r)..(cy + r).min(img.height()) {
        for x in cx.saturating_sub(r)..(cx + r).min(img.width()) {
            best = best.max(luma(img, x, y));
        }
    }
    best
}

#[test]
fn clicks_get_ripples_in_output_time() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = black_clip(dir.path(), 3.0);
    let mut p = project_for(&src);
    let info = probe(&src).unwrap();
    let opts = ExportOptions::default();
    p.clicks = vec![
        Click {
            t: 1.2,
            x: 100.0,
            y: 120.0,
        },
        // Inside the cut: never shown.
        Click {
            t: 0.7,
            x: 250.0,
            y: 120.0,
        },
    ];
    // Clicks alone don't force a re-encode while they are hidden.
    assert_eq!(
        export_method(&p, &opts, &info, None),
        ExportMethod::StreamCopy
    );
    p.cursor.click_effect = snaptern_core::video::ClickEffect::Ripple;
    p.add_cut(0.5, 1.0);
    let out = dir.path().join("clicks.mp4");
    export(&p, &opts, &no_overlay, &out, &mut |_| true).unwrap();
    let at = |t: f64| extract_frame(&out, t, 0).unwrap();
    // Source 1.2 is output 0.7; the ripple lasts under half a second.
    let during = at(0.78);
    assert!(max_luma(&during, 100, 120, 20) > 150, "ripple drawn");
    assert!(max_luma(&during, 250, 120, 20) < 40, "cut click dropped");
    assert!(max_luma(&at(0.3), 250, 120, 20) < 40);
    assert!(max_luma(&at(1.6), 100, 120, 20) < 40, "ripple gone");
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
        (
            if snaptern_media::webm_encoder() == "libvpx-vp9" {
                "vp9"
            } else {
                "av1"
            },
            640,
            360
        )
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
        let mut steps = Vec::new();
        export(&p, &opts, &no_overlay, &gif, &mut |f| {
            steps.push(f);
            true
        })
        .unwrap();
        assert!(steps.windows(2).all(|w| w[0] <= w[1]), "{steps:?}");
        let pass1 = steps.iter().filter(|f| **f > 0.0 && **f < 0.4).count();
        assert!(pass1 >= 5, "palette pass reports progress: {steps:?}");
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
fn webm_trim_copies_only_from_keyframes() {
    // The source clip is VP9; builds without libvpx (e.g. Windows ARM64) export AV1 instead.
    if !have_ffmpeg() || snaptern_media::webm_encoder() != "libvpx-vp9" {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src.webm");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=320x240:rate=30",
        "-f",
        "lavfi",
        "-i",
        "sine",
        "-t",
        "4",
        "-c:v",
        "libvpx-vp9",
        "-deadline",
        "realtime",
        "-cpu-used",
        "8",
        "-g",
        "30",
        "-keyint_min",
        "30",
        "-c:a",
        "libopus",
        src.to_str().unwrap(),
    ]);
    let info = probe(&src).unwrap();
    let k = keyframes(&src).unwrap();
    let opts = ExportOptions {
        format: VideoFormat::Webm,
        ..Default::default()
    };
    let mut p = project_for(&src);
    p.set_trim(k[1], 3.5);
    assert_eq!(
        export_method(&p, &opts, &info, Some(&k)),
        ExportMethod::StreamCopy
    );
    let out = dir.path().join("copy.webm");
    export(&p, &opts, &no_overlay, &out, &mut |_| true).unwrap();
    let o = probe(&out).unwrap();
    assert!((o.duration - (3.5 - k[1])).abs() < 0.1, "{}", o.duration);
    p.set_trim(k[1] + 0.5, 3.5);
    assert!(matches!(
        export_method(&p, &opts, &info, Some(&k)),
        ExportMethod::Reencode { .. }
    ));
    // MP4 output from a VP9 source must re-encode.
    assert!(matches!(
        export_method(&p, &ExportOptions::default(), &info, None),
        ExportMethod::Reencode { .. }
    ));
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

/// Timings on a long clip: `SNAPTERN_BENCH_CLIP=/path/10min.mp4 cargo test -p snaptern-media --test media bench -- --ignored --nocapture`
#[test]
#[ignore]
fn bench() {
    let Some(src) = std::env::var_os("SNAPTERN_BENCH_CLIP").map(PathBuf::from) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let time = |label: &str, f: &mut dyn FnMut()| {
        let t = Instant::now();
        f();
        eprintln!("{label:<44} {:>8.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    };
    let mut info = None;
    time("probe", &mut || info = Some(probe(&src).unwrap()));
    let info = info.unwrap();
    eprintln!("  {info:?}");
    time("keyframes", &mut || {
        let k = keyframes(&src).unwrap();
        eprintln!("  {} keyframes", k.len());
    });
    time("extract_frame mid (accurate, 640w)", &mut || {
        extract_frame(&src, info.duration * 0.51, 640).unwrap();
    });
    time("extract_keyframe mid (640w)", &mut || {
        snaptern_media::extract_keyframe(&src, info.duration * 0.51, 640).unwrap();
    });
    time("thumbnails 20 x 64px", &mut || {
        thumbnails(&src, 20, 64).unwrap();
    });
    time("thumbnails 60 x 48px", &mut || {
        thumbnails(&src, 60, 48).unwrap();
    });
    time("FrameReader 300 frames 960w @30", &mut || {
        let n = FrameReader::open(
            &src,
            &FrameReaderOptions {
                start: 100.0,
                fps: 30.0,
                max_width: 960,
                ..Default::default()
            },
        )
        .unwrap()
        .take(300)
        .count();
        assert_eq!(n, 300);
    });
    let mut p = project_for(&src);
    p.set_trim(30.0, info.duration - 30.0);
    time("export plain trim 9 min (stream copy)", &mut || {
        export(
            &p,
            &ExportOptions::default(),
            &no_overlay,
            &dir.path().join("copy.mp4"),
            &mut |_| true,
        )
        .unwrap();
    });
    let mut p = project_for(&src);
    p.set_trim(60.0, 120.0);
    p.add_cut(80.0, 90.0);
    p.markups.push(markup(
        1,
        Rect::new(100.0, 100.0, 400.0, 200.0),
        Some((70.0, 100.0)),
    ));
    let render = renderer(&p);
    eprintln!("  H.264 encoder: {}", snaptern_media::h264_encoder().name);
    time("export 50 s 1080p mp4, 1 cut + markup", &mut || {
        export(
            &p,
            &ExportOptions::default(),
            &render,
            &dir.path().join("re.mp4"),
            &mut |_| true,
        )
        .unwrap();
    });
    let webm = ExportOptions {
        format: VideoFormat::Webm,
        ..Default::default()
    };
    time("export 50 s 1080p webm, 1 cut + markup", &mut || {
        export(&p, &webm, &render, &dir.path().join("re.webm"), &mut |_| {
            true
        })
        .unwrap();
    });
    let mut g = project_for(&src);
    g.set_trim(60.0, 70.0);
    let gif = ExportOptions {
        format: VideoFormat::Gif,
        ..Default::default()
    };
    time("export 10 s gif (960w, 15 fps, hq)", &mut || {
        export(
            &g,
            &gif,
            &no_overlay,
            &dir.path().join("a.gif"),
            &mut |_| true,
        )
        .unwrap();
    });
    eprintln!(
        "  gif size {} KB",
        std::fs::metadata(dir.path().join("a.gif")).unwrap().len() / 1024
    );
}
