//! Editor model: document, tools, pointer gestures, selection and undo/redo.
//! Pure logic (no Slint), so every interaction is unit-testable.

use image::RgbaImage;
use snaptern_core::annotation::recognize_shape;
use snaptern_core::color::{average_color, darkest_color};
use snaptern_core::snap::{Guide, Snapper, grid_spacing};
use snaptern_core::{
    Annotation, AnnotationId, Color, DocState, Document, History, LineStyle, Point, Rect, Shape,
    Style, TextAlign,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const HISTORY_LIMIT: usize = 200;
/// How long the pointer must rest for Draw & Hold shape recognition.
pub const HOLD_DELAY: Duration = Duration::from_millis(600);
/// Consecutive edits of the same inspector control within this window merge into one undo step.
const COALESCE: Duration = Duration::from_millis(900);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Select,
    Arrow,
    Line,
    Rect,
    Ellipse,
    Pen,
    Highlighter,
    Text,
    Counter,
    Blur,
    Pixelate,
    Redact,
    Spotlight,
    Magnifier,
    Ruler,
    Crop,
    ColorPicker,
}

impl Tool {
    /// Toolbar order (the Slint side lists icons in the same order).
    pub const ALL: [Tool; 17] = [
        Tool::Select,
        Tool::Arrow,
        Tool::Line,
        Tool::Rect,
        Tool::Ellipse,
        Tool::Pen,
        Tool::Highlighter,
        Tool::Text,
        Tool::Counter,
        Tool::Blur,
        Tool::Pixelate,
        Tool::Redact,
        Tool::Spotlight,
        Tool::Magnifier,
        Tool::Ruler,
        Tool::Crop,
        Tool::ColorPicker,
    ];

    pub fn index(self) -> usize {
        Tool::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }

    pub fn from_index(i: usize) -> Tool {
        Tool::ALL.get(i).copied().unwrap_or(Tool::Select)
    }

    pub fn shortcut(self) -> char {
        match self {
            Tool::Select => 'v',
            Tool::Arrow => 'a',
            Tool::Line => 'l',
            Tool::Rect => 'r',
            Tool::Ellipse => 'o',
            Tool::Pen => 'p',
            Tool::Highlighter => 'h',
            Tool::Text => 't',
            Tool::Counter => 'n',
            Tool::Blur => 'b',
            Tool::Pixelate => 'x',
            Tool::Redact => 'k',
            Tool::Spotlight => 's',
            Tool::Magnifier => 'm',
            Tool::Ruler => 'u',
            Tool::Crop => 'c',
            Tool::ColorPicker => 'i',
        }
    }

    pub fn from_shortcut(c: char) -> Option<Tool> {
        let c = c.to_ascii_lowercase();
        Tool::ALL.iter().copied().find(|t| t.shortcut() == c)
    }

    pub fn name(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Arrow => "Arrow",
            Tool::Line => "Line",
            Tool::Rect => "Rectangle",
            Tool::Ellipse => "Ellipse",
            Tool::Pen => "Pen",
            Tool::Highlighter => "Highlighter",
            Tool::Text => "Text",
            Tool::Counter => "Step",
            Tool::Blur => "Blur",
            Tool::Pixelate => "Pixelate",
            Tool::Redact => "Redact",
            Tool::Spotlight => "Spotlight",
            Tool::Magnifier => "Magnifier",
            Tool::Ruler => "Ruler",
            Tool::Crop => "Crop",
            Tool::ColorPicker => "Color Picker",
        }
    }

    /// Status bar hint, with modifier and key names the platform way.
    pub fn hint(self) -> String {
        let shift = super::tips::key("shift");
        match self {
            Tool::Select => format!(
                "Click to select · drag to move · {} moves freely · {} deletes",
                super::tips::key("alt"),
                super::tips::key("backspace")
            ),
            Tool::Arrow => {
                format!("Drag to draw · {shift} snaps to 45° · drag the middle handle to curve")
            }
            Tool::Line => format!("Drag to draw · {shift} snaps to 45°"),
            Tool::Rect => format!("Drag to draw · {shift} for a square"),
            Tool::Ellipse => format!("Drag to draw · {shift} for a circle"),
            Tool::Pen => "Draw freely · hold still to turn the stroke into a shape".into(),
            Tool::Highlighter => "Drag across text to highlight it".into(),
            Tool::Text => "Click to add text · double-click text to edit".into(),
            Tool::Counter => "Click to place numbered steps".into(),
            Tool::Blur => "Drag over the area to blur".into(),
            Tool::Pixelate => "Drag over the area to pixelate".into(),
            Tool::Redact => "Drag to cover content with a solid box".into(),
            Tool::Spotlight => "Drag to highlight an area and dim the rest".into(),
            Tool::Magnifier => "Press on the detail, drag to place the loupe".into(),
            Tool::Ruler => format!("Drag to measure · {shift} snaps to 45°"),
            Tool::Crop => format!(
                "Drag the handles · {} to apply · {} to cancel",
                super::tips::key("return"),
                super::tips::key("escape")
            ),
            Tool::ColorPicker => {
                format!("Click to pick · {shift}-click for background · drag for area colors")
            }
        }
    }

    /// Which tool's style controls apply to an existing shape.
    pub fn for_shape(shape: &Shape) -> Tool {
        match shape {
            Shape::Arrow { .. } => Tool::Arrow,
            Shape::Line { .. } => Tool::Line,
            Shape::Rect { .. } => Tool::Rect,
            Shape::Ellipse { .. } => Tool::Ellipse,
            Shape::Freehand { .. } => Tool::Pen,
            Shape::Highlighter { .. } => Tool::Highlighter,
            Shape::Text { .. } => Tool::Text,
            Shape::Counter { .. } => Tool::Counter,
            Shape::Blur { .. } => Tool::Blur,
            Shape::Pixelate { .. } => Tool::Pixelate,
            Shape::Redact { .. } => Tool::Redact,
            Shape::Spotlight { .. } => Tool::Spotlight,
            Shape::Magnifier { .. } => Tool::Magnifier,
            Shape::Measure { .. } => Tool::Ruler,
            Shape::Image { .. } => Tool::Select,
        }
    }
}

/// Which inspector controls make sense for a tool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub color: bool,
    pub width: bool,
    pub fill: bool,
    pub line_style: bool,
    pub hand_drawn: bool,
    pub shadow: bool,
    pub text: bool,
    /// Blur radius, pixel size, spotlight dim or magnifier zoom.
    pub amount: Option<&'static str>,
}

impl Capabilities {
    pub fn of(tool: Tool) -> Self {
        use Tool::*;
        Capabilities {
            color: !matches!(
                tool,
                Select | Blur | Pixelate | Spotlight | Crop | ColorPicker
            ),
            width: matches!(
                tool,
                Arrow | Line | Rect | Ellipse | Pen | Highlighter | Counter | Magnifier | Ruler
            ),
            fill: matches!(tool, Rect | Ellipse),
            line_style: matches!(tool, Arrow | Line | Rect | Ellipse | Pen | Ruler),
            hand_drawn: matches!(tool, Arrow | Line | Rect | Ellipse | Text),
            shadow: matches!(
                tool,
                Arrow | Line | Rect | Ellipse | Pen | Text | Counter | Magnifier
            ),
            text: tool == Text,
            amount: match tool {
                Blur => Some("Blur radius"),
                Pixelate => Some("Pixel size"),
                Spotlight => Some("Dim"),
                Magnifier => Some("Zoom"),
                _ => None,
            },
        }
    }

    pub fn any(&self) -> bool {
        self.color || self.width || self.amount.is_some() || self.text
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub cmd: bool,
}

/// What the UI must do after a pointer event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    None,
    /// Show the inline text editor for this annotation.
    EditText(AnnotationId),
    /// A color was picked; show the color inspector.
    ColorPicked,
}

#[derive(Debug, Clone)]
enum Drag {
    Create {
        id: AnnotationId,
        start: Point,
    },
    Freehand {
        id: AnnotationId,
        anchor: Point,
        since: Instant,
    },
    /// Freehand stroke that was turned into a clean shape; ignore further motion.
    Recognized,
    /// `moved` is how far the shape has moved since the press at `start`, after snapping.
    Move {
        id: AnnotationId,
        start: Point,
        moved: Point,
    },
    Handle {
        id: AnnotationId,
        index: usize,
        /// Where the shown handle sits relative to the point it moves (see [`handle_points`]).
        offset: Point,
    },
    CropNew {
        start: Point,
    },
    CropMove {
        last: Point,
    },
    CropHandle {
        index: usize,
    },
    ColorArea {
        start: Point,
    },
}

/// Color picker results shown in the inspector.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ColorProbe {
    pub picked: Option<Color>,
    pub average: Option<Color>,
    pub darkest: Option<Color>,
    /// Text color for the contrast checker.
    pub fg: Option<Color>,
    /// Background color for the contrast checker.
    pub bg: Option<Color>,
    /// Area being measured (canvas space), shown on the canvas.
    pub area: Option<Rect>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextDefaults {
    pub font_size: f32,
    pub bold: bool,
    pub background: Option<Color>,
    pub align: TextAlign,
}

/// See [`Editor::save_target`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveTarget {
    Image(PathBuf),
    Project(PathBuf),
    New,
}

pub struct Editor {
    pub doc: Document,
    history: History,
    /// Parallel to `history`: the base image replaced by each undo step, if any.
    base_undo: Vec<Option<Arc<RgbaImage>>>,
    base_redo: Vec<Option<Arc<RgbaImage>>>,
    pub tool: Tool,
    pub selected: Option<AnnotationId>,
    /// Gap between a shape and its handles in canvas pixels ([`HANDLE_GAP`] screen pixels).
    pub handle_gap: f32,
    /// How close, in canvas pixels, a dragged shape must come to a guide to snap to it.
    pub snap_tol: f32,
    /// Show the grid and snap shapes to it.
    pub grid: bool,
    /// Smart guides the shape being dragged lines up with.
    pub guides: Vec<Guide>,
    styles: HashMap<Tool, Style>,
    amounts: HashMap<Tool, f32>,
    pub text: TextDefaults,
    drag: Option<Drag>,
    gesture_before: Option<DocState>,
    last_edit: Option<(String, Instant)>,
    /// Crop rect being edited while the crop tool is active.
    pub crop_draft: Option<Rect>,
    /// Width / height ratio the crop keeps (None = free).
    pub crop_aspect: Option<f32>,
    /// Text annotation being edited inline (not drawn by the renderer).
    pub editing: Option<AnnotationId>,
    /// Bumped on every change that affects rendering.
    pub generation: u64,
    /// Bumped when the base image is replaced (renderer caches must be dropped).
    pub base_generation: u64,
    pub color: ColorProbe,
    /// Last measured ruler, in canvas pixels.
    pub ruler: Option<(Point, Point)>,
    /// File this document was opened from or last saved to.
    pub path: Option<PathBuf>,
    /// The document as it was when opened or last saved, to tell whether it has
    /// unsaved changes (undoing back to it counts as unchanged).
    saved: (DocState, Arc<RgbaImage>),
}

/// Corner radius of a new rectangle drawn with a `width` stroke.
pub fn rect_corner_radius(width: f32) -> f32 {
    (width * 2.0).max(12.0)
}

/// Screen pixels between a shape's outline and its selection handles.
pub const HANDLE_GAP: f32 = 2.0;

