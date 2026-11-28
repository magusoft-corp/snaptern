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

/// Background frame around the image (gradient, padding, rounded corners, shadow).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BackdropSpec {
    /// Named gradient preset (see `image_ops::backdrop_presets`).
    #[serde(default)]
    pub preset: Option<String>,
    /// Custom gradient colors (2+) instead of a preset; one color = solid.
    #[serde(default)]
    pub colors: Option<Vec<String>>,
    /// Gradient angle in degrees (default 135).
    #[serde(default)]
    pub angle: Option<f32>,
    #[serde(default)]
    pub padding: Option<f32>,
    /// Corner radius of the image.
    #[serde(default)]
    pub radius: Option<f32>,
    #[serde(default)]
    pub shadow: Option<bool>,
    /// Output aspect ratio, e.g. "16:9", "1:1", "4:5" (padding grows to fit).
    #[serde(default)]
    pub aspect: Option<String>,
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
    Annotation, Backdrop, Background, Color, Document, LineStyle, Point, Rect, Shape, Style,
    TextAlign,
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
    if ratio.is_finite() && ratio > 0.0 {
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
                let img = image::open(path)
                    .with_context(|| format!("cannot open image {path:?}"))?
                    .into_rgba8();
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

/// The built-in gradient called `name` (case-insensitive, see [`BACKDROP_PRESETS`]).
pub fn backdrop_preset(name: &str) -> Result<Background> {
    let index = BACKDROP_PRESETS
        .iter()
        .position(|p| p.eq_ignore_ascii_case(name.trim()))
        .ok_or_else(|| {
            anyhow!(
                "unknown backdrop preset {name:?} (one of: {})",
                BACKDROP_PRESETS.join(", ")
            )
        })?;
    Ok(Background::presets().swap_remove(index))
}

/// Backdrop for an image of `width × height` (after crop). Defaults: the
/// [`DEFAULT_BACKDROP_PRESET`] gradient, padding 6 % of the longer side, rounded
/// corners and a soft shadow. With 3+ colors only the first and last are used.
pub fn backdrop(spec: &BackdropSpec, width: u32, height: u32) -> Result<Backdrop> {
    let s = size_scale(width, height);
    let mut background = match (&spec.colors, &spec.preset) {
        (Some(colors), _) if !colors.is_empty() => {
            let first = parse_color(&colors[0])?;
            let last = parse_color(&colors[colors.len() - 1])?;
            if colors.len() == 1 {
                Background::Solid { color: first }
            } else {
                Background::Gradient {
                    from: first,
                    to: last,
                    angle: 135.0,
                }
            }
        }
        (_, Some(name)) => backdrop_preset(name)?,
        _ => backdrop_preset(DEFAULT_BACKDROP_PRESET)?,
    };
    if let (Some(a), Background::Gradient { angle, .. }) = (spec.angle, &mut background) {
        *angle = a;
    }
    let longer = width.max(height) as f32;
    Ok(Backdrop {
        enabled: true,
        background,
        padding: spec.padding.unwrap_or((longer * 0.06).round()).max(0.0),
        corner_radius: spec.radius.unwrap_or((12.0 * s).round()).max(0.0),
        shadow: if spec.shadow.unwrap_or(true) {
            0.6
        } else {
            0.0
        },
        aspect: spec.aspect.as_deref().map(parse_aspect).transpose()?,
        ..Backdrop::default()
    })
}

/// Output size of a `width × height` image on `backdrop` (same math as the renderer).
pub fn backdrop_size(width: u32, height: u32, backdrop: &Backdrop) -> (u32, u32) {
    let double = (backdrop.padding.max(0.0).ceil() as u32).saturating_mul(2);
    let (mut w, mut h) = (width.saturating_add(double), height.saturating_add(double));
    if let Some(aspect) = backdrop.aspect.filter(|a| a.is_finite() && *a > 0.0) {
        let (wf, hf, aspect) = (f64::from(w), f64::from(h), f64::from(aspect));
        if wf / hf < aspect {
            w = (hf * aspect).round().max(wf) as u32;
        } else {
            h = (wf / aspect).round().max(hf) as u32;
        }
    }
    (w, h)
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
        doc.state.backdrop = backdrop(b, vw, vh)?;
    }
    Ok((doc, resolver.warnings))
}
