use image::RgbaImage;
use snaptern_core::{Annotation, Color, LineStyle, Point, Rect, Shape, Style, TextAlign};
use vello_cpu::{
    PixmapMut, RasterizerSettings, RenderContext, Resources, TargetInit,
    color::{AlphaColor, Srgb},
    filter_effects::{EdgeMode, Filter, FilterPrimitive},
    kurbo::{
        self, Affine, BezPath, Circle, Ellipse, ParamCurve, ParamCurveArclen, QuadBez, RoundedRect,
        Shape as _, Stroke,
    },
    peniko::Gradient,
};

use crate::{pixels::Mapping, text};

#[derive(Debug)]
pub(crate) struct Painter {
    ctx: RenderContext,
    resources: Resources,
    dirty: bool,
}

impl Default for Painter {
    fn default() -> Self {
        Self {
            ctx: RenderContext::new(1, 1),
            resources: Resources::new(),
            dirty: false,
        }
    }
}

impl Painter {
    pub fn begin(&mut self, target: &RgbaImage, map: Mapping, clip: Option<Rect>) {
        self.ctx.reset_and_resize(
            u16::try_from(target.width()).expect("render tile width exceeds u16"),
            u16::try_from(target.height()).expect("render tile height exceeds u16"),
        );
        self.dirty = false;
        if let Some(clip) = clip
            && (clip.x > 0.0
                || clip.y > 0.0
                || clip.right() < target.width() as f32
                || clip.bottom() < target.height() as f32)
        {
            self.ctx.push_clip_rect(&rect(clip));
        }
        self.ctx.set_transform(map.affine());
    }

    pub fn finish(&mut self, target: &mut RgbaImage) {
        if self.dirty {
            self.ctx.flush();
            let pixmap = PixmapMut::new(self.ctx.width(), self.ctx.height(), target.as_mut())
                .expect("pixmap matches render tile");
            self.ctx.render_with(
                pixmap,
                &mut self.resources,
                RasterizerSettings {
                    target_init: TargetInit::SrcOver,
                    ..RasterizerSettings::default()
                },
            );
        }
    }

    pub fn solid_rect(&mut self, bounds: Rect, color: Color) {
        self.dirty = true;
        self.ctx.set_paint(paint(color));
        self.ctx.fill_rect(&rect(bounds));
    }

    pub fn gradient(&mut self, bounds: Rect, gradient: Gradient) {
        self.dirty = true;
        self.ctx.set_paint(gradient);
        self.ctx.fill_rect(&rect(bounds));
    }

    pub fn soft_rect(&mut self, bounds: Rect, radius: f32, sigma: f32, color: Color) {
        self.dirty = true;
        self.ctx.set_paint(paint(color));
        self.ctx
            .fill_blurred_rounded_rect(&rect(bounds), radius, sigma);
    }

    pub fn path(&mut self, path: &BezPath, color: Color, stroke: Option<&Stroke>) {
        self.dirty = true;
        self.ctx.set_paint(paint(color));
        if let Some(stroke) = stroke {
            self.ctx.set_stroke(stroke.clone());
            self.ctx.stroke_path(path);
        } else {
            self.ctx.fill_path(path);
        }
    }

    fn glyphs(
        &mut self,
        layout: &parley::Layout<()>,
        at: Point,
        color: Color,
        sketch: Option<u64>,
    ) {
        self.dirty = true;
        self.ctx.set_paint(paint(color));
        text::draw(&mut self.ctx, &mut self.resources, layout, at, sketch);
    }

