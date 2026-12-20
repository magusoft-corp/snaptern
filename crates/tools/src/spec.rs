//! JSON specification of annotations, backdrops and timed video overlays.
//!
//! Example (marketing screenshot):
//! ```json
//! {
//!   "annotations": [
//!     { "type": "spotlight", "target": { "text": "Start free trial" }, "padding": 12 },
//!     { "type": "arrow", "from": [1200, 200], "to": { "text": "Start free trial" }, "color": "#FF3B30" },
//!     { "type": "text", "at": [80, 60], "text": "Set up in 2 minutes", "size": 40, "bold": true,
//!       "color": "#FFFFFF", "background": "#111827" },
//!     { "type": "step", "at": { "text": "Email" }, "number": 1 },
//!     { "type": "blur", "rect": [40, 700, 300, 40] }
//!   ],
//!   "crop": [0, 0, 1440, 900],
//!   "backdrop": { "preset": "sunset", "padding": 64, "radius": 14, "shadow": true }
//! }
//! ```
//!
//! CONTRACT: the serde shape of these types is the public CLI/MCP format; keep field names
//! stable. Implementation of resolving and converting to `snaptern_core` types belongs
//! to the image agent (`resolve` / `to_document`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A point given as `[x, y]` pixels, or a text target resolved by OCR (the target box's
/// center; for arrows the nearest edge).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum PointSpec {
    Xy([f32; 2]),
    Target(Target),
}

/// A rectangle given as `[x, y, width, height]` pixels, or a text target resolved by OCR.
/// Annotation fields holding one are named `rect` and also accept `target`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum RectSpec {
    Xywh([f32; 4]),
    Target(Target),
}

/// Something found in the image instead of fixed coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Target {
    /// Text to look for (case-insensitive substring of an OCR line; the matching words'
    /// box is used when the line is longer).
    pub text: String,
    /// Which match to use when the text occurs several times (0 = first in reading order).
    #[serde(default)]
    pub index: usize,
}

/// One annotation. Colors are `#RRGGBB` or `#RRGGBBAA`. `width` is the stroke width in px.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AnnotationSpec {
    Arrow {
        from: PointSpec,
        to: PointSpec,
        /// Bend: 0 = straight, ±0.1…0.5 = curved to the left/right.
        #[serde(default)]
        curve: f32,
        #[serde(default)]
        double_headed: bool,
        #[serde(flatten)]
        style: StyleSpec,
    },
    Line {
        from: PointSpec,
        to: PointSpec,
        #[serde(flatten)]
        style: StyleSpec,
    },
    Rect {
        #[serde(alias = "target")]
        rect: RectSpec,
        #[serde(default)]
        radius: f32,
        /// Extra space around a text target.
        #[serde(default)]
        padding: f32,
        #[serde(flatten)]
        style: StyleSpec,
    },
    Ellipse {
        #[serde(alias = "target")]
        rect: RectSpec,
        #[serde(default)]
        padding: f32,
        #[serde(flatten)]
        style: StyleSpec,
    },
    /// Semi-transparent marker over a box (e.g. a line of text).
    Highlight {
        #[serde(alias = "target")]
        rect: RectSpec,
        #[serde(flatten)]
        style: StyleSpec,
    },
    Freehand {
        points: Vec<[f32; 2]>,
        #[serde(flatten)]
        style: StyleSpec,
    },
    Text {
        at: PointSpec,
        text: String,
        #[serde(default)]
        size: Option<f32>,
        #[serde(default)]
        bold: bool,
        /// Pill background color behind the text.
        #[serde(default)]
        background: Option<String>,
        #[serde(flatten)]
        style: StyleSpec,
    },
    /// Numbered step marker; numbers count up automatically when omitted.
    Step {
        at: PointSpec,
        #[serde(default)]
        number: Option<u32>,
        #[serde(default)]
        radius: Option<f32>,
        #[serde(flatten)]
        style: StyleSpec,
    },
    Blur {
        #[serde(alias = "target")]
        rect: RectSpec,
        #[serde(default)]
        radius: Option<f32>,
        #[serde(default)]
        padding: f32,
    },
    Pixelate {
        #[serde(alias = "target")]
        rect: RectSpec,
        #[serde(default)]
        block: Option<f32>,
        #[serde(default)]
        padding: f32,
    },
    /// Solid box hiding the content.
    Redact {
        #[serde(alias = "target")]
        rect: RectSpec,
        #[serde(default)]
        padding: f32,
        #[serde(flatten)]
        style: StyleSpec,
    },
    /// Dims everything outside the box.
    Spotlight {
        #[serde(alias = "target")]
        rect: RectSpec,
        /// 0…1, default 0.55.
        #[serde(default)]
        dim: Option<f32>,
        #[serde(default)]
        padding: f32,
    },
    /// Circular loupe showing `source` enlarged at `at`.
    Magnify {
        source: PointSpec,
        at: PointSpec,
        #[serde(default)]
        radius: Option<f32>,
        #[serde(default)]
        zoom: Option<f32>,
    },
    /// Another image placed on the canvas (logo, second screenshot).
    Image { path: String, rect: [f32; 4] },
}

/// Shared stroke/fill style; every field optional (Snaptern defaults: red, 5 px).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StyleSpec {
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub width: Option<f32>,
    #[serde(default)]
    pub fill: Option<String>,
    /// 0…1.
    #[serde(default)]
    pub opacity: Option<f32>,
    /// "solid" | "dashed" | "dotted".
    #[serde(default)]
    pub line: Option<String>,
    /// Hand-drawn look.
    #[serde(default)]
    pub sketch: bool,
    #[serde(default)]
    pub shadow: Option<bool>,
}