/// Where the handles of `a` are shown and grabbed: [`Annotation::handles`] moved out of
/// the shape by half its stroke plus `gap` (canvas pixels), so they never cover it.
pub fn handle_points(a: &Annotation, gap: f32) -> Vec<Point> {
    a.handles()
        .iter()
        .zip(handle_offsets(a, gap))
        .map(|(h, o)| Point::new(h.x + o.x, h.y + o.y))
        .collect()
}

fn handle_offsets(a: &Annotation, gap: f32) -> Vec<Point> {
    let half = a.style.width.max(0.0) / 2.0;
    match &a.shape {
        Shape::Arrow { from, to, .. } | Shape::Line { from, to } | Shape::Measure { from, to } => {
            let d = half + gap;
            let away = |p: &Point, other: &Point| {
                let len = p.distance(*other);
                if len < 1e-3 {
                    Point::new(0.0, 0.0)
                } else {
                    Point::new((p.x - other.x) / len * d, (p.y - other.y) / len * d)
                }
            };
            let mut v = vec![away(from, to), away(to, from)];
            // The arrow's bend handle stays on the curve.
            v.resize(a.handles().len(), Point::new(0.0, 0.0));
            v
        }
        Shape::Rect { .. }
        | Shape::Ellipse { .. }
        | Shape::Blur { .. }
        | Shape::Pixelate { .. }
        | Shape::Redact { .. }
        | Shape::Spotlight { .. }
        | Shape::Image { .. } => {
            let stroked = matches!(a.shape, Shape::Rect { .. } | Shape::Ellipse { .. });
            let d = gap + if stroked { half } else { 0.0 };
            vec![
                Point::new(-d, -d),
                Point::new(d, -d),
                Point::new(d, d),
                Point::new(-d, d),
            ]
        }
        _ => vec![Point::new(0.0, 0.0); a.handles().len()],
    }
}

/// The box of a shape resized by its four corner handles
/// (top-left, top-right, bottom-right, bottom-left).
fn corner_rect(shape: &Shape) -> Option<Rect> {
    match shape {
        Shape::Rect { rect, .. }
        | Shape::Ellipse { rect }
        | Shape::Blur { rect, .. }
        | Shape::Pixelate { rect, .. }
        | Shape::Redact { rect }
        | Shape::Spotlight { rect, .. }
        | Shape::Image { rect, .. } => Some(*rect),
        _ => None,
    }
}

/// Where corner handle `index` of `rect` goes for a pointer at `p` grabbed `offset` away
/// from the corner. Dragged past the opposite edge, the handle becomes the mirrored corner
/// and its grab offset mirrors with it, so the shape grows on the other side instead of
/// sliding along with the pointer. Returns the corner, its new index and offset.
fn flip_corner(rect: Rect, index: usize, p: Point, offset: Point) -> (Point, usize, Point) {
    let (mut right, mut bottom) = (matches!(index, 1 | 2), matches!(index, 2 | 3));
    let anchor_x = if right { rect.x } else { rect.right() };
    let anchor_y = if bottom { rect.y } else { rect.bottom() };
    let (x, ox) = flip_axis(p.x, offset.x, anchor_x, &mut right);
    let (y, oy) = flip_axis(p.y, offset.y, anchor_y, &mut bottom);
    let index = match (right, bottom) {
        (false, false) => 0,
        (true, false) => 1,
        (true, true) => 2,
        (false, true) => 3,
    };
    (Point::new(x, y), index, Point::new(ox, oy))
}

/// One axis of [`flip_corner`]. `after` says the corner sits right of (or below) the
/// fixed `anchor` edge. Between the two sides the size stays zero.
fn flip_axis(p: f32, offset: f32, anchor: f32, after: &mut bool) -> (f32, f32) {
    let on_side = |after: bool, v: f32| if after { v >= anchor } else { v <= anchor };
    if on_side(*after, p - offset) {
        (p - offset, offset)
    } else if on_side(!*after, p + offset) {
        *after = !*after;
        (p + offset, -offset)
    } else {
        (anchor, offset)
    }
}

pub fn default_style(tool: Tool) -> Style {
    let base = Style::default();
    match tool {
        Tool::Arrow => Style { width: 8.0, ..base },
        Tool::Highlighter => Style {
            stroke: Color::YELLOW,
            width: 20.0,
            shadow: false,
            ..base
        },
        Tool::Pen => Style {
            width: 8.0,
            shadow: false,
            ..base
        },
        Tool::Counter => Style {
            fill: Some(Color::RED),
            ..base
        },
        Tool::Blur | Tool::Pixelate | Tool::Spotlight | Tool::Crop | Tool::ColorPicker => Style {
            shadow: false,
            ..base
        },
        Tool::Redact => Style {
            stroke: Color::BLACK,
            fill: Some(Color::BLACK),
            shadow: false,
            ..base
        },
        Tool::Magnifier => Style {
            stroke: Color::WHITE,
            width: 4.0,
            ..base
        },
        Tool::Ruler => Style {
            stroke: Color::BLUE,
            width: 2.0,
            shadow: false,
            ..base
        },
        _ => base,
    }
}

fn default_amount(tool: Tool) -> f32 {
    match tool {
        Tool::Blur => 14.0,
        Tool::Pixelate => 12.0,
        Tool::Spotlight => 0.55,
        Tool::Magnifier => 2.0,
        _ => 0.0,
    }
}

/// Radius of a numbered step for the inspector's Size (stroke width) value.
pub fn counter_radius(width: f32) -> f32 {
    (14.0 + width * 1.5).clamp(12.0, 40.0)
}

/// Snaps `p` so the segment from `origin` is a multiple of 45°.
pub fn snap_45(origin: Point, p: Point) -> Point {
    let (dx, dy) = (p.x - origin.x, p.y - origin.y);
    let len = (dx * dx + dy * dy).sqrt();
    let step = std::f32::consts::FRAC_PI_4;
    let angle = (dy.atan2(dx) / step).round() * step;
    Point::new(origin.x + len * angle.cos(), origin.y + len * angle.sin())
}

/// Rect from a drag; `square` keeps sides equal (Shift).
pub fn drag_rect(start: Point, p: Point, square: bool) -> Rect {
    if !square {
        return Rect::from_points(start, p);
    }
    let side = (p.x - start.x).abs().max((p.y - start.y).abs());
    let q = Point::new(
        start.x + side * (p.x - start.x).signum(),
        start.y + side * (p.y - start.y).signum(),
    );
    Rect::from_points(start, q)
}

/// Crop rect handles: 4 corners then 4 edge midpoints.
pub fn crop_handles(r: Rect) -> [Point; 8] {
    let c = r.center();
    [
        Point::new(r.x, r.y),
        Point::new(r.right(), r.y),
        Point::new(r.right(), r.bottom()),
        Point::new(r.x, r.bottom()),
        Point::new(c.x, r.y),
        Point::new(r.right(), c.y),
        Point::new(c.x, r.bottom()),
        Point::new(r.x, c.y),
    ]
}

fn move_crop_handle(r: Rect, index: usize, p: Point) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (r.x, r.y, r.right(), r.bottom());
    match index {
        0 => (x0, y0) = (p.x, p.y),
        1 => (x1, y0) = (p.x, p.y),
        2 => (x1, y1) = (p.x, p.y),
        3 => (x0, y1) = (p.x, p.y),
        4 => y0 = p.y,
        5 => x1 = p.x,
        6 => y1 = p.y,
        _ => x0 = p.x,
    }
    Rect::from_points(Point::new(x0, y0), Point::new(x1, y1))
}

/// Largest rect with `aspect` (width / height) centered in `r`.
pub fn fit_aspect(r: Rect, aspect: f32) -> Rect {
    if aspect <= 0.0 || r.is_empty() {
        return r;
    }
    let (w, h) = if r.width / r.height > aspect {
        (r.height * aspect, r.height)
    } else {
        (r.width, r.width / aspect)
    };
    let c = r.center();
    Rect::new(c.x - w / 2.0, c.y - h / 2.0, w, h)
}

/// Rect of size `w × h` placed so that `anchor` sits at fraction (`fx`, `fy`) of it
/// (0 = left/top edge, 0.5 = center, 1 = right/bottom edge), shrunk about the anchor
/// (keeping its aspect) until it fits inside `bounds`.
fn anchored_rect(anchor: Point, (fx, fy): (f32, f32), w: f32, h: f32, bounds: Rect) -> Rect {
    let room = |a: f32, lo: f32, hi: f32, f: f32| {
        if f <= 0.0 {
            hi - a
        } else if f >= 1.0 {
            a - lo
        } else {
            2.0 * (a - lo).min(hi - a)
        }
    };
    let max_w = room(anchor.x, bounds.x, bounds.right(), fx).max(1.0);
    let max_h = room(anchor.y, bounds.y, bounds.bottom(), fy).max(1.0);
    let s = (max_w / w.max(1e-3)).min(max_h / h.max(1e-3)).min(1.0);
    let (w, h) = (w * s, h * s);
    Rect::new(anchor.x - fx * w, anchor.y - fy * h, w, h)
}

/// Crop rect for a new drag from `start` to `p` that keeps `aspect`.
fn aspect_drag(start: Point, p: Point, aspect: f32, bounds: Rect) -> Rect {
    let (dx, dy) = (p.x - start.x, p.y - start.y);
    let (mut w, mut h) = (dx.abs(), dy.abs());
    if w / h.max(1e-3) > aspect {
        h = w / aspect;
    } else {
        w = h * aspect;
    }
    let f = |d: f32| if d < 0.0 { 1.0 } else { 0.0 };
    anchored_rect(start, (f(dx), f(dy)), w, h, bounds)
}

/// Re-applies `aspect` to a crop rect whose handle `index` (see [`crop_handles`]) moved,
/// keeping the opposite corner or edge in place.
fn constrain_crop(old: Rect, moved: Rect, index: usize, aspect: f32, bounds: Rect) -> Rect {
    let (w, h) = (moved.width, moved.height);
    match index {
        0..=3 => {
            let (w, h) = if w / h.max(1e-3) > aspect {
                (w, w / aspect)
            } else {
                (h * aspect, h)
            };
            let (anchor, f) = match index {
                0 => (Point::new(old.right(), old.bottom()), (1.0, 1.0)),
                1 => (Point::new(old.x, old.bottom()), (0.0, 1.0)),
                2 => (Point::new(old.x, old.y), (0.0, 0.0)),
                _ => (Point::new(old.right(), old.y), (1.0, 0.0)),
            };
            anchored_rect(anchor, f, w, h, bounds)
        }
        4 => anchored_rect(
            Point::new(old.center().x, old.bottom()),
            (0.5, 1.0),
            h * aspect,
            h,
            bounds,
        ),
        6 => anchored_rect(
            Point::new(old.center().x, old.y),
            (0.5, 0.0),
            h * aspect,
            h,
            bounds,
        ),
        5 => anchored_rect(
            Point::new(old.x, old.center().y),
            (0.0, 0.5),
            w,
            w / aspect,
            bounds,
        ),
        _ => anchored_rect(
            Point::new(old.right(), old.center().y),
            (1.0, 0.5),
            w,
            w / aspect,
            bounds,
        ),
    }
}

/// Annotations that change what text recognition can read: inserted images add text,
/// redact, blur and pixelate hide it.
fn shapes_text(shape: &Shape) -> bool {
    matches!(
        shape,
        Shape::Image { .. } | Shape::Redact { .. } | Shape::Blur { .. } | Shape::Pixelate { .. }
    )
}

