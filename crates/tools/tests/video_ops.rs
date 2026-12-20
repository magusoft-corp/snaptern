//! Video operations against short clips generated with ffmpeg's lavfi sources.

use image::RgbaImage;
use snaptern_tools::spec::{AnnotationSpec, OverlaySpec, PointSpec, RectSpec, StyleSpec};
use snaptern_tools::video_ops::{self, EditParams, FrameParams};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn dir() -> &'static Path {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIR.get_or_init(|| tempfile::tempdir().unwrap()).path()
}

fn ffmpeg() -> PathBuf {
    snaptern_media::ffmpeg_path().expect("ffmpeg on PATH")
}

/// `seconds` of `testsrc2` at `size` with a sine tone, H.264/AAC in MP4.
fn generate(name: &str, size: &str, seconds: u32) -> PathBuf {
    let path = dir().join(name);
    let status = Command::new(ffmpeg())
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg(format!("testsrc2=size={size}:rate=30:duration={seconds}"))
        .args(["-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=440:duration={seconds}"))
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-g",
            "30",
            "-c:a",
            "aac",
            "-shortest",
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    path
}

fn clip() -> &'static Path {
    static CLIP: OnceLock<PathBuf> = OnceLock::new();
    CLIP.get_or_init(|| generate("clip.mp4", "640x360", 4))
}

fn edit(input: &Path) -> EditParams {
    EditParams {
        input: input.to_path_buf(),
        start: None,
        end: None,
        cuts: Vec::new(),
        overlays: Vec::new(),
        format: None,
        size: None,
        fps: None,
        mute: false,
        subtitles: false,
        output: None,
        style: Default::default(),
        sound: Default::default(),
    }
}

fn frame_params() -> FrameParams {
    FrameParams {
        input: clip().to_path_buf(),
        time: 0.0,
        max_width: None,
        output: None,
        styled: false,
        style: Default::default(),
    }
}

fn out(name: &str) -> Option<PathBuf> {
    Some(dir().join(name))
}

fn frame_at(path: &Path, t: f64) -> RgbaImage {
    snaptern_media::extract_frame(path, t, 0).unwrap()
}

/// Mean absolute RGB difference inside `[x, y, w, h]`.
fn diff(a: &RgbaImage, b: &RgbaImage, [x, y, w, h]: [u32; 4]) -> f64 {
    let mut sum = 0u64;
    for yy in y..y + h {
        for xx in x..x + w {
            let (p, q) = (a.get_pixel(xx, yy).0, b.get_pixel(xx, yy).0);
            sum += (0..3).map(|c| p[c].abs_diff(q[c]) as u64).sum::<u64>();
        }
    }
    sum as f64 / (w * h * 3) as f64
}

/// Mean absolute difference between horizontally adjacent pixels (detail) in a box.
fn detail(img: &RgbaImage, [x, y, w, h]: [u32; 4]) -> f64 {
    let mut sum = 0u64;
    for yy in y..y + h {
        for xx in x..x + w - 1 {
            let (p, q) = (img.get_pixel(xx, yy).0, img.get_pixel(xx + 1, yy).0);
            sum += (0..3).map(|c| p[c].abs_diff(q[c]) as u64).sum::<u64>();
        }
    }
    sum as f64 / ((w - 1) * h * 3) as f64
}

fn overlay(start: f64, end: f64, annotation: AnnotationSpec) -> OverlaySpec {
    OverlaySpec {
        start,
        end,
        annotation,
    }
}

fn black_box(rect: [f32; 4]) -> AnnotationSpec {
    AnnotationSpec::Redact {
        rect: RectSpec::Xywh(rect),
        padding: 0.0,
        style: StyleSpec::default(),
    }
}

#[test]
fn info_reads_the_clip() {
    let info = video_ops::info(clip()).unwrap();
    assert_eq!((info.width, info.height), (640, 360));
    assert!((info.duration - 4.0).abs() < 0.1, "{}", info.duration);
    assert!((info.fps - 30.0).abs() < 0.01);
    assert!(info.has_audio);
    assert_eq!(info.codec, "h264");
    assert!(video_ops::info(&dir().join("missing.mp4")).is_err());
}