/// Background frame around the image (gradient, wallpaper, mesh or picture; padding,
/// rounded corners, inset, shadow, border).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BackdropSpec {
    /// Named gradient or procedural wallpaper (see `list_backdrop_presets`).
    #[serde(default)]
    pub preset: Option<String>,
    /// Custom colors instead of a preset: one = solid, two or more = gradient (first and
    /// last) or, with `style: "mesh"`, a smooth mesh of 2–6 colors.
    #[serde(default)]
    pub colors: Option<Vec<String>>,
    /// How `colors` are blended: "linear" (default) or "mesh".
    #[serde(default)]
    pub style: Option<String>,
    /// Seed that places the mesh colors (default 0); change it for a different layout.
    #[serde(default)]
    pub seed: Option<u32>,
    /// Picture file used as the background (scaled to cover); overrides preset and colors.
    #[serde(default)]
    pub image: Option<PathBuf>,
    /// Gradient angle in degrees (default 135).
    #[serde(default)]
    pub angle: Option<f32>,
    /// Gaussian blur of the background in px (useful with `image`; default 0).
    #[serde(default)]
    pub blur: Option<f32>,
    #[serde(default)]
    pub padding: Option<f32>,
    /// Corner radius of the image.
    #[serde(default)]
    pub radius: Option<f32>,
    /// "round" (default) or "continuous" (squircle corners).
    #[serde(default)]
    pub corners: Option<String>,
    /// Space in px between the image and its rounded frame (default 0).
    #[serde(default)]
    pub inset: Option<f32>,
    /// Color of the inset area (default: the average color of the image edge).
    #[serde(default)]
    pub inset_color: Option<String>,
    /// false = no drop shadow (default true).
    #[serde(default)]
    pub shadow: Option<bool>,
    /// Shadow opacity 0–1; setting any shadow_* field switches to an explicit shadow.
    #[serde(default)]
    pub shadow_opacity: Option<f32>,
    /// Shadow softness (Gaussian sigma) in px.
    #[serde(default)]
    pub shadow_blur: Option<f32>,
    /// Downward shadow offset in px.
    #[serde(default)]
    pub shadow_distance: Option<f32>,
    /// Stroke around the image frame.
    #[serde(default)]
    pub border: Option<BorderSpec>,
    /// Output aspect ratio, e.g. "16:9", "1:1", "4:5" (padding grows to fit).
    #[serde(default)]
    pub aspect: Option<String>,
}

/// A stroke drawn on the edge of the backdrop frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BorderSpec {
    /// Width in px.
    pub width: f32,
    /// `#RRGGBB` or `#RRGGBBAA` (default translucent white `#FFFFFF66`).
    #[serde(default)]
    pub color: Option<String>,
}

/// A zoomed stretch of a video (source seconds).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ZoomSpec {
    pub start: f64,
    pub end: f64,
    /// Magnification 1.2–5 (default 2).
    #[serde(default)]
    pub scale: Option<f32>,
    /// Fixed focus, 0–1 across the (cropped) video; omit `x` and `y` to follow the cursor.
    #[serde(default)]
    pub x: Option<f32>,
    #[serde(default)]
    pub y: Option<f32>,
    /// Jump to the zoom instead of animating.
    #[serde(default)]
    pub instant: bool,
}

/// How the cursor of a recording is drawn (needs the `<name>.cursor.json` track that
/// Snaptern records next to the video).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CursorSpec {
    /// "styled" (default: smooth vector cursor drawn from the track; needs a recording made
    /// with the editable cursor), "recorded" (keep the pixels) or "hidden".
    #[serde(default)]
    pub mode: Option<String>,
    /// Size multiplier (default 1 = 24 px at the source size).
    #[serde(default)]
    pub size: Option<f32>,
    /// "off", "rapid", "medium" (default) or "smooth".
    #[serde(default)]
    pub smoothing: Option<String>,
    /// Fade the cursor out after 2 s without movement.
    #[serde(default)]
    pub hide_when_idle: bool,
    /// Click effect: "none" (default), "ring" or "ripple".
    #[serde(default)]
    pub click: Option<String>,
    /// Color of the click effect (`#RRGGBBAA`).
    #[serde(default)]
    pub click_color: Option<String>,
    /// Draw every cursor shape as the arrow.
    #[serde(default)]
    pub always_arrow: bool,
}

/// Screen Studio-style styling of a video: crop, backdrop, zooms, cursor, motion blur and
/// speed. Any of these makes the export compose every frame.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VideoStyleSpec {
    /// `[x, y, width, height]` of the source to keep, in video pixels.
    #[serde(default)]
    pub crop: Option<[f32; 4]>,
    /// Frame around the video (same fields as for images; lengths in video pixels).
    #[serde(default)]
    pub backdrop: Option<BackdropSpec>,
    /// Zoom segments.
    #[serde(default)]
    pub zooms: Vec<ZoomSpec>,
    /// Add zooms around clicks (or, without clicks, where the cursor rests) from the
    /// recording's cursor track.
    #[serde(default)]
    pub auto_zoom: bool,
    /// Styled cursor drawn from the recording's cursor track (size, smoothing, clicks).
    #[serde(default)]
    pub cursor: Option<CursorSpec>,
    /// Motion blur of zooms, pans and the cursor, 0–1 (default 0.5).
    #[serde(default)]
    pub motion_blur: Option<f32>,
    /// What zooms magnify: `video` (default; the backdrop stays in place) or `frame`
    /// (the whole card, so the padding melts away).
    #[serde(default)]
    pub zoom_scope: Option<String>,
    /// `[start, end, rate]` playback-rate changes (rate 0.25–16).
    #[serde(default)]
    pub speed: Vec<[f64; 3]>,
    /// Webcam bubble from `<video>.camera.mp4` (recorded with "Record camera"). Shown by
    /// default when that file exists; `{"enabled": false}` hides it.
    #[serde(default)]
    pub camera: Option<CameraSpec>,
    /// Show the keyboard shortcuts recorded in `<video>.keys.json` (default true when that
    /// file exists).
    #[serde(default)]
    pub keystrokes: Option<bool>,
    /// Burn in captions transcribed from the speech on this computer: Parakeet (25 European
    /// languages) when installed, else Whisper (English). See docs/AUTOMATION.md.
    #[serde(default)]
    pub captions: bool,
    /// Caption line rules: `standard` (default: up to two lines of 42 characters at a
    /// comfortable reading speed), `bbc` (two lines of 37) or `short` (one line, for
    /// vertical videos).
    #[serde(default)]
    pub caption_rules: Option<String>,
    /// Step notes for the parts nobody narrates, e.g. `{"start": 6, "end": 9, "text":
    /// "Click Export"}` (seconds of the source video).
    #[serde(default)]
    pub notes: Vec<NoteSpec>,
    /// Where step notes show: `top` (default) or `bottom`, above the captions.
    #[serde(default)]
    pub notes_position: Option<String>,
}