impl Editor {
    pub fn new(doc: Document) -> Self {
        let saved = (doc.state.clone(), doc.base.clone());
        let styles = Tool::ALL.iter().map(|t| (*t, default_style(*t))).collect();
        let amounts = Tool::ALL.iter().map(|t| (*t, default_amount(*t))).collect();
        Self {
            doc,
            history: History::new(HISTORY_LIMIT),
            base_undo: Vec::new(),
            base_redo: Vec::new(),
            tool: Tool::Arrow,
            selected: None,
            handle_gap: HANDLE_GAP,
            snap_tol: 0.0,
            grid: false,
            guides: Vec::new(),
            styles,
            amounts,
            text: TextDefaults {
                font_size: 28.0,
                bold: true,
                background: None,
                align: TextAlign::Left,
            },
            drag: None,
            gesture_before: None,
            last_edit: None,
            crop_draft: None,
            crop_aspect: None,
            editing: None,
            generation: 1,
            base_generation: 1,
            color: ColorProbe::default(),
            ruler: None,
            path: None,
            saved,
        }
    }

    /// Applies user defaults from settings (stroke width and color).
    pub fn apply_defaults(&mut self, width: f32, color: Option<Color>) {
        for tool in [
            Tool::Arrow,
            Tool::Line,
            Tool::Rect,
            Tool::Ellipse,
            Tool::Pen,
            Tool::Text,
        ] {
            let s = self.styles.get_mut(&tool).unwrap();
            if width > 0.0 {
                s.width = width;
            }
            if let Some(c) = color {
                s.stroke = c;
            }
        }
        if let Some(c) = color {
            self.styles.get_mut(&Tool::Counter).unwrap().fill = Some(c);
        }
    }

    // ----- history -------------------------------------------------------------------

    fn touch(&mut self) {
        self.generation += 1;
    }

    fn push_history(&mut self, before: &DocState, base: Option<Arc<RgbaImage>>) {
        self.history.record(before);
        self.base_undo.push(base);
        if self.base_undo.len() > HISTORY_LIMIT {
            self.base_undo.remove(0);
        }
        self.base_redo.clear();
    }

    /// Records an undo point and applies `f` as one step.
    pub fn mutate<R>(&mut self, f: impl FnOnce(&mut Document) -> R) -> R {
        self.last_edit = None;
        let before = self.doc.state.clone();
        let r = f(&mut self.doc);
        if self.doc.state != before {
            self.push_history(&before, None);
            self.touch();
        }
        r
    }

    /// Like [`mutate`](Self::mutate), but repeated edits with the same `key` in quick
    /// succession (slider drags) merge into a single undo step.
    pub fn mutate_coalesced(&mut self, key: &str, f: impl FnOnce(&mut Document)) {
        let now = Instant::now();
        let merge = matches!(&self.last_edit, Some((k, t)) if k == key && now - *t < COALESCE);
        let before = self.doc.state.clone();
        f(&mut self.doc);
        if self.doc.state != before {
            if !merge {
                self.push_history(&before, None);
            }
            self.touch();
        }
        self.last_edit = Some((key.to_string(), now));
    }

    /// Replaces the base image as one undoable step (e.g. background removal).
    pub fn replace_base(&mut self, image: RgbaImage) {
        let before = self.doc.state.clone();
        let old = std::mem::replace(&mut self.doc.base, Arc::new(image));
        self.push_history(&before, Some(old));
        self.base_generation += 1;
        self.touch();
    }

    fn begin_gesture(&mut self) {
        self.last_edit = None;
        if self.gesture_before.is_none() {
            self.gesture_before = Some(self.doc.state.clone());
        }
    }

    fn end_gesture(&mut self) {
        if let Some(before) = self.gesture_before.take()
            && before != self.doc.state
        {
            self.push_history(&before, None);
        }
    }

