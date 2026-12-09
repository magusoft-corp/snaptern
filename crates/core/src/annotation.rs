use crate::color::Color;
use crate::geom::{Point, Rect, distance_to_segment, quad_point};
use serde::{Deserialize, Serialize};

pub type AnnotationId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LineStyle {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Style {
    pub stroke: Color,
    pub fill: Option<Color>,
    pub width: f32,
    /// 0.0–1.0, applied to the whole annotation.
    pub opacity: f32,
    pub line_style: LineStyle,
    /// Sketchy, hand-drawn rendering for shapes, arrows and text.
    pub hand_drawn: bool,
    pub shadow: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            stroke: Color::RED,
            fill: None,
            width: 4.0,
            opacity: 1.0,
            line_style: LineStyle::Solid,
            hand_drawn: false,
            shadow: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Time range in seconds, used by markups on video.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TimeRange {
    pub start: f64,
    pub end: f64,
}

impl TimeRange {
    pub fn contains(&self, t: f64) -> bool {
        t >= self.start && t <= self.end
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Shape {
    Arrow {
        from: Point,
        to: Point,
        /// Quadratic control point for curved arrows.
        control: Option<Point>,
        double_headed: bool,
    },
    Line {
        from: Point,
        to: Point,
    },
    Rect {
        rect: Rect,
        corner_radius: f32,
    },
    Ellipse {
        rect: Rect,
    },
    Freehand {
        points: Vec<Point>,
    },
    /// Semi-transparent marker stroke drawn under text.
    Highlighter {
        points: Vec<Point>,
    },
    Text {
        origin: Point,
        text: String,
        font_size: f32,
        bold: bool,
        align: TextAlign,
        /// Pill-shaped background behind the text.
        background: Option<Color>,
    },
    /// Numbered step marker.
    Counter {
        center: Point,
        number: u32,
        radius: f32,
    },
    Blur {
        rect: Rect,
        radius: f32,
    },
    Pixelate {
        rect: Rect,
        block: f32,
    },
    /// Solid box that hides content (uses style.fill or stroke).
    Redact {
        rect: Rect,
    },
    /// Dims everything outside `rect`.
    Spotlight {
        rect: Rect,
        dim: f32,
    },
    /// Circular loupe that shows `source` enlarged at `center`.
    Magnifier {
        source: Point,
        center: Point,
        radius: f32,
        zoom: f32,
    },
    /// Ruler with its length stamped on the image.
    Measure {
        from: Point,
        to: Point,
    },
    /// Another image placed on the canvas (combine screenshots, overlays, signatures).
    Image {
        image_id: u64,
        rect: Rect,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: AnnotationId,
    pub shape: Shape,
    pub style: Style,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<TimeRange>,
    #[serde(default)]
    pub hidden: bool,
}

impl Annotation {
    pub fn new(id: AnnotationId, shape: Shape, style: Style) -> Self {
        Self {
            id,
            shape,
            style,
            time: None,
            hidden: false,
        }
    }

    /// Approximate bounds in canvas coordinates, including stroke width.
    pub fn bounds(&self) -> Rect {
        let pad = self.style.width / 2.0 + 1.0;
        let r = match &self.shape {
            Shape::Arrow {
                from, to, control, ..
            } => {
                let mut pts = vec![*from, *to];
                pts.extend(control.iter().copied());
                Rect::bounding(&pts).inflate(self.style.width * 3.5 + 3.0)
            }
            Shape::Line { from, to } | Shape::Measure { from, to } => Rect::bounding(&[*from, *to]),
            Shape::Rect { rect, .. }
            | Shape::Ellipse { rect }
            | Shape::Blur { rect, .. }
            | Shape::Pixelate { rect, .. }
            | Shape::Redact { rect }
            | Shape::Spotlight { rect, .. }
            | Shape::Image { rect, .. } => *rect,
            Shape::Freehand { points } => Rect::bounding(points),
            Shape::Highlighter { points } => Rect::bounding(points).inflate(self.style.width * 2.0),
            Shape::Text {
                origin,
                text,
                font_size,
                ..
            } => {
                let lines = text.lines().count().max(1) as f32;
                let longest = text
                    .lines()
                    .map(|l| l.chars().count())
                    .max()
                    .unwrap_or(1)
                    .max(1) as f32;
                Rect::new(
                    origin.x,
                    origin.y,
                    longest * font_size * 0.6,
                    lines * font_size * 1.25,
                )
            }
            Shape::Counter { center, radius, .. } => Rect::new(
                center.x - radius,
                center.y - radius,
                radius * 2.0,
                radius * 2.0,
            ),
            Shape::Magnifier { center, radius, .. } => Rect::new(
                center.x - radius,
                center.y - radius,
                radius * 2.0,
                radius * 2.0,
            ),
        };
        r.inflate(pad)
    }

    /// The shape's own box, without the stroke, that lines up with others when snapping:
    /// an arrow's ends, a rectangle's edges, a step's circle.
    pub fn snap_bounds(&self) -> Rect {
        match &self.shape {
            Shape::Arrow { from, to, .. }
            | Shape::Line { from, to }
            | Shape::Measure { from, to } => Rect::bounding(&[*from, *to]),
            Shape::Freehand { points } | Shape::Highlighter { points } => Rect::bounding(points),
            _ => self.bounds().inflate(-(self.style.width / 2.0 + 1.0)),
        }
    }

    /// Whether a click at `p` (canvas coordinates) selects this annotation.
    pub fn hit_test(&self, p: Point, tolerance: f32) -> bool {
        let tol = tolerance + self.style.width / 2.0;
        match &self.shape {
            Shape::Arrow {
                from,
                to,
                control: Some(c),
                ..
            } => {
                let mut prev = *from;
                (1..=24).any(|i| {
                    let q = quad_point(*from, *c, *to, i as f32 / 24.0);
                    let hit = distance_to_segment(p, prev, q) <= tol;
                    prev = q;
                    hit
                })
            }
            Shape::Arrow { from, to, .. }
            | Shape::Line { from, to }
            | Shape::Measure { from, to } => distance_to_segment(p, *from, *to) <= tol,
            Shape::Rect { rect, .. } if self.style.fill.is_none() => {
                let outer = rect.inflate(tol);
                let inner = rect.inflate(-tol);
                outer.contains(p) && (inner.is_empty() || !inner.contains(p))
            }
            Shape::Ellipse { rect } if self.style.fill.is_none() => {
                let c = rect.center();
                let (rx, ry) = (rect.width / 2.0, rect.height / 2.0);
                if rx <= 0.0 || ry <= 0.0 {
                    return false;
                }
                let d = ((p.x - c.x) / rx).powi(2) + ((p.y - c.y) / ry).powi(2);
                let band = tol / rx.min(ry);
                (d.sqrt() - 1.0).abs() <= band
            }
            Shape::Ellipse { rect } => {
                let c = rect.center();
                let (rx, ry) = (rect.width / 2.0 + tol, rect.height / 2.0 + tol);
                ((p.x - c.x) / rx).powi(2) + ((p.y - c.y) / ry).powi(2) <= 1.0
            }
            Shape::Freehand { points } | Shape::Highlighter { points } => {
                let tol = if matches!(self.shape, Shape::Highlighter { .. }) {
                    tol * 3.0
                } else {
                    tol
                };
                match points.len() {
                    0 => false,
                    1 => points[0].distance(p) <= tol,
                    _ => points
                        .windows(2)
                        .any(|w| distance_to_segment(p, w[0], w[1]) <= tol),
                }
            }
            Shape::Counter { center, radius, .. } | Shape::Magnifier { center, radius, .. } => {
                center.distance(p) <= radius + tolerance
            }
            Shape::Spotlight { rect, .. } => {
                let outer = rect.inflate(tol);
                let inner = rect.inflate(-tol);
                outer.contains(p) && !inner.contains(p)
            }
            _ => self.bounds().inflate(tolerance).contains(p),
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        let mv = |p: &mut Point| *p = p.offset(dx, dy);
        match &mut self.shape {
            Shape::Arrow {
                from, to, control, ..
            } => {
                mv(from);
                mv(to);
                if let Some(c) = control {
                    mv(c);
                }
            }
            Shape::Line { from, to } | Shape::Measure { from, to } => {
                mv(from);
                mv(to);
            }
            Shape::Rect { rect, .. }
            | Shape::Ellipse { rect }
            | Shape::Blur { rect, .. }
            | Shape::Pixelate { rect, .. }
            | Shape::Redact { rect }
            | Shape::Spotlight { rect, .. }
            | Shape::Image { rect, .. } => *rect = rect.translate(dx, dy),
            Shape::Freehand { points } | Shape::Highlighter { points } => {
                points.iter_mut().for_each(mv)
            }
            Shape::Text { origin, .. } => mv(origin),
            Shape::Counter { center, .. } => mv(center),
            Shape::Magnifier { center, source, .. } => {
                mv(center);
                mv(source);
            }
        }
    }

    /// Editable control points (handles) shown when selected.
    pub fn handles(&self) -> Vec<Point> {
        match &self.shape {
            Shape::Arrow {
                from, to, control, ..
            } => {
                let mid =
                    control.unwrap_or(Point::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0));
                vec![*from, *to, mid]
            }
            Shape::Line { from, to } | Shape::Measure { from, to } => vec![*from, *to],
            Shape::Rect { rect, .. }
            | Shape::Ellipse { rect }
            | Shape::Blur { rect, .. }
            | Shape::Pixelate { rect, .. }
            | Shape::Redact { rect }
            | Shape::Spotlight { rect, .. }
            | Shape::Image { rect, .. } => vec![
                Point::new(rect.x, rect.y),
                Point::new(rect.right(), rect.y),
                Point::new(rect.right(), rect.bottom()),
                Point::new(rect.x, rect.bottom()),
            ],
            Shape::Magnifier { source, center, .. } => vec![*center, *source],
            _ => Vec::new(),
        }
    }

    /// Moves handle `index` (as returned by [`handles`](Self::handles)) to `p` and returns
    /// the index of the handle now at `p`. That is `index`, except for a corner dragged past
    /// the opposite edge: the box flips and the handle becomes the mirrored corner, so the
    /// rest of the drag should continue with the returned index.
    pub fn move_handle(&mut self, index: usize, p: Point) -> usize {
        match &mut self.shape {
            Shape::Arrow {
                from, to, control, ..
            } => match index {
                0 => *from = p,
                1 => *to = p,
                _ => *control = Some(p),
            },
            Shape::Line { from, to } | Shape::Measure { from, to } => {
                if index == 0 {
                    *from = p
                } else {
                    *to = p
                }
            }
            Shape::Rect { rect, .. }
            | Shape::Ellipse { rect }
            | Shape::Blur { rect, .. }
            | Shape::Pixelate { rect, .. }
            | Shape::Redact { rect }
            | Shape::Spotlight { rect, .. }
            | Shape::Image { rect, .. } => {
                let opposite = match index {
                    0 => Point::new(rect.right(), rect.bottom()),
                    1 => Point::new(rect.x, rect.bottom()),
                    2 => Point::new(rect.x, rect.y),
                    _ => Point::new(rect.right(), rect.y),
                };
                *rect = Rect::from_points(opposite, p);
                // On the anchor's line the corner keeps its side.
                let right = p.x > opposite.x || (p.x == opposite.x && matches!(index, 1 | 2));
                let bottom = p.y > opposite.y || (p.y == opposite.y && matches!(index, 2 | 3));
                return match (right, bottom) {
                    (false, false) => 0,
                    (true, false) => 1,
                    (true, true) => 2,
                    (false, true) => 3,
                };
            }
            Shape::Magnifier { source, center, .. } => {
                if index == 0 {
                    *center = p
                } else {
                    *source = p
                }
            }
            _ => {}
        }
        index
    }

    pub fn is_visible_at(&self, t: Option<f64>) -> bool {
        !self.hidden
            && match (self.time, t) {
                (Some(range), Some(t)) => range.contains(t),
                _ => true,
            }
    }
}

/// Converts a rough freehand stroke into a clean shape when it resembles one
/// ("Draw & Hold" / shape recognition). Returns `None` if nothing matches.
pub fn recognize_shape(points: &[Point]) -> Option<Shape> {
    if points.len() < 5 {
        return None;
    }
    let first = points[0];
    let last = *points.last()?;
    let bounds = Rect::bounding(points);
    let diag = (bounds.width.powi(2) + bounds.height.powi(2)).sqrt();
    if diag < 12.0 {
        return None;
    }
    let path_len: f32 = points.windows(2).map(|w| w[0].distance(w[1])).sum();
    let closed = first.distance(last) < diag * 0.2;

    if !closed {
        let straight = first.distance(last);
        if straight / path_len > 0.92 {
            return Some(Shape::Line {
                from: first,
                to: last,
            });
        }
        return None;
    }

    // Closed: compare to an ellipse vs a rectangle by mean distance to each outline.
    let c = bounds.center();
    let (rx, ry) = (bounds.width / 2.0, bounds.height / 2.0);
    if rx < 4.0 || ry < 4.0 {
        return None;
    }
    let mut ellipse_err = 0.0;
    let mut rect_err = 0.0;
    for p in points {
        let dx = (p.x - c.x) / rx;
        let dy = (p.y - c.y) / ry;
        ellipse_err += ((dx * dx + dy * dy).sqrt() - 1.0).abs();
        let d_edge = (p.x - bounds.x)
            .abs()
            .min((p.x - bounds.right()).abs())
            .min((p.y - bounds.y).abs())
            .min((p.y - bounds.bottom()).abs());
        rect_err += d_edge / rx.min(ry);
    }
    let n = points.len() as f32;
    ellipse_err /= n;
    rect_err /= n;
    if ellipse_err.min(rect_err) > 0.25 {
        return None;
    }
    Some(if rect_err < ellipse_err {
        Shape::Rect {
            rect: bounds,
            corner_radius: 0.0,
        }
    } else {
        Shape::Ellipse { rect: bounds }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ann(shape: Shape) -> Annotation {
        Annotation::new(1, shape, Style::default())
    }

    #[test]
    fn arrow_hit_and_translate() {
        let mut a = ann(Shape::Arrow {
            from: Point::new(0.0, 0.0),
            to: Point::new(100.0, 0.0),
            control: None,
            double_headed: false,
        });
        assert!(a.hit_test(Point::new(50.0, 3.0), 2.0));
        assert!(!a.hit_test(Point::new(50.0, 30.0), 2.0));
        a.translate(10.0, 10.0);
        assert!(a.hit_test(Point::new(60.0, 10.0), 2.0));
    }

    #[test]
    fn rect_handle_resize_normalizes() {
        let mut a = ann(Shape::Rect {
            rect: Rect::new(10.0, 10.0, 20.0, 20.0),
            corner_radius: 0.0,
        });
        // Bottom-right dragged past the top-left corner becomes the top-left handle.
        assert_eq!(a.move_handle(2, Point::new(0.0, 0.0)), 0);
        assert_eq!(
            a.shape,
            Shape::Rect {
                rect: Rect::new(0.0, 0.0, 10.0, 10.0),
                corner_radius: 0.0
            }
        );
        // Continuing with that index keeps growing the box on the other side.
        assert_eq!(a.move_handle(0, Point::new(5.0, -5.0)), 0);
        assert_eq!(a.handles()[0], Point::new(5.0, -5.0));
        assert_eq!(a.handles()[2], Point::new(10.0, 10.0));
        // Past the right edge only: top-left becomes top-right.
        assert_eq!(a.move_handle(0, Point::new(30.0, 0.0)), 1);
        assert_eq!(a.handles()[1], Point::new(30.0, 0.0));
    }

    #[test]
    fn recognizes_circle_and_line() {
        let circle: Vec<Point> = (0..=40)
            .map(|i| {
                let t = i as f32 / 40.0 * std::f32::consts::TAU;
                Point::new(100.0 + 50.0 * t.cos(), 100.0 + 50.0 * t.sin())
            })
            .collect();
        assert!(matches!(
            recognize_shape(&circle),
            Some(Shape::Ellipse { .. })
        ));
        let line: Vec<Point> = (0..20)
            .map(|i| Point::new(i as f32 * 5.0, i as f32 * 2.0 + (i % 2) as f32))
            .collect();
        assert!(matches!(recognize_shape(&line), Some(Shape::Line { .. })));
        let square: Vec<Point> = (0..40)
            .map(|i| {
                let s = (i % 10) as f32 * 10.0;
                match i / 10 {
                    0 => Point::new(s, 0.0),
                    1 => Point::new(100.0, s),
                    2 => Point::new(100.0 - s, 100.0),
                    _ => Point::new(0.0, 100.0 - s),
                }
            })
            .collect();
        assert!(matches!(recognize_shape(&square), Some(Shape::Rect { .. })));
    }

    #[test]
    fn serde_roundtrip() {
        let a = ann(Shape::Text {
            origin: Point::new(1.0, 2.0),
            text: "Ahoj 你好".into(),
            font_size: 24.0,
            bold: true,
            align: TextAlign::Left,
            background: Some(Color::WHITE),
        });
        let json = serde_json::to_string(&a).unwrap();
        assert_eq!(serde_json::from_str::<Annotation>(&json).unwrap(), a);
    }
}