    pub fn annotation(&mut self, annotation: &Annotation) {
        let style = &annotation.style;
        let width = style.width.max(0.0);
        let opacity = style.opacity.clamp(0.0, 1.0);
        if opacity <= 0.0 || !opacity.is_finite() {
            return;
        }
        let pen = Pen {
            color: style.stroke,
            width,
            line_style: style.line_style,
            sketch: style.hand_drawn.then_some(annotation.id),
        };
        let grouped = opacity < 1.0;
        if grouped {
            self.ctx.push_opacity_layer(opacity);
        }
        if style.shadow {
            let sigma = shadow_sigma(width);
            self.ctx
                .push_filter_layer(Filter::from_primitive(FilterPrimitive::DropShadow {
                    dx: 0.0,
                    dy: sigma * 0.72,
                    std_deviation: sigma,
                    color: paint(Color::rgba(0, 0, 0, 63)),
                    edge_mode: EdgeMode::None,
                }));
        }
        match &annotation.shape {
            Shape::Line { from, to } => {
                if from == to {
                    self.path(
                        &Circle::new(point(*from), f64::from(width) / 2.0).to_path(0.1),
                        pen.color,
                        None,
                    );
                } else {
                    self.stroke(&line(*from, *to), pen);
                }
            }
            Shape::Arrow {
                from,
                to,
                control,
                double_headed,
            } => {
                self.arrow(*from, *to, *control, *double_headed, pen);
            }
            Shape::Rect {
                rect,
                corner_radius,
            } => self.filled_path(&rounded(*rect, *corner_radius), style.fill, pen),
            Shape::Ellipse { rect: bounds } => self.filled_path(
                &Ellipse::from_rect(rect(*bounds)).to_path(0.08),
                style.fill,
                pen,
            ),
            Shape::Freehand { points } => {
                if let Some(path) = smoothed(points, width) {
                    if points.iter().all(|point| point == &points[0]) {
                        self.path(&path, pen.color, None);
                    } else {
                        self.stroke(&path, pen);
                    }
                }
            }
            Shape::Text {
                origin,
                text: value,
                font_size,
                bold,
                align,
                background,
            } => {
                if *font_size > 0.0 && font_size.is_finite() && !value.is_empty() {
                    let layout = text::layout(value, *font_size, *bold, *align);
                    if let Some(color) = background {
                        self.pill(&layout, *origin, *font_size, *color);
                    }
                    self.glyphs(&layout, *origin, pen.color, pen.sketch);
                }
            }
            Shape::Counter {
                center,
                number,
                radius,
            } => {
                if *radius > 0.0 {
                    let circle = Circle::new(point(*center), f64::from(*radius)).to_path(0.08);
                    self.path(&circle, style.fill.unwrap_or(pen.color), None);
                    let mut size = radius * 1.05;
                    let label = number.to_string();
                    let mut layout = text::layout(&label, size, true, TextAlign::Center);
                    if layout.width() > radius * 1.65 {
                        size *= radius * 1.65 / layout.width();
                        layout = text::layout(&label, size, true, TextAlign::Center);
                    }
                    let at = center.offset(-layout.width() / 2.0, -layout.height() / 2.0);
                    self.glyphs(&layout, at, Color::WHITE, pen.sketch);
                }
            }
            Shape::Measure { from, to } => self.measure(*from, *to, pen, style.fill),
            Shape::Redact { rect } => self.solid_rect(*rect, style.fill.unwrap_or(pen.color)),
            _ => unreachable!("raster effects are dispatched separately"),
        }
        if style.shadow {
            self.ctx.pop_layer();
        }
        if grouped {
            self.ctx.pop_layer();
        }
    }

    fn pill(&mut self, layout: &parley::Layout<()>, origin: Point, size: f32, color: Color) {
        let bounds = text::pill_rect(origin, layout, size);
        let radius = if layout.len() > 1 {
            size * 0.65
        } else {
            bounds.height / 2.0
        };
        self.path(&rounded(bounds, radius), color, None);
    }

    fn filled_path(&mut self, path: &BezPath, fill: Option<Color>, pen: Pen) {
        if let Some(fill) = fill {
            self.path(path, fill, None);
        }
        self.stroke(path, pen);
    }

    fn stroke(&mut self, path: &BezPath, pen: Pen) {
        if pen.width <= 0.0 {
            return;
        }
        let style = stroke_style(pen.width, pen.line_style);
        if let Some(seed) = pen.sketch {
            let amount = (pen.width * 0.43).clamp(0.85, 3.5);
            self.path(
                &roughen(path, seed, amount),
                pen.color,
                Some(&stroke_style(pen.width * 0.78, pen.line_style)),
            );
            self.path(
                &roughen(path, seed.wrapping_add(41), amount * 1.5),
                pen.color
                    .with_alpha((f32::from(pen.color.a) * 0.64).round() as u8),
                Some(&stroke_style(pen.width * 0.43, pen.line_style)),
            );
        } else {
            self.path(path, pen.color, Some(&style));
        }
    }