/// A step note: text shown from `start` to `end` (seconds of the source video).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NoteSpec {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// Background music and the sound of an exported video.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SoundSpec {
    /// Music under the video. Each track loops to the end of the video unless it has a
    /// `length` or `"loop": false`.
    #[serde(default)]
    pub music: Vec<MusicSpec>,
    /// Lower the music while someone speaks (default true).
    #[serde(default)]
    pub ducking: Option<bool>,
    /// How much quieter the music gets under speech, 3–30 dB (default 14).
    #[serde(default)]
    pub ducking_db: Option<f32>,
    /// Voice level change, −12 to 12 dB.
    #[serde(default)]
    pub voice_gain_db: Option<f32>,
    /// Reduce steady background noise (fans, hum) in the voice.
    #[serde(default)]
    pub denoise: bool,
    /// Normalise the loudness to this many LUFS (YouTube plays at −14).
    #[serde(default)]
    pub loudness: Option<f32>,
    /// Caption the music where nobody speaks ("♪ Music ♪"), for viewers who can't hear it.
    #[serde(default)]
    pub music_captions: bool,
}

/// One music track under the video.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MusicSpec {
    pub path: PathBuf,
    /// Second of the exported video where the track starts (default 0).
    #[serde(default)]
    pub start: Option<f64>,
    /// Seconds into the track to start from (default 0).
    #[serde(default)]
    pub offset: Option<f64>,
    /// Play at most this many seconds (default: to the end of the video).
    #[serde(default)]
    pub length: Option<f64>,
    /// Level in dB (default −10, under the voice).
    #[serde(default)]
    pub volume_db: Option<f32>,
    /// Fade-in seconds (default 1).
    #[serde(default)]
    pub fade_in: Option<f64>,
    /// Fade-out seconds (default 2.5).
    #[serde(default)]
    pub fade_out: Option<f64>,
    /// Repeat the track to fill its time (default true).
    #[serde(default, rename = "loop")]
    pub looped: Option<bool>,
    /// cc0, pdm, by, by-sa, by-nc, by-nd, by-nc-sa, by-nc-nd, library, youtube or own.
    /// Default: the licence Snaptern saved next to the track (`<track>.licence.json`).
    #[serde(default)]
    pub licence: Option<String>,
    /// Track title, artist and page, for the credit returned in `credits`.
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
}

/// Webcam picture-in-picture.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CameraSpec {
    /// Show the webcam (default true when the camera video exists).
    #[serde(default)]
    pub enabled: Option<bool>,
    /// circle (default; a pill when the bubble is not square), squircle, rounded or square.
    #[serde(default)]
    pub shape: Option<String>,
    /// Width over height of the bubble, 0.5 to 2 (default 1). The bubble keeps the area
    /// `size` gives it.
    #[serde(default)]
    pub aspect: Option<f32>,
    /// Bubble size as a fraction of the shorter side, 0.1–0.5 (default 0.24).
    #[serde(default)]
    pub size: Option<f32>,
    /// top-left, top-right, bottom-left or bottom-right (default).
    #[serde(default)]
    pub corner: Option<String>,
    /// Centre of the bubble as [x, y] fractions (0-1) of the video width and height, in place
    /// of a corner. The bubble always stays inside the video.
    #[serde(default)]
    pub position: Option<[f32; 2]>,
    /// Mirror the camera (default true).
    #[serde(default)]
    pub mirror: Option<bool>,
    /// What shows behind the person: original (default), blur, remove (the person is cut
    /// out and stands over the video) or replace (with `scene`). Needs the person model; see
    /// docs/AUTOMATION.md.
    #[serde(default)]
    pub background: Option<String>,
    /// The picture behind the person with background replace: backdrop (default, the video's
    /// backdrop), sunset, ocean, mint, graphite or white.
    #[serde(default)]
    pub scene: Option<String>,
    /// Keep the person centred in the bubble, also when they sit to one side of the camera.
    #[serde(default)]
    pub auto_center: Option<bool>,
}

/// Everything applied to one image.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ImageSpec {
    #[serde(default)]
    pub annotations: Vec<AnnotationSpec>,
    /// `[x, y, width, height]` crop applied before the backdrop.
    #[serde(default)]
    pub crop: Option<[f32; 4]>,
    #[serde(default)]
    pub backdrop: Option<BackdropSpec>,
    /// Final scale factor (e.g. 0.5 for a smaller export).
    #[serde(default)]
    pub scale: Option<f32>,
}

/// An annotation shown during part of a video (seconds in the source video).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OverlaySpec {
    pub start: f64,
    pub end: f64,
    #[serde(flatten)]
    pub annotation: AnnotationSpec,
}

// ----- resolving specs into Snaptern documents -------------------------------------------

use anyhow::{Context, Result, anyhow, bail};
use image::RgbaImage;
use snaptern_core::document::ImageId;
use snaptern_core::{
    Annotation, Backdrop, Background, Border, Color, CornerStyle, Document, LineStyle, Point, Rect,
    ShadowStyle, Shape, Style, TextAlign,
};
use snaptern_ml::TextLine;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Stable names of [`Background::presets`], in the same order.
pub const BACKDROP_PRESETS: [&str; 10] = [
    "sunset", "indigo", "ocean", "mint", "peach", "aurora", "lavender", "graphite", "white", "mist",
];

/// Preset used when a backdrop names neither a preset nor colors.
pub const DEFAULT_BACKDROP_PRESET: &str = "indigo";

/// Default stroke color (Snaptern red).
pub const DEFAULT_COLOR: Color = Color::RED;

/// Parses `#RGB`, `#RRGGBB` or `#RRGGBBAA` (the `#` is optional).
pub fn parse_color(value: &str) -> Result<Color> {
    Color::from_hex(value).ok_or_else(|| anyhow!("invalid color {value:?} (use #RRGGBB)"))
}

