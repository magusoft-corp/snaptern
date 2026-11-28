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
        rect: RectSpec,
        #[serde(default)]
        padding: f32,
        #[serde(flatten)]
        style: StyleSpec,
    },
    /// Semi-transparent marker over a box (e.g. a line of text).
    Highlight {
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
        rect: RectSpec,
        #[serde(default)]
        radius: Option<f32>,
        #[serde(default)]
        padding: f32,
    },
    Pixelate {
        rect: RectSpec,
        #[serde(default)]
        block: Option<f32>,
        #[serde(default)]
        padding: f32,
    },
    /// Solid box hiding the content.
    Redact {
        rect: RectSpec,
        #[serde(default)]
        padding: f32,
        #[serde(flatten)]
        style: StyleSpec,
    },
    /// Dims everything outside the box.
    Spotlight {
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
    Image {
        path: String,
        rect: [f32; 4],
    },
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