#[test]
fn trim_stream_copies() {
    let mut p = edit(clip());
    p.start = Some(1.0);
    p.end = Some(3.0);
    p.output = out("trim.mp4");
    let r = video_ops::edit(&p).unwrap();
    assert!((r.duration - 2.0).abs() < 0.1, "{}", r.duration);
    assert_eq!((r.width, r.height), (640, 360));
    let info = video_ops::info(&r.path).unwrap();
    assert!(info.has_audio);
    // A plain trim keeps the source frames: the frame at 0.5 s is the source frame at 1.5 s.
    let a = frame_at(&r.path, 0.5);
    let b = frame_at(clip(), 1.5);
    assert!(diff(&a, &b, [0, 0, 640, 360]) < 1.0);
}

#[test]
fn cuts_shorten_the_clip() {
    let mut p = edit(clip());
    p.cuts = vec![[1.0, 2.0], [2.5, 3.0]];
    p.mute = true;
    p.output = out("cuts.mp4");
    let r = video_ops::edit(&p).unwrap();
    assert!((r.duration - 2.5).abs() < 0.1, "{}", r.duration);
    assert!(!video_ops::info(&r.path).unwrap().has_audio);
}

#[test]
fn overlays_show_only_in_their_range() {
    let boxed = [100, 100, 200, 100];
    let blurred = [360, 60, 200, 200];
    let effects = |start: f64, end: f64| {
        vec![
            overlay(start, end, black_box([100.0, 100.0, 200.0, 100.0])),
            overlay(
                start,
                end,
                AnnotationSpec::Blur {
                    rect: RectSpec::Xywh([360.0, 60.0, 200.0, 200.0]),
                    radius: Some(24.0),
                    padding: 0.0,
                },
            ),
            overlay(
                start,
                end,
                AnnotationSpec::Arrow {
                    from: PointSpec::Xy([40.0, 330.0]),
                    to: PointSpec::Xy([90.0, 220.0]),
                    curve: 0.0,
                    double_headed: false,
                    style: StyleSpec {
                        width: Some(10.0),
                        ..Default::default()
                    },
                },
            ),
        ]
    };
    let mut with = edit(clip());
    with.overlays = effects(1.0, 2.0);
    with.output = out("overlay-on.mp4");
    let with = video_ops::edit(&with).unwrap();
    assert!(with.warnings.is_empty(), "{:?}", with.warnings);
    assert!((with.duration - 4.0).abs() < 0.1);
    // Same pipeline (effects pass + re-encode), overlays at a time we don't look at.
    let mut without = edit(clip());
    without.overlays = effects(3.6, 3.9);
    without.output = out("overlay-off.mp4");
    let without = video_ops::edit(&without).unwrap();

    let (a, b) = (frame_at(&with.path, 1.5), frame_at(&without.path, 1.5));
    assert!(diff(&a, &b, boxed) > 40.0, "box missing");
    let px = a.get_pixel(200, 150).0;
    assert!(
        px[0] < 30 && px[1] < 30 && px[2] < 30,
        "box not black: {px:?}"
    );
    assert!(
        detail(&a, blurred) < detail(&b, blurred) * 0.5,
        "blur missing: {} vs {}",
        detail(&a, blurred),
        detail(&b, blurred)
    );
    assert!(diff(&a, &b, [58, 268, 14, 14]) > 30.0, "arrow missing");

    let (a, b) = (frame_at(&with.path, 0.5), frame_at(&without.path, 0.5));
    assert!(diff(&a, &b, [0, 0, 640, 360]) < 3.0);
    let (a, b) = (frame_at(&with.path, 2.5), frame_at(&without.path, 2.5));
    assert!(diff(&a, &b, [0, 0, 640, 360]) < 3.0);
}

