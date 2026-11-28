//! Video operations (video agent). CONTRACT: signatures and serde shapes are stable.

use crate::image_ops::ImageResult;
use crate::spec::{AnnotationSpec, OverlaySpec, PointSpec, RectSpec, StyleSpec, Target};
use anyhow::{Context, anyhow, bail};
use image::{Pixel, Rgba, RgbaImage};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use snaptern_capture::{RecordConfig, RecordTarget, Recorder};
use snaptern_core::video::{ExportOptions, VideoFormat, VideoProject};
use snaptern_core::{
    Annotation, Color, LineStyle, Point, Rect, Shape, Style, TextAlign, TimeRange,
};
use snaptern_media::MediaInfo;
use snaptern_media::process::FfmpegProcess;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct RecordParams {
    /// "screen" (primary or `display`), "window" (`window` id) or "region".
    pub target: String,
    #[serde(default)]
    pub display: Option<u32>,
    #[serde(default)]
    pub window: Option<u32>,
    #[serde(default)]
    pub region: Option<[i32; 4]>,
    /// Seconds to record (required for agents; recording stops by itself).
    pub duration: f64,
    #[serde(default)]
    pub fps: Option<u32>,
    #[serde(default)]
    pub microphone: bool,
    #[serde(default)]
    pub system_audio: bool,
    #[serde(default)]
    pub show_cursor: Option<bool>,
    /// .mp4 (default) — convert with `export` for WebM/GIF.
    #[serde(default)]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VideoResult {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub duration: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

pub fn record(params: &RecordParams) -> anyhow::Result<VideoResult> {
    if !(params.duration.is_finite() && params.duration > 0.0) {
        bail!("duration must be a positive number of seconds");
    }
    let target = record_target(params)?;
    let output = crate::output_path(params.output.as_deref(), "recording", "mp4")?;
    let config = RecordConfig {
        target,
        fps: params.fps.unwrap_or(30).clamp(1, 120),
        microphone: params.microphone,
        system_audio: params.system_audio,
        show_cursor: params.show_cursor.unwrap_or(true),
        cursor: None,
        output,
    };
    let recorder =
        Recorder::start(config).map_err(|e| anyhow!("could not start recording: {e}"))?;
    let want = Duration::from_secs_f64(params.duration);
    // The recorder's clock starts when capture really begins; never wait forever for it.
    let deadline = Instant::now() + want + Duration::from_secs(20);
    let mut warnings = Vec::new();
    loop {
        let elapsed = recorder.elapsed();
        if elapsed >= want {
            break;
        }
        if Instant::now() > deadline {
            warnings.push(format!(
                "recording stopped after {:.1} s: capture started late",
                elapsed.as_secs_f64()
            ));
            break;
        }
        std::thread::sleep((want - elapsed).min(Duration::from_millis(20)));
    }
    warnings.extend(recorder.warnings().iter().cloned());
    let path = recorder
        .stop()
        .map_err(|e| anyhow!("recording failed: {e}"))?;
    let info = snaptern_media::probe(&path)?;
    Ok(VideoResult {
        path,
        width: info.width,
        height: info.height,
        duration: info.duration,
        warnings,
    })
}

fn record_target(params: &RecordParams) -> anyhow::Result<RecordTarget> {
    let display = || -> anyhow::Result<u32> {
        if let Some(id) = params.display {
            return Ok(id);
        }
        let displays = snaptern_capture::displays()?;
        displays
            .iter()
            .find(|d| d.primary)
            .or(displays.first())
            .map(|d| d.id)
            .context("no display found")
    };
    Ok(match params.target.trim().to_ascii_lowercase().as_str() {
        "screen" | "display" | "" => RecordTarget::Display(display()?),
        "window" => RecordTarget::Window(
            params
                .window
                .context("target \"window\" needs a `window` id (see list_windows)")?,
        ),
        "region" => {
            let [x, y, w, h] = params
                .region
                .context("target \"region\" needs `region`: [x, y, width, height]")?;
            if w <= 0 || h <= 0 {
                bail!("region width and height must be positive");
            }
            RecordTarget::Region {
                display: display()?,
                x,
                y,
                width: w as u32,
                height: h as u32,
            }
        }
        other => bail!("unknown target {other:?}: use \"screen\", \"window\" or \"region\""),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VideoInfo {
    pub path: PathBuf,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
    pub codec: String,
}

pub fn info(input: &std::path::Path) -> anyhow::Result<VideoInfo> {
    let m = probe(input)?;
    Ok(VideoInfo {
        path: input.to_path_buf(),
        duration: m.duration,
        width: m.width,
        height: m.height,
        fps: m.fps,
        has_audio: m.has_audio,
        codec: m.video_codec,
    })
}

fn probe(input: &Path) -> anyhow::Result<MediaInfo> {
    if !input.is_file() {
        bail!("{} does not exist", input.display());
    }
    let m = snaptern_media::probe(input)
        .with_context(|| format!("could not read {}", input.display()))?;
    if m.width == 0 || m.height == 0 {
        bail!("{} has no video stream", input.display());
    }
    Ok(m)
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EditParams {
    pub input: PathBuf,
    /// Keep from this second (default 0).
    #[serde(default)]
    pub start: Option<f64>,
    /// Keep until this second (default: end).
    #[serde(default)]
    pub end: Option<f64>,
    /// `[start, end]` ranges (source seconds) to remove.
    #[serde(default)]
    pub cuts: Vec<[f64; 2]>,
    /// Annotations shown during time ranges (arrows, boxes, text, blur…).
    #[serde(default)]
    pub overlays: Vec<OverlaySpec>,
    /// "mp4" (default), "webm" or "gif"; or taken from `output`'s extension.
    #[serde(default)]
    pub format: Option<String>,
    /// Output height: "source" (default), "2160", "1080", "720", "480".
    #[serde(default)]
    pub size: Option<String>,
    /// Frames per second for GIF (default 15) or to resample video.
    #[serde(default)]
    pub fps: Option<u32>,
    /// Drop the audio track.
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

/// Trims, cuts, burns in timed overlays and exports MP4/WebM/GIF in one pass (stream copy
/// for plain trims).
pub fn edit(params: &EditParams) -> anyhow::Result<VideoResult> {
    let info = probe(&params.input)?;
    let format = output_format(params.format.as_deref(), params.output.as_deref())?;
    let options = ExportOptions {
        format,
        height: output_height(params.size.as_deref())?,
        fps: match params.fps {
            Some(0) => bail!("fps must be at least 1"),
            f => f,
        },
        gif_high_quality: true,
        mute: params.mute,
    };

    let mut project =
        VideoProject::new(params.input.clone(), info.duration, info.width, info.height);
    let start = params.start.unwrap_or(0.0).max(0.0);
    let end = params.end.unwrap_or(info.duration).min(info.duration);
    if !(start.is_finite() && end.is_finite()) || start >= end {
        bail!(
            "invalid range {start:.3}–{end:.3} s for a {:.3} s video",
            info.duration
        );
    }
    project.set_trim(start, end);
    for &[a, b] in &params.cuts {
        if !(a.is_finite() && b.is_finite()) || a >= b {
            bail!("invalid cut [{a}, {b}]: start must be before end");
        }
        project.add_cut(a, b);
    }
    if project.output_duration() <= 1e-3 {
        bail!("nothing left to export after trimming and cuts");
    }

    let mut warnings = Vec::new();
    let overlays = Overlays::build(&params.overlays, &params.input, &info, &mut warnings)?;
    project.markups = overlays.markups;
    let images = overlays.images;

    // Blur, pixelate and magnifier need the video pixels: ffmpeg applies them in a lossless
    // pre-pass over the kept range, and the export then works on that intermediate.
    let scratch = ScratchDir::new()?;
    let effects: Vec<&Effect> = overlays
        .effects
        .iter()
        .filter(|e| e.time.start < project.trim_end && e.time.end > project.trim_start)
        .collect();
    if !effects.is_empty() {
        let offset = project.trim_start;
        let length = project.trim_end - project.trim_start;
        let source = apply_effects(&params.input, &info, (offset, length), &effects, &scratch.0)?;
        let inter = probe(&source)?;
        let mut shifted = VideoProject::new(source, inter.duration, inter.width, inter.height);
        shifted.set_trim(0.0, length.min(inter.duration));
        for &(a, b) in &project.cuts {
            if b > offset {
                shifted.add_cut((a - offset).max(0.0), b - offset);
            }
        }
        shifted.markups = std::mem::take(&mut project.markups);
        for m in &mut shifted.markups {
            if let Some(t) = &mut m.time {
                t.start -= offset;
                t.end -= offset;
            }
        }
        project = shifted;
    }

    let output = crate::output_path(params.output.as_deref(), "video", format.extension())?;
    let (w, h) = (project.width, project.height);
    let markups = &project.markups;
    let overlay = |t: f64| render_markups(markups, &images, w, h, t);
    snaptern_media::export(&project, &options, &overlay, &output, &mut |_| true)
        .map_err(|e| anyhow!("export failed: {e}"))?;
    drop(scratch);

    let out = probe(&output)?;
    Ok(VideoResult {
        path: output,
        width: out.width,
        height: out.height,
        duration: out.duration,
        warnings,
    })
}

fn output_format(format: Option<&str>, output: Option<&Path>) -> anyhow::Result<VideoFormat> {
    let name = match format {
        Some(f) => f.trim().trim_start_matches('.').to_ascii_lowercase(),
        None => match output.and_then(|p| p.extension()) {
            Some(ext) => ext.to_string_lossy().to_ascii_lowercase(),
            None => return Ok(VideoFormat::Mp4),
        },
    };
    Ok(match name.as_str() {
        "mp4" | "m4v" | "mov" => VideoFormat::Mp4,
        "webm" => VideoFormat::Webm,
        "gif" => VideoFormat::Gif,
        other => bail!("unsupported video format {other:?}: use mp4, webm or gif"),
    })
}

fn output_height(size: Option<&str>) -> anyhow::Result<Option<u32>> {
    let Some(size) = size else { return Ok(None) };
    let s = size.trim().to_ascii_lowercase();
    Ok(match s.trim_end_matches('p') {
        "" | "source" | "original" => None,
        "4k" | "2160" => Some(2160),
        "1080" => Some(1080),
        "720" => Some(720),
        "480" => Some(480),
        _ => bail!("unsupported size {size:?}: use source, 2160, 1080, 720 or 480"),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FrameParams {
    pub input: PathBuf,
    /// Seconds.
    pub time: f64,
    /// Longest side in px (default: source size).
    #[serde(default)]
    pub max_width: Option<u32>,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

/// One frame as an image (poster images, thumbnails).
pub fn frame(params: &FrameParams) -> anyhow::Result<crate::image_ops::ImageResult> {
    let info = probe(&params.input)?;
    if !params.time.is_finite() || params.time < 0.0 {
        bail!("time must be 0 or more seconds");
    }
    // `extract_frame` limits the width; turn "longest side" into a width limit.
    let max_width = match params.max_width {
        Some(0) => bail!("max_width must be at least 1"),
        Some(m) if info.height > info.width => {
            ((m as u64 * info.width as u64) / info.height as u64).max(1) as u32
        }
        Some(m) => m,
        None => 0,
    };
    let max_width = if max_width >= info.width {
        0
    } else {
        max_width
    };
    let img =
        snaptern_media::extract_frame(&params.input, params.time.min(info.duration), max_width)
            .map_err(|e| anyhow!("could not read a frame at {:.3} s: {e}", params.time))?;
    let ext = params
        .output
        .as_deref()
        .and_then(|p| p.extension())
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_else(|| "png".into());
    let path = crate::output_path(params.output.as_deref(), "frame", &ext)?;
    save_image(&img, &path)?;
    Ok(ImageResult {
        path,
        width: img.width(),
        height: img.height(),
        warnings: Vec::new(),
    })
}

fn save_image(img: &RgbaImage, path: &Path) -> anyhow::Result<()> {
    let format = image::ImageFormat::from_path(path)
        .with_context(|| format!("unknown image type for {}", path.display()))?;
    let result = match format {
        image::ImageFormat::Jpeg | image::ImageFormat::Bmp => {
            image::DynamicImage::ImageRgba8(img.clone())
                .to_rgb8()
                .save_with_format(path, format)
        }
        _ => img.save_with_format(path, format),
    };
    result.with_context(|| format!("could not write {}", path.display()))
}

// ----- timed overlays ----------------------------------------------------------------------
//
// A converter from `AnnotationSpec` to core annotations for video. Defaults follow the video
// editor: stroke widths and sizes scale with the video height.

/// An effect that samples the video pixels, applied by ffmpeg before the export.
#[derive(Debug, Clone, PartialEq)]
enum EffectKind {
    Blur {
        rect: Rect,
        sigma: f32,
    },
    Pixelate {
        rect: Rect,
        block: f32,
    },
    Magnify {
        source: Point,
        center: Point,
        radius: f32,
        zoom: f32,
    },
}

#[derive(Debug, Clone, PartialEq)]
struct Effect {
    kind: EffectKind,
    time: TimeRange,
}

#[derive(Default)]
struct Overlays {
    markups: Vec<Annotation>,
    effects: Vec<Effect>,
    /// Pixels of image annotations by annotation id, already scaled to their rect.
    images: HashMap<u64, RgbaImage>,
}

struct Ctx {
    index: usize,
    /// Source second at which text targets are looked up.
    time: f64,
}

impl Overlays {
    fn build(
        specs: &[OverlaySpec],
        source: &Path,
        info: &MediaInfo,
        warnings: &mut Vec<String>,
    ) -> anyhow::Result<Overlays> {
        let mut out = Overlays::default();
        let mut resolver = Resolver {
            source,
            ocr: HashMap::new(),
            ocr_missing_warned: false,
        };
        let h = info.height as f32;
        let mut steps = 0u32;
        for (i, spec) in specs.iter().enumerate() {
            let id = i as u64 + 1;
            if !(spec.start.is_finite() && spec.end.is_finite()) || spec.start >= spec.end {
                bail!(
                    "overlay {i}: start ({}) must be before end ({})",
                    spec.start,
                    spec.end
                );
            }
            let time = TimeRange {
                start: spec.start.max(0.0),
                end: spec.end,
            };
            let ctx = Ctx {
                index: i,
                time: time.start.min(info.duration),
            };
            let mut push = |shape: Shape, style: Style| {
                let mut a = Annotation::new(id, shape, style);
                a.time = Some(time);
                out.markups.push(a);
            };
            macro_rules! resolve {
                ($e:expr) => {
                    match $e {
                        Some(v) => v,
                        None => {
                            warnings.push(format!(
                                "overlay {i}: text target not found at {:.2} s, skipped",
                                ctx.time
                            ));
                            continue;
                        }
                    }
                };
            }
            match &spec.annotation {
                AnnotationSpec::Arrow {
                    from,
                    to,
                    curve,
                    double_headed,
                    style,
                } => {
                    let (from, to) = resolve!(resolver.segment(from, to, &ctx, warnings));
                    let control = (curve.abs() > 1e-3).then(|| {
                        let mid = Point::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
                        mid.offset(-(to.y - from.y) * curve, (to.x - from.x) * curve)
                    });
                    push(
                        Shape::Arrow {
                            from,
                            to,
                            control,
                            double_headed: *double_headed,
                        },
                        make_style(style, &ctx, Color::RED, (h / 150.0).max(2.0))?,
                    );
                }
                AnnotationSpec::Line { from, to, style } => {
                    let (from, to) = resolve!(resolver.segment(from, to, &ctx, warnings));
                    push(
                        Shape::Line { from, to },
                        make_style(style, &ctx, Color::RED, (h / 150.0).max(2.0))?,
                    );
                }
                AnnotationSpec::Rect {
                    rect,
                    radius,
                    padding,
                    style,
                } => {
                    let rect = resolve!(resolver.rect(rect, &ctx, warnings)).inflate(*padding);
                    push(
                        Shape::Rect {
                            rect,
                            corner_radius: *radius,
                        },
                        make_style(style, &ctx, Color::RED, (h / 180.0).max(2.0))?,
                    );
                }
                AnnotationSpec::Ellipse {
                    rect,
                    padding,
                    style,
                } => {
                    let rect = resolve!(resolver.rect(rect, &ctx, warnings)).inflate(*padding);
                    push(
                        Shape::Ellipse { rect },
                        make_style(style, &ctx, Color::RED, (h / 180.0).max(2.0))?,
                    );
                }
                AnnotationSpec::Highlight { rect, style } => {
                    let r = resolve!(resolver.rect(rect, &ctx, warnings));
                    // A marker stroke through the middle, as thick as the box (round caps).
                    let inset = (r.height / 2.0).min(r.width / 2.0);
                    let y = r.y + r.height / 2.0;
                    let mut st = make_style(style, &ctx, Color::YELLOW, r.height.max(2.0))?;
                    st.shadow = style.shadow.unwrap_or(false);
                    push(
                        Shape::Highlighter {
                            points: vec![
                                Point::new(r.x + inset, y),
                                Point::new(r.right() - inset, y),
                            ],
                        },
                        st,
                    );
                }
                AnnotationSpec::Freehand { points, style } => {
                    if points.is_empty() {
                        bail!("overlay {i}: freehand needs at least one point");
                    }
                    let mut st = make_style(style, &ctx, Color::RED, (h / 180.0).max(2.0))?;
                    st.shadow = style.shadow.unwrap_or(false);
                    push(
                        Shape::Freehand {
                            points: points.iter().map(|p| Point::new(p[0], p[1])).collect(),
                        },
                        st,
                    );
                }
                AnnotationSpec::Text {
                    at,
                    text,
                    size,
                    bold,
                    background,
                    style,
                } => {
                    let origin = resolve!(resolver.point(at, &ctx, warnings));
                    let background = background
                        .as_deref()
                        .map(|c| parse_color(c, &ctx))
                        .transpose()?;
                    let ink = background.map_or(Color::RED, ink_on);
                    let mut st = make_style(style, &ctx, ink, 2.0)?;
                    st.shadow = style.shadow.unwrap_or(background.is_none());
                    push(
                        Shape::Text {
                            origin,
                            text: text.clone(),
                            font_size: size.unwrap_or((h / 22.0).max(14.0)),
                            bold: *bold,
                            align: TextAlign::Left,
                            background,
                        },
                        st,
                    );
                }
                AnnotationSpec::Step {
                    at,
                    number,
                    radius,
                    style,
                } => {
                    let center = resolve!(resolver.point(at, &ctx, warnings));
                    steps += 1;
                    let mut st = make_style(style, &ctx, Color::RED, (h / 220.0).max(2.0))?;
                    st.fill = st.fill.or(Some(st.stroke));
                    push(
                        Shape::Counter {
                            center,
                            number: number.unwrap_or(steps),
                            radius: radius.unwrap_or((h / 34.0).max(10.0)),
                        },
                        st,
                    );
                }
                AnnotationSpec::Blur {
                    rect,
                    radius,
                    padding,
                } => {
                    let rect = resolve!(resolver.rect(rect, &ctx, warnings)).inflate(*padding);
                    let radius = radius.unwrap_or((h / 60.0).max(6.0));
                    out.effects.push(Effect {
                        kind: EffectKind::Blur {
                            rect,
                            sigma: (radius * 0.5).max(0.5),
                        },
                        time,
                    });
                }
                AnnotationSpec::Pixelate {
                    rect,
                    block,
                    padding,
                } => {
                    let rect = resolve!(resolver.rect(rect, &ctx, warnings)).inflate(*padding);
                    out.effects.push(Effect {
                        kind: EffectKind::Pixelate {
                            rect,
                            block: block.unwrap_or((h / 90.0).max(12.0)).max(2.0),
                        },
                        time,
                    });
                }
                AnnotationSpec::Redact {
                    rect,
                    padding,
                    style,
                } => {
                    let rect = resolve!(resolver.rect(rect, &ctx, warnings)).inflate(*padding);
                    let mut st = make_style(style, &ctx, Color::BLACK, 1.0)?;
                    st.fill = st.fill.or(Some(st.stroke));
                    st.shadow = style.shadow.unwrap_or(false);
                    push(Shape::Redact { rect }, st);
                }
                AnnotationSpec::Spotlight { rect, dim, padding } => {
                    let rect = resolve!(resolver.rect(rect, &ctx, warnings)).inflate(*padding);
                    push(
                        Shape::Spotlight {
                            rect,
                            dim: dim.unwrap_or(0.55).clamp(0.0, 1.0),
                        },
                        Style {
                            shadow: false,
                            ..Style::default()
                        },
                    );
                }
                AnnotationSpec::Magnify {
                    source,
                    at,
                    radius,
                    zoom,
                } => {
                    let src = resolve!(resolver.point(source, &ctx, warnings));
                    let center = resolve!(resolver.point(at, &ctx, warnings));
                    let radius = radius.unwrap_or((h / 12.0).max(40.0)).max(4.0);
                    out.effects.push(Effect {
                        kind: EffectKind::Magnify {
                            source: src,
                            center,
                            radius,
                            zoom: zoom.unwrap_or(2.0).max(1.0),
                        },
                        time,
                    });
                    // The loupe's ring; the enlarged pixels come from the ffmpeg pass.
                    push(
                        Shape::Ellipse {
                            rect: Rect::new(
                                center.x - radius,
                                center.y - radius,
                                radius * 2.0,
                                radius * 2.0,
                            ),
                        },
                        Style {
                            stroke: Color::WHITE,
                            width: (h / 270.0).max(2.0),
                            ..Style::default()
                        },
                    );
                }
                AnnotationSpec::Image { path, rect } => {
                    let [x, y, w, ih] = *rect;
                    if w < 1.0 || ih < 1.0 {
                        bail!("overlay {i}: image rect needs a positive size");
                    }
                    let img = image::open(path)
                        .with_context(|| format!("overlay {i}: could not open image {path}"))?
                        .to_rgba8();
                    let img = image::imageops::resize(
                        &img,
                        w.round() as u32,
                        ih.round() as u32,
                        image::imageops::FilterType::Lanczos3,
                    );
                    out.images.insert(id, img);
                    push(
                        Shape::Image {
                            image_id: id,
                            rect: Rect::new(x, y, w, ih),
                        },
                        Style {
                            shadow: false,
                            ..Style::default()
                        },
                    );
                }
            }
        }
        Ok(out)
    }
}

fn parse_color(s: &str, ctx: &Ctx) -> anyhow::Result<Color> {
    Color::from_hex(s).with_context(|| {
        format!(
            "overlay {}: invalid color {s:?} (use #RRGGBB or #RRGGBBAA)",
            ctx.index
        )
    })
}

fn make_style(
    spec: &StyleSpec,
    ctx: &Ctx,
    default_color: Color,
    default_width: f32,
) -> anyhow::Result<Style> {
    let line_style = match spec.line.as_deref().map(str::to_ascii_lowercase).as_deref() {
        None | Some("solid") => LineStyle::Solid,
        Some("dashed") => LineStyle::Dashed,
        Some("dotted") => LineStyle::Dotted,
        Some(other) => bail!(
            "overlay {}: unknown line style {other:?} (solid, dashed or dotted)",
            ctx.index
        ),
    };
    Ok(Style {
        stroke: match &spec.color {
            Some(c) => parse_color(c, ctx)?,
            None => default_color,
        },
        fill: spec
            .fill
            .as_deref()
            .map(|c| parse_color(c, ctx))
            .transpose()?,
        width: spec.width.unwrap_or(default_width).max(0.5),
        opacity: spec.opacity.unwrap_or(1.0).clamp(0.0, 1.0),
        line_style,
        hand_drawn: spec.sketch,
        shadow: spec.shadow.unwrap_or(true),
    })
}

/// Black or white, whichever reads better on `background` (as in the video editor).
fn ink_on(background: Color) -> Color {
    if background.relative_luminance() > 0.45 {
        Color::BLACK
    } else {
        Color::WHITE
    }
}

/// Space between an arrow tip and the box of a text target.
const ARROW_GAP: f32 = 6.0;

/// Resolves points and rectangles, looking text targets up by OCR on the source frame at the
/// overlay's start time.
struct Resolver<'a> {
    source: &'a Path,
    /// OCR lines by frame time in milliseconds; `None` when OCR failed for that frame.
    ocr: HashMap<i64, Option<Vec<snaptern_ml::TextLine>>>,
    ocr_missing_warned: bool,
}

impl Resolver<'_> {
    fn target(&mut self, target: &Target, ctx: &Ctx, warnings: &mut Vec<String>) -> Option<Rect> {
        if !snaptern_ml::ocr_available() {
            if !self.ocr_missing_warned {
                self.ocr_missing_warned = true;
                warnings.push(
                    "OCR models are not installed: overlays with text targets were skipped".into(),
                );
            }
            return None;
        }
        let key = (ctx.time * 1000.0).round() as i64;
        let source = self.source;
        let lines = self.ocr.entry(key).or_insert_with(|| {
            let frame = snaptern_media::extract_frame(source, ctx.time, 0)
                .map_err(|e| {
                    warnings.push(format!("could not read frame at {:.2} s: {e}", ctx.time))
                })
                .ok()?;
            snaptern_ml::recognize_text(&frame)
                .map_err(|e| warnings.push(format!("OCR failed at {:.2} s: {e}", ctx.time)))
                .ok()
        });
        find_text(lines.as_deref()?, target)
    }

    fn rect(&mut self, spec: &RectSpec, ctx: &Ctx, warnings: &mut Vec<String>) -> Option<Rect> {
        match spec {
            RectSpec::Xywh([x, y, w, h]) => Some(Rect::new(*x, *y, *w, *h)),
            RectSpec::Target(t) => self.target(t, ctx, warnings),
        }
    }

    fn point(&mut self, spec: &PointSpec, ctx: &Ctx, warnings: &mut Vec<String>) -> Option<Point> {
        match spec {
            PointSpec::Xy([x, y]) => Some(Point::new(*x, *y)),
            PointSpec::Target(t) => self.target(t, ctx, warnings).map(|r| r.center()),
        }
    }

    /// Endpoints of an arrow or line; an end on a text target stops at the edge of its box.
    fn segment(
        &mut self,
        from: &PointSpec,
        to: &PointSpec,
        ctx: &Ctx,
        warnings: &mut Vec<String>,
    ) -> Option<(Point, Point)> {
        let mut end = |spec: &PointSpec| -> Option<(Point, Option<Rect>)> {
            Some(match spec {
                PointSpec::Xy([x, y]) => (Point::new(*x, *y), None),
                PointSpec::Target(t) => {
                    let r = self.target(t, ctx, warnings)?;
                    (r.center(), Some(r))
                }
            })
        };
        let (a, ra) = end(from)?;
        let (b, rb) = end(to)?;
        let a2 = ra.map_or(a, |r| edge_toward(r.inflate(ARROW_GAP), b));
        let b2 = rb.map_or(b, |r| edge_toward(r.inflate(ARROW_GAP), a));
        Some((a2, b2))
    }
}

/// Where the line from the center of `rect` toward `p` leaves `rect`.
fn edge_toward(rect: Rect, p: Point) -> Point {
    let c = rect.center();
    if rect.contains(p) {
        return c;
    }
    let (dx, dy) = (p.x - c.x, p.y - c.y);
    let scale = |half: f32, d: f32| {
        if d.abs() > f32::EPSILON {
            half / d.abs()
        } else {
            f32::INFINITY
        }
    };
    let s = scale(rect.width / 2.0, dx)
        .min(scale(rect.height / 2.0, dy))
        .min(1.0);
    Point::new(c.x + dx * s, c.y + dy * s)
}

/// The `target.index`-th OCR match of `target.text` (case-insensitive substring), narrowed to
/// the matching characters when the line is longer.
fn find_text(lines: &[snaptern_ml::TextLine], target: &Target) -> Option<Rect> {
    let needle: Vec<char> = target.text.trim().to_lowercase().chars().collect();
    if needle.is_empty() {
        return None;
    }
    let mut found = 0;
    for line in lines {
        let hay: Vec<char> = line.text.to_lowercase().chars().collect();
        if hay.len() < needle.len() {
            continue;
        }
        for start in 0..=hay.len() - needle.len() {
            if hay[start..start + needle.len()] != needle[..] {
                continue;
            }
            if found == target.index {
                let n = hay.len() as f32;
                let b = line.bbox;
                return Some(Rect::new(
                    b.x + b.width * start as f32 / n,
                    b.y,
                    b.width * needle.len() as f32 / n,
                    b.height,
                ));
            }
            found += 1;
        }
    }
    None
}

// ----- rendering ---------------------------------------------------------------------------

/// Markups visible at `t` on a transparent canvas: vector annotations through
/// `snaptern_render::render_overlay`, spotlights and images drawn here (in order).
fn render_markups(
    markups: &[Annotation],
    images: &HashMap<u64, RgbaImage>,
    width: u32,
    height: u32,
    t: f64,
) -> RgbaImage {
    let mut out = RgbaImage::new(width, height);
    let mut batch: Vec<Annotation> = Vec::new();
    let flush = |out: &mut RgbaImage, batch: &mut Vec<Annotation>| {
        if !batch.is_empty() {
            let layer = snaptern_render::render_overlay(batch, width, height, Some(t));
            image::imageops::overlay(out, &layer, 0, 0);
            batch.clear();
        }
    };
    for m in markups.iter().filter(|m| m.is_visible_at(Some(t))) {
        match &m.shape {
            Shape::Spotlight { rect, dim } => {
                flush(&mut out, &mut batch);
                spotlight(&mut out, *rect, dim * m.style.opacity);
            }
            Shape::Image { image_id, rect } => {
                flush(&mut out, &mut batch);
                if let Some(img) = images.get(image_id) {
                    image::imageops::overlay(
                        &mut out,
                        img,
                        rect.x.round() as i64,
                        rect.y.round() as i64,
                    );
                }
            }
            _ => batch.push(m.clone()),
        }
    }
    flush(&mut out, &mut batch);
    out
}

/// Dims everything outside `rect`.
fn spotlight(out: &mut RgbaImage, rect: Rect, dim: f32) {
    let shade = Rgba([0, 0, 0, (dim.clamp(0.0, 1.0) * 255.0).round() as u8]);
    for (x, y, p) in out.enumerate_pixels_mut() {
        if !rect.contains(Point::new(x as f32 + 0.5, y as f32 + 0.5)) {
            p.blend(&shade);
        }
    }
}

// ----- pixel effects (ffmpeg pre-pass) -----------------------------------------------------

/// A temporary directory, removed on drop.
struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new() -> anyhow::Result<ScratchDir> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("snaptern-tools-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(ScratchDir(dir))
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Pixel box of `rect` inside a `w × h` frame with even offsets and sizes (chroma-subsampled
/// crops need them).
fn even_box(rect: Rect, w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
    let x0 = (rect.x.max(0.0).floor() as u32 / 2 * 2).min(w);
    let y0 = (rect.y.max(0.0).floor() as u32 / 2 * 2).min(h);
    let x1 = ((rect.right().max(0.0).ceil() as u32).div_ceil(2) * 2).min(w & !1);
    let y1 = ((rect.bottom().max(0.0).ceil() as u32).div_ceil(2) * 2).min(h & !1);
    (x1 >= x0 + 2 && y1 >= y0 + 2).then(|| (x0, y0, x1 - x0, y1 - y0))
}

/// Filter graph applying `effects` (times shifted by `-offset`) from `[0:v:0]` to `[vout]`.
fn effects_graph(info: &MediaInfo, effects: &[&Effect], offset: f64) -> String {
    let (fw, fh) = (info.width, info.height);
    let mut g = String::new();
    let mut cur = String::from("0:v:0");
    for (i, e) in effects.iter().enumerate() {
        let enable = format!(
            "between(t,{:.6},{:.6})",
            e.time.start - offset,
            e.time.end - offset
        );
        let next = format!("fx{i}");
        let effect = match e.kind {
            EffectKind::Blur { rect, sigma } => {
                let Some((x, y, w, h)) = even_box(rect, fw, fh) else {
                    continue;
                };
                (
                    format!("crop={w}:{h}:{x}:{y},gblur=sigma={sigma:.2}"),
                    x as i64,
                    y as i64,
                )
            }
            EffectKind::Pixelate { rect, block } => {
                let Some((x, y, w, h)) = even_box(rect, fw, fh) else {
                    continue;
                };
                let bw = ((w as f32 / block).round() as u32).max(1);
                let bh = ((h as f32 / block).round() as u32).max(1);
                (
                    format!(
                        "crop={w}:{h}:{x}:{y},scale={bw}:{bh}:flags=area,\
                         scale={w}:{h}:flags=neighbor"
                    ),
                    x as i64,
                    y as i64,
                )
            }
            EffectKind::Magnify {
                source,
                center,
                radius,
                zoom,
            } => {
                let d = ((radius * 2.0).round() as u32 / 2 * 2).max(4);
                let r = d / 2;
                let side = ((d as f32 / zoom).round() as u32 / 2 * 2).clamp(2, fw.min(fh) & !1);
                let corner = |c: f32, frame: u32| {
                    ((c - side as f32 / 2.0).round().max(0.0) as u32).min(frame - side) / 2 * 2
                };
                let (sx, sy) = (corner(source.x, fw), corner(source.y, fh));
                (
                    format!(
                        "crop={side}:{side}:{sx}:{sy},scale={d}:{d}:flags=lanczos,\
                         format=yuva444p,geq=lum='lum(X,Y)':cb='cb(X,Y)':cr='cr(X,Y)':\
                         a='255*clip({r}+0.5-hypot(X+0.5-{r},Y+0.5-{r}),0,1)'"
                    ),
                    (center.x - r as f32).round() as i64,
                    (center.y - r as f32).round() as i64,
                )
            }
        };
        let (chain, x, y) = effect;
        g.push_str(&format!(
            "[{cur}]split[m{i}][s{i}];[s{i}]{chain}[e{i}];\
             [m{i}][e{i}]overlay={x}:{y}:enable='{enable}'[{next}];"
        ));
        cur = next;
    }
    let pix_fmt = match info.pix_fmt.as_str() {
        f @ ("yuv420p" | "yuv422p" | "yuv444p") => f,
        _ => "yuv420p",
    };
    g.push_str(&format!("[{cur}]format={pix_fmt}[vout]"));
    g
}

/// Renders `effects` into a lossless copy of `source` covering `offset .. offset + length`.
fn apply_effects(
    source: &Path,
    info: &MediaInfo,
    (offset, length): (f64, f64),
    effects: &[&Effect],
    dir: &Path,
) -> anyhow::Result<PathBuf> {
    let out = dir.join("effects.mkv");
    let mut args: Vec<String> = Vec::new();
    if offset > 0.0 {
        args.extend(["-ss".into(), format!("{offset:.6}")]);
    }
    args.extend([
        "-t".into(),
        format!("{length:.6}"),
        "-i".into(),
        source.to_string_lossy().into_owned(),
        "-filter_complex".into(),
        effects_graph(info, effects, offset),
        "-map".into(),
        "[vout]".into(),
        "-map".into(),
        "0:a?".into(),
        "-c:a".into(),
        "copy".into(),
    ]);
    if snaptern_media::encoders::has_encoder("libx264") {
        args.extend(["-c:v", "libx264", "-preset", "ultrafast", "-qp", "0"].map(String::from));
    } else {
        args.extend(["-c:v", "ffv1"].map(String::from));
    }
    args.extend(["-y".into(), out.to_string_lossy().into_owned()]);
    FfmpegProcess::spawn(&args, false)
        .and_then(FfmpegProcess::wait)
        .map_err(|e| anyhow!("blur/pixelate/magnify pass failed: {e}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_sizes() {
        assert_eq!(output_format(None, None).unwrap(), VideoFormat::Mp4);
        assert_eq!(
            output_format(None, Some(Path::new("a/b.GIF"))).unwrap(),
            VideoFormat::Gif
        );
        assert_eq!(
            output_format(Some("webm"), Some(Path::new("x.mp4"))).unwrap(),
            VideoFormat::Webm
        );
        assert!(output_format(Some("avi"), None).is_err());
        assert_eq!(output_height(Some("720p")).unwrap(), Some(720));
        assert_eq!(output_height(Some("source")).unwrap(), None);
        assert!(output_height(Some("123")).is_err());
    }

    #[test]
    fn even_boxes_stay_inside() {
        assert_eq!(
            even_box(Rect::new(3.0, 5.0, 10.0, 7.0), 640, 360),
            Some((2, 4, 12, 8))
        );
        assert_eq!(
            even_box(Rect::new(630.0, 350.0, 50.0, 50.0), 640, 360),
            Some((630, 350, 10, 10))
        );
        assert_eq!(even_box(Rect::new(700.0, 0.0, 5.0, 5.0), 640, 360), None);
    }

    #[test]
    fn arrow_stops_at_box_edge() {
        let r = Rect::new(100.0, 100.0, 100.0, 50.0);
        let p = edge_toward(r, Point::new(0.0, 125.0));
        assert_eq!((p.x, p.y), (100.0, 125.0));
    }

    #[test]
    fn text_match_narrows_to_words() {
        let lines = vec![snaptern_ml::TextLine {
            text: "Start free trial".into(),
            bbox: Rect::new(0.0, 10.0, 160.0, 20.0),
            confidence: 1.0,
        }];
        let target = Target {
            text: "FREE".into(),
            index: 0,
        };
        let r = find_text(&lines, &target).unwrap();
        assert_eq!((r.x, r.width), (60.0, 40.0));
        let second = Target {
            text: "free".into(),
            index: 1,
        };
        assert!(find_text(&lines, &second).is_none());
    }
}
