use image::RgbaImage;
use snaptern_core::{Backdrop, BackdropLayout, Background, Color, CornerStyle, Rect, Size};
use vello_cpu::peniko::Gradient;

use crate::{
    background::{Images, render_background},
    pixels::{self, Bounds, Mapping, alpha, mul_alpha, over, rect_coverage, rounded_coverage},
    vector::{Painter, paint},
};

/// Same contract as `Backdrop::layout` (core, WP1). Kept private here until that lands so
/// the renderer does not call a stub; the lead swaps the call sites to the core function.
pub(crate) fn layout(backdrop: &Backdrop, width: u32, height: u32) -> BackdropLayout {
    let full = Rect::new(0.0, 0.0, width as f32, height as f32);
    if !backdrop.enabled {
        return BackdropLayout {
            canvas: Size::new(width, height),
            frame: full,
            content: full,
        };
    }
    let inset = backdrop.inset.max(0.0).ceil() as u32;
    let (fw, fh) = (
        width.saturating_add(inset.saturating_mul(2)),
        height.saturating_add(inset.saturating_mul(2)),
    );
    let padding = backdrop.padding.max(0.0).ceil() as u32;
    let double = padding.saturating_mul(2);
    let (mut cw, mut ch) = (fw.saturating_add(double), fh.saturating_add(double));
    if let Some(aspect) = backdrop
        .aspect
        .filter(|aspect| aspect.is_finite() && *aspect > 0.0)
    {
        let (wf, hf, aspect) = (f64::from(cw), f64::from(ch), f64::from(aspect));
        if wf / hf < aspect {
            cw = (hf * aspect).round().max(wf) as u32;
        } else {
            ch = (wf / aspect).round().max(hf) as u32;
        }
    }
    let (x, y) = ((cw - fw) / 2, (ch - fh) / 2);
    BackdropLayout {
        canvas: Size::new(cw, ch),
        frame: Rect::new(x as f32, y as f32, fw as f32, fh as f32),
        content: Rect::new(
            (x + inset) as f32,
            (y + inset) as f32,
            width as f32,
            height as f32,
        ),
    }
}

/// Flattens a premultiplied `image` onto its backdrop (premultiplied output).
pub(crate) fn apply(image: RgbaImage, backdrop: &Backdrop, images: &Images) -> RgbaImage {
    if !backdrop.enabled || image.is_empty() {
        return image;
    }
    let (w, h) = image.dimensions();
    let layout = layout(backdrop, w, h);
    let mut resolved;
    let backdrop = if backdrop.inset > 0.0 && backdrop.inset_color.is_none() {
        resolved = backdrop.clone();
        resolved.inset_color = Some(edge_color(&image));
        &resolved
    } else {
        backdrop
    };
    let mut target = layer_premultiplied(
        backdrop,
        layout.canvas.width,
        layout.canvas.height,
        layout.frame,
        images,
    );
    let (x, y) = (layout.content.x as i32, layout.content.y as i32);
    let mask = Mask::new(backdrop, layout.frame, layout.content);
    let Some(visible) = Bounds::of(layout.content).intersect(Bounds::image(&target)) else {
        return target;
    };
    for py in visible.y..visible.bottom {
        for px in visible.x..visible.right {
            let coverage = mask.coverage(px, py);
            let src = image.get_pixel((px - x) as u32, (py - y) as u32).0;
            over(
                &mut target.get_pixel_mut(px as u32, py as u32).0,
                src,
                alpha(coverage),
            );
        }
    }
    target
}