#[test]
fn overlays_follow_trim_and_cuts() {
    // Box shown 2.0–2.4 s in the source; after trimming 0.5 s and cutting 1.0–1.5 s it shows
    // at 1.0–1.4 s of the output.
    let mut p = edit(clip());
    p.start = Some(0.5);
    p.cuts = vec![[1.0, 1.5]];
    p.overlays = vec![
        overlay(2.0, 2.4, black_box([10.0, 10.0, 100.0, 100.0])),
        overlay(
            2.0,
            2.4,
            AnnotationSpec::Pixelate {
                rect: RectSpec::Xywh([300.0, 100.0, 200.0, 150.0]),
                block: Some(20.0),
                padding: 0.0,
            },
        ),
    ];
    p.output = out("overlay-cut.mp4");
    let r = video_ops::edit(&p).unwrap();
    assert!((r.duration - 3.0).abs() < 0.1, "{}", r.duration);
    let inside = frame_at(&r.path, 1.2);
    let px = inside.get_pixel(60, 60).0;
    assert!(
        px[0] < 30 && px[1] < 30 && px[2] < 30,
        "box missing: {px:?}"
    );
    let source = frame_at(clip(), 2.2);
    assert!(detail(&inside, [300, 100, 200, 150]) < detail(&source, [300, 100, 200, 150]));
    let before = frame_at(&r.path, 0.2);
    assert!(before.get_pixel(60, 60).0[..3].iter().any(|&c| c > 60));
}

#[test]
fn gif_export() {
    let mut p = edit(clip());
    p.end = Some(2.0);
    p.fps = Some(10);
    p.overlays = vec![overlay(0.0, 1.0, black_box([10.0, 10.0, 50.0, 50.0]))];
    p.output = out("clip.gif");
    let r = video_ops::edit(&p).unwrap();
    let info = video_ops::info(&r.path).unwrap();
    assert_eq!(info.codec, "gif");
    assert_eq!((info.width, info.height), (640, 360));
    assert!((info.duration - 2.0).abs() < 0.2, "{}", info.duration);
}

#[test]
fn webm_export() {
    if !snaptern_media::encoders::has_encoder(snaptern_media::webm_encoder()) {
        eprintln!("skipped: no WebM encoder in this ffmpeg");
        return;
    }
    let mut p = edit(clip());
    p.format = Some("webm".into());
    p.end = Some(1.5);
    p.output = out("clip-webm");
    let r = video_ops::edit(&p).unwrap();
    let info = video_ops::info(&r.path).unwrap();
    assert!(
        ["vp9", "av1"].contains(&info.codec.as_str()),
        "{}",
        info.codec
    );
    assert!((info.duration - 1.5).abs() < 0.15, "{}", info.duration);
}

#[test]
fn size_downscales() {
    let big = generate("big.mp4", "1280x720", 1);
    let mut p = edit(&big);
    p.size = Some("480".into());
    p.output = out("small.mp4");
    let r = video_ops::edit(&p).unwrap();
    assert_eq!((r.width, r.height), (854, 480));
    // Never upscales.
    let mut p = edit(clip());
    p.size = Some("720".into());
    p.end = Some(1.0);
    p.output = out("not-upscaled.mp4");
    let r = video_ops::edit(&p).unwrap();
    assert_eq!((r.width, r.height), (640, 360));
    assert!(
        video_ops::edit(&EditParams {
            size: Some("999".into()),
            ..edit(clip())
        })
        .is_err()
    );
}

#[test]
fn bad_ranges_fail() {
    let mut p = edit(clip());
    p.start = Some(3.0);
    p.end = Some(2.0);
    assert!(video_ops::edit(&p).is_err());
    let mut p = edit(clip());
    p.cuts = vec![[0.0, 4.0]];
    assert!(video_ops::edit(&p).is_err());
    let mut p = edit(clip());
    p.overlays = vec![overlay(2.0, 1.0, black_box([0.0, 0.0, 10.0, 10.0]))];
    assert!(video_ops::edit(&p).is_err());
}

#[test]
fn frame_extraction() {
    let r = video_ops::frame(&FrameParams {
        input: clip().to_path_buf(),
        time: 1.0,
        max_width: None,
        output: out("frame.png"),
        ..frame_params()
    })
    .unwrap();
    assert_eq!((r.width, r.height), (640, 360));
    let img = image::open(&r.path).unwrap().to_rgba8();
    assert!(diff(&img, &frame_at(clip(), 1.0), [0, 0, 640, 360]) < 1.0);

    let r = video_ops::frame(&FrameParams {
        input: clip().to_path_buf(),
        time: 2.0,
        max_width: Some(320),
        output: out("thumb.jpg"),
        ..frame_params()
    })
    .unwrap();
    assert_eq!((r.width, r.height), (320, 180));
    assert_eq!(
        image::ImageFormat::from_path(&r.path).unwrap(),
        image::ImageFormat::Jpeg
    );
    assert_eq!(image::image_dimensions(&r.path).unwrap(), (320, 180));
}