    fn arrow(&mut self, from: Point, to: Point, control: Option<Point>, double: bool, pen: Pen) {
        if pen.width <= 0.0 {
            return;
        }
        let a = point(from);
        let b = point(to);
        let curve = QuadBez::new(a, control.map(point).unwrap_or_else(|| a.midpoint(b)), b);
        let length = curve.arclen(0.1);
        if length < 0.1 {
            self.path(
                &Circle::new(b, f64::from(pen.width) / 2.0).to_path(0.1),
                pen.color,
                None,
            );
            return;
        }
        let length_limit = length * if double { 0.36 } else { 0.62 };
        let head = (f64::from(pen.width) * 3.5 + 3.0).min(length_limit);
        // Stop the round shaft inside each filled head, including when the curve
        // has a short or degenerate tangent at an endpoint.
        let inset = head * 0.58;
        let t0 = if double {
            curve.inv_arclen(inset, 0.02)
        } else {
            0.0
        };
        let t1 = curve.inv_arclen(length - inset, 0.02);
        let shaft = curve.subsegment(t0..t1).to_path(0.1);
        let translucent = pen.color.a < 255;
        if translucent {
            self.ctx.push_opacity_layer(f32::from(pen.color.a) / 255.0);
        }
        let pen = Pen {
            color: pen.color.with_alpha(255),
            ..pen
        };
        self.stroke(&shaft, pen);
        let half_width = (head * 0.48).min(f64::from(pen.width) * 1.65 + 1.5);
        self.path(
            &arrowhead(b, curve.eval(t1), head, half_width),
            pen.color,
            None,
        );
        if double {
            self.path(
                &arrowhead(a, curve.eval(t0), head, half_width),
                pen.color,
                None,
            );
        }
        if translucent {
            self.ctx.pop_layer();
        }
    }

    fn measure(&mut self, from: Point, to: Point, pen: Pen, fill: Option<Color>) {
        let length = from.distance(to);
        if length < 0.1 || !length.is_finite() {
            return;
        }
        let tick = measure_tick(pen.width);
        let (dx, dy) = (
            (from.y - to.y) * tick / length,
            (to.x - from.x) * tick / length,
        );
        self.stroke(&line(from, to), pen);
        for p in [from, to] {
            self.stroke(
                &line(p.offset(dx, dy), p.offset(-dx, -dy)),
                Pen {
                    line_style: LineStyle::Solid,
                    ..pen
                },
            );
        }

        let (layout, origin, size) = measure_label(from, to, pen.width);
        let background = fill.unwrap_or(Color::rgb(34, 39, 51));
        let foreground = if background.relative_luminance() > 0.45 {
            Color::BLACK
        } else {
            Color::WHITE
        };
        self.pill(&layout, origin, size, background);
        self.glyphs(&layout, origin, foreground, pen.sketch);
    }

    pub fn selection(&mut self, annotation: &Annotation, map: Mapping) {
        let bounds = match &annotation.shape {
            Shape::Text { .. } => text_bounds(annotation).unwrap_or_else(|| annotation.bounds()),
            _ => annotation.bounds(),
        };
        let bounds = map.rect(bounds).inflate(2.0);
        let accent = Color::BLUE;
        self.path(&rounded(bounds, 2.0), accent, Some(&Stroke::new(1.0)));
        for handle in annotation.handles() {
            let p = map.point(handle);
            let box_path = rounded(Rect::new(p.x - 3.5, p.y - 3.5, 7.0, 7.0), 1.25);
            self.path(&box_path, Color::WHITE, None);
            self.path(&box_path, accent, Some(&Stroke::new(1.25)));
        }
    }

    pub fn magnifier_rim(&mut self, lens: Rect, style: &Style) {
        let width = style.width.max(1.0);
        let opacity = style.opacity.min(1.0);
        self.path(
            &rounded(lens, lens.width / 2.0),
            style.stroke.with_alpha(crate::pixels::alpha(
                opacity * f32::from(style.stroke.a) / 255.0,
            )),
            Some(&Stroke::new(f64::from(width))),
        );
        let keyline = (width * 0.25).clamp(0.55, 1.2);
        let inner = lens.inflate(-(width + keyline) / 2.0);
        if !inner.is_empty() {
            self.path(
                &rounded(inner, inner.width / 2.0),
                Color::WHITE.with_alpha(crate::pixels::alpha(opacity * 0.86)),
                Some(&Stroke::new(f64::from(keyline))),
            );
        }
    }
}