/// Parses an aspect ratio such as "16:9", "4/5" or "1.91" into width / height.
pub fn parse_aspect(value: &str) -> Result<f32> {
    let bad = || anyhow!("invalid aspect ratio {value:?} (use e.g. \"16:9\")");
    let num = |s: &str| s.trim().parse::<f32>().map_err(|_| bad());
    let ratio = match value.trim().split_once([':', '/', 'x']) {
        Some((w, h)) => num(w)? / num(h)?,
        None => num(value)?,
    };
    // Wider than 10:1 is never a useful frame and would make a giant canvas.
    if ratio.is_finite() && (0.1..=10.0).contains(&ratio) {
        Ok(ratio)
    } else {
        Err(bad())
    }
}

/// Multiplier for default sizes (stroke widths, text, markers) so annotations look the
/// same on an 800 px image and a 2880 px Retina screenshot: 1.0 at 1440 px.
pub fn size_scale(width: u32, height: u32) -> f32 {
    (width.max(height) as f32 / 1440.0).clamp(0.6, 4.0)
}

impl Target {
    fn describe(&self) -> String {
        if self.index > 0 {
            format!("{:?} (match #{})", self.text, self.index)
        } else {
            format!("{:?}", self.text)
        }
    }
}

impl AnnotationSpec {
    /// The `type` name used in JSON.
    pub fn kind(&self) -> &'static str {
        match self {
            AnnotationSpec::Arrow { .. } => "arrow",
            AnnotationSpec::Line { .. } => "line",
            AnnotationSpec::Rect { .. } => "rect",
            AnnotationSpec::Ellipse { .. } => "ellipse",
            AnnotationSpec::Highlight { .. } => "highlight",
            AnnotationSpec::Freehand { .. } => "freehand",
            AnnotationSpec::Text { .. } => "text",
            AnnotationSpec::Step { .. } => "step",
            AnnotationSpec::Blur { .. } => "blur",
            AnnotationSpec::Pixelate { .. } => "pixelate",
            AnnotationSpec::Redact { .. } => "redact",
            AnnotationSpec::Spotlight { .. } => "spotlight",
            AnnotationSpec::Magnify { .. } => "magnify",
            AnnotationSpec::Image { .. } => "image",
        }
    }

    /// Text targets this annotation refers to.
    pub fn targets(&self) -> Vec<&Target> {
        fn point(p: &PointSpec) -> Option<&Target> {
            match p {
                PointSpec::Target(t) => Some(t),
                PointSpec::Xy(_) => None,
            }
        }
        fn rect(r: &RectSpec) -> Option<&Target> {
            match r {
                RectSpec::Target(t) => Some(t),
                RectSpec::Xywh(_) => None,
            }
        }
        match self {
            AnnotationSpec::Arrow { from, to, .. } | AnnotationSpec::Line { from, to, .. } => {
                point(from).into_iter().chain(point(to)).collect()
            }
            AnnotationSpec::Rect { rect: r, .. }
            | AnnotationSpec::Ellipse { rect: r, .. }
            | AnnotationSpec::Highlight { rect: r, .. }
            | AnnotationSpec::Blur { rect: r, .. }
            | AnnotationSpec::Pixelate { rect: r, .. }
            | AnnotationSpec::Redact { rect: r, .. }
            | AnnotationSpec::Spotlight { rect: r, .. } => rect(r).into_iter().collect(),
            AnnotationSpec::Text { at, .. } | AnnotationSpec::Step { at, .. } => {
                point(at).into_iter().collect()
            }
            AnnotationSpec::Magnify { source, at, .. } => {
                point(source).into_iter().chain(point(at)).collect()
            }
            AnnotationSpec::Freehand { .. } | AnnotationSpec::Image { .. } => Vec::new(),
        }
    }
}

impl ImageSpec {
    /// Whether any annotation targets text (OCR is only run then).
    pub fn needs_ocr(&self) -> bool {
        self.annotations.iter().any(|a| !a.targets().is_empty())
    }
}

/// Every case-insensitive occurrence of `query` in the OCR lines, in reading order.
/// Whole-word occurrences win: "Pro" matches the word "Pro", not "Product", unless
/// the text occurs only inside longer words. When the line is longer than the query,
/// the box is estimated from character offsets.
pub fn find_text(lines: &[TextLine], query: &str) -> Vec<Rect> {
    let needle: Vec<char> = query.trim().chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for line in lines {
        let hay: Vec<char> = line.text.chars().flat_map(char::to_lowercase).collect();
        if hay.len() < needle.len() {
            continue;
        }
        let step = line.bbox.width / hay.len() as f32;
        let mut i = 0;
        while i + needle.len() <= hay.len() {
            let end = i + needle.len();
            if hay[i..end] == needle[..] {
                let edge = |c: Option<&char>| c.is_none_or(|c| !c.is_alphanumeric());
                let word = edge(i.checked_sub(1).and_then(|j| hay.get(j))) && edge(hay.get(end));
                let rect = if needle.len() == hay.len() {
                    line.bbox
                } else {
                    Rect::new(
                        line.bbox.x + step * i as f32,
                        line.bbox.y,
                        step * needle.len() as f32,
                        line.bbox.height,
                    )
                };
                found.push((rect, word));
                i = end;
            } else {
                i += 1;
            }
        }
    }
    let whole = found.iter().any(|(_, word)| *word);
    found
        .into_iter()
        .filter(|(_, word)| *word || !whole)
        .map(|(r, _)| r)
        .collect()
}

/// Where the segment from the center of `r` towards `p` leaves `r` (the center when
/// `p` is inside).
pub fn edge_toward(r: Rect, p: Point) -> Point {
    let c = r.center();
    let (dx, dy) = (p.x - c.x, p.y - c.y);
    if r.contains(p) {
        return c;
    }
    let tx = if dx != 0.0 {
        (r.width / 2.0) / dx.abs()
    } else {
        f32::INFINITY
    };
    let ty = if dy != 0.0 {
        (r.height / 2.0) / dy.abs()
    } else {
        f32::INFINITY
    };
    let t = tx.min(ty).min(1.0);
    Point::new(c.x + dx * t, c.y + dy * t)
}