/// Records the X11 screen for 3 s. Needs a graphical session:
/// `xvfb-run -a cargo test -p snaptern-tools --test video_ops -- --ignored record`.
#[test]
#[ignore]
fn record_screen() {
    let r = video_ops::record(&video_ops::RecordParams {
        target: "screen".into(),
        duration: 3.0,
        output: out("recording.mp4"),
        ..Default::default()
    })
    .unwrap();
    eprintln!("{r:?}");
    assert!((r.duration - 3.0).abs() < 0.5, "{}", r.duration);
    assert!(r.width > 0 && r.height > 0);
    assert_eq!(video_ops::info(&r.path).unwrap().codec, "h264");
}

/// Writes a demo into `$SNAPTERN_DEMO_DIR` (default `/tmp/snaptern-video-demo`).
#[test]
#[ignore]
fn demo() {
    let dir = std::env::var_os("SNAPTERN_DEMO_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/snaptern-video-demo"));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("source.mp4");
    let status = Command::new(ffmpeg())
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg("testsrc2=size=1280x720:rate=30:duration=6")
        .args(["-f", "lavfi", "-i", "sine=frequency=330:duration=6"])
        .args([
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());
    let overlays: Vec<OverlaySpec> = serde_json::from_value(serde_json::json!([
        { "start": 1.0, "end": 5.0, "type": "arrow", "from": [200, 600], "to": [520, 330],
          "curve": 0.2 },
        { "start": 1.0, "end": 5.0, "type": "text", "at": [80, 640], "text": "Look here",
          "bold": true, "background": "#111827", "color": "#FFFFFF" },
        { "start": 2.0, "end": 6.0, "type": "blur", "rect": [800, 80, 380, 220] },
        { "start": 3.0, "end": 6.0, "type": "rect", "rect": [560, 300, 220, 130], "radius": 10 },
        { "start": 3.5, "end": 6.0, "type": "step", "at": [790, 290] },
        { "start": 4.5, "end": 6.0, "type": "spotlight", "rect": [540, 280, 260, 170] },
        { "start": 4.5, "end": 6.0, "type": "magnify", "source": [100, 20], "at": [1100, 560],
          "radius": 110, "zoom": 2.5 }
    ]))
    .unwrap();
    for (name, format) in [("demo.mp4", None), ("demo.gif", Some("gif"))] {
        let r = video_ops::edit(&EditParams {
            overlays: overlays.clone(),
            format: format.map(String::from),
            output: Some(dir.join(name)),
            ..edit(&source)
        })
        .unwrap();
        eprintln!("{r:?}");
    }
    for t in [0.5, 1.5, 2.5, 4.0, 5.0] {
        for name in ["demo.mp4", "demo.gif"] {
            video_ops::frame(&FrameParams {
                input: dir.join(name),
                time: t,
                max_width: Some(960),
                output: Some(dir.join(format!("{name}-{t}.png"))),
                ..frame_params()
            })
            .unwrap();
        }
    }
}

// ----- styling (crop, backdrop, zoom, cursor) ---------------------------------------------

use snaptern_core::cursor::{CURSOR_TRACK_VERSION, CursorSample, CursorTrack, cursor_track_path};
use snaptern_core::video::{CursorMode, VideoProject, ZoomTarget};
use snaptern_tools::spec::{
    BackdropSpec, CursorSpec, MusicSpec, NoteSpec, SoundSpec, VideoStyleSpec, ZoomSpec,
};

/// A 640×360 cursor track (editable cursor) moving across the frame with a click at 1 s.
fn track(cursor_in_video: bool) -> CursorTrack {
    let samples = (0..240)
        .map(|i| {
            let t = i as f64 / 60.0;
            CursorSample {
                t,
                x: 100.0 + 100.0 * t as f32,
                y: 80.0 + 40.0 * t as f32,
                buttons: u8::from((1.0..1.1).contains(&t)),
                shape: 0,
            }
        })
        .collect();
    CursorTrack {
        version: CURSOR_TRACK_VERSION,
        width: 640,
        height: 360,
        samples,
        cursor_in_video,
    }
}

