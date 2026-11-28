use image::RgbaImage;
use snaptern_core::{Backdrop, Background, Color, Rect};
use vello_cpu::peniko::Gradient;

use crate::{
    pixels::{Bounds, Mapping, alpha, over, rounded_coverage},
    vector::{Painter, paint},
};

pub(crate) fn apply(image: RgbaImage, backdrop: &Backdrop) -> RgbaImage {
    if !backdrop.enabled || image.is_empty() {
        return image;
    }
    let (w, h) = image.dimensions();
    let padding = backdrop.padding.max(0.0).ceil() as u32;
    let double = padding.saturating_mul(2);
    let (mut width, mut height) = (w.saturating_add(double), h.saturating_add(double));
    if let Some(aspect) = backdrop
        .aspect
        .filter(|aspect| aspect.is_finite() && *aspect > 0.0)
    {
        let (wf, hf, aspect) = (f64::from(width), f64::from(height), f64::from(aspect));
        if wf / hf < aspect {
            width = (hf * aspect).round().max(wf) as u32;
        } else {
            height = (wf / aspect).round().max(hf) as u32;
        }
    }

    let x = (width - w) / 2;
    let y = (height - h) / 2;
    let frame = Rect::new(x as f32, y as f32, w as f32, h as f32);
    let radius = backdrop
        .corner_radius
        .max(0.0)
        .min(frame.width.min(frame.height) * 0.5);
    let shadow = backdrop.shadow.clamp(0.0, 1.0);
    let size = Rect::new(0.0, 0.0, width as f32, height as f32);

    crate::render_tiles(width, height, |tile| {
        let mut target = RgbaImage::new(tile.width(), tile.height());
        let mut painter = Painter::default();
        painter.begin(&target, Mapping::IDENTITY.shifted(tile.x, tile.y), None);
        match backdrop.background {
            Background::Solid { color } => painter.solid_rect(size, color),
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
            // WP2 replaces this function with `Backdrop::layout` + `backdrop_layer`.
            Background::Mesh { .. } | Background::Wallpaper { .. } | Background::Image { .. } => {
                painter.solid_rect(size, Color::WHITE)
            }
        }
        if shadow > 0.0 {
            let sigma = ((w.min(h) as f32 * 0.04).clamp(5.0, 32.0)) * (0.7 + shadow * 0.55);
            painter.soft_rect(
                frame.translate(0.0, sigma * 0.67),
                radius,
                sigma,
                Color::rgba(0, 0, 0, alpha(shadow * 0.68)),
            );
        }
        painter.finish(&mut target);

        if let Some(visible) = Bounds::of(frame).intersect(tile) {
            for py in visible.y..visible.bottom {
                for px in visible.x..visible.right {
                    let coverage = rounded_coverage(frame, radius, radius, px, py);
                    let src = image.get_pixel(px as u32 - x, py as u32 - y).0;
                    let dst = &mut target
                        .get_pixel_mut((px - tile.x) as u32, (py - tile.y) as u32)
                        .0;
                    over(dst, src, alpha(coverage));
                }
            }
        }
        target
    })
}