/// Average colour of the outermost pixel ring of a straight-alpha `image`, opaque; the
/// default fill of a backdrop inset.
pub fn edge_color(image: &RgbaImage) -> Color {
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return Color::WHITE;
    }
    let mut sum = [0u64; 4];
    let mut add = |x: u32, y: u32| {
        let p = image.get_pixel(x, y).0;
        let a = u64::from(p[3]);
        for c in 0..3 {
            sum[c] += u64::from(p[c]) * a;
        }
        sum[3] += a;
    };
    for x in 0..w {
        add(x, 0);
        if h > 1 {
            add(x, h - 1);
        }
    }
    for y in 1..h.saturating_sub(1) {
        add(0, y);
        if w > 1 {
            add(w - 1, y);
        }
    }
    if sum[3] == 0 {
        return Color::WHITE;
    }
    let c = |i: usize| ((sum[i] + sum[3] / 2) / sum[3]).min(255) as u8;
    Color::rgba(c(0), c(1), c(2), 255)
}

/// Draws a straight-alpha `image` scaled into `content` through the backdrop's rounded mask
/// (concentric corners when there is an inset, clipped inside the border) onto a layer from
/// `backdrop_layer`. `frame` and `content` are in `target` pixels, so the editor preview
/// (view scale) and the compositor use exactly the mask that export uses.
pub fn frame_content(
    target: &mut RgbaImage,
    backdrop: &Backdrop,
    frame: Rect,
    content: Rect,
    image: &RgbaImage,
) {
    if image.is_empty() || content.width <= 0.0 || content.height <= 0.0 {
        return;
    }
    let Some(visible) = Bounds::of(content).intersect(Bounds::image(target)) else {
        return;
    };
    let mask = Mask::new(backdrop, frame, content);
    let sx = image.width() as f32 / content.width;
    let sy = image.height() as f32 / content.height;
    let aligned = sx == 1.0 && sy == 1.0 && content.x.fract() == 0.0 && content.y.fract() == 0.0;
    for py in visible.y..visible.bottom {
        for px in visible.x..visible.right {
            let coverage = mask.coverage(px, py);
            if coverage <= 0.0 {
                continue;
            }
            let src = if aligned {
                let p = image
                    .get_pixel(
                        (px - content.x as i32) as u32,
                        (py - content.y as i32) as u32,
                    )
                    .0;
                [
                    mul_alpha(p[0], p[3]),
                    mul_alpha(p[1], p[3]),
                    mul_alpha(p[2], p[3]),
                    p[3],
                ]
            } else {
                pixels::bilinear(
                    image,
                    (px as f32 + 0.5 - content.x) * sx - 0.5,
                    (py as f32 + 0.5 - content.y) * sy - 0.5,
                    true,
                )
            };
            let dst = &mut target.get_pixel_mut(px as u32, py as u32).0;
            let a = dst[3];
            if a != 255 {
                *dst = [
                    mul_alpha(dst[0], a),
                    mul_alpha(dst[1], a),
                    mul_alpha(dst[2], a),
                    a,
                ];
            }
            over(dst, src, alpha(coverage));
            if dst[3] != 255 && dst[3] != 0 {
                let a = u32::from(dst[3]);
                for c in &mut dst[..3] {
                    *c = ((255 * u32::from(*c) + a / 2) / a).min(255) as u8;
                }
            }
        }
    }
}

/// Coverage of the content: its own rounded rect (radius reduced by the inset), clipped
/// inside the border.
struct Mask {
    content: Rect,
    content_radius: f32,
    inner: Option<(Rect, f32)>,
    style: CornerStyle,
}

impl Mask {
    fn new(backdrop: &Backdrop, frame: Rect, content: Rect) -> Self {
        let radius = frame_radius(backdrop, frame);
        let inset = ((frame.width - content.width) * 0.5).max(0.0);
        let inner = backdrop
            .border
            .filter(|b| b.width > 0.0 && b.width.is_finite() && b.color.a > 0)
            .map(|b| (frame.inflate(-b.width), (radius - b.width).max(0.0)));
        Self {
            content,
            content_radius: (radius - inset)
                .max(0.0)
                .min(content.width.min(content.height) * 0.5),
            inner,
            style: backdrop.corner_style,
        }
    }

    fn coverage(&self, x: i32, y: i32) -> f32 {
        let c = card_coverage(self.content, self.content_radius, self.style, x, y);
        match self.inner {
            Some((rect, radius)) if c > 0.0 => c.min(card_coverage(rect, radius, self.style, x, y)),
            _ => c,
        }
    }
}