/// A resolved [`PointSpec`]: a fixed point or the (margin-grown) box of a text target.
#[derive(Debug, Clone, Copy)]
enum Anchor {
    Point(Point),
    Box(Rect),
}

impl Anchor {
    fn center(self) -> Point {
        match self {
            Anchor::Point(p) => p,
            Anchor::Box(r) => r.center(),
        }
    }

    fn toward(self, p: Point) -> Point {
        match self {
            Anchor::Point(own) => own,
            Anchor::Box(r) => edge_toward(r, p),
        }
    }
}

/// Converts [`AnnotationSpec`]s into Snaptern annotations with size-aware defaults that
/// match the editor. Text targets are resolved against `lines` (OCR of the image);
/// annotations whose targets cannot be resolved are skipped with a warning.
pub struct Resolver<'a> {
    width: u32,
    height: u32,
    scale: f32,
    lines: Option<&'a [TextLine]>,
    next_step: u32,
    /// Notes about skipped annotations.
    pub warnings: Vec<String>,
}

impl<'a> Resolver<'a> {
    /// `width`/`height` are the image size in pixels; `lines` the OCR result (None when
    /// OCR did not run or is unavailable).
    pub fn new(width: u32, height: u32, lines: Option<&'a [TextLine]>) -> Self {
        Self {
            width,
            height,
            scale: size_scale(width, height),
            lines,
            next_step: 1,
            warnings: Vec::new(),
        }
    }

    /// Default-size multiplier (see [`size_scale`]).
    pub fn scale(&self) -> f32 {
        self.scale
    }

    fn target_box(&mut self, target: &Target, kind: &str) -> Option<Rect> {
        let Some(lines) = self.lines else {
            self.warnings.push(format!(
                "skipped {kind}: text target {} needs OCR, which is not available",
                target.describe()
            ));
            return None;
        };
        let found = find_text(lines, &target.text);
        if let Some(r) = found.get(target.index) {
            return Some(*r);
        }
        self.warnings.push(if found.is_empty() {
            format!("skipped {kind}: text {} not found", target.describe())
        } else {
            format!(
                "skipped {kind}: text {} found only {} time(s)",
                target.describe(),
                found.len()
            )
        });
        None
    }

    /// Breathing room around an OCR box (PP-OCR boxes already include some padding).
    fn margin(&self, r: Rect) -> f32 {
        (r.height * 0.08).max(2.0 * self.scale)
    }

    /// The first candidate inside the image that covers no recognized text, else the
    /// first one inside the image, else the first one.
    fn place(&self, candidates: &[Rect]) -> Rect {
        let image = Rect::new(0.0, 0.0, self.width as f32, self.height as f32);
        let inside = |r: &&Rect| {
            r.x >= 0.0 && r.y >= 0.0 && r.right() <= image.right() && r.bottom() <= image.bottom()
        };
        let clear = |r: &&Rect| {
            self.lines
                .unwrap_or_default()
                .iter()
                .all(|l| l.bbox.intersect(r).is_none())
        };
        candidates
            .iter()
            .filter(inside)
            .find(clear)
            .or_else(|| candidates.iter().find(inside))
            .or(candidates.first())
            .copied()
            .unwrap_or_default()
    }

    fn anchor(&mut self, p: &PointSpec, kind: &str) -> Option<Anchor> {
        match p {
            PointSpec::Xy([x, y]) => Some(Anchor::Point(Point::new(*x, *y))),
            PointSpec::Target(t) => {
                let r = self.target_box(t, kind)?;
                Some(Anchor::Box(r.inflate(self.margin(r))))
            }
        }
    }

    /// A rect spec grown by `padding`; text targets also get a margin. The flag tells
    /// whether it came from a text target.
    fn rect(&mut self, r: &RectSpec, padding: f32, kind: &str) -> Option<(Rect, bool)> {
        match r {
            RectSpec::Xywh([x, y, w, h]) => Some((
                Rect::from_points(Point::new(*x, *y), Point::new(x + w, y + h)).inflate(padding),
                false,
            )),
            RectSpec::Target(t) => {
                let b = self.target_box(t, kind)?;
                Some((b.inflate(self.margin(b) + padding), true))
            }
        }
    }

    fn style(&self, spec: &StyleSpec, width: f32, shadow: bool) -> Result<Style> {
        let line_style = match spec.line.as_deref().map(str::to_ascii_lowercase).as_deref() {
            None | Some("solid") => LineStyle::Solid,
            Some("dashed") => LineStyle::Dashed,
            Some("dotted") => LineStyle::Dotted,
            Some(other) => bail!("invalid line style {other:?} (solid, dashed or dotted)"),
        };
        Ok(Style {
            stroke: spec
                .color
                .as_deref()
                .map(parse_color)
                .transpose()?
                .unwrap_or(DEFAULT_COLOR),
            fill: spec.fill.as_deref().map(parse_color).transpose()?,
            width: spec.width.unwrap_or(width * self.scale).max(0.0),
            opacity: spec.opacity.unwrap_or(1.0).clamp(0.0, 1.0),
            line_style,
            hand_drawn: spec.sketch,
            shadow: spec.shadow.unwrap_or(shadow),
        })
    }

    fn plain() -> Style {
        Style {
            shadow: false,
            ..Style::default()
        }
    }