/// A 4 s clip with an editable-cursor track next to it (`recording.cursor.json`).
fn recording() -> &'static Path {
    static REC: OnceLock<PathBuf> = OnceLock::new();
    REC.get_or_init(|| {
        let path = generate("recording.mp4", "640x360", 4);
        track(false).save(&cursor_track_path(&path)).unwrap();
        path
    })
}

fn project() -> VideoProject {
    VideoProject::new("rec.mp4".into(), 4.0, 640, 360)
}

#[test]
fn style_spec_resolves_into_the_project() {
    let style = VideoStyleSpec {
        crop: Some([0.0, 0.0, 600.0, 340.0]),
        backdrop: Some(BackdropSpec {
            preset: Some("ocean".into()),
            padding: Some(20.0),
            inset: Some(4.0),
            ..BackdropSpec::default()
        }),
        zooms: vec![ZoomSpec {
            start: 3.3,
            end: 3.9,
            scale: Some(3.0),
            x: Some(0.25),
            y: Some(0.75),
            instant: false,
        }],
        auto_zoom: true,
        cursor: Some(CursorSpec {
            size: Some(1.5),
            click: Some("ripple".into()),
            ..CursorSpec::default()
        }),
        motion_blur: Some(0.8),
        zoom_scope: Some("frame".into()),
        speed: vec![[3.0, 4.0, 2.0]],
        camera: None,
        keystrokes: None,
        captions: false,
        caption_rules: Some("bbc".into()),
        notes: vec![NoteSpec {
            start: 1.0,
            end: 2.5,
            text: " Click Export ".into(),
        }],
        notes_position: Some("bottom".into()),
    };
    let mut p = project();
    let mut warnings = Vec::new();
    video_ops::apply_style(&mut p, &style, Some(&track(false)), &mut warnings).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(p.is_styled());
    assert!(p.backdrop.enabled && p.backdrop.inset == 4.0);
    assert_eq!(p.composed_size(None), (648, 388));
    assert_eq!(p.cursor.mode, CursorMode::Styled);
    assert_eq!(p.cursor.size, 1.5);
    assert_eq!(p.motion.blur, 0.8);
    assert_eq!(p.motion.scope, snaptern_core::video::ZoomScope::Frame);
    assert_eq!(p.speeds.len(), 1);
    // The manual zoom plus one auto zoom around the click at 1 s; ids are unique.
    assert_eq!(p.zooms.len(), 2, "{:?}", p.zooms);
    assert_eq!(p.zooms[0].target, ZoomTarget::Cursor);
    assert!((p.zooms[0].start - 0.7).abs() < 1e-9);
    assert_eq!(p.zooms[1].target, ZoomTarget::Point { x: 0.25, y: 0.75 });
    assert_ne!(p.zooms[0].id, p.zooms[1].id);
    // Notes are captions of their own kind; line rules and placement are kept.
    assert_eq!(p.captions.len(), 1);
    let note = &p.captions[0];
    assert_eq!(note.kind, snaptern_core::video::CaptionKind::Note);
    assert_eq!(
        (note.start, note.end, note.text.as_str()),
        (1.0, 2.5, "Click Export")
    );
    assert!(p.caption_style.enabled);
    assert_eq!(
        p.caption_style.preset,
        snaptern_core::subtitles::SubtitlePreset::Bbc
    );
    assert_eq!(
        p.caption_style.notes,
        snaptern_core::video::NotePlacement::Bottom
    );

    // Baked-in cursors cannot be restyled; a missing track disables auto zoom.
    let mut p = project();
    let mut warnings = Vec::new();
    let cursor = VideoStyleSpec {
        cursor: Some(CursorSpec::default()),
        auto_zoom: true,
        ..VideoStyleSpec::default()
    };
    video_ops::apply_style(&mut p, &cursor, Some(&track(true)), &mut warnings).unwrap();
    assert_eq!(p.cursor.mode, CursorMode::Recorded);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let mut warnings = Vec::new();
    video_ops::apply_style(&mut project(), &cursor, None, &mut warnings).unwrap();
    assert_eq!(warnings.len(), 2, "{warnings:?}");

    let bad = |style: VideoStyleSpec| {
        video_ops::apply_style(&mut project(), &style, None, &mut Vec::new()).is_err()
    };
    let zoom = |start, end, x| ZoomSpec {
        start,
        end,
        scale: None,
        x,
        y: None,
        instant: false,
    };
    assert!(bad(VideoStyleSpec {
        zooms: vec![zoom(1.0, 2.0, Some(0.5))],
        ..Default::default()
    }));
    assert!(bad(VideoStyleSpec {
        zooms: vec![zoom(1.0, 2.0, None), zoom(1.5, 3.0, None)],
        ..Default::default()
    }));
    assert!(bad(VideoStyleSpec {
        crop: Some([700.0, 0.0, 10.0, 10.0]),
        ..Default::default()
    }));
    assert!(bad(VideoStyleSpec {
        speed: vec![[1.0, 2.0, 40.0]],
        ..Default::default()
    }));
    assert!(bad(VideoStyleSpec {
        zoom_scope: Some("card".into()),
        ..Default::default()
    }));
}