    /// Abandons the gesture in progress, restoring the document as it was before it.
    fn cancel_gesture(&mut self) {
        if let Some(before) = self.gesture_before.take() {
            self.doc.state = before;
            self.generation += 1;
        }
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub fn undo(&mut self) -> bool {
        self.finish_interaction();
        if !self.history.undo(&mut self.doc.state) {
            return false;
        }
        if let Some(Some(old)) = self
            .base_undo
            .pop()
            .map(|b| b.map(|old| std::mem::replace(&mut self.doc.base, old)))
        {
            self.base_redo.push(Some(old));
            self.base_generation += 1;
        } else {
            self.base_redo.push(None);
        }
        self.after_history_jump();
        true
    }

    pub fn redo(&mut self) -> bool {
        self.finish_interaction();
        if !self.history.redo(&mut self.doc.state) {
            return false;
        }
        if let Some(Some(new)) = self
            .base_redo
            .pop()
            .map(|b| b.map(|new| std::mem::replace(&mut self.doc.base, new)))
        {
            self.base_undo.push(Some(new));
            self.base_generation += 1;
        } else {
            self.base_undo.push(None);
        }
        self.after_history_jump();
        true
    }

    fn after_history_jump(&mut self) {
        if self.selected.is_some_and(|id| self.doc.get(id).is_none()) {
            self.selected = None;
        }
        if self.tool == Tool::Crop {
            self.crop_draft = Some(self.doc.state.crop.unwrap_or(self.doc.canvas_rect()));
        }
        self.touch();
    }

    /// Ends any drag or inline edit in progress (before undo, tool switch, save…).
    pub fn finish_interaction(&mut self) {
        if self.editing.is_some() {
            self.commit_text();
        }
        if self.drag.take().is_some() {
            self.end_gesture();
        }
    }

    // ----- tools and styles ----------------------------------------------------------

    pub fn set_tool(&mut self, tool: Tool) {
        self.finish_interaction();
        if self.tool == Tool::Crop && tool != Tool::Crop {
            self.crop_draft = None;
        }
        self.tool = tool;
        if tool == Tool::Crop {
            self.selected = None;
            self.crop_draft = Some(self.doc.state.crop.unwrap_or(self.doc.canvas_rect()));
        }
        if tool != Tool::ColorPicker {
            self.color.area = None;
        }
        self.touch_view();
    }

    /// Something visible changed that does not modify the document.
    fn touch_view(&mut self) {
        self.generation += 1;
    }

    /// Tool whose style the inspector edits: the selection's, else the active tool's.
    pub fn style_target(&self) -> Tool {
        self.selected
            .and_then(|id| self.doc.get(id))
            .map(|a| Tool::for_shape(&a.shape))
            .unwrap_or(self.tool)
    }

    /// The style shown in the inspector.
    pub fn current_style(&self) -> Style {
        self.selected
            .and_then(|id| self.doc.get(id))
            .map(|a| a.style.clone())
            .unwrap_or_else(|| self.styles[&self.tool].clone())
    }

    #[cfg(test)]
    pub fn tool_style(&self, tool: Tool) -> Style {
        self.styles[&tool].clone()
    }

    /// Edits the style of the selection (one coalesced undo step) and of the tool defaults.
    pub fn edit_style(&mut self, key: &str, f: impl Fn(&mut Style)) {
        let target = self.style_target();
        if let Some(s) = self.styles.get_mut(&target) {
            f(s);
        }
        if let Some(id) = self.selected {
            self.mutate_coalesced(key, |doc| {
                if let Some(a) = doc.get_mut(id) {
                    f(&mut a.style);
                }
            });
        } else {
            self.touch_view();
        }
    }

    /// Width slider: stroke width, or the size of a numbered step.
    pub fn edit_width(&mut self, width: f32) {
        self.edit_style("width", |s| s.width = width);
        if let Some(id) = self.selected {
            self.mutate_coalesced("width", |doc| {
                if let Some(Shape::Counter { radius, .. }) = doc.get_mut(id).map(|a| &mut a.shape) {
                    *radius = counter_radius(width);
                }
            });
        }
    }

    /// Text properties of the selection or the defaults.
    pub fn current_text(&self) -> TextDefaults {
        if let Some(Shape::Text {
            font_size,
            bold,
            background,
            align,
            ..
        }) = self
            .selected
            .and_then(|id| self.doc.get(id))
            .map(|a| &a.shape)
        {
            return TextDefaults {
                font_size: *font_size,
                bold: *bold,
                background: *background,
                align: *align,
            };
        }
        self.text.clone()
    }

    pub fn edit_text_props(&mut self, key: &str, f: impl Fn(&mut TextDefaults)) {
        f(&mut self.text);
        let Some(id) = self.selected else {
            self.touch_view();
            return;
        };
        self.mutate_coalesced(key, |doc| {
            if let Some(Shape::Text {
                font_size,
                bold,
                background,
                align,
                ..
            }) = doc.get_mut(id).map(|a| &mut a.shape)
            {
                let mut t = TextDefaults {
                    font_size: *font_size,
                    bold: *bold,
                    background: *background,
                    align: *align,
                };
                f(&mut t);
                (*font_size, *bold, *background, *align) =
                    (t.font_size, t.bold, t.background, t.align);
            }
        });
    }

    /// Blur radius / pixel size / dim / zoom of the selection or the tool default.
    pub fn current_amount(&self) -> f32 {
        let from_shape =
            self.selected
                .and_then(|id| self.doc.get(id))
                .and_then(|a| match a.shape {
                    Shape::Blur { radius, .. } => Some(radius),
                    Shape::Pixelate { block, .. } => Some(block),
                    Shape::Spotlight { dim, .. } => Some(dim),
                    Shape::Magnifier { zoom, .. } => Some(zoom),
                    _ => None,
                });
        from_shape.unwrap_or(self.amounts[&self.style_target()])
    }

    pub fn edit_amount(&mut self, value: f32) {
        let target = self.style_target();
        self.amounts.insert(target, value);
        let Some(id) = self.selected else {
            self.touch_view();
            return;
        };
        self.mutate_coalesced("amount", |doc| {
            if let Some(a) = doc.get_mut(id) {
                match &mut a.shape {
                    Shape::Blur { radius, .. } => *radius = value,
                    Shape::Pixelate { block, .. } => *block = value,
                    Shape::Spotlight { dim, .. } => *dim = value,
                    Shape::Magnifier { zoom, .. } => *zoom = value,
                    _ => {}
                }
            }
        });
    }

    // ----- selection commands --------------------------------------------------------

    pub fn delete_selected(&mut self) -> bool {
        let Some(id) = self.selected.take() else {
            return false;
        };
        self.mutate(|doc| doc.remove(id));
        true
    }

    pub fn duplicate_selected(&mut self) -> bool {
        let Some(id) = self.selected else {
            return false;
        };
        self.selected = self.mutate(|doc| doc.duplicate(id));
        true
    }

    pub fn nudge(&mut self, dx: f32, dy: f32) -> bool {
        let Some(id) = self.selected else {
            return false;
        };
        self.mutate_coalesced("nudge", |doc| {
            if let Some(a) = doc.get_mut(id) {
                a.translate(dx, dy);
            }
        });
        true
    }

    pub fn reorder(&mut self, to_front: bool) -> bool {
        let Some(id) = self.selected else {
            return false;
        };
        self.mutate(|doc| {
            if to_front {
                doc.bring_to_front(id)
            } else {
                doc.send_to_back(id)
            }
        });
        true
    }

    /// Selects the annotation under `p` (keeps the selection if nothing is hit there).
    pub fn select_at(&mut self, p: Point, tol: f32) -> bool {
        self.finish_interaction();
        if let Some(id) = self.doc.hit_test(p, tol) {
            self.selected = Some(id);
            self.touch_view();
        }
        self.selected.is_some()
    }

    /// Escape: cancel the gesture/crop, otherwise deselect, otherwise back to Select.
    pub fn escape(&mut self) {
        if self.editing.is_some() {
            self.commit_text();
        } else if self.tool == Tool::Crop {
            self.set_tool(Tool::Select);
        } else if self.selected.is_some() {
            self.selected = None;
            self.touch_view();
        } else if self.tool != Tool::Select {
            self.set_tool(Tool::Select);
        }
    }

    pub fn apply_crop(&mut self) {
        let Some(draft) = self.crop_draft else {
            return;
        };
        let canvas = self.doc.canvas_rect();
        let crop = draft.intersect(&canvas).map(|r| {
            Rect::new(
                r.x.round(),
                r.y.round(),
                r.width.round().max(1.0),
                r.height.round().max(1.0),
            )
        });
        let crop = crop.filter(|r| *r != canvas);
        self.mutate(|doc| doc.state.crop = crop);
        self.crop_draft = None;
        self.tool = Tool::Select;
        self.touch_view();
    }

    /// Aspect ratio for the crop (None = free); reshapes the draft right away.
    pub fn set_crop_aspect(&mut self, aspect: Option<f32>) {
        self.crop_aspect = aspect.filter(|a| *a > 0.0);
        if let (Some(a), Some(draft)) = (self.crop_aspect, self.crop_draft) {
            self.crop_draft = Some(fit_aspect(draft, a));
        }
        self.touch_view();
    }

    /// Width / height of the full canvas, the "Original" crop aspect.
    pub fn original_aspect(&self) -> f32 {
        let c = self.doc.canvas_rect();
        c.width / c.height.max(1.0)
    }

    /// Sets the crop draft's width or height (canvas pixels) from the inspector, keeping
    /// its top-left corner and the chosen aspect, clamped to the canvas.
    pub fn set_crop_size(&mut self, width: Option<f32>, height: Option<f32>) {
        let Some(r) = self.crop_draft else { return };
        let canvas = self.doc.canvas_rect();
        let (mut w, mut h) = (width.unwrap_or(r.width), height.unwrap_or(r.height));
        if let Some(a) = self.crop_aspect {
            if width.is_some() {
                h = w / a;
            } else {
                w = h * a;
            }
        }
        let fitted = anchored_rect(
            Point::new(r.x, r.y),
            (0.0, 0.0),
            w.max(1.0),
            h.max(1.0),
            canvas,
        );
        self.crop_draft = Some(if self.crop_aspect.is_some() {
            fitted
        } else {
            // Free aspect: clamp each side on its own.
            Rect::new(
                r.x,
                r.y,
                w.clamp(1.0, canvas.right() - r.x),
                h.clamp(1.0, canvas.bottom() - r.y),
            )
        });
        self.touch_view();
    }

    pub fn rotate(&mut self, clockwise: bool) {
        self.mutate(|doc| {
            doc.state.rotation = if clockwise {
                doc.state.rotation.rotate_cw()
            } else {
                doc.state.rotation.rotate_ccw()
            }
        });
    }

    /// Adds a pasted/dropped image next to the content (combine screenshots).
    pub fn insert_image(&mut self, image: RgbaImage) {
        self.finish_interaction();
        let id = self.mutate(|doc| {
            let at = doc.state.crop.map(|c| Point::new(c.right() + 16.0, c.y));
            let id = doc.insert_image(image, at);
            if let Some(crop) = doc.state.crop
                && let Some(a) = doc.get(id)
            {
                doc.state.crop = Some(crop.union(&a.bounds()));
            }
            id
        });
        self.selected = Some(id);
        self.tool = Tool::Select;
    }

    /// Pastes a copied annotation. The `nth` paste of the same copy (1, 2, 3…) is
    /// offset `nth` steps, so repeated pastes cascade instead of stacking.
    pub fn paste_annotation(&mut self, a: &snaptern_core::Annotation, nth: u32) {
        self.finish_interaction();
        let step = 16.0 * nth.max(1) as f32;
        let id = self.mutate(|doc| {
            let id = doc.add(a.shape.clone(), a.style.clone());
            if let Some(new) = doc.get_mut(id) {
                new.translate(step, step);
            }
            id
        });
        self.selected = Some(id);
    }

    /// Adds redaction boxes (or blurs) over canvas rects in one undo step.
    pub fn redact_rects(&mut self, rects: &[Rect], blur: bool) -> usize {
        self.finish_interaction();
        let style = if blur {
            self.styles[&Tool::Blur].clone()
        } else {
            self.styles[&Tool::Redact].clone()
        };
        let radius = self.amounts[&Tool::Blur];
        self.mutate(|doc| {
            for r in rects {
                let rect = r.inflate(3.0);
                let shape = if blur {
                    Shape::Blur { rect, radius }
                } else {
                    Shape::Redact { rect }
                };
                doc.add(shape, style.clone());
            }
        });
        rects.len()
    }

    // ----- inline text ---------------------------------------------------------------

    pub fn start_text_edit(&mut self, id: AnnotationId) -> bool {
        if !matches!(self.doc.get(id).map(|a| &a.shape), Some(Shape::Text { .. })) {
            return false;
        }
        self.begin_gesture();
        self.editing = Some(id);
        self.selected = Some(id);
        self.touch_view();
        true
    }

    pub fn editing_text(&self) -> Option<(AnnotationId, String)> {
        let id = self.editing?;
        match &self.doc.get(id)?.shape {
            Shape::Text { text, .. } => Some((id, text.clone())),
            _ => None,
        }
    }

    pub fn update_text(&mut self, value: &str) {
        let Some(id) = self.editing else { return };
        if let Some(Shape::Text { text, .. }) = self.doc.get_mut(id).map(|a| &mut a.shape) {
            *text = value.to_string();
        }
    }

    pub fn commit_text(&mut self) {
        let Some(id) = self.editing.take() else {
            return;
        };
        let empty = matches!(
            self.doc.get(id).map(|a| &a.shape),
            Some(Shape::Text { text, .. }) if text.trim().is_empty()
        );
        if empty {
            if self.selected == Some(id) {
                self.selected = None;
            }
            let created_now = self
                .gesture_before
                .as_ref()
                .is_some_and(|b| !b.annotations.iter().any(|a| a.id == id));
            if created_now {
                self.cancel_gesture();
            } else {
                self.doc.remove(id);
                self.end_gesture();
            }
        } else {
            self.end_gesture();
        }
        self.touch_view();
    }

    /// Live Text: turns a recognized line (`bbox` in canvas space) into editable text.
    /// A cover box in the background color hides the original pixels and a text
    /// annotation with the recognized text sits on top, ready to edit. Committing the
    /// edit records both as one undo step; clearing the text removes both again.
    pub fn replace_text_line(
        &mut self,
        bbox: Rect,
        value: &str,
        fg: Color,
        bg: Color,
    ) -> Option<AnnotationId> {
        if value.trim().is_empty() || bbox.is_empty() {
            return None;
        }
        self.finish_interaction();
        self.begin_gesture();
        let font_size = super::livetext::fit_font_size(bbox, |fs| {
            snaptern_render::text_size(value, fs, false).0
        });
        let (_, h) = snaptern_render::text_size(value, font_size, false);
        let cover = Style {
            stroke: bg,
            fill: Some(bg),
            shadow: false,
            ..Style::default()
        };
        self.doc.add(
            Shape::Redact {
                rect: bbox.inflate(2.0),
            },
            cover,
        );
        let style = Style {
            stroke: fg,
            fill: None,
            shadow: false,
            ..self.styles[&Tool::Text].clone()
        };
        let id = self.doc.add(
            Shape::Text {
                origin: Point::new(bbox.x, bbox.center().y - h / 2.0),
                text: value.to_string(),
                font_size,
                bold: false,
                align: TextAlign::Left,
                background: None,
            },
            style,
        );
        self.editing = Some(id);
        self.selected = Some(id);
        self.touch_view();
        Some(id)
    }

    // ----- pointer -------------------------------------------------------------------

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn is_freehand_drag(&self) -> bool {
        matches!(self.drag, Some(Drag::Freehand { .. }))
    }

    /// The selected shape a press at `p` moves instead of drawing, with a drawing tool:
    /// one that tool made. Pens always draw, so strokes can be drawn over each other,
    /// and steps always place a new one.
    pub fn grab_at(&self, p: Point, tol: f32) -> Option<AnnotationId> {
        self.grabbable(self.doc.hit_test(p, tol))
    }

    fn grabbable(&self, hit: Option<AnnotationId>) -> Option<AnnotationId> {
        if matches!(self.tool, Tool::Pen | Tool::Highlighter | Tool::Counter) {
            return None;
        }
        hit.filter(|id| {
            Some(*id) == self.selected
                && self
                    .doc
                    .get(*id)
                    .is_some_and(|a| Tool::for_shape(&a.shape) == self.tool)
        })
    }

    /// Index of the selection handle under `p` and its offset, if any.
    fn handle_at(&self, p: Point, tol: f32) -> Option<(AnnotationId, usize, Point)> {
        let id = self.selected?;
        let a = self.doc.get(id)?;
        let offsets = handle_offsets(a, self.handle_gap);
        a.handles()
            .iter()
            .zip(&offsets)
            .position(|(h, o)| Point::new(h.x + o.x, h.y + o.y).distance(p) <= tol)
            .map(|i| (id, i, offsets[i]))
    }

    /// `tol` is the hit tolerance in canvas pixels (a few screen pixels / zoom).
    pub fn pointer_down(&mut self, p: Point, tol: f32, mods: Mods) -> Outcome {
        if self.editing.is_some() {
            self.commit_text();
            if self.tool == Tool::Text {
                return Outcome::None;
            }
        }
        self.drag = None;
        self.guides.clear();
        match self.tool {
            Tool::Crop => {
                self.pointer_down_crop(p, tol);
                return Outcome::None;
            }
            Tool::ColorPicker => {
                self.drag = Some(Drag::ColorArea { start: p });
                return Outcome::None;
            }
            _ => {}
        }
        // Selection handles win (curve arrows, resize shapes), but with a drawing tool only
        // for a shape that tool made: a redact drag next to a selected blur is a new box.
        if let Some((id, index, offset)) = self.handle_at(p, tol).filter(|(id, _, _)| {
            self.tool == Tool::Select
                || self
                    .doc
                    .get(*id)
                    .is_some_and(|a| Tool::for_shape(&a.shape) == self.tool)
        }) {
            self.begin_gesture();
            self.drag = Some(Drag::Handle { id, index, offset });
            return Outcome::None;
        }
        let hit = self.doc.hit_test(p, tol);
        match self.tool {
            Tool::Select => {
                self.selected = hit;
                if let Some(id) = hit {
                    self.begin_gesture();
                    self.drag = Some(Drag::Move {
                        id,
                        start: p,
                        moved: Point::default(),
                    });
                }
                self.touch_view();
                Outcome::None
            }
            Tool::Text => {
                if let Some(id) = hit.filter(|id| {
                    matches!(
                        self.doc.get(*id).map(|a| &a.shape),
                        Some(Shape::Text { .. })
                    )
                }) {
                    self.start_text_edit(id);
                    return Outcome::EditText(id);
                }
                self.begin_gesture();
                let style = self.styles[&Tool::Text].clone();
                let t = self.text.clone();
                let origin = Point::new(p.x, p.y - t.font_size * 0.62);
                let id = self.doc.add(
                    Shape::Text {
                        origin,
                        text: String::new(),
                        font_size: t.font_size,
                        bold: t.bold,
                        align: t.align,
                        background: t.background,
                    },
                    style,
                );
                self.editing = Some(id);
                self.selected = Some(id);
                self.touch_view();
                Outcome::EditText(id)
            }
            Tool::Counter => {
                self.begin_gesture();
                let style = self.styles[&Tool::Counter].clone();
                let radius = counter_radius(style.width);
                let id = self.doc.add(
                    Shape::Counter {
                        center: p,
                        number: 0,
                        radius,
                    },
                    style,
                );
                self.selected = Some(id);
                // Dragging right after placing moves the new counter.
                self.drag = Some(Drag::Move {
                    id,
                    start: p,
                    moved: Point::default(),
                });
                self.touch();
                Outcome::None
            }
            tool => {
                if let Some(id) = self.grabbable(hit) {
                    self.begin_gesture();
                    self.drag = Some(Drag::Move {
                        id,
                        start: p,
                        moved: Point::default(),
                    });
                    return Outcome::None;
                }
                self.begin_gesture();
                let style = self.styles[&tool].clone();
                let amount = self.amounts[&tool];
                let p = if matches!(tool, Tool::Pen | Tool::Highlighter) {
                    p
                } else {
                    self.snap_point(p, None, mods)
                };
                let shape = match tool {
                    Tool::Pen => Shape::Freehand { points: vec![p] },
                    Tool::Highlighter => Shape::Highlighter { points: vec![p] },
                    _ => self.shape_for(tool, p, p, false, amount),
                };
                let id = self.doc.add(shape, style);
                self.selected = Some(id);
                self.drag = Some(if matches!(tool, Tool::Pen | Tool::Highlighter) {
                    Drag::Freehand {
                        id,
                        anchor: p,
                        since: Instant::now(),
                    }
                } else {
                    Drag::Create { id, start: p }
                });
                self.touch();
                Outcome::None
            }
        }
    }

    fn pointer_down_crop(&mut self, p: Point, tol: f32) {
        let draft = self.crop_draft.unwrap_or(self.doc.canvas_rect());
        if let Some(index) = crop_handles(draft)
            .iter()
            .position(|h| h.distance(p) <= tol * 1.5)
        {
            self.drag = Some(Drag::CropHandle { index });
        } else if draft.contains(p) {
            self.drag = Some(Drag::CropMove { last: p });
        } else {
            self.drag = Some(Drag::CropNew { start: p });
        }
    }

    fn shape_for(&self, tool: Tool, start: Point, p: Point, shift: bool, amount: f32) -> Shape {
        let line_end = if shift { snap_45(start, p) } else { p };
        let rect = drag_rect(start, p, shift);
        match tool {
            Tool::Arrow => Shape::Arrow {
                from: start,
                to: line_end,
                control: None,
                double_headed: false,
            },
            Tool::Line => Shape::Line {
                from: start,
                to: line_end,
            },
            Tool::Ruler => Shape::Measure {
                from: start,
                to: line_end,
            },
            Tool::Rect => Shape::Rect {
                rect,
                corner_radius: rect_corner_radius(self.styles[&Tool::Rect].width),
            },
            Tool::Ellipse => Shape::Ellipse { rect },
            Tool::Blur => Shape::Blur {
                rect,
                radius: amount,
            },
            Tool::Pixelate => Shape::Pixelate {
                rect,
                block: amount,
            },
            Tool::Redact => Shape::Redact { rect },
            Tool::Spotlight => Shape::Spotlight { rect, dim: amount },
            Tool::Magnifier => {
                let radius = 90.0;
                let center = if start.distance(p) < 12.0 {
                    start.offset(radius * 1.4, -radius * 1.4)
                } else {
                    p
                };
                Shape::Magnifier {
                    source: start,
                    center,
                    radius,
                    zoom: amount.max(1.2),
                }
            }
            _ => Shape::Rect {
                rect,
                corner_radius: 0.0,
            },
        }
    }

    pub fn pointer_move(&mut self, p: Point, mods: Mods) {
        let Some(drag) = self.drag.clone() else {
            return;
        };
        match drag {
            Drag::Create { id, start } => {
                let tool = self
                    .doc
                    .get(id)
                    .map(|a| Tool::for_shape(&a.shape))
                    .unwrap_or(self.tool);
                let p = if mods.shift {
                    self.guides.clear();
                    p
                } else {
                    self.snap_point(p, Some(id), mods)
                };
                let amount = self.amounts[&tool];
                let shape = self.shape_for(tool, start, p, mods.shift, amount);
                if let Some(a) = self.doc.get_mut(id) {
                    a.shape = shape;
                }
                if tool == Tool::Ruler {
                    self.ruler = Some((start, p));
                }
            }
            Drag::Freehand { id, anchor, since } => {
                if let Some(Shape::Freehand { points } | Shape::Highlighter { points }) =
                    self.doc.get_mut(id).map(|a| &mut a.shape)
                {
                    let last = *points.last().unwrap_or(&p);
                    if last.distance(p) >= 0.75 {
                        points.push(p);
                    }
                }
                // Restart the hold timer once the pointer really moves.
                let (anchor, since) = if anchor.distance(p) > 3.0 {
                    (p, Instant::now())
                } else {
                    (anchor, since)
                };
                self.drag = Some(Drag::Freehand { id, anchor, since });
            }
            Drag::Recognized => return,
            Drag::Move { id, start, moved } => {
                let mut total = Point::new(p.x - start.x, p.y - start.y);
                self.guides.clear();
                if let Some(r) = self.doc.get(id).map(|a| a.snap_bounds())
                    && !mods.alt
                {
                    let r = r.translate(total.x - moved.x, total.y - moved.y);
                    let snap = self.snapper(Some(id)).snap_rect(r, self.snap_tol);
                    total = total.offset(snap.dx, snap.dy);
                    self.guides = snap.guides;
                }
                if let Some(a) = self.doc.get_mut(id) {
                    a.translate(total.x - moved.x, total.y - moved.y);
                }
                self.drag = Some(Drag::Move {
                    id,
                    start,
                    moved: total,
                });
            }
            Drag::Handle { id, index, offset } => {
                if let Some(rect) = self.doc.get(id).and_then(|a| corner_rect(&a.shape)) {
                    let (corner, flipped, offset) = flip_corner(rect, index, p, offset);
                    let corner = self.snap_point(corner, Some(id), mods);
                    // Still relative to the old corner, whose opposite is the fixed one.
                    if let Some(a) = self.doc.get_mut(id) {
                        a.move_handle(index, corner);
                    }
                    self.drag = Some(Drag::Handle {
                        id,
                        index: flipped,
                        offset,
                    });
                } else {
                    let p = Point::new(p.x - offset.x, p.y - offset.y);
                    let angled = match (self.doc.get(id).map(|a| &a.shape), mods.shift, index) {
                        (
                            Some(
                                Shape::Arrow { from, to, .. }
                                | Shape::Line { from, to }
                                | Shape::Measure { from, to },
                            ),
                            true,
                            0 | 1,
                        ) => Some(snap_45(if index == 0 { *to } else { *from }, p)),
                        _ => None,
                    };
                    let target = match angled {
                        Some(q) => {
                            self.guides.clear();
                            q
                        }
                        None => self.snap_point(p, Some(id), mods),
                    };
                    let Some(a) = self.doc.get_mut(id) else {
                        return;
                    };
                    a.move_handle(index, target);
                    if let Shape::Measure { from, to } = a.shape {
                        self.ruler = Some((from, to));
                    }
                }
            }
            Drag::CropNew { start } => {
                let canvas = self.doc.canvas_rect();
                self.crop_draft = Some(match self.crop_aspect {
                    Some(aspect) => aspect_drag(start, p, aspect, canvas),
                    None => drag_rect(start, p, mods.shift),
                });
            }
            Drag::CropMove { last } => {
                if let Some(r) = self.crop_draft {
                    let canvas = self.doc.canvas_rect();
                    let dx = (p.x - last.x).clamp(canvas.x - r.x, canvas.right() - r.right());
                    let dy = (p.y - last.y).clamp(canvas.y - r.y, canvas.bottom() - r.bottom());
                    self.crop_draft = Some(r.translate(dx, dy));
                }
                self.drag = Some(Drag::CropMove { last: p });
            }
            Drag::CropHandle { index } => {
                let canvas = self.doc.canvas_rect();
                let p = Point::new(
                    p.x.clamp(canvas.x, canvas.right()),
                    p.y.clamp(canvas.y, canvas.bottom()),
                );
                if let Some(r) = self.crop_draft {
                    let moved = move_crop_handle(r, index, p);
                    self.crop_draft = Some(match self.crop_aspect {
                        Some(aspect) => constrain_crop(r, moved, index, aspect, canvas),
                        None => moved,
                    });
                }
            }
            Drag::ColorArea { start } => {
                let r = Rect::from_points(start, p);
                self.color.area = (r.width >= 3.0 || r.height >= 3.0).then_some(r);
            }
        }
        self.touch_view();
    }

    pub fn pointer_up(&mut self, p: Point, mods: Mods) -> Outcome {
        self.pointer_move(p, mods);
        self.guides.clear();
        let Some(drag) = self.drag.take() else {
            return Outcome::None;
        };
        let mut outcome = Outcome::None;
        match drag {
            Drag::Create { id, start } => {
                let tiny = start.distance(p) < 3.0;
                let keep_on_click = matches!(
                    self.doc.get(id).map(|a| &a.shape),
                    Some(Shape::Magnifier { .. })
                );
                if tiny && !keep_on_click {
                    self.cancel_gesture();
                    self.selected = None;
                } else {
                    self.end_gesture();
                }
            }
            Drag::Freehand { id, .. } => {
                let single = matches!(
                    self.doc.get(id).map(|a| &a.shape),
                    Some(Shape::Freehand { points } | Shape::Highlighter { points }) if points.len() < 2
                );
                if single {
                    self.cancel_gesture();
                    self.selected = None;
                } else {
                    self.end_gesture();
                }
            }
            Drag::CropNew { .. } => {
                if self
                    .crop_draft
                    .is_none_or(|r| r.width < 4.0 || r.height < 4.0)
                {
                    self.crop_draft = Some(self.doc.canvas_rect());
                }
            }
            Drag::CropMove { .. } | Drag::CropHandle { .. } => {}
            Drag::ColorArea { start } => {
                if let Some(area) = self.color.area.filter(|_| start.distance(p) >= 3.0) {
                    self.probe_area(area);
                } else {
                    self.color.area = None;
                    if let Some(c) = self.sample(p) {
                        self.color.picked = Some(c);
                        if mods.shift {
                            self.color.bg = Some(c);
                        } else {
                            self.color.fg = Some(c);
                        }
                        if self.color.bg.is_none() {
                            self.color.bg = Some(Color::WHITE);
                        }
                    }
                }
                outcome = Outcome::ColorPicked;
            }
            Drag::Recognized | Drag::Move { .. } | Drag::Handle { .. } => self.end_gesture(),
        }
        self.touch_view();
        outcome
    }

    /// What a dragged shape snaps to: the canvas, the other visible shapes and the grid.
    fn snapper(&self, exclude: Option<AnnotationId>) -> Snapper {
        let canvas = self.doc.canvas_rect();
        let others = self
            .doc
            .state
            .annotations
            .iter()
            .filter(|a| Some(a.id) != exclude && !a.hidden)
            .map(|a| a.snap_bounds());
        Snapper::new(canvas, others, self.grid.then(|| grid_spacing(canvas)))
    }

    /// Snaps a point being placed (a corner, an arrow's end) and shows its guides.
    /// Holding Option (Alt) places it freely.
    fn snap_point(&mut self, p: Point, exclude: Option<AnnotationId>, mods: Mods) -> Point {
        self.guides.clear();
        if mods.alt {
            return p;
        }
        let snap = self.snapper(exclude).snap_point(p, self.snap_tol);
        self.guides = snap.guides;
        p.offset(snap.dx, snap.dy)
    }

    pub fn double_click(&mut self, p: Point, tol: f32) -> Outcome {
        let hit = self.doc.hit_test(p, tol);
        match hit {
            Some(id) if self.start_text_edit(id) => Outcome::EditText(id),
            _ => Outcome::None,
        }
    }

    /// Draw & Hold: once the pen rests for [`HOLD_DELAY`], turn the stroke into a shape.
    /// Returns true if the stroke was replaced.
    pub fn check_hold(&mut self, now: Instant) -> bool {
        let Some(Drag::Freehand { id, since, .. }) = self.drag else {
            return false;
        };
        if now.duration_since(since) < HOLD_DELAY {
            return false;
        }
        let Some(Shape::Freehand { points }) = self.doc.get(id).map(|a| &a.shape) else {
            return false;
        };
        let Some(shape) = recognize_shape(points) else {
            return false;
        };
        if let Some(a) = self.doc.get_mut(id) {
            a.shape = shape;
        }
        self.drag = Some(Drag::Recognized);
        self.touch_view();
        true
    }

    // ----- color picker --------------------------------------------------------------

    /// What the canvas shows inside `area` (canvas space) at one pixel per canvas pixel:
    /// the screenshot with inserted images and annotations, in straight RGBA.
    fn flattened(&self, area: Rect) -> Option<RgbaImage> {
        let r = area.intersect(&self.doc.canvas_rect())?;
        let (x0, y0) = (r.x.floor(), r.y.floor());
        let (x1, y1) = (r.right().ceil(), r.bottom().ceil());
        let source = Rect::new(x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0));
        let viewport = snaptern_render::Viewport {
            source,
            width: source.width as u32,
            height: source.height as u32,
        };
        let mut img =
            snaptern_render::CanvasRenderer::new().render(&self.doc, viewport, None, None);
        for p in img.pixels_mut() {
            let a = p.0[3];
            if a > 0 && a < 255 {
                for c in &mut p.0[..3] {
                    *c = ((*c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
                }
            }
        }
        Some(img)
    }

    /// Color under canvas point `p` as shown (annotations and inserted images included).
    pub fn sample(&self, p: Point) -> Option<Color> {
        let img = self.flattened(Rect::new(p.x.floor(), p.y.floor(), 1.0, 1.0))?;
        let c = img.get_pixel(0, 0).0;
        (c[3] > 0).then(|| Color::rgb(c[0], c[1], c[2]))
    }

    fn probe_area(&mut self, area: Rect) {
        let Some(img) = self.flattened(area) else {
            return;
        };
        let pixels = || img.pixels().map(|p| p.0).filter(|p| p[3] > 0);
        let avg = average_color(pixels());
        let dark = darkest_color(pixels());
        self.color.average = avg;
        self.color.darkest = dark;
        self.color.picked = dark.or(avg);
        self.color.fg = dark;
        self.color.bg = avg;
    }

    pub fn swap_contrast(&mut self) {
        std::mem::swap(&mut self.color.fg, &mut self.color.bg);
    }

    // ----- ruler ---------------------------------------------------------------------

    /// Endpoints of the selected or last measured ruler.
    pub fn current_ruler(&self) -> Option<(Point, Point)> {
        if let Some(Shape::Measure { from, to }) = self
            .selected
            .and_then(|id| self.doc.get(id))
            .map(|a| &a.shape)
        {
            return Some((*from, *to));
        }
        self.ruler
    }

    // ----- misc ----------------------------------------------------------------------

    /// Canvas-space rect currently shown: the whole canvas while cropping.
    pub fn frame(&self) -> Rect {
        if self.tool == Tool::Crop {
            self.doc.canvas_rect()
        } else {
            self.doc.visible_rect()
        }
    }

    pub fn set_line_style(&mut self, index: i32) {
        let ls = match index {
            1 => LineStyle::Dashed,
            2 => LineStyle::Dotted,
            _ => LineStyle::Solid,
        };
        self.edit_style("line-style", move |s| s.line_style = ls);
    }

    /// Where ⌘S writes: over the image or project this document is, or (for a capture
    /// that was never saved) a new file in the screenshots folder.
    pub fn save_target(&self) -> SaveTarget {
        match &self.path {
            Some(p) if super::gallery::is_image(p) => SaveTarget::Image(p.clone()),
            Some(p)
                if p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    e.eq_ignore_ascii_case(snaptern_core::project::PROJECT_EXTENSION)
                }) =>
            {
                SaveTarget::Project(p.clone())
            }
            _ => SaveTarget::New,
        }
    }