    /// Converts one annotation. `images` receives embedded images (`type: image`); when
    /// it is None, image annotations are skipped with a warning. The returned
    /// annotation has id 0; the caller assigns ids.
    pub fn annotation(
        &mut self,
        spec: &AnnotationSpec,
        images: Option<&mut BTreeMap<ImageId, Arc<RgbaImage>>>,
    ) -> Result<Option<Annotation>> {
        let kind = spec.kind();
        let s = self.scale;
        let (shape, style) = match spec {
            AnnotationSpec::Arrow {
                from,
                to,
                curve,
                double_headed,
                style,
            } => {
                let (Some(a), Some(b)) = (self.anchor(from, kind), self.anchor(to, kind)) else {
                    return Ok(None);
                };
                let from = a.toward(b.center());
                let to = b.toward(from);
                let control = (curve.abs() > 1e-3).then(|| {
                    let (dx, dy) = (to.x - from.x, to.y - from.y);
                    let mid = Point::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
                    // Positive bends to the left of the direction of travel; the
                    // curve's peak is half the control point's offset.
                    mid.offset(dy * curve * 2.0, -dx * curve * 2.0)
                });
                (
                    Shape::Arrow {
                        from,
                        to,
                        control,
                        double_headed: *double_headed,
                    },
                    self.style(style, 5.0, true)?,
                )
            }
            AnnotationSpec::Line { from, to, style } => {
                let (Some(a), Some(b)) = (self.anchor(from, kind), self.anchor(to, kind)) else {
                    return Ok(None);
                };
                let from = a.toward(b.center());
                let to = b.toward(from);
                (Shape::Line { from, to }, self.style(style, 4.0, true)?)
            }
            AnnotationSpec::Rect {
                rect,
                radius,
                padding,
                style,
            } => {
                let Some((rect, _)) = self.rect(rect, *padding, kind) else {
                    return Ok(None);
                };
                (
                    Shape::Rect {
                        rect,
                        corner_radius: radius.max(0.0),
                    },
                    self.style(style, 4.0, true)?,
                )
            }
            AnnotationSpec::Ellipse {
                rect,
                padding,
                style,
            } => {
                let Some((mut rect, target)) = self.rect(rect, *padding, kind) else {
                    return Ok(None);
                };
                if target {
                    // Circumscribe the text box instead of cutting its corners.
                    let c = rect.center();
                    let (w, h) = (rect.width * 1.25, rect.height * 1.6);
                    rect = Rect::new(c.x - w / 2.0, c.y - h / 2.0, w, h);
                }
                (Shape::Ellipse { rect }, self.style(style, 4.0, true)?)
            }
            AnnotationSpec::Highlight { rect, style: st } => {
                let r = match rect {
                    RectSpec::Xywh(_) => self.rect(rect, 0.0, kind).map(|(r, _)| r),
                    // OCR boxes are loose: a marker 3/4 of their height covers the glyphs.
                    RectSpec::Target(t) => self.target_box(t, kind).map(|b| {
                        let h = b.height * 0.75;
                        Rect::new(b.x, b.center().y - h / 2.0, b.width, h)
                    }),
                };
                let Some(r) = r else { return Ok(None) };
                // The marker is drawn 3.4 × the style width thick with round caps.
                let thick = r.height.min(r.width).max(1.0);
                let inset = thick / 2.0;
                let c = r.center();
                let (from, to) = if r.width >= r.height {
                    (
                        Point::new(r.x + inset, c.y),
                        Point::new(r.right() - inset, c.y),
                    )
                } else {
                    (
                        Point::new(c.x, r.y + inset),
                        Point::new(c.x, r.bottom() - inset),
                    )
                };
                let mut style = self.style(st, 0.0, false)?;
                if st.color.is_none() {
                    style.stroke = Color::YELLOW;
                }
                style.width = thick / 3.4;
                (
                    Shape::Highlighter {
                        points: vec![from, to],
                    },
                    style,
                )
            }
            AnnotationSpec::Freehand { points, style } => {
                if points.is_empty() {
                    self.warnings.push("skipped freehand: no points".into());
                    return Ok(None);
                }
                (
                    Shape::Freehand {
                        points: points.iter().map(|[x, y]| Point::new(*x, *y)).collect(),
                    },
                    self.style(style, 4.0, false)?,
                )
            }
            AnnotationSpec::Text {
                at,
                text,
                size,
                bold,
                background,
                style,
            } => {
                let Some(anchor) = self.anchor(at, kind) else {
                    return Ok(None);
                };
                let font_size = size.unwrap_or(28.0 * s).max(1.0);
                let background = background.as_deref().map(parse_color).transpose()?;
                let mut st = self.style(style, 4.0, background.is_none())?;
                if style.color.is_none()
                    && let Some(bg) = background
                {
                    st.stroke = readable_on(bg);
                }
                // A pill extends beyond the text by these insets (see snaptern-render).
                let (px, py) = if background.is_some() {
                    (font_size * 0.42, font_size * 0.16)
                } else {
                    (0.0, 0.0)
                };
                let (tw, th) = snaptern_render::text_size(text, font_size, *bold);
                let origin = match anchor {
                    Anchor::Point(p) => Point::new(p.x + px, p.y + py),
                    Anchor::Box(r) => {
                        // Beside the target where it covers no other text: right, left,
                        // below or above.
                        let (w, h) = (tw + 2.0 * px, th + 2.0 * py);
                        let gap = 10.0 * s;
                        let cy = r.center().y - h / 2.0;
                        let spot = self.place(&[
                            Rect::new(r.right() + gap, cy, w, h),
                            Rect::new(r.x - gap - w, cy, w, h),
                            Rect::new(r.x, r.bottom() + gap, w, h),
                            Rect::new(r.x, r.y - gap - h, w, h),
                        ]);
                        Point::new(spot.x + px, spot.y + py)
                    }
                };
                (
                    Shape::Text {
                        origin,
                        text: text.clone(),
                        font_size,
                        bold: *bold,
                        align: TextAlign::Left,
                        background,
                    },
                    st,
                )
            }
            AnnotationSpec::Step {
                at,
                number,
                radius,
                style,
            } => {
                let Some(anchor) = self.anchor(at, kind) else {
                    return Ok(None);
                };
                let number = number.unwrap_or(self.next_step);
                self.next_step = number.saturating_add(1);
                let radius = radius.unwrap_or(20.0 * s).max(1.0);
                let mut st = self.style(style, 4.0, true)?;
                if st.fill.is_none() {
                    st.fill = Some(st.stroke);
                }
                let center = match anchor {
                    Anchor::Point(p) => p,
                    // Beside the target where it covers no text: left, right, above
                    // or below.
                    Anchor::Box(r) => {
                        let (d, c) = (radius * 1.15, r.center());
                        let at = |x: f32, y: f32| {
                            Rect::new(x - radius, y - radius, 2.0 * radius, 2.0 * radius)
                        };
                        self.place(&[
                            at(r.x - d, c.y),
                            at(r.right() + d, c.y),
                            at(c.x, r.y - d),
                            at(c.x, r.bottom() + d),
                        ])
                        .center()
                    }
                };
                (
                    Shape::Counter {
                        center,
                        number,
                        radius,
                    },
                    st,
                )
            }
            AnnotationSpec::Blur {
                rect,
                radius,
                padding,
            } => {
                let Some((rect, _)) = self.rect(rect, *padding, kind) else {
                    return Ok(None);
                };
                let radius = radius.unwrap_or(14.0 * s).max(1.0);
                (Shape::Blur { rect, radius }, Self::plain())
            }
            AnnotationSpec::Pixelate {
                rect,
                block,
                padding,
            } => {
                let Some((rect, _)) = self.rect(rect, *padding, kind) else {
                    return Ok(None);
                };
                let block = block.unwrap_or(12.0 * s).max(2.0);
                (Shape::Pixelate { rect, block }, Self::plain())
            }
            AnnotationSpec::Redact {
                rect,
                padding,
                style,
            } => {
                let Some((rect, _)) = self.rect(rect, *padding, kind) else {
                    return Ok(None);
                };
                let mut st = self.style(style, 0.0, false)?;
                if style.color.is_none() {
                    st.stroke = Color::BLACK;
                }
                st.fill = Some(st.fill.unwrap_or(st.stroke));
                (Shape::Redact { rect }, st)
            }
            AnnotationSpec::Spotlight { rect, dim, padding } => {
                let Some((rect, _)) = self.rect(rect, *padding, kind) else {
                    return Ok(None);
                };
                let dim = dim.unwrap_or(0.55).clamp(0.0, 1.0);
                (Shape::Spotlight { rect, dim }, Self::plain())
            }
            AnnotationSpec::Magnify {
                source,
                at,
                radius,
                zoom,
            } => {
                let (Some(src), Some(at)) = (self.anchor(source, kind), self.anchor(at, kind))
                else {
                    return Ok(None);
                };
                let style = Style {
                    stroke: Color::WHITE,
                    width: 4.0 * s,
                    ..Style::default()
                };
                (
                    Shape::Magnifier {
                        source: src.center(),
                        center: at.center(),
                        radius: radius.unwrap_or(90.0 * s).max(4.0),
                        zoom: zoom.unwrap_or(2.0).clamp(1.0, 16.0),
                    },
                    style,
                )
            }
            AnnotationSpec::Image { path, rect } => {
                let Some(images) = images else {
                    self.warnings
                        .push(format!("skipped image {path:?}: not supported here"));
                    return Ok(None);
                };
                let img = snaptern_media::image_codec::open_image(path.as_ref())
                    .with_context(|| format!("cannot open image {path:?}"))?;
                let [x, y, mut w, mut h] = *rect;
                let (iw, ih) = (img.width() as f32, img.height() as f32);
                match (w > 0.0, h > 0.0) {
                    (false, false) => (w, h) = (iw, ih),
                    (true, false) => h = w * ih / iw.max(1.0),
                    (false, true) => w = h * iw / ih.max(1.0),
                    (true, true) => {}
                }
                let image_id = images.keys().next_back().copied().unwrap_or(0) + 1;
                images.insert(image_id, Arc::new(img));
                let rect = Rect::new(x, y, w, h);
                (Shape::Image { image_id, rect }, Self::plain())
            }
        };
        Ok(Some(Annotation::new(0, shape, style)))
    }
}