/// Exports through the compositor.
/// Click effects reach the export when the pointer stays as recorded (no other styling).
#[test]
fn click_effects_with_the_recorded_cursor() {
    let export = |click: &str, name: &str| {
        video_ops::edit(&EditParams {
            end: Some(2.0),
            output: out(name),
            style: VideoStyleSpec {
                cursor: Some(CursorSpec {
                    mode: Some("recorded".into()),
                    click: Some(click.into()),
                    click_color: Some("#FF0000FF".into()),
                    ..CursorSpec::default()
                }),
                ..VideoStyleSpec::default()
            },
            ..edit(recording())
        })
        .unwrap()
    };
    let ring = export("ring", "click-ring.mp4");
    let none = export("none", "click-none.mp4");
    assert!(ring.warnings.is_empty(), "{:?}", ring.warnings);
    // The click is at 1 s at (200, 120).
    let area = [150, 70, 100, 100];
    let during = diff(
        &frame_at(&ring.path, 1.15),
        &frame_at(&none.path, 1.15),
        area,
    );
    let before = diff(&frame_at(&ring.path, 0.5), &frame_at(&none.path, 0.5), area);
    assert!(
        during > before + 2.0,
        "no click effect: {during} vs {before}"
    );
}

#[test]
fn edit_with_backdrop_and_auto_zoom() {
    let r = video_ops::edit(&EditParams {
        end: Some(3.0),
        output: out("styled.mp4"),
        style: VideoStyleSpec {
            backdrop: Some(BackdropSpec {
                colors: Some(vec!["#FF0000".into()]),
                padding: Some(40.0),
                shadow: Some(false),
                ..BackdropSpec::default()
            }),
            auto_zoom: true,
            cursor: Some(CursorSpec::default()),
            ..VideoStyleSpec::default()
        },
        ..edit(recording())
    })
    .unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert_eq!((r.width, r.height), (720, 440));
    assert!((r.duration - 3.0).abs() < 0.1, "{}", r.duration);
    // At rest the padding shows the solid red background.
    let first = frame_at(&r.path, 0.1);
    let p = first.get_pixel(10, 10).0;
    assert!(p[0] > 200 && p[1] < 60 && p[2] < 60, "{p:?}");
    // Zoomed in around the click only the video zooms: the background stays.
    let zoomed = frame_at(&r.path, 1.8);
    let z = zoomed.get_pixel(10, 10).0;
    assert!(z[0] > 200 && z[1] < 60 && z[2] < 60, "{z:?}");

    // Zooming the whole frame makes the card cover the background.
    let whole = video_ops::edit(&EditParams {
        end: Some(2.0),
        output: out("styled-frame.mp4"),
        style: VideoStyleSpec {
            backdrop: Some(BackdropSpec {
                colors: Some(vec!["#FF0000".into()]),
                padding: Some(40.0),
                shadow: Some(false),
                ..BackdropSpec::default()
            }),
            auto_zoom: true,
            cursor: Some(CursorSpec::default()),
            zoom_scope: Some("frame".into()),
            ..VideoStyleSpec::default()
        },
        ..edit(recording())
    })
    .unwrap();
    let zoomed = frame_at(&whole.path, 1.8);
    assert_ne!(zoomed.get_pixel(10, 10).0, p);

    let gif = video_ops::edit(&EditParams {
        end: Some(1.0),
        format: Some("gif".into()),
        output: out("styled.gif"),
        style: VideoStyleSpec {
            zooms: vec![ZoomSpec {
                start: 0.0,
                end: 1.0,
                scale: Some(2.0),
                x: Some(0.5),
                y: Some(0.5),
                instant: true,
            }],
            ..VideoStyleSpec::default()
        },
        ..edit(recording())
    })
    .unwrap();
    assert_eq!((gif.width, gif.height), (640, 360));
}