fn frame_radius(backdrop: &Backdrop, frame: Rect) -> f32 {
    backdrop
        .corner_radius
        .max(0.0)
        .min(frame.width.min(frame.height) * 0.5)
}

/// Pixel coverage of a rounded rect with circular or continuous (superellipse) corners.
pub(crate) fn card_coverage(rect: Rect, radius: f32, style: CornerStyle, x: i32, y: i32) -> f32 {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return 0.0;
    }
    match style {
        CornerStyle::Round => rounded_coverage(rect, radius, radius, x, y),
        CornerStyle::Continuous => {
            // Continuous corners start earlier than a circular arc of the same radius and
            // blend into the straight edge with matching curvature.
            let extent = (radius * 1.28).min(rect.width.min(rect.height) * 0.5);
            let dx = (x as f32 + 0.5 - rect.center().x).abs() - rect.width * 0.5;
            let dy = (y as f32 + 0.5 - rect.center().y).abs() - rect.height * 0.5;
            if extent <= 0.0 || dx <= -extent || dy <= -extent {
                return rect_coverage(rect, x, y);
            }
            const N: f32 = 5.0;
            let u = ((dx + extent) / extent).max(0.0);
            let v = ((dy + extent) / extent).max(0.0);
            let length = (u.powf(N) + v.powf(N)).powf(1.0 / N);
            if length < 0.5 {
                return rect_coverage(rect, x, y);
            }
            let gu = (u / length).powf(N - 1.0);
            let gv = (v / length).powf(N - 1.0);
            let gradient = gu.hypot(gv) / extent;
            (0.5 - (length - 1.0) / gradient).clamp(0.0, 1.0)
        }
    }
}

/// Opaque Solid/Gradient background through the vector painter (the original path).
pub(crate) fn vector_background(bg: &Background, width: u32, height: u32) -> RgbaImage {
    let mut image = crate::render_tiles(width, height, |tile| {
        let mut target = RgbaImage::new(tile.width(), tile.height());
        let mut painter = Painter::default();
        painter.begin(&target, Mapping::IDENTITY.shifted(tile.x, tile.y), None);
        paint_vector(&mut painter, bg, width, height);
        painter.finish(&mut target);
        target
    });
    pixels::straighten(&mut image);
    image
}

fn paint_vector(painter: &mut Painter, bg: &Background, width: u32, height: u32) {
    let size = Rect::new(0.0, 0.0, width as f32, height as f32);
    match *bg {
        Background::Gradient { from, to, angle } => {
            // Zero points right; angles increase clockwise in image coordinates.
            let (dy, dx) = f64::from(angle).to_radians().sin_cos();
            let center = (f64::from(width) * 0.5, f64::from(height) * 0.5);
            let length = center.0 * dx.abs() + center.1 * dy.abs();
            let gradient = Gradient::new_linear(
                (center.0 - dx * length, center.1 - dy * length),
                (center.0 + dx * length, center.1 + dy * length),
            )
            .with_stops([paint(from), paint(to)]);
            painter.gradient(size, gradient);
        }
        Background::Solid { color } => painter.solid_rect(size, color),
        _ => painter.solid_rect(size, Color::WHITE),
    }
}

pub(crate) fn layer(
    backdrop: &Backdrop,
    width: u32,
    height: u32,
    frame: Rect,
    images: &Images,
) -> RgbaImage {
    let mut image = layer_premultiplied(backdrop, width, height, frame, images);
    pixels::straighten(&mut image);
    image
}