/// Near-black or white, whichever reads better on `bg`.
pub fn readable_on(bg: Color) -> Color {
    let dark = Color::rgb(0x11, 0x18, 0x27);
    if dark.contrast_ratio(bg) >= Color::WHITE.contrast_ratio(bg) {
        dark
    } else {
        Color::WHITE
    }
}

/// Names of the built-in procedural wallpapers (accepted by `preset`, like the gradients).
pub fn wallpaper_presets() -> Vec<&'static str> {
    snaptern_render::wallpaper_names().to_vec()
}

/// The built-in gradient or wallpaper called `name` (case-insensitive, see
/// [`BACKDROP_PRESETS`] and [`wallpaper_presets`]).
pub fn backdrop_preset(name: &str) -> Result<Background> {
    let name = name.trim();
    if let Some(index) = BACKDROP_PRESETS
        .iter()
        .position(|p| p.eq_ignore_ascii_case(name))
    {
        return Ok(Background::presets().swap_remove(index));
    }
    if let Some(wallpaper) = wallpaper_presets()
        .into_iter()
        .find(|w| w.eq_ignore_ascii_case(name))
    {
        return Ok(Background::Wallpaper {
            name: wallpaper.to_owned(),
        });
    }
    let mut all: Vec<&str> = BACKDROP_PRESETS.to_vec();
    all.extend(wallpaper_presets());
    Err(anyhow!(
        "unknown backdrop preset {name:?} (one of: {})",
        all.join(", ")
    ))
}

/// Backdrop for an image of `width × height` (after crop). Defaults: the
/// [`DEFAULT_BACKDROP_PRESET`] gradient, padding 6 % of the longer side, rounded
/// corners and a soft shadow. With 3+ colors only the first and last are used (unless
/// `style` is "mesh"). Fails for `image` backdrops, which need somewhere to keep the
/// picture: use [`backdrop_with_images`].
pub fn backdrop(spec: &BackdropSpec, width: u32, height: u32) -> Result<Backdrop> {
    backdrop_with_images(spec, width, height, &mut |path: &Path| {
        bail!(
            "a backdrop image ({}) is not supported here",
            path.display()
        )
    })
}