#[test]
fn styled_frame_uses_the_style() {
    let r = video_ops::frame(&FrameParams {
        input: recording().to_path_buf(),
        time: 0.5,
        output: out("styled-frame.png"),
        style: VideoStyleSpec {
            backdrop: Some(BackdropSpec {
                padding: Some(30.0),
                ..BackdropSpec::default()
            }),
            ..VideoStyleSpec::default()
        },
        ..frame_params()
    })
    .unwrap();
    assert_eq!((r.width, r.height), (700, 420));
}

/// A webcam video next to the recording is drawn as a bubble by default and can be left out.
#[test]
fn camera_bubble_from_the_camera_video() {
    let source = generate("withcam.mp4", "640x360", 2);
    // A solid red "webcam" next to it.
    let camera = snaptern_core::video::camera_path(&source);
    let status = Command::new(ffmpeg())
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg("color=c=red:size=320x240:rate=30:duration=2")
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&camera)
        .status()
        .unwrap();
    assert!(status.success());
    let r = video_ops::edit(&EditParams {
        end: Some(1.0),
        output: out("withcam-out.mp4"),
        ..edit(&source)
    })
    .unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let f = frame_at(&r.path, 0.5);
    let o = snaptern_core::video::CameraOverlay::default();
    let rect = snaptern_render::camera_rect(&o, f.width(), f.height());
    let c = f
        .get_pixel(
            (rect.x + rect.width / 2.0) as u32,
            (rect.y + rect.height / 2.0) as u32,
        )
        .0;
    assert!(
        c[0] > 200 && c[1] < 60 && c[2] < 60,
        "bubble shows the camera: {c:?}"
    );

    let plain = video_ops::edit(&EditParams {
        end: Some(1.0),
        output: out("withcam-plain.mp4"),
        style: VideoStyleSpec {
            camera: Some(snaptern_tools::spec::CameraSpec {
                enabled: Some(false),
                ..Default::default()
            }),
            ..VideoStyleSpec::default()
        },
        ..edit(&source)
    })
    .unwrap();
    let f = frame_at(&plain.path, 0.5);
    let c = f
        .get_pixel(
            (rect.x + rect.width / 2.0) as u32,
            (rect.y + rect.height / 2.0) as u32,
        )
        .0;
    assert!(!(c[0] > 200 && c[1] < 60 && c[2] < 60), "no bubble: {c:?}");

    let placed = video_ops::edit(&EditParams {
        end: Some(1.0),
        output: out("withcam-placed.mp4"),
        style: VideoStyleSpec {
            camera: Some(snaptern_tools::spec::CameraSpec {
                shape: Some("squircle".into()),
                aspect: Some(2.0),
                position: Some([0.3, 0.25]),
                ..Default::default()
            }),
            ..VideoStyleSpec::default()
        },
        ..edit(&source)
    })
    .unwrap();
    let f = frame_at(&placed.path, 0.5);
    let red = |x: f32, y: f32| {
        let c = f.get_pixel(x as u32, y as u32).0;
        c[0] > 200 && c[1] < 60 && c[2] < 60
    };
    let moved = snaptern_render::camera_rect(
        &snaptern_core::video::CameraOverlay {
            aspect: 2.0,
            center: Some([0.3, 0.25]),
            ..o
        },
        f.width(),
        f.height(),
    );
    let (cx, cy) = (moved.x + moved.width / 2.0, moved.y + moved.height / 2.0);
    assert!(moved.width > 1.9 * moved.height);
    assert!(red(cx, cy), "the bubble moved");
    assert!(!red(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0));
    assert!(red(moved.x + moved.width - 6.0, cy), "wide bubble");
    assert!(!red(cx, moved.y - 6.0) && !red(cx, moved.y + moved.height + 6.0));
}