fn layer_premultiplied(
    backdrop: &Backdrop,
    width: u32,
    height: u32,
    frame: Rect,
    images: &Images,
) -> RgbaImage {
    let vector = matches!(
        backdrop.background,
        Background::Solid { .. } | Background::Gradient { .. }
    );
    let background = (!vector).then(|| {
        render_background(
            &backdrop.background,
            backdrop.background_blur,
            width,
            height,
            images,
        )
    });
    let radius = frame_radius(backdrop, frame);
    let inset = backdrop
        .inset
        .max(0.0)
        .min(frame.width.min(frame.height) * 0.5);
    let content = frame.inflate(-inset);
    let shadow = shadow(backdrop, frame, content);
    let inset_fill =
        (inset > 0.0).then(|| premultiplied(backdrop.inset_color.unwrap_or(Color::WHITE)));
    let border = backdrop
        .border
        .filter(|b| b.width > 0.0 && b.width.is_finite() && b.color.a > 0);

    crate::render_tiles(width, height, |tile| {
        let mut target = match &background {
            Some(bg) => image::imageops::crop_imm(
                bg,
                tile.x as u32,
                tile.y as u32,
                tile.width(),
                tile.height(),
            )
            .to_image(),
            None => RgbaImage::new(tile.width(), tile.height()),
        };
        let mut painter = Painter::default();
        painter.begin(&target, Mapping::IDENTITY.shifted(tile.x, tile.y), None);
        if vector {
            paint_vector(&mut painter, &backdrop.background, width, height);
        }
        if let Some((rect, sigma, color)) = shadow {
            painter.soft_rect(rect, radius, sigma, color);
        }
        painter.finish(&mut target);

        if inset_fill.is_some() || border.is_some() {
            let Some(visible) = Bounds::of(frame).intersect(tile) else {
                return target;
            };
            for py in visible.y..visible.bottom {
                for px in visible.x..visible.right {
                    let outer = card_coverage(frame, radius, backdrop.corner_style, px, py);
                    if outer <= 0.0 {
                        continue;
                    }
                    let dst = &mut target
                        .get_pixel_mut((px - tile.x) as u32, (py - tile.y) as u32)
                        .0;
                    if let Some(fill) = inset_fill {
                        over(dst, fill, alpha(outer));
                    }
                    if let Some(border) = border {
                        let inner = card_coverage(
                            frame.inflate(-border.width),
                            (radius - border.width).max(0.0),
                            backdrop.corner_style,
                            px,
                            py,
                        );
                        let ring = (outer - inner).max(0.0);
                        over(dst, premultiplied(border.color), alpha(ring));
                    }
                }
            }
        }
        target
    })
}

fn premultiplied(color: Color) -> [u8; 4] {
    [
        mul_alpha(color.r, color.a),
        mul_alpha(color.g, color.a),
        mul_alpha(color.b, color.a),
        color.a,
    ]
}

/// Shadow rect, Gaussian sigma and colour; `None` when there is no shadow.
fn shadow(backdrop: &Backdrop, frame: Rect, content: Rect) -> Option<(Rect, f32, Color)> {
    match backdrop.shadow_style {
        Some(style) => {
            let opacity = style.opacity.clamp(0.0, 1.0);
            if opacity <= 0.0 || !opacity.is_finite() {
                return None;
            }
            let sigma = if style.blur.is_finite() {
                style.blur.max(0.0)
            } else {
                0.0
            };
            let distance = if style.distance.is_finite() {
                style.distance
            } else {
                0.0
            };
            let (sin, cos) = style.angle.to_radians().sin_cos();
            Some((
                frame.translate(cos * distance, sin * distance),
                sigma.max(0.01),
                Color::rgba(0, 0, 0, alpha(opacity)),
            ))
        }
        None => {
            let shadow = backdrop.shadow.clamp(0.0, 1.0);
            if shadow.is_nan() || shadow <= 0.0 {
                return None;
            }
            let (w, h) = (content.width, content.height);
            let sigma = ((w.min(h) * 0.04).clamp(5.0, 32.0)) * (0.7 + shadow * 0.55);
            Some((
                frame.translate(0.0, sigma * 0.67),
                sigma,
                Color::rgba(0, 0, 0, alpha(shadow * 0.68)),
            ))
        }
    }
}
