//! Original vector cursor shapes (white outline, dark fill, soft shadow), rasterised on demand
//! and cached per (shape, size). No Apple or Microsoft artwork.

use std::collections::HashMap;
use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, PI};
use std::sync::{Mutex, OnceLock};

use image::RgbaImage;
use snaptern_core::Color;
use snaptern_core::cursor::shape;
use vello_cpu::kurbo::{
    Affine, Arc as KArc, BezPath, Cap, Circle, Join, Point, Rect as KRect, RoundedRect, Shape as _,
    Stroke,
};

use crate::pixels::{Mapping, straighten};
use crate::vector::Painter;

/// A rasterised cursor and the position of its hot spot inside the image.
#[derive(Debug, Clone)]
pub struct CursorSprite {
    pub image: RgbaImage,
    /// Hot spot in image pixels (the tip for the arrow, the centre for the crosshair).
    pub hotspot: (f32, f32),
}

/// Cursor `shape` (a `snaptern_core::cursor::shape` id; unknown ids draw the arrow) rendered
/// `height` pixels tall, shadow included in the image. Cached; repeated calls are cheap.
pub fn cursor_sprite(shape: u8, height: f32) -> CursorSprite {
    static CACHE: OnceLock<Mutex<HashMap<(u8, u32), CursorSprite>>> = OnceLock::new();
    let shape = if shape < shape::COUNT {
        shape
    } else {
        shape::ARROW
    };
    let height = if height.is_finite() {
        height.clamp(4.0, 1024.0)
    } else {
        24.0
    };
    let key = (shape, (height * 8.0).round() as u32);
    let cache = CACHE.get_or_init(Default::default);
    if let Some(sprite) = cache.lock().ok().and_then(|cache| cache.get(&key).cloned()) {
        return sprite;
    }
    let sprite = rasterize(shape, key.1 as f32 / 8.0);
    if let Ok(mut cache) = cache.lock() {
        if cache.len() > 256 {
            cache.clear();
        }
        cache.insert(key, sprite.clone());
    }
    sprite
}

/// Height of the design grid every shape is drawn in.
const UNITS: f64 = 24.0;
/// Width of the white rim outside the dark body, in design units.
const RIM: f64 = 1.25;
const SHADOW_SIGMA: f64 = 1.1;
const SHADOW_OFFSET: f64 = 0.9;
const SHADOW_ALPHA: f32 = 0.34;
const INK: Color = Color::rgba(22, 22, 26, 255);
const RIM_COLOR: Color = Color::rgba(255, 255, 255, 255);

/// One filled region or thick line of a cursor body; the white rim follows all of them.
enum Part {
    Fill(BezPath),
    Line(BezPath, f64),
}

struct Design {
    body: Vec<Part>,
    /// Thin lines on top of the body (finger gaps, spinner arcs).
    details: Vec<(BezPath, f64, Color)>,
    fill: Color,
    hotspot: Point,
}

fn rasterize(id: u8, height: f32) -> CursorSprite {
    let design = design(id);
    let scale = f64::from(height) / UNITS;
    let mut bounds: Option<KRect> = None;
    for part in &design.body {
        let (rect, grow) = match part {
            Part::Fill(path) => (path.bounding_box(), 0.0),
            Part::Line(path, width) => (path.bounding_box(), width * 0.5),
        };
        let rect = rect.inflate(grow, grow);
        bounds = Some(bounds.map_or(rect, |b| b.union(rect)));
    }
    let margin = RIM + SHADOW_SIGMA * 3.0 + SHADOW_OFFSET;
    let bounds = bounds
        .unwrap_or(KRect::new(0.0, 0.0, UNITS, UNITS))
        .inflate(margin, margin);
    let width = (bounds.width() * scale).ceil().max(1.0) as u32;
    let height_px = (bounds.height() * scale).ceil().max(1.0) as u32;
    let transform = Affine::scale(scale) * Affine::translate((-bounds.x0, -bounds.y0));

    let mut painter = Painter::default();
    // Silhouette (body plus rim) for the shadow.
    let mut silhouette = RgbaImage::new(width, height_px);
    painter.begin(&silhouette, Mapping::IDENTITY, None);
    draw_body(
        &mut painter,
        &design,
        transform,
        scale,
        RIM_COLOR,
        RIM_COLOR,
        true,
    );
    painter.finish(&mut silhouette);
    let mut alpha: Vec<f32> = silhouette.pixels().map(|p| f32::from(p.0[3])).collect();
    blur(
        &mut alpha,
        width as usize,
        height_px as usize,
        (SHADOW_SIGMA * scale) as f32,
    );
    let offset = (SHADOW_OFFSET * scale) as f32;
    let mut image = RgbaImage::new(width, height_px);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let a = sample_alpha(
            &alpha,
            width as usize,
            height_px as usize,
            x as f32,
            y as f32 - offset,
        );
        pixel.0 = [0, 0, 0, (a * SHADOW_ALPHA).round().clamp(0.0, 255.0) as u8];
    }

    painter.begin(&image, Mapping::IDENTITY, None);
    draw_body(
        &mut painter,
        &design,
        transform,
        scale,
        RIM_COLOR,
        design.fill,
        false,
    );
    for (path, line, color) in &design.details {
        let stroke = Stroke::new(line * scale)
            .with_caps(Cap::Round)
            .with_join(Join::Round);
        painter.path(&(transform * path.clone()), *color, Some(&stroke));
    }
    painter.finish(&mut image);
    straighten(&mut image);
    let hot = transform * design.hotspot;
    CursorSprite {
        image,
        hotspot: (hot.x as f32, hot.y as f32),
    }
}

