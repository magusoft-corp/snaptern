use std::path::{Path, PathBuf};
use std::process::Command;

use image::RgbaImage;
use snaptern_core::motion::CameraTrack;
use snaptern_core::settings::{ImageFormat, Settings};
use snaptern_core::video::{ExportOptions, VideoFormat, VideoProject, ZoomSegment, ZoomTarget};
use snaptern_core::{Annotation, Color, Document, Rect, Shape, TimeRange};
use snaptern_media::image_codec::{can_encode, decode_image, encode_image};
use snaptern_media::{FrameReader, FrameReaderOptions, MediaInfo};
use snaptern_render::{ComposeSpec, Compositor, FrameState, Images};

use crate::input::{K4, digest, hash, ink, screenshot};
use crate::resources::{ffmpeg_missing, scratch_dir};
use crate::runner::{BenchDef, Runner};

pub const GROUP: &str = "media";

pub const BENCHES: &[BenchDef] = &[
    BenchDef {
        name: "media/probe",
        group: GROUP,
        about: "snaptern_media::probe of the 30 s 1920x1080 60 fps H.264 + AAC clip (what opening a video in the editor runs first)",
        run: probe,
    },
    BenchDef {
        name: "media/keyframes",
        group: GROUP,
        about: "snaptern_media::keyframes of the 30 s clip (2 s GOP, demux only), as the timeline loads them",
        run: keyframes,
    },
    BenchDef {
        name: "media/scrub/extract-frame",
        group: GROUP,
        about: "extract_frame(clip, t, 1280) at pseudo-random times of the 30 s clip: one accurate-seek ffmpeg process per scrub frame",
        run: |r| scrub(r, false),
    },
    BenchDef {
        name: "media/scrub/extract-keyframe",
        group: GROUP,
        about: "extract_keyframe(clip, t, 1280) at pseudo-random times of the 30 s clip: one keyframe-seek ffmpeg process per fast scrub frame",
        run: |r| scrub(r, true),
    },
    BenchDef {
        name: "media/thumbnails/12",
        group: GROUP,
        about: "thumbnails(clip, 12, 112) of the 30 s clip, the timeline filmstrip of crates/app/src/video.rs",
        run: thumbnails,
    },
    BenchDef {
        name: "media/frame-reader/300",
        group: GROUP,
        about: "FrameReader of the first 5 s of the 30 s clip at the app's playback options (60 fps, fit 1280x800): 300 decoded RGBA frames",
        run: frame_reader,
    },
    BenchDef {
        name: "media/export/mp4",
        group: GROUP,
        about: "export of the 10 s clip to MP4 with ExportOptions::default() and no markups, which the app stream-copies",
        run: |r| export(r, VideoFormat::Mp4, false),
    },
    BenchDef {
        name: "media/export/mp4-markup",
        group: GROUP,
        about: "export of the 10 s clip to MP4 with one rect and one arrow markup, burned in through render_overlay as the app does (re-encode with h264_encoder())",
        run: |r| export(r, VideoFormat::Mp4, true),
    },
    BenchDef {
        name: "media/export/webm",
        group: GROUP,
        about: "export of the 10 s clip to WebM with ExportOptions::default() (VP9 re-encode)",
        run: |r| export(r, VideoFormat::Webm, false),
    },
    BenchDef {
        name: "media/export/gif",
        group: GROUP,
        about: "export of the 10 s clip to GIF with ExportOptions::default() (high quality palettegen/paletteuse, scaled to 960 wide)",
        run: |r| export(r, VideoFormat::Gif, false),
    },
    BenchDef {
        name: "media/export-composed/mp4",
        group: GROUP,
        about: "Replica of crates/app/src/video/style.rs:951 export_styled (no camera, captions, keystrokes or cursor track) of the 10 s clip: default backdrop, one 3 s zoom, one markup, composed on the CPU and piped to ffmpeg",
        run: export_composed,
    },
    BenchDef {
        name: "media/compose-frames/600",
        group: GROUP,
        about: "Compositor::frame_into for the 600 output frames of media/export-composed/mp4 (backdrop, one 3 s zoom with motion blur) from one decoded-size frame, without ffmpeg",
        run: compose_frames,
    },
    BenchDef {
        name: "media/image-encode/avif/4k",
        group: GROUP,
        about: "encode_image of a 3840x2160 screenshot as AVIF at Settings::default().quality_for(Avif)",
        run: |r| image_encode(r, ImageFormat::Avif),
    },
    BenchDef {
        name: "media/image-encode/jxl/4k",
        group: GROUP,
        about: "encode_image of a 3840x2160 screenshot as JPEG XL at Settings::default().quality_for(Jxl) (libjxl on macOS, as the app links it)",
        run: |r| image_encode(r, ImageFormat::Jxl),
    },
    BenchDef {
        name: "media/image-encode/heic/4k",
        group: GROUP,
        about: "encode_image of a 3840x2160 screenshot as HEIC at Settings::default().quality_for(Heic)",
        run: |r| image_encode(r, ImageFormat::Heic),
    },
    BenchDef {
        name: "media/image-decode/avif/4k",
        group: GROUP,
        about: "decode_image of the 3840x2160 AVIF that media/image-encode/avif/4k writes",
        run: |r| image_decode(r, ImageFormat::Avif),
    },
    BenchDef {
        name: "media/image-decode/jxl/4k",
        group: GROUP,
        about: "decode_image of the 3840x2160 JPEG XL that media/image-encode/jxl/4k writes",
        run: |r| image_decode(r, ImageFormat::Jxl),
    },
    BenchDef {
        name: "media/image-decode/heic/4k",
        group: GROUP,
        about: "decode_image of the 3840x2160 HEIC that media/image-encode/heic/4k writes",
        run: |r| image_decode(r, ImageFormat::Heic),
    },
];