pub(crate) fn affected_bounds(annotation: &Annotation, canvas: Rect) -> Rect {
    let style = &annotation.style;
    let stroke_pad = style.width.max(0.0) * 0.5 + 1.0;
    let common = annotation.bounds();
    let bounds = match annotation.shape {
        Shape::Spotlight { .. } => return canvas,
        Shape::Blur { rect, .. } | Shape::Pixelate { rect, .. } => return rect,
        Shape::Image { rect, .. } => {
            return if style.shadow {
                rect.inflate(15.0)
            } else {
                rect
            };
        }
        Shape::Magnifier { radius, .. } => {
            let pad = if style.shadow {
                (radius * 0.11).clamp(2.5, 12.0) * 2.5 + radius * 0.10
            } else {
                0.0
            };
            return common.inflate(pad + 2.0);
        }
        Shape::Text { font_size, .. } => text_bounds(annotation)
            .unwrap_or(common)
            .inflate((font_size * 0.30).max(0.0)),
        Shape::Measure { from, to } => common
            .union(&Rect::from_points(from, to).inflate(measure_tick(style.width) + stroke_pad))
            .union(&measure_label_bounds(from, to, style.width)),
        _ => common,
    };
    let sketch = if style.hand_drawn {
        (style.width * 0.43).clamp(0.85, 3.5) * 1.5
    } else {
        0.0
    };
    let shadow = if style.shadow {
        shadow_sigma(style.width) * 4.5 + 1.0
    } else {
        0.0
    };
    bounds.inflate(sketch + shadow)
}

fn text_bounds(annotation: &Annotation) -> Option<Rect> {
    let Shape::Text {
        origin,
        text: value,
        font_size,
        bold,
        background,
        ..
    } = &annotation.shape
    else {
        return None;
    };
    if *font_size <= 0.0 || !font_size.is_finite() {
        return None;
    }
    let layout = text::layout(value, *font_size, *bold, TextAlign::Left);
    Some(if background.is_some() {
        text::pill_rect(*origin, &layout, *font_size)
    } else {
        Rect::new(origin.x, origin.y, layout.width(), layout.height())
    })
}

fn shadow_sigma(width: f32) -> f32 {
    (width * 0.54 + 0.85).clamp(1.25, 4.5)
}

fn measure_tick(width: f32) -> f32 {
    (width.max(1.0) * 1.5 + 3.0).clamp(4.0, 14.0)
}

fn measure_label_bounds(from: Point, to: Point, width: f32) -> Rect {
    let (layout, origin, size) = measure_label(from, to, width);
    text::pill_rect(origin, &layout, size)
}

fn measure_label(
    from: Point,
    to: Point,
    width: f32,
) -> (std::rc::Rc<parley::Layout<()>>, Point, f32) {
    let size = (12.0 + width.max(1.0) * 0.8).min(30.0);
    let layout = text::layout(
        &format!("{:.0} px", from.distance(to)),
        size,
        true,
        TextAlign::Center,
    );
    let center = Point::new((from.x + to.x) * 0.5, (from.y + to.y) * 0.5);
    let origin = center.offset(-layout.width() / 2.0, -layout.height() / 2.0);
    (layout, origin, size)
}

#[derive(Clone, Copy)]
struct Pen {
    color: Color,
    width: f32,
    line_style: LineStyle,
    sketch: Option<u64>,
}

pub(crate) fn paint(color: Color) -> AlphaColor<Srgb> {
    AlphaColor::from_rgba8(color.r, color.g, color.b, color.a)
}

fn point(p: Point) -> kurbo::Point {
    (f64::from(p.x), f64::from(p.y)).into()
}

fn rect(r: Rect) -> kurbo::Rect {
    kurbo::Rect::new(r.x.into(), r.y.into(), r.right().into(), r.bottom().into())
}