fn draw_body(
    painter: &mut Painter,
    design: &Design,
    transform: Affine,
    scale: f64,
    rim: Color,
    fill: Color,
    rim_only: bool,
) {
    let round = |width: f64| {
        Stroke::new(width * scale)
            .with_caps(Cap::Round)
            .with_join(Join::Round)
    };
    // The rim is every part stroked wider; internal edges vanish under the fill below.
    for part in &design.body {
        match part {
            Part::Fill(path) => {
                let path = transform * path.clone();
                painter.path(&path, rim, Some(&round(RIM * 2.0)));
                painter.path(&path, rim, None);
            }
            Part::Line(path, width) => {
                painter.path(
                    &(transform * path.clone()),
                    rim,
                    Some(&round(width + RIM * 2.0)),
                );
            }
        }
    }
    if rim_only {
        return;
    }
    for part in &design.body {
        match part {
            Part::Fill(path) => painter.path(&(transform * path.clone()), fill, None),
            Part::Line(path, width) => {
                painter.path(&(transform * path.clone()), fill, Some(&round(*width)))
            }
        }
    }
}

fn polygon(points: &[(f64, f64)]) -> BezPath {
    let mut path = BezPath::new();
    for (index, point) in points.iter().enumerate() {
        if index == 0 {
            path.move_to(*point);
        } else {
            path.line_to(*point);
        }
    }
    path.close_path();
    path
}

fn rounded(x0: f64, y0: f64, x1: f64, y1: f64, radius: f64) -> BezPath {
    RoundedRect::new(x0, y0, x1, y1, radius).to_path(0.01)
}

/// A stadium from `a` to `b`, `width` thick.
fn capsule(a: (f64, f64), b: (f64, f64), width: f64) -> BezPath {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx.hypot(dy);
    let half = width * 0.5;
    let shape = RoundedRect::new(-half, -half, length + half, half, half).to_path(0.01);
    Affine::translate(a) * Affine::rotate(dy.atan2(dx)) * shape
}

fn line(a: (f64, f64), b: (f64, f64)) -> BezPath {
    let mut path = BezPath::new();
    path.move_to(a);
    path.line_to(b);
    path
}

fn gap_lines(lines: &[(f64, f64, f64)]) -> Vec<(BezPath, f64, Color)> {
    lines
        .iter()
        .map(|&(x, y0, y1)| (line((x, y0), (x, y1)), 0.8, Color::rgba(255, 255, 255, 150)))
        .collect()
}