const LONG: u32 = 30;
const SHORT: u32 = 10;

/// Generates the clips in the parent, because a child's child RSS is a lifetime high-water
/// mark and would otherwise report the libx264 fixture encode instead of the benchmark.
pub fn prepare(ffmpeg: &Path) -> Result<(), String> {
    clip_with(ffmpeg, LONG)?;
    clip_with(ffmpeg, SHORT).map(drop)
}

/// The test clip of `seconds`, generated once into the scratch dir and reused after.
fn clip(seconds: u32) -> Result<PathBuf, String> {
    let ffmpeg = snaptern_media::ffmpeg_path().ok_or("ffmpeg not found")?;
    clip_with(&ffmpeg, seconds)
}

fn clip_with(ffmpeg: &Path, seconds: u32) -> Result<PathBuf, String> {
    let path = scratch_dir().join(format!("clip-{seconds}s-1080p60.mp4"));
    if path.is_file() {
        return Ok(path);
    }
    let partial = path.with_extension(format!("{}.mp4", std::process::id()));
    let t = seconds.to_string();
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=60"])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"])
        .args(["-t", &t, "-c:v", "libx264", "-preset", "veryfast"])
        .args(["-g", "120", "-keyint_min", "120", "-sc_threshold", "0"])
        .args(["-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "128k"])
        .arg(&partial)
        .output()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&partial);
        return Err(format!(
            "generating the clip failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    std::fs::rename(&partial, &path).map_err(|e| e.to_string())?;
    Ok(path)
}

/// The clip, or the reason the benchmark skips.
fn input(r: &mut Runner, seconds: u32) -> Option<PathBuf> {
    if let Some(reason) = ffmpeg_missing() {
        r.skip(reason);
        return None;
    }
    match clip(seconds) {
        Ok(p) => Some(p),
        Err(e) => {
            r.skip(e);
            None
        }
    }
}

fn assert_clip(info: &MediaInfo, seconds: u32) {
    assert_eq!((info.width, info.height), (1920, 1080), "clip size");
    assert!(
        (info.duration - f64::from(seconds)).abs() <= 0.1,
        "duration {} is not {seconds} s",
        info.duration
    );
    assert!((info.fps - 60.0).abs() < 0.5, "fps {}", info.fps);
    assert!(info.has_audio, "the clip has an AAC track");
}

fn probe(r: &mut Runner) {
    let Some(path) = input(r, LONG) else { return };
    r.work("1 probe of a 30 s 1080p60 clip");
    r.measure(2, 40, |_| {
        let info = snaptern_media::probe(&path).expect("probed");
        assert_clip(&info, LONG);
        hash(info.duration.to_bits()) | 1
    });
}

fn keyframes(r: &mut Runner) {
    let Some(path) = input(r, LONG) else { return };
    r.work("15 keyframes of a 30 s clip");
    r.measure(1, 20, |_| {
        let keys = snaptern_media::keyframes(&path).expect("keyframes");
        assert_eq!(keys.len(), 15, "a 2 s GOP over 30 s");
        assert!(
            keys[0].abs() < 0.05 && (keys[1] - 2.0).abs() < 0.05,
            "{keys:?}"
        );
        hash(keys.iter().map(|k| k.to_bits()).fold(1, |a, b| hash(a ^ b))) | 1
    });
}

/// Pseudo-random scrub positions inside the 30 s clip.
fn scrub_time(i: usize) -> f64 {
    (hash(i as u64 + 4242) % 29_000) as f64 / 1000.0 + 0.25
}

fn scrub(r: &mut Runner, keyframe: bool) {
    let Some(path) = input(r, LONG) else { return };
    r.work("1 frame decoded and scaled to 1280x720");
    r.measure(2, 30, |i| {
        let t = scrub_time(i);
        let frame = if keyframe {
            snaptern_media::extract_keyframe(&path, t, 1280)
        } else {
            snaptern_media::extract_frame(&path, t, 1280)
        }
        .expect("frame");
        assert_eq!(frame.dimensions(), (1280, 720));
        digest(&frame)
    });
}

fn thumbnails(r: &mut Runner) {
    let Some(path) = input(r, LONG) else { return };
    r.work("12 thumbnails 199x112");
    r.measure(1, 5, |_| {
        let thumbs = snaptern_media::thumbnails(&path, 12, 112).expect("thumbnails");
        assert_eq!(thumbs.len(), 12);
        assert!(thumbs.iter().all(|t| t.height() == 112 && t.width() >= 198));
        thumbs.iter().fold(1, |a, t| hash(a ^ digest(t))) | 1
    });
}

fn frame_reader(r: &mut Runner) {
    let Some(path) = input(r, LONG) else { return };
    let options = FrameReaderOptions {
        start: 0.0,
        end: Some(5.0),
        fps: 60.0,
        max_width: 1280,
        max_height: 800,
        preview: false,
    };
    r.work("300 frames 1280x720");
    r.measure(1, 3, |_| {
        let mut reader = FrameReader::open(&path, &options).expect("opened");
        let mut sum = 1;
        let mut count = 0usize;
        for (t, frame) in reader.by_ref() {
            assert_eq!(frame.dimensions(), (1280, 720));
            if count.is_multiple_of(30) {
                sum = hash(sum ^ digest(&frame) ^ t.to_bits());
            }
            count += 1;
        }
        assert!(reader.error().is_none(), "{:?}", reader.error());
        assert!(count.abs_diff(300) <= 1, "{count} frames");
        sum | 1
    });
}

fn markups() -> Vec<Annotation> {
    let mut doc = Document::new(RgbaImage::new(1920, 1080));
    doc.add(
        Shape::Rect {
            rect: Rect::new(300.0, 200.0, 700.0, 400.0),
            corner_radius: 16.0,
        },
        ink(Color::RED, 8.0),
    );
    doc.add(
        Shape::Arrow {
            from: snaptern_core::Point::new(1500.0, 900.0),
            to: snaptern_core::Point::new(1050.0, 450.0),
            control: None,
            double_headed: false,
        },
        ink(Color::BLUE, 10.0),
    );
    let mut list = doc.state.annotations.clone();
    for (i, a) in list.iter_mut().enumerate() {
        a.time = Some(TimeRange {
            start: i as f64 * 2.0,
            end: 9.0,
        });
    }
    list
}

fn project(path: &Path, info: &MediaInfo) -> VideoProject {
    VideoProject::new(path.to_owned(), info.duration, info.width, info.height)
}

fn options(info: &MediaInfo, format: VideoFormat) -> ExportOptions {
    ExportOptions {
        format,
        mute: !info.has_audio,
        ..ExportOptions::default()
    }
}

fn output(format: VideoFormat, tag: &str) -> PathBuf {
    scratch_dir().join(format!(
        "export-{tag}-{}.{}",
        std::process::id(),
        format.extension()
    ))
}

fn assert_export(out: &Path, size: (u32, u32), seconds: u32) -> u64 {
    let len = std::fs::metadata(out).expect("written").len();
    assert!(len > 10_000, "{len} bytes");
    let info = snaptern_media::probe(out).expect("output probes");
    assert_eq!((info.width, info.height), size, "output size");
    assert!(
        (info.duration - f64::from(seconds)).abs() <= 0.1,
        "output duration {}",
        info.duration
    );
    hash(len ^ info.duration.to_bits()) | 1
}

fn export(r: &mut Runner, format: VideoFormat, markup: bool) {
    let Some(path) = input(r, SHORT) else { return };
    let info = snaptern_media::probe(&path).expect("probed");
    let mut project = project(&path, &info);
    if markup {
        project.markups = markups();
    }
    assert!(!project.is_styled(), "the app takes the plain export path");
    let options = options(&info, format);
    let size = if format == VideoFormat::Gif {
        (snaptern_media::GIF_DEFAULT_MAX_WIDTH, 540)
    } else {
        (1920, 1080)
    };
    let out = output(format, if markup { "markup" } else { "plain" });
    r.work(format!("10 s 1080p60 to {}x{} {format:?}", size.0, size.1));
    let overlay = |t: f64| {
        snaptern_render::render_overlay(&project.markups, project.width, project.height, Some(t))
    };
    r.measure(0, 3, |_| {
        snaptern_media::export(&project, &options, &overlay, &out, &mut |_| true)
            .expect("exported");
        assert_export(&out, size, SHORT)
    });
    let _ = std::fs::remove_file(&out);
}

/// `crates/app/src/video/style.rs` `even`.
fn even(v: f32) -> u32 {
    let v = v.round().max(2.0) as u32;
    v + v % 2
}

fn export_composed(r: &mut Runner) {
    let Some(path) = input(r, SHORT) else { return };
    let info = snaptern_media::probe(&path).expect("probed");
    let mut project = project(&path, &info);
    project.markups = markups();
    project.backdrop.enabled = true;
    project.zooms.push(ZoomSegment {
        id: 1,
        start: 3.0,
        end: 6.0,
        scale: 2.0,
        target: ZoomTarget::Point { x: 0.3, y: 0.3 },
        instant: false,
        disabled: false,
    });
    assert!(project.is_styled(), "the app takes export_styled");
    let options = options(&info, VideoFormat::Mp4);
    let layout = project.backdrop.layout(project.width, project.height);
    let canvas = (
        even(layout.canvas.width as f32),
        even(layout.canvas.height as f32),
    );
    let out = output(VideoFormat::Mp4, "composed");
    r.work(format!(
        "600 frames composed to {}x{} MP4",
        canvas.0, canvas.1
    ));
    r.measure(0, 2, |_| {
        let camera = CameraTrack::build(&project, None);
        let spec = ComposeSpec {
            source: (project.width, project.height),
            crop: project.crop,
            backdrop: project.backdrop.clone(),
            output: canvas,
            images: Images::new(),
            cursor: project.cursor,
        };
        let mut compositor = Compositor::new(spec);
        let mut prev = None;
        let mut compose = |source_t: f64, output_t: f64, mut frame: RgbaImage, out: &mut [u8]| {
            snaptern_render::apply_markups(&mut frame, &project.markups, source_t);
            let cam = camera.at(output_t);
            let state = FrameState {
                camera: cam,
                prev_camera: prev,
                cursor: None,
                prev_cursor: None,
                blur: project.motion,
                fast: false,
            };
            compositor.frame_into(&frame, &state, out);
            prev = Some(cam);
        };
        snaptern_media::export_composed(
            &project,
            &options,
            canvas,
            &mut compose,
            &out,
            &mut |_| true,
        )
        .expect("exported");
        assert_export(&out, canvas, SHORT)
    });
    let _ = std::fs::remove_file(&out);
}

fn compose_frames(r: &mut Runner) {
    let Some(path) = input(r, SHORT) else { return };
    let info = snaptern_media::probe(&path).expect("probed");
    let mut project = project(&path, &info);
    project.backdrop.enabled = true;
    project.zooms.push(ZoomSegment {
        id: 1,
        start: 3.0,
        end: 6.0,
        scale: 2.0,
        target: ZoomTarget::Point { x: 0.3, y: 0.3 },
        instant: false,
        disabled: false,
    });
    let layout = project.backdrop.layout(project.width, project.height);
    let canvas = (
        even(layout.canvas.width as f32),
        even(layout.canvas.height as f32),
    );
    let frame = screenshot((project.width, project.height));
    let frames = (f64::from(SHORT) * 60.0) as usize;
    r.work(format!(
        "{frames} frames of {}x{} composed to {}x{}",
        project.width, project.height, canvas.0, canvas.1
    ));
    let mut out = vec![0u8; canvas.0 as usize * canvas.1 as usize * 4];
    r.measure(0, 2, |_| {
        let camera = CameraTrack::build(&project, None);
        let spec = ComposeSpec {
            source: (project.width, project.height),
            crop: project.crop,
            backdrop: project.backdrop.clone(),
            output: canvas,
            images: Images::new(),
            cursor: project.cursor,
        };
        let mut compositor = Compositor::new(spec);
        let mut prev = None;
        let mut sum = 0u64;
        for i in 0..frames {
            let cam = camera.at(i as f64 / 60.0);
            let state = FrameState {
                camera: cam,
                prev_camera: prev,
                cursor: None,
                prev_cursor: None,
                blur: project.motion,
                fast: false,
            };
            compositor.frame_into(&frame, &state, &mut out);
            prev = Some(cam);
            sum = hash(sum ^ u64::from(out[out.len() / 2 + i * 4]));
        }
        sum
    });
}

fn encoded_path(format: ImageFormat) -> PathBuf {
    scratch_dir().join(format!("screenshot-4k.{}", format.extension()))
}

fn quality(format: ImageFormat) -> u8 {
    Settings::default().quality_for(format)
}

fn codec_missing(r: &mut Runner, format: ImageFormat) -> bool {
    if !can_encode(format) {
        r.skip(format!("this build and ffmpeg cannot encode {format:?}"));
        return true;
    }
    false
}

fn image_encode(r: &mut Runner, format: ImageFormat) {
    if codec_missing(r, format) {
        return;
    }
    let img = screenshot(K4);
    let q = quality(format);
    r.work(format!("3840x2160 to {format:?} at quality {q}"));
    let mut last = Vec::new();
    r.measure(0, 3, |_| {
        let bytes = encode_image(&img, format, q).expect("encoded");
        assert!(bytes.len() > 10_000, "{} bytes", bytes.len());
        let h = hash(bytes.len() as u64) | 1;
        last = bytes;
        h
    });
    std::fs::write(encoded_path(format), &last).expect("encoded image cached");
}

fn image_decode(r: &mut Runner, format: ImageFormat) {
    if codec_missing(r, format) {
        return;
    }
    let path = encoded_path(format);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(_) => {
            let b = encode_image(&screenshot(K4), format, quality(format)).expect("encoded");
            std::fs::write(&path, &b).expect("encoded image cached");
            b
        }
    };
    r.work(format!(
        "{} KB {format:?} to 3840x2160 RGBA",
        bytes.len() / 1024
    ));
    r.measure(1, 5, |_| {
        let img = decode_image(&bytes).expect("decoded");
        assert_eq!(img.dimensions(), K4);
        digest(&img)
    });
}