/// Shortcuts recorded next to the video show as a label at the bottom while they're fresh.
#[test]
fn keystroke_labels_from_the_keys_file() {
    let source = generate("withkeys.mp4", "640x360", 2);
    snaptern_core::keys::KeyTrack {
        version: 1,
        strokes: vec![snaptern_core::keys::KeyStroke {
            t: 0.5,
            keys: "Ctrl+S".into(),
        }],
    }
    .save(&snaptern_core::keys::keys_path(&source))
    .unwrap();
    let r = video_ops::edit(&EditParams {
        end: Some(2.0),
        output: out("withkeys-out.mp4"),
        ..edit(&source)
    })
    .unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let before = frame_at(&r.path, 0.2);
    let during = frame_at(&r.path, 0.9);
    let after = frame_at(&r.path, 1.9);
    let (w, h) = (during.width(), during.height());
    let strip = [w / 2 - 60, h - 70, 120, 50];
    let base = generate("withkeys-plain.mp4", "640x360", 2);
    let plain = frame_at(&base, 0.9);
    assert!(
        diff(&during, &plain, strip) > 20.0,
        "label drawn while fresh"
    );
    assert!(
        diff(&before, &frame_at(&base, 0.2), strip) < 8.0,
        "nothing before"
    );
    assert!(
        diff(&after, &frame_at(&base, 1.9), strip) < 8.0,
        "gone afterwards"
    );
}

#[test]
fn sound_spec_adds_music_with_its_licence() {
    let Some(ffmpeg) = snaptern_media::ffmpeg_path() else {
        eprintln!("skipped: ffmpeg not found");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("pad.wav");
    let ok = Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("sine=frequency=220:sample_rate=48000:duration=3")
        .arg(&music)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let saved = snaptern_core::soundtrack::TrackLicence {
        kind: snaptern_core::soundtrack::LicenceKind::CcBy,
        version: "4.0".into(),
        title: "Pad".into(),
        artist: "Tester".into(),
        ..Default::default()
    };
    saved.save_beside(&music).unwrap();
    let sound = SoundSpec {
        music: vec![MusicSpec {
            path: music.clone(),
            start: Some(1.0),
            volume_db: Some(-14.0),
            looped: Some(false),
            ..MusicSpec::default()
        }],
        ducking_db: Some(9.0),
        loudness: Some(-14.0),
        ..SoundSpec::default()
    };
    let mut p = project();
    let mut warnings = Vec::new();
    video_ops::apply_sound(&mut p, &sound, false, &mut warnings).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let s = &p.soundtrack;
    assert!(s.is_active() && s.ducking && s.ducking_db == 9.0);
    assert_eq!(s.loudness, Some(-14.0));
    let clip = &s.music[0];
    assert_eq!((clip.start, clip.gain_db, clip.looped), (1.0, -14.0, false));
    assert!((clip.duration - 3.0).abs() < 0.1, "{}", clip.duration);
    assert_eq!(clip.licence, saved, "the saved licence is used");
    assert!(s.credits().contains("Pad"), "{}", s.credits());

    // An explicit licence wins; unknown codes and missing files are errors.
    let mut p = project();
    let mut nc = sound.clone();
    nc.music[0].licence = Some("by-nc".into());
    video_ops::apply_sound(&mut p, &nc, false, &mut warnings).unwrap();
    assert!(p.soundtrack.warnings()[0].contains("non-commercial"));
    let mut bad = sound.clone();
    bad.music[0].licence = Some("whatever".into());
    assert!(video_ops::apply_sound(&mut project(), &bad, false, &mut warnings).is_err());
    let mut missing = sound;
    missing.music[0].path = dir.path().join("none.mp3");
    assert!(video_ops::apply_sound(&mut project(), &missing, false, &mut warnings).is_err());
}