pub(crate) fn rounded(r: Rect, radius: f32) -> BezPath {
    RoundedRect::from_rect(rect(r), f64::from(radius.max(0.0))).to_path(0.08)
}

fn line(from: Point, to: Point) -> BezPath {
    kurbo::Line::new(point(from), point(to)).to_path(0.1)
}

fn stroke_style(width: f32, line_style: LineStyle) -> Stroke {
    let width = f64::from(width);
    let stroke = Stroke::new(width);
    match line_style {
        LineStyle::Solid => stroke,
        LineStyle::Dashed => stroke.with_dashes(0.0, [width * 3.1, width * 2.45]),
        LineStyle::Dotted => stroke.with_dashes(0.0, [width * 0.035, width * 2.1]),
    }
}

pub(crate) fn smoothed(points: &[Point], width: f32) -> Option<BezPath> {
    let first = point(*points.first()?);
    if points.iter().all(|p| point(*p) == first) {
        return Some(Circle::new(first, f64::from(width) / 2.0).to_path(0.08));
    }
    let mut path = BezPath::new();
    path.move_to(first);
    let mut points = points.iter().copied().map(point);
    points.next();
    let mut current = points.next().unwrap_or(first);
    for next in points {
        path.quad_to(current, current.midpoint(next));
        current = next;
    }
    path.line_to(current);
    Some(path)
}

fn arrowhead(tip: kurbo::Point, shaft: kurbo::Point, length: f64, width: f64) -> BezPath {
    let dir = tip - shaft;
    let angle = dir.y.atan2(dir.x);
    let transform = Affine::translate(tip.to_vec2()) * Affine::rotate(angle);
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    path.quad_to((-length * 0.19, -width * 0.39), (-length * 0.91, -width));
    path.quad_to((-length * 1.06, -width * 1.08), (-length, -width * 0.83));
    path.quad_to((-length * 0.77, -width * 0.27), (-length * 0.72, 0.0));
    path.quad_to((-length * 0.77, width * 0.27), (-length, width * 0.83));
    path.quad_to((-length * 1.06, width * 1.08), (-length * 0.91, width));
    path.quad_to((-length * 0.19, width * 0.39), (0.0, 0.0));
    path.close_path();
    transform * path
}

/// A stable hash with no platform-dependent RNG state.
pub(crate) fn noise(mut seed: u64) -> f32 {
    seed = (seed ^ (seed >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    seed = (seed ^ (seed >> 27)).wrapping_mul(0x94d049bb133111eb);
    let bits = ((seed ^ (seed >> 31)) >> 40) as u32;
    bits as f32 / 8_388_608.0 - 1.0
}

fn roughen(path: &BezPath, seed: u64, amount: f32) -> BezPath {
    use kurbo::PathEl;
    let mut rough = BezPath::new();
    let mut current = kurbo::Point::ZERO;
    let mut first = current;
    let mut previous = current;
    let mut index = 0;
    let mut jitter = |p: kurbo::Point| {
        let key = seed.wrapping_add(index * 2);
        index += 1;
        p + kurbo::Vec2::new(
            f64::from(amount * noise(key)),
            f64::from(amount * noise(key.wrapping_add(1))),
        )
    };

    // Subdivide long straight edges, then join the jittered samples with quadratics.
    kurbo::flatten(path.iter(), 0.75, |element| {
        let (end, closed) = match element {
            PathEl::MoveTo(p) => {
                current = p;
                first = p;
                previous = jitter(p);
                rough.move_to(previous);
                return;
            }
            PathEl::LineTo(p) => (p, false),
            PathEl::ClosePath => (first, true),
            _ => unreachable!("flatten emits lines"),
        };
        let count = ((end - current).hypot() / 18.0).ceil().clamp(1.0, 256.0) as u32;
        for step in 1..=count {
            let next = jitter(current.lerp(end, f64::from(step) / f64::from(count)));
            rough.quad_to(previous, previous.midpoint(next));
            previous = next;
        }
        current = end;
        if closed {
            rough.line_to(previous);
            rough.close_path();
        }
    });
    if !rough.is_empty() && !matches!(rough.elements().last(), Some(PathEl::ClosePath)) {
        rough.line_to(previous);
    }
    rough
}