fn design(id: u8) -> Design {
    let plain = |body: Vec<Part>, hotspot: (f64, f64)| Design {
        body,
        details: Vec::new(),
        fill: INK,
        hotspot: hotspot.into(),
    };
    match id {
        shape::POINTER => Design {
            body: vec![
                Part::Fill(rounded(6.2, 1.0, 9.6, 14.0, 1.7)),
                Part::Fill(rounded(9.4, 7.4, 12.6, 14.5, 1.6)),
                Part::Fill(rounded(12.4, 8.4, 15.4, 15.0, 1.5)),
                Part::Fill(rounded(15.2, 9.8, 17.9, 15.5, 1.35)),
                Part::Fill(rounded(6.2, 11.0, 17.9, 22.6, 3.6)),
                Part::Fill(capsule((7.8, 18.2), (3.4, 12.8), 3.3)),
            ],
            details: gap_lines(&[(9.5, 10.6, 13.4), (12.5, 11.2, 13.8), (15.3, 12.2, 14.4)]),
            fill: INK,
            hotspot: (7.9, 1.2).into(),
        },
        shape::TEXT => plain(
            vec![
                Part::Fill(rounded(5.15, 2.4, 6.85, 21.6, 0.4)),
                Part::Fill(rounded(2.4, 1.0, 9.6, 2.9, 0.95)),
                Part::Fill(rounded(2.4, 21.1, 9.6, 23.0, 0.95)),
            ],
            (6.0, 12.0),
        ),
        shape::CROSSHAIR => plain(
            vec![
                Part::Fill(rounded(1.5, 11.2, 9.4, 12.8, 0.5)),
                Part::Fill(rounded(14.6, 11.2, 22.5, 12.8, 0.5)),
                Part::Fill(rounded(11.2, 1.5, 12.8, 9.4, 0.5)),
                Part::Fill(rounded(11.2, 14.6, 12.8, 22.5, 0.5)),
                Part::Fill(Circle::new((12.0, 12.0), 1.15).to_path(0.01)),
            ],
            (12.0, 12.0),
        ),
        shape::GRAB => Design {
            body: vec![
                Part::Fill(rounded(4.4, 4.4, 7.4, 14.0, 1.5)),
                Part::Fill(rounded(7.5, 2.2, 10.5, 13.0, 1.5)),
                Part::Fill(rounded(10.6, 2.8, 13.6, 13.0, 1.5)),
                Part::Fill(rounded(13.7, 5.0, 16.5, 14.0, 1.4)),
                Part::Fill(rounded(4.4, 10.4, 16.5, 21.8, 3.9)),
                Part::Fill(capsule((6.2, 17.8), (1.9, 12.3), 3.1)),
            ],
            details: gap_lines(&[(7.45, 9.4, 12.6), (10.55, 9.0, 12.6), (13.65, 9.6, 12.8)]),
            fill: INK,
            hotspot: (10.4, 11.5).into(),
        },
        shape::GRABBING => Design {
            body: vec![
                Part::Fill(rounded(4.6, 8.4, 7.6, 14.0, 1.5)),
                Part::Fill(rounded(7.6, 7.4, 10.6, 14.0, 1.5)),
                Part::Fill(rounded(10.6, 7.7, 13.6, 14.0, 1.5)),
                Part::Fill(rounded(13.6, 8.7, 16.3, 14.0, 1.35)),
                Part::Fill(rounded(4.6, 10.6, 16.3, 20.8, 3.7)),
                Part::Fill(capsule((6.6, 15.8), (3.0, 12.6), 3.0)),
            ],
            details: gap_lines(&[(7.6, 9.6, 12.2), (10.6, 9.2, 12.2), (13.6, 9.9, 12.4)]),
            fill: INK,
            hotspot: (10.4, 13.0).into(),
        },
        shape::RESIZE_H => plain(vec![Part::Fill(double_arrow())], (12.0, 12.0)),
        shape::RESIZE_V => plain(
            vec![Part::Fill(
                Affine::rotate_about(FRAC_PI_2, (12.0, 12.0)) * double_arrow(),
            )],
            (12.0, 12.0),
        ),
        shape::NOT_ALLOWED => {
            let radius = 8.2;
            let (dx, dy) = (radius * FRAC_1_SQRT_2, radius * FRAC_1_SQRT_2);
            Design {
                body: vec![
                    Part::Line(Circle::new((12.0, 12.0), radius).to_path(0.01), 2.8),
                    Part::Line(line((12.0 - dx, 12.0 + dy), (12.0 + dx, 12.0 - dy)), 2.8),
                ],
                details: Vec::new(),
                fill: Color::rgba(226, 62, 72, 255),
                hotspot: (12.0, 12.0).into(),
            }
        }
        shape::WAIT => {
            let arc = |start: f64, sweep: f64| {
                KArc::new((12.0, 12.0), (5.6, 5.6), start, sweep, 0.0).to_path(0.01)
            };
            Design {
                body: vec![Part::Fill(Circle::new((12.0, 12.0), 9.4).to_path(0.01))],
                details: vec![
                    (arc(0.0, 2.0 * PI), 2.3, Color::rgba(255, 255, 255, 60)),
                    (
                        arc(-FRAC_PI_2, PI * 1.25),
                        2.3,
                        Color::rgba(255, 255, 255, 235),
                    ),
                ],
                fill: INK,
                hotspot: (12.0, 12.0).into(),
            }
        }
        _ => plain(
            vec![Part::Fill(polygon(&[
                (1.0, 1.0),
                (1.0, 18.4),
                (5.2, 14.6),
                (7.9, 20.6),
                (10.6, 19.4),
                (8.0, 13.5),
                (13.6, 13.5),
            ]))],
            (1.0, 1.0),
        ),
    }
}