/// Like [`backdrop`]; `add_image` stores the picture of an `image` backdrop and returns
/// the id that `Background::Image` refers to.
pub fn backdrop_with_images(
    spec: &BackdropSpec,
    width: u32,
    height: u32,
    add_image: &mut dyn FnMut(&Path) -> Result<ImageId>,
) -> Result<Backdrop> {
    let s = size_scale(width, height);
    let mesh = match spec.style.as_deref().map(|v| v.trim().to_ascii_lowercase()) {
        None => false,
        Some(v) if v.is_empty() || v == "linear" => false,
        Some(v) if v == "mesh" => true,
        Some(v) => bail!("unknown backdrop style {v:?} (use \"linear\" or \"mesh\")"),
    };
    let mut background = match (&spec.image, &spec.colors, &spec.preset) {
        (Some(path), _, _) => Background::Image {
            image: add_image(path)?,
        },
        (None, Some(colors), _) if !colors.is_empty() => {
            let parsed = colors
                .iter()
                .map(|c| parse_color(c))
                .collect::<Result<Vec<_>>>()?;
            if parsed.len() == 1 {
                Background::Solid { color: parsed[0] }
            } else if mesh {
                if parsed.len() > 6 {
                    bail!("a mesh backdrop takes 2 to 6 colors, got {}", parsed.len());
                }
                Background::Mesh {
                    colors: parsed,
                    seed: spec.seed.unwrap_or(0),
                }
            } else {
                Background::Gradient {
                    from: parsed[0],
                    to: parsed[parsed.len() - 1],
                    angle: 135.0,
                }
            }
        }
        (None, _, Some(name)) => backdrop_preset(name)?,
        _ => backdrop_preset(DEFAULT_BACKDROP_PRESET)?,
    };
    if let (Some(a), Background::Gradient { angle, .. }) = (spec.angle, &mut background) {
        *angle = a;
    }
    let shadow_on = spec.shadow.unwrap_or(true);
    let explicit_shadow = spec.shadow_opacity.is_some()
        || spec.shadow_blur.is_some()
        || spec.shadow_distance.is_some();
    let shadow_style = (shadow_on && explicit_shadow).then(|| {
        let d = ShadowStyle::default();
        ShadowStyle {
            opacity: spec.shadow_opacity.unwrap_or(d.opacity).clamp(0.0, 1.0),
            blur: spec.shadow_blur.unwrap_or(d.blur).max(0.0),
            distance: spec.shadow_distance.unwrap_or(d.distance),
            angle: d.angle,
        }
    });
    let corner_style = match spec
        .corners
        .as_deref()
        .map(|v| v.trim().to_ascii_lowercase())
    {
        None => CornerStyle::Round,
        Some(v) if v.is_empty() || v == "round" => CornerStyle::Round,
        Some(v) if v == "continuous" || v == "squircle" => CornerStyle::Continuous,
        Some(v) => bail!("unknown corners {v:?} (use \"round\" or \"continuous\")"),
    };
    let border = spec
        .border
        .as_ref()
        .filter(|b| b.width > 0.0)
        .map(|b| -> Result<Border> {
            Ok(Border {
                width: b.width,
                color: match &b.color {
                    Some(c) => parse_color(c)?,
                    None => Color::rgba(255, 255, 255, 102),
                },
            })
        })
        .transpose()?;
    let longer = width.max(height) as f32;
    // Lengths beyond a few image sizes only make huge canvases (memory) or slow blurs.
    let limit = (longer * 4.0).clamp(64.0, 8192.0);
    let length = |what: &str, v: f32| -> Result<f32> {
        if !v.is_finite() || v > limit {
            bail!("{what} {v} is too large (at most {limit:.0} px for this image)");
        }
        Ok(v.max(0.0))
    };
    let padding = length("padding", spec.padding.unwrap_or((longer * 0.06).round()))?;
    let inset = length("inset", spec.inset.unwrap_or(0.0))?;
    let blur = spec.blur.unwrap_or(0.0);
    if !blur.is_finite() || blur > 500.0 {
        bail!("blur {blur} is too large (at most 500 px)");
    }
    Ok(Backdrop {
        enabled: true,
        background,
        padding,
        corner_radius: spec.radius.unwrap_or((12.0 * s).round()).max(0.0),
        shadow: if shadow_on { 0.6 } else { 0.0 },
        aspect: spec.aspect.as_deref().map(parse_aspect).transpose()?,
        background_blur: blur.max(0.0),
        inset,
        inset_color: spec.inset_color.as_deref().map(parse_color).transpose()?,
        shadow_style,
        border,
        corner_style,
    })
}

/// Output size of a `width × height` image on `backdrop` ([`Backdrop::layout`]).
pub fn backdrop_size(width: u32, height: u32, backdrop: &Backdrop) -> (u32, u32) {
    let canvas = Backdrop {
        enabled: true,
        ..backdrop.clone()
    }
    .layout(width, height)
    .canvas;
    (canvas.width, canvas.height)
}

/// Opens a backdrop picture.
pub fn load_backdrop_image(path: &Path) -> Result<RgbaImage> {
    snaptern_media::image_codec::open_image(path)
        .with_context(|| format!("cannot open backdrop image {}", path.display()))
}

/// Builds an editable document from `base` and `spec` (annotations, crop, backdrop).
/// `lines` is the OCR of `base` for text targets. Returns the document and warnings
/// about skipped annotations. The final `scale` is not part of the document.
pub fn to_document(
    spec: &ImageSpec,
    base: RgbaImage,
    lines: Option<&[TextLine]>,
) -> Result<(Document, Vec<String>)> {
    let (w, h) = base.dimensions();
    let mut doc = Document::new(base);
    let mut resolver = Resolver::new(w, h, lines);
    for a in &spec.annotations {
        if let Some(mut annotation) = resolver.annotation(a, Some(&mut doc.images))? {
            annotation.id = doc.state.next_id;
            doc.state.next_id += 1;
            doc.state.annotations.push(annotation);
        }
    }
    if let Some([x, y, cw, ch]) = spec.crop {
        let crop = Rect::new(x, y, cw, ch)
            .intersect(&doc.canvas_rect())
            .filter(|r| r.width >= 1.0 && r.height >= 1.0)
            .ok_or_else(|| anyhow!("crop {:?} is outside the {w}×{h} image", spec.crop))?;
        doc.state.crop = Some(crop);
    }
    if let Some(b) = &spec.backdrop {
        let visible = doc.visible_rect();
        let (vw, vh) = (visible.width.round() as u32, visible.height.round() as u32);
        let images = &mut doc.images;
        doc.state.backdrop = backdrop_with_images(b, vw, vh, &mut |path: &Path| {
            let img = load_backdrop_image(path)?;
            let id = images.keys().next_back().copied().unwrap_or(0) + 1;
            images.insert(id, Arc::new(img));
            Ok(id)
        })?;
    }
    Ok((doc, resolver.warnings))
}