    /// Changes whenever what text recognition should read changes: the screenshot's
    /// pixels, the crop, or the inserted images.
    pub fn text_source_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.base_generation.hash(&mut h);
        let r = self.doc.visible_rect();
        [
            r.x,
            r.y,
            r.width,
            r.height,
            self.doc.state.base_offset.x,
            self.doc.state.base_offset.y,
        ]
        .iter()
        .for_each(|v| v.to_bits().hash(&mut h));
        for a in self
            .doc
            .state
            .annotations
            .iter()
            .filter(|a| shapes_text(&a.shape))
        {
            a.id.hash(&mut h);
            let r = a.bounds();
            [r.x, r.y, r.width, r.height]
                .iter()
                .for_each(|v| v.to_bits().hash(&mut h));
        }
        h.finish()
    }

    /// The pixels text recognition reads: the visible (cropped) part of the canvas with
    /// inserted images and with redacted, blurred or pixelated areas hidden (so text the
    /// user covered is never copied or searched), without other annotations or backdrop.
    /// Returns the image and the canvas position of its top-left pixel.
    pub fn text_source(&self) -> (Arc<RgbaImage>, Point) {
        let shaped = self
            .doc
            .state
            .annotations
            .iter()
            .any(|a| shapes_text(&a.shape));
        if !shaped && self.doc.state.crop.is_none() {
            return (self.doc.base.clone(), self.doc.state.base_offset);
        }
        let mut doc = self.doc.clone();
        doc.state.annotations.retain(|a| shapes_text(&a.shape));
        doc.state.backdrop.enabled = false;
        doc.state.rotation = Default::default();
        let size = doc.state.canvas;
        let origin = doc
            .visible_rect()
            .to_pixels(size)
            .map(|(x, y, _, _)| Point::new(x as f32, y as f32))
            .unwrap_or_default();
        (Arc::new(snaptern_render::export(&doc)), origin)
    }

    /// Records that the document as it is now was written to disk (`path`, when given,
    /// becomes the file it is saved to from now on).
    pub fn mark_saved(&mut self, path: Option<PathBuf>) {
        if path.is_some() {
            self.path = path;
        }
        self.saved = (self.doc.state.clone(), self.doc.base.clone());
    }

    /// The document as it is now, for [`Self::mark_saved_as`] once a background save of
    /// it finishes (edits made meanwhile stay unsaved).
    pub fn save_snapshot(&self) -> (DocState, Arc<RgbaImage>) {
        (self.doc.state.clone(), self.doc.base.clone())
    }

    pub fn mark_saved_as(&mut self, path: PathBuf, snapshot: (DocState, Arc<RgbaImage>)) {
        self.path = Some(path);
        self.saved = snapshot;
    }

    /// Whether the document differs from how it was opened or last saved. Text being
    /// typed counts; an edit that was undone does not.
    pub fn is_modified(&self) -> bool {
        self.doc.state != self.saved.0 || !Arc::ptr_eq(&self.doc.base, &self.saved.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> Editor {
        Editor::new(Document::new(RgbaImage::from_pixel(
            400,
            300,
            image::Rgba([200, 200, 200, 255]),
        )))
    }

    #[test]
    fn replacing_a_text_line_is_one_undo_step() {
        let mut ed = editor();
        let bbox = Rect::new(20.0, 40.0, 160.0, 24.0);
        let id = ed
            .replace_text_line(bbox, "Hello world", Color::BLACK, Color::WHITE)
            .unwrap();
        assert_eq!(ed.editing, Some(id));
        assert_eq!(ed.doc.state.annotations.len(), 2);
        let cover = &ed.doc.state.annotations[0];
        assert!(
            matches!(cover.shape, Shape::Redact { rect } if rect.contains(Point::new(20.0, 40.0)))
        );
        assert_eq!(cover.style.fill, Some(Color::WHITE));
        match &ed.doc.get(id).unwrap().shape {
            Shape::Text {
                text, font_size, ..
            } => {
                assert_eq!(text, "Hello world");
                assert!(*font_size > 8.0 && *font_size <= 24.0, "{font_size}");
            }
            other => panic!("{other:?}"),
        }
        ed.update_text("Hello there");
        ed.commit_text();
        assert!(ed.can_undo());
        ed.undo();
        assert!(ed.doc.state.annotations.is_empty());
        assert!(!ed.can_undo());
        // Clearing the text drops the cover too.
        ed.replace_text_line(bbox, "x", Color::BLACK, Color::WHITE);
        ed.update_text("  ");
        ed.commit_text();
        assert!(ed.doc.state.annotations.is_empty());
    }

    const M: Mods = Mods {
        shift: false,
        alt: false,
        cmd: false,
    };

    fn drag(e: &mut Editor, a: (f32, f32), b: (f32, f32), mods: Mods) {
        e.pointer_down(Point::new(a.0, a.1), 4.0, mods);
        e.pointer_move(Point::new((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0), mods);
        e.pointer_up(Point::new(b.0, b.1), mods);
    }

    #[test]
    fn the_pen_draws_over_its_stroke_instead_of_moving_it() {
        let mut e = editor();
        e.set_tool(Tool::Pen);
        drag(&mut e, (20.0, 100.0), (200.0, 100.0), M);
        let stroke = e.doc.state.annotations[0].clone();
        assert!(e.grab_at(Point::new(110.0, 100.0), 4.0).is_none());
        drag(&mut e, (110.0, 100.0), (110.0, 180.0), M);
        assert_eq!(e.doc.state.annotations.len(), 2);
        assert_eq!(e.doc.state.annotations[0], stroke);
        // The rectangle tool still grabs its selected rectangle.
        e.set_tool(Tool::Rect);
        drag(&mut e, (40.0, 40.0), (140.0, 90.0), M);
        assert!(e.grab_at(Point::new(40.0, 60.0), 4.0).is_some());
    }

    #[test]
    fn corner_handles_flip_past_the_opposite_edge() {
        let mut e = editor();
        e.set_tool(Tool::Rect);
        e.edit_width(8.0);
        drag(&mut e, (50.0, 50.0), (150.0, 120.0), M);
        let id = e.selected.unwrap();
        let rect = |e: &Editor| corner_rect(&e.doc.get(id).unwrap().shape).unwrap();
        // Width 8 and a 2px gap put the bottom-right handle 6px out from the corner.
        e.pointer_down(Point::new(156.0, 126.0), 4.0, M);
        // Up past the top edge: the shape grows upward from y = 50, redrawn on every move.
        for y in [100.0, 60.0, 20.0, 0.0] {
            let generation = e.generation;
            e.pointer_move(Point::new(156.0, y), M);
            assert!(e.generation > generation, "no redraw at y = {y}");
        }
        let r = rect(&e);
        assert_eq!((r.x, r.y, r.right(), r.bottom()), (50.0, 6.0, 150.0, 50.0));
        // Then left past the left edge, and back down past the bottom edge again.
        e.pointer_move(Point::new(0.0, 0.0), M);
        let r = rect(&e);
        assert_eq!((r.x, r.y, r.right(), r.bottom()), (6.0, 6.0, 50.0, 50.0));
        e.pointer_move(Point::new(156.0, 126.0), M);
        e.pointer_up(Point::new(156.0, 126.0), M);
        let r = rect(&e);
        assert_eq!(
            (r.x, r.y, r.right(), r.bottom()),
            (50.0, 50.0, 150.0, 120.0)
        );
    }

    #[test]
    fn handles_sit_outside_the_stroke_and_drag_without_jumping() {
        let mut e = editor();
        e.set_tool(Tool::Rect);
        e.edit_width(8.0);
        drag(&mut e, (50.0, 50.0), (150.0, 120.0), M);
        let a = e.doc.state.annotations[0].clone();
        // Half the 8 px stroke plus the 2 px gap outside the bottom-right corner.
        assert_eq!(handle_points(&a, 2.0)[2], Point::new(156.0, 126.0));
        drag(&mut e, (156.0, 126.0), (166.0, 136.0), M);
        let Shape::Rect { rect, .. } = e.doc.state.annotations[0].shape else {
            panic!("not a rect");
        };
        assert_eq!((rect.right(), rect.bottom()), (160.0, 130.0));
    }

    #[test]
    fn another_tool_draws_next_to_the_selected_shape() {
        let mut e = editor();
        e.set_tool(Tool::Blur);
        drag(&mut e, (10.0, 10.0), (60.0, 40.0), M);
        let blur = e.doc.state.annotations[0].clone();
        // Redact starting on the blur's corner handle: a new box, the blur stays.
        e.set_tool(Tool::Redact);
        drag(&mut e, (61.0, 42.0), (120.0, 90.0), M);
        assert_eq!(e.doc.state.annotations.len(), 2);
        assert_eq!(e.doc.state.annotations[0], blur);
        // The same tool still resizes its own shape from the handle.
        e.set_tool(Tool::Redact);
        let before = e.doc.state.annotations.len();
        drag(&mut e, (120.0, 90.0), (140.0, 100.0), M);
        assert_eq!(e.doc.state.annotations.len(), before);
    }

    #[test]
    fn drag_creates_arrow_in_one_undo_step() {
        let mut e = editor();
        e.set_tool(Tool::Arrow);
        drag(&mut e, (10.0, 10.0), (100.0, 40.0), M);
        assert_eq!(e.doc.state.annotations.len(), 1);
        assert!(e.selected.is_some());
        assert!(e.undo());
        assert!(e.doc.state.annotations.is_empty());
        assert!(!e.can_undo());
        assert!(e.redo());
        assert_eq!(e.doc.state.annotations.len(), 1);
    }

    #[test]
    fn shift_snaps_lines_and_squares() {
        let mut e = editor();
        e.set_tool(Tool::Line);
        drag(&mut e, (0.0, 0.0), (100.0, 90.0), Mods { shift: true, ..M });
        match &e.doc.state.annotations[0].shape {
            Shape::Line { to, .. } => assert!((to.x - to.y).abs() < 1e-3),
            s => panic!("{s:?}"),
        }
        e.set_tool(Tool::Rect);
        drag(
            &mut e,
            (150.0, 10.0),
            (190.0, 100.0),
            Mods { shift: true, ..M },
        );
        match &e.doc.state.annotations[1].shape {
            Shape::Rect { rect, .. } => assert_eq!(rect.width, rect.height),
            s => panic!("{s:?}"),
        }
    }

    fn rect_of(e: &Editor, id: AnnotationId) -> Rect {
        match e.doc.get(id).map(|a| &a.shape) {
            Some(Shape::Rect { rect, .. }) => *rect,
            _ => panic!("not a rectangle"),
        }
    }

    #[test]
    fn moving_snaps_to_the_centre_and_shows_guides() {
        let mut e = editor();
        e.snap_tol = 6.0;
        let id = e.doc.add(
            Shape::Rect {
                rect: Rect::new(20.0, 20.0, 100.0, 60.0),
                corner_radius: 0.0,
            },
            Style::default(),
        );
        e.set_tool(Tool::Select);
        e.pointer_down(Point::new(20.0, 50.0), 4.0, M);
        // Centre lands 4px left and 3px above the canvas centre (200, 150).
        e.pointer_move(Point::new(146.0, 147.0), M);
        assert_eq!(rect_of(&e, id), Rect::new(150.0, 120.0, 100.0, 60.0));
        assert_eq!(e.guides.len(), 2);
        // Moving on keeps following the pointer instead of sticking.
        e.pointer_move(Point::new(176.0, 187.0), M);
        assert_eq!(rect_of(&e, id), Rect::new(176.0, 157.0, 100.0, 60.0));
        assert!(e.guides.is_empty());
        e.pointer_up(Point::new(176.0, 187.0), M);
        assert!(e.guides.is_empty());
        assert!(e.undo());
        assert_eq!(rect_of(&e, id), Rect::new(20.0, 20.0, 100.0, 60.0));
    }

    #[test]
    fn alt_moves_freely_and_edges_line_up_with_other_shapes() {
        let mut e = editor();
        e.snap_tol = 6.0;
        e.doc.add(
            Shape::Rect {
                rect: Rect::new(30.0, 200.0, 80.0, 40.0),
                corner_radius: 0.0,
            },
            Style::default(),
        );
        let id = e.doc.add(
            Shape::Rect {
                rect: Rect::new(250.0, 30.0, 50.0, 50.0),
                corner_radius: 0.0,
            },
            Style::default(),
        );
        e.set_tool(Tool::Select);
        let alt = Mods { alt: true, ..M };
        e.pointer_down(Point::new(250.0, 55.0), 4.0, alt);
        e.pointer_move(Point::new(34.0, 55.0), alt);
        assert_eq!(rect_of(&e, id).x, 34.0);
        assert!(e.guides.is_empty());
        e.pointer_move(Point::new(34.0, 55.0), M);
        assert_eq!(rect_of(&e, id).x, 30.0);
        assert!(e.guides.iter().any(|g| g.at == 30.0 && g.to >= 240.0));
    }

    #[test]
    fn drawing_and_resizing_snap_to_the_grid() {
        let mut e = editor();
        e.snap_tol = 2.0;
        e.grid = true;
        e.set_tool(Tool::Rect);
        // Grid of 16px from the centre (200, 150): lines at 8, 24, … and 6, 22, ….
        drag(&mut e, (9.0, 21.0), (70.0, 51.0), M);
        let id = e.selected.unwrap();
        assert_eq!(rect_of(&e, id), Rect::new(8.0, 22.0, 64.0, 32.0));
        e.set_tool(Tool::Select);
        // The bottom-right handle sits just outside the corner; drag it a little.
        let h = handle_points(e.doc.get(id).unwrap(), e.handle_gap)[2];
        drag(&mut e, (h.x, h.y), (h.x + 13.0, h.y + 15.0), M);
        assert_eq!(rect_of(&e, id), Rect::new(8.0, 22.0, 80.0, 48.0));
    }

    #[test]
    fn click_without_drag_creates_nothing() {
        let mut e = editor();
        e.set_tool(Tool::Rect);
        e.pointer_down(Point::new(10.0, 10.0), 4.0, M);
        e.pointer_up(Point::new(11.0, 10.0), M);
        assert!(e.doc.state.annotations.is_empty());
        assert!(!e.can_undo());
    }

    #[test]
    fn move_and_curve_arrow() {
        let mut e = editor();
        e.set_tool(Tool::Arrow);
        drag(&mut e, (10.0, 10.0), (110.0, 10.0), M);
        // Middle handle bends the arrow.
        drag(&mut e, (60.0, 10.0), (60.0, 60.0), M);
        match &e.doc.state.annotations[0].shape {
            Shape::Arrow { control, .. } => assert_eq!(*control, Some(Point::new(60.0, 60.0))),
            s => panic!("{s:?}"),
        }
        e.set_tool(Tool::Select);
        drag(&mut e, (10.0, 10.0), (20.0, 30.0), M);
        match &e.doc.state.annotations[0].shape {
            Shape::Arrow { from, .. } => assert_eq!(*from, Point::new(20.0, 30.0)),
            s => panic!("{s:?}"),
        }
    }

    #[test]
    fn counters_number_and_delete() {
        let mut e = editor();
        e.set_tool(Tool::Counter);
        for x in [20.0, 60.0, 100.0] {
            e.pointer_down(Point::new(x, 20.0), 4.0, M);
            e.pointer_up(Point::new(x, 20.0), M);
        }
        let numbers: Vec<u32> = e
            .doc
            .state
            .annotations
            .iter()
            .filter_map(|a| match a.shape {
                Shape::Counter { number, .. } => Some(number),
                _ => None,
            })
            .collect();
        assert_eq!(numbers, vec![1, 2, 3]);
        assert!(e.delete_selected());
        assert_eq!(e.doc.state.annotations.len(), 2);
    }

    #[test]
    fn empty_text_leaves_no_history() {
        let mut e = editor();
        e.set_tool(Tool::Text);
        assert!(matches!(
            e.pointer_down(Point::new(50.0, 50.0), 4.0, M),
            Outcome::EditText(_)
        ));
        e.pointer_up(Point::new(50.0, 50.0), M);
        e.commit_text();
        assert!(e.doc.state.annotations.is_empty());
        assert!(!e.can_undo());

        e.pointer_down(Point::new(50.0, 50.0), 4.0, M);
        e.pointer_up(Point::new(50.0, 50.0), M);
        e.update_text("Hello");
        e.commit_text();
        assert_eq!(e.doc.state.annotations.len(), 1);
        assert!(e.undo());
        assert!(e.doc.state.annotations.is_empty());
    }

    #[test]
    fn crop_is_undoable() {
        let mut e = editor();
        e.set_tool(Tool::Crop);
        assert_eq!(e.crop_draft, Some(Rect::new(0.0, 0.0, 400.0, 300.0)));
        // Drag the top-left corner inwards.
        drag(&mut e, (0.0, 0.0), (50.0, 40.0), M);
        e.apply_crop();
        assert_eq!(e.doc.state.crop, Some(Rect::new(50.0, 40.0, 350.0, 260.0)));
        assert_eq!(e.tool, Tool::Select);
        e.undo();
        assert_eq!(e.doc.state.crop, None);
    }

    #[test]
    fn slider_edits_coalesce() {
        let mut e = editor();
        e.set_tool(Tool::Rect);
        drag(&mut e, (10.0, 10.0), (80.0, 80.0), M);
        for w in [5.0, 6.0, 7.0, 8.0] {
            e.edit_style("width", |s| s.width = w);
        }
        assert_eq!(e.current_style().width, 8.0);
        e.undo();
        assert_eq!(e.current_style().width, 4.0);
        // The tool default follows the last edit for the next shape.
        assert_eq!(e.tool_style(Tool::Rect).width, 8.0);
    }

    #[test]
    fn base_replacement_undoes() {
        let mut e = editor();
        let original = e.doc.base.clone();
        e.replace_base(RgbaImage::new(400, 300));
        assert!(!Arc::ptr_eq(&original, &e.doc.base));
        e.undo();
        assert!(Arc::ptr_eq(&original, &e.doc.base));
        e.redo();
        assert_eq!(e.doc.base.get_pixel(0, 0).0, [0, 0, 0, 0]);
    }

    #[test]
    fn a_fresh_document_is_unmodified() {
        let mut e = editor();
        assert!(!e.is_modified());
        // Looking around changes nothing.
        e.set_tool(Tool::Crop);
        e.set_tool(Tool::Arrow);
        e.pointer_down(Point::new(10.0, 10.0), 4.0, M);
        e.pointer_up(Point::new(11.0, 10.0), M);
        assert!(!e.is_modified());
    }

    #[test]
    fn edits_mark_the_document_until_saved() {
        let mut e = editor();
        e.set_tool(Tool::Rect);
        drag(&mut e, (10.0, 10.0), (80.0, 80.0), M);
        assert!(e.is_modified());
        e.mark_saved(Some(PathBuf::from("/tmp/shot.png")));
        assert!(!e.is_modified());
        assert_eq!(e.path, Some(PathBuf::from("/tmp/shot.png")));
        e.edit_style("width", |s| s.width = 9.0);
        assert!(e.is_modified());
        // Saving without a new path keeps the file.
        e.mark_saved(None);
        assert!(!e.is_modified());
        assert_eq!(e.path, Some(PathBuf::from("/tmp/shot.png")));
    }

    #[test]
    fn undoing_back_to_the_saved_state_is_unmodified() {
        let mut e = editor();
        e.set_tool(Tool::Arrow);
        drag(&mut e, (10.0, 10.0), (100.0, 40.0), M);
        e.mark_saved(None);
        drag(&mut e, (10.0, 100.0), (100.0, 140.0), M);
        assert!(e.is_modified());
        e.undo();
        assert!(!e.is_modified());
        e.undo();
        assert!(e.is_modified(), "the saved file has the first arrow");
        e.redo();
        assert!(!e.is_modified());
    }

    #[test]
    fn typing_and_pixel_edits_count_as_changes() {
        let mut e = editor();
        e.set_tool(Tool::Text);
        e.pointer_down(Point::new(50.0, 50.0), 4.0, M);
        e.pointer_up(Point::new(50.0, 50.0), M);
        e.update_text("Hi");
        assert!(e.is_modified(), "text still being typed is a change");
        e.update_text("");
        e.commit_text();
        assert!(!e.is_modified(), "an abandoned empty text box is not");

        e.replace_base(RgbaImage::new(400, 300));
        assert!(e.is_modified());
        e.undo();
        assert!(!e.is_modified());
    }

    #[test]
    fn color_area_probe() {
        let mut img = RgbaImage::from_pixel(100, 100, image::Rgba([255, 255, 255, 255]));
        img.put_pixel(10, 10, image::Rgba([10, 20, 30, 255]));
        let mut e = Editor::new(Document::new(img));
        e.set_tool(Tool::ColorPicker);
        assert_eq!(
            {
                e.pointer_down(Point::new(10.5, 10.5), 4.0, M);
                e.pointer_up(Point::new(10.5, 10.5), M)
            },
            Outcome::ColorPicked
        );
        assert_eq!(e.color.picked, Some(Color::rgb(10, 20, 30)));
        drag(&mut e, (0.0, 0.0), (50.0, 50.0), M);
        assert_eq!(e.color.darkest, Some(Color::rgb(10, 20, 30)));
        assert_eq!(e.color.bg, e.color.average);
    }

    #[test]
    fn draw_and_hold_recognizes_shape() {
        let mut e = editor();
        e.set_tool(Tool::Pen);
        e.pointer_down(Point::new(200.0, 150.0), 4.0, M);
        for i in 1..=40 {
            let t = i as f32 / 40.0 * std::f32::consts::TAU;
            e.pointer_move(
                Point::new(150.0 + 50.0 * t.cos() - 0.0, 150.0 + 50.0 * t.sin()),
                M,
            );
        }
        assert!(!e.check_hold(Instant::now()));
        assert!(e.check_hold(Instant::now() + HOLD_DELAY));
        e.pointer_up(Point::new(200.0, 150.0), M);
        assert!(matches!(
            e.doc.state.annotations[0].shape,
            Shape::Ellipse { .. }
        ));
        assert!(e.undo());
        assert!(e.doc.state.annotations.is_empty());
    }

    #[test]
    fn hints_name_keys_the_platform_way() {
        let hint = Tool::Arrow.hint();
        if cfg!(target_os = "macos") {
            assert!(hint.contains('⇧'), "{hint}");
        } else {
            assert!(hint.contains("Shift") && !hint.contains('⇧'), "{hint}");
            for tool in Tool::ALL {
                let h = tool.hint();
                assert!(!h.contains(['⌘', '⇧', '⌫', '↩']), "{h}");
            }
        }
    }

    #[test]
    fn step_size_follows_the_width_slider() {
        let mut e = editor();
        e.set_tool(Tool::Counter);
        e.pointer_down(Point::new(50.0, 50.0), 4.0, M);
        e.pointer_up(Point::new(50.0, 50.0), M);
        assert!(Capabilities::of(Tool::Counter).width);
        e.edit_width(10.0);
        e.edit_width(20.0);
        match e.doc.state.annotations[0].shape {
            Shape::Counter { radius, .. } => assert_eq!(radius, counter_radius(20.0)),
            ref s => panic!("{s:?}"),
        }
        // One slider drag is one undo step.
        e.undo();
        match e.doc.state.annotations[0].shape {
            Shape::Counter { radius, .. } => {
                assert_eq!(radius, counter_radius(Style::default().width))
            }
            ref s => panic!("{s:?}"),
        }
    }

    #[test]
    fn repeated_pastes_cascade() {
        let mut e = editor();
        e.set_tool(Tool::Rect);
        drag(&mut e, (10.0, 10.0), (50.0, 50.0), M);
        let copied = e.doc.state.annotations[0].clone();
        e.paste_annotation(&copied, 1);
        e.paste_annotation(&copied, 2);
        let xs: Vec<f32> = e
            .doc
            .state
            .annotations
            .iter()
            .map(|a| a.bounds().x)
            .collect();
        assert_eq!(xs.len(), 3);
        assert!(xs[0] < xs[1] && xs[1] < xs[2], "{xs:?}");
    }

    #[test]
    fn crop_keeps_the_chosen_aspect() {
        let mut e = editor();
        e.set_tool(Tool::Crop);
        e.set_crop_aspect(Some(1.0));
        let r = e.crop_draft.unwrap();
        assert_eq!((r.width, r.height), (300.0, 300.0));
        // Dragging a corner keeps it square and inside the canvas.
        drag(&mut e, (350.0, 300.0), (300.0, 200.0), M);
        let r = e.crop_draft.unwrap();
        assert!((r.width - r.height).abs() < 0.01, "{r:?}");
        assert!(
            e.doc
                .canvas_rect()
                .contains(Point::new(r.right() - 0.01, r.bottom() - 0.01))
        );
        // A new drag too.
        drag(&mut e, (390.0, 290.0), (300.0, 280.0), M);
        let r = e.crop_draft.unwrap();
        assert!((r.width - r.height).abs() < 0.01, "{r:?}");
        // Numeric size keeps the aspect and the canvas.
        e.set_crop_aspect(Some(16.0 / 9.0));
        e.crop_draft = Some(Rect::new(0.0, 0.0, 160.0, 90.0));
        e.set_crop_size(Some(320.0), None);
        assert_eq!(e.crop_draft, Some(Rect::new(0.0, 0.0, 320.0, 180.0)));
        e.set_crop_size(Some(10_000.0), None);
        let r = e.crop_draft.unwrap();
        assert!(r.width <= 400.0 && r.height <= 300.0, "{r:?}");
        e.set_crop_aspect(None);
        e.set_crop_size(None, Some(120.0));
        assert_eq!(e.crop_draft.unwrap().height, 120.0);
    }

    #[test]
    fn color_picker_sees_annotations() {
        let mut e = editor();
        e.set_tool(Tool::Redact);
        drag(&mut e, (10.0, 10.0), (60.0, 60.0), M);
        assert_eq!(e.sample(Point::new(30.0, 30.0)), Some(Color::BLACK));
        assert_eq!(
            e.sample(Point::new(200.0, 200.0)),
            Some(Color::rgb(200, 200, 200))
        );
        assert_eq!(e.sample(Point::new(-5.0, 10.0)), None);
    }

    #[test]
    fn save_target_follows_the_document() {
        let mut e = editor();
        assert_eq!(e.save_target(), SaveTarget::New);
        e.path = Some("/tmp/a/shot.JPG".into());
        assert_eq!(e.save_target(), SaveTarget::Image("/tmp/a/shot.JPG".into()));
        e.path = Some("/tmp/a/shot.snaptern".into());
        assert_eq!(
            e.save_target(),
            SaveTarget::Project("/tmp/a/shot.snaptern".into())
        );
        e.set_tool(Tool::Rect);
        drag(&mut e, (10.0, 10.0), (50.0, 50.0), M);
        assert!(e.is_modified());
        e.mark_saved(None);
        assert!(!e.is_modified());
    }

    #[test]
    fn text_alignment_applies_to_the_selection() {
        let mut e = editor();
        e.set_tool(Tool::Text);
        e.pointer_down(Point::new(50.0, 50.0), 4.0, M);
        e.update_text("Hi");
        e.commit_text();
        e.edit_text_props("align", |t| t.align = TextAlign::Center);
        assert_eq!(e.current_text().align, TextAlign::Center);
        match &e.doc.state.annotations[0].shape {
            Shape::Text { align, .. } => assert_eq!(*align, TextAlign::Center),
            s => panic!("{s:?}"),
        }
    }

    #[test]
    fn text_source_follows_crop_and_inserted_images() {
        let mut e = editor();
        let (img, origin) = e.text_source();
        assert!(Arc::ptr_eq(&img, &e.doc.base));
        assert_eq!(origin, Point::default());
        let key = e.text_source_key();
        e.mutate(|doc| doc.state.crop = Some(Rect::new(20.0, 10.0, 100.0, 50.0)));
        assert_ne!(e.text_source_key(), key);
        let (img, origin) = e.text_source();
        assert_eq!(img.dimensions(), (100, 50));
        assert_eq!(origin, Point::new(20.0, 10.0));
        // Drawn shapes aren't read; redacted areas stay hidden; inserted images are read.
        e.mutate(|doc| doc.state.crop = None);
        e.set_tool(Tool::Rect);
        drag(&mut e, (0.0, 0.0), (50.0, 50.0), M);
        e.set_tool(Tool::Redact);
        drag(&mut e, (100.0, 60.0), (140.0, 90.0), M);
        let key = e.text_source_key();
        e.insert_image(RgbaImage::from_pixel(10, 10, image::Rgba([1, 2, 3, 255])));
        assert_ne!(e.text_source_key(), key);
        let (img, origin) = e.text_source();
        assert_eq!(img.get_pixel(5, 5).0, [200, 200, 200, 255]);
        assert_ne!(img.get_pixel(120, 75).0, [200, 200, 200, 255], "redacted");
        let Shape::Image { rect: r, .. } = e.doc.state.annotations.last().unwrap().shape else {
            panic!("no image layer");
        };
        let (x, y) = ((r.x - origin.x) as u32 + 2, (r.y - origin.y) as u32 + 2);
        assert_eq!(img.get_pixel(x, y).0, [1, 2, 3, 255]);
    }
}