fn double_arrow() -> BezPath {
    polygon(&[
        (1.0, 12.0),
        (7.0, 6.0),
        (7.0, 10.1),
        (17.0, 10.1),
        (17.0, 6.0),
        (23.0, 12.0),
        (17.0, 18.0),
        (17.0, 13.9),
        (7.0, 13.9),
        (7.0, 18.0),
    ])
}

/// Three box blurs approximate a Gaussian of `sigma`.
fn blur(values: &mut [f32], width: usize, height: usize, sigma: f32) {
    if sigma < 0.3 || width == 0 || height == 0 {
        return;
    }
    let radius = ((sigma * sigma * 4.0 + 1.0).sqrt() * 0.5).round().max(1.0) as usize;
    let mut line = vec![0.0f32; width.max(height)];
    for _ in 0..3 {
        for y in 0..height {
            let row = &mut values[y * width..(y + 1) * width];
            box_pass(row, &mut line[..width], radius);
        }
        let mut column = vec![0.0f32; height];
        for x in 0..width {
            for y in 0..height {
                column[y] = values[y * width + x];
            }
            box_pass(&mut column, &mut line[..height], radius);
            for y in 0..height {
                values[y * width + x] = column[y];
            }
        }
    }
}

fn box_pass(data: &mut [f32], scratch: &mut [f32], radius: usize) {
    let n = data.len();
    let at = |i: isize| -> f32 {
        if i < 0 || i as usize >= n {
            0.0
        } else {
            data[i as usize]
        }
    };
    let r = radius as isize;
    let mut sum: f32 = (-r..=r).map(at).sum();
    let norm = 1.0 / (2 * radius + 1) as f32;
    for i in 0..n as isize {
        scratch[i as usize] = sum * norm;
        sum += at(i + r + 1) - at(i - r);
    }
    data.copy_from_slice(scratch);
}

fn sample_alpha(values: &[f32], width: usize, height: usize, x: f32, y: f32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let get = |xi: f32, yi: f32| {
        if xi < 0.0 || yi < 0.0 || xi >= width as f32 || yi >= height as f32 {
            0.0
        } else {
            values[yi as usize * width + xi as usize]
        }
    };
    let top = get(x0, y0) * (1.0 - fx) + get(x0 + 1.0, y0) * fx;
    let bottom = get(x0, y0 + 1.0) * (1.0 - fx) + get(x0 + 1.0, y0 + 1.0) * fx;
    top * (1.0 - fy) + bottom * fy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shape_has_ink_and_a_hotspot_inside() {
        for id in 0..shape::COUNT + 1 {
            let sprite = cursor_sprite(id, 32.0);
            let (w, h) = sprite.image.dimensions();
            assert!(w > 8 && h > 8, "shape {id}: {w}x{h}");
            assert!((0.0..w as f32).contains(&sprite.hotspot.0));
            assert!((0.0..h as f32).contains(&sprite.hotspot.1));
            let dark = sprite
                .image
                .pixels()
                .filter(|p| p.0[3] > 200 && p.0[1] < 120)
                .count();
            let light = sprite
                .image
                .pixels()
                .filter(|p| p.0[3] > 200 && p.0[0] > 230)
                .count();
            assert!(
                dark > 10 && light > 10,
                "shape {id}: {dark} dark, {light} light"
            );
        }
    }

    #[test]
    fn sprites_scale_with_height() {
        let small = cursor_sprite(shape::ARROW, 24.0);
        let large = cursor_sprite(shape::ARROW, 96.0);
        let ratio = large.image.height() as f32 / small.image.height() as f32;
        assert!((3.6..4.4).contains(&ratio), "{ratio}");
        assert!((large.hotspot.0 / small.hotspot.0 - 4.0).abs() < 0.5);
    }
}
