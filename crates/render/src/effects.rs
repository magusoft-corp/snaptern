use image::RgbaImage;
use snaptern_core::{Annotation, Color, Point, Rect, Shape, Style};
use vello_cpu::kurbo::Stroke;

use crate::{
    pixels::{self, Bounds, Mapping, Patch, alpha, mix, mul_alpha, over},
    vector::{self, Painter},
};

pub(crate) fn samples_beneath(shape: &Shape) -> bool {
    matches!(
        shape,
        Shape::Blur { .. }
            | Shape::Pixelate { .. }
            | Shape::Spotlight { .. }
            | Shape::Magnifier { .. }
    )
}

pub(crate) fn frosted(painter: &mut Painter, shape: &Shape, opacity: f32) {
    let rect = match *shape {
        Shape::Blur { rect, .. } | Shape::Pixelate { rect, .. } | Shape::Spotlight { rect, .. } => {
            rect
        }
        Shape::Magnifier { center, radius, .. } => circle_rect(center, radius),
        _ => return,
    };
    if rect.is_empty() {
        return;
    }
    let radius = if matches!(shape, Shape::Magnifier { .. }) {
        rect.width / 2.0
    } else {
        5.0
    };
    let path = vector::rounded(rect, radius);
    painter.path(
        &path,
        Color::rgba(112, 121, 136, alpha(opacity * 0.74)),
        None,
    );
    painter.path(
        &path,
        Color::rgba(229, 234, 243, alpha(opacity * 0.74)),
        Some(&Stroke::new(1.0)),
    );
}

/// Raster effects only request the rectangle they sample. The editor can
/// recompose that region when it extends beyond the viewport.
pub(crate) fn apply(
    stage: &mut Stage<'_>,
    annotation: &Annotation,
    sample: impl FnOnce(&RgbaImage, Bounds) -> Patch,
) {
    let opacity = annotation.style.opacity.clamp(0.0, 1.0);
    let map = stage.map;
    match annotation.shape {
        Shape::Blur { rect, radius } if radius > 0.0 => {
            if let Some((visible, bounds)) = stage.region(map.rect(rect)) {
                let radii_x = box_radii(radius * map.sx * 0.5, stage.canvas.width);
                let radii_y = box_radii(radius * map.sy * 0.5, stage.canvas.height);
                let extent = bounds.inflate(radii_x.iter().sum(), radii_y.iter().sum());
                let needed = extent.intersect(Bounds::of(stage.canvas)).unwrap_or(bounds);
                let mut patch = sample(stage.target, needed);
                box_blur(&mut patch.image, radii_x, radii_y);
                for y in bounds.y..bounds.bottom {
                    for x in bounds.x..bounds.right {
                        let dst = &mut stage.target.get_pixel_mut(x as u32, y as u32).0;
                        mix(
                            dst,
                            patch.pixel(x, y),
                            alpha(opacity * pixels::rect_coverage(visible, x, y)),
                        );
                    }
                }
            }
        }
        Shape::Pixelate { rect, block } if block > 0.0 => {
            pixelate(
                stage,
                map.rect(rect),
                (block * map.sx).max(1.0),
                (block * map.sy).max(1.0),
                opacity,
                sample,
            );
        }
        Shape::Spotlight { rect, dim } => {
            spotlight(stage, map.rect(rect), opacity * dim.clamp(0.0, 1.0));
        }
        Shape::Magnifier {
            source,
            center,
            radius,
            zoom,
        } if radius > 0.0 && zoom > 0.0 && zoom.is_finite() => {
            magnifier(
                stage,
                source,
                circle_rect(center, radius),
                zoom,
                &annotation.style,
                sample,
            );
        }
        _ => {}
    }
}

pub(crate) struct Stage<'a> {
    pub painter: &'a mut Painter,
    pub target: &'a mut RgbaImage,
    pub map: Mapping,
    /// Whole canvas in device coordinates, shared by visible and offscreen patches.
    pub canvas: Rect,
    /// Canvas clipped to the current target's extent.
    pub clip: Rect,
}

impl Stage<'_> {
    fn region(&self, rect: Rect) -> Option<(Rect, Bounds)> {
        let visible = rect.intersect(&self.clip)?;
        let bounds = Bounds::of(visible).intersect(Bounds::image(self.target))?;
        Some((visible, bounds))
    }

    fn begin(&mut self) {
        self.painter.begin(self.target, self.map, Some(self.canvas));
    }

    fn finish(&mut self) {
        self.painter.finish(self.target);
    }

    pub fn image(&mut self, image: &RgbaImage, rect: Rect, style: &Style) {
        if image.is_empty() || self.region(self.map.rect(rect)).is_none() {
            return;
        }
        if style.shadow {
            self.begin();
            self.painter.soft_rect(
                rect.translate(0.0, 3.0),
                0.0,
                4.0,
                Color::rgba(0, 0, 0, alpha(0.27 * style.opacity)),
            );
            self.finish();
        }
        pixels::place_image(
            self.target,
            image,
            self.map.rect(rect),
            self.clip,
            style.opacity,
            false,
        );
    }

    pub fn highlighter(&mut self, points: &[Point], style: &Style) {
        let width = style.width.max(0.0) * 3.4;
        if width <= 0.0 {
            return;
        }
        let Some(path) = vector::smoothed(points, width) else {
            return;
        };
        let area = self
            .map
            .rect(Rect::bounding(points).inflate(width * 0.5 + 1.0));
        let Some((_, bounds)) = self.region(area) else {
            return;
        };
        let mut mask = RgbaImage::new(bounds.width(), bounds.height());
        self.painter.begin(
            &mask,
            self.map.shifted(bounds.x, bounds.y),
            Some(self.clip.translate(-bounds.x as f32, -bounds.y as f32)),
        );
        let single = points.iter().all(|point| point == &points[0]);
        let stroke = Stroke::new(f64::from(width));
        self.painter
            .path(&path, Color::WHITE, (!single).then_some(&stroke));
        self.painter.finish(&mut mask);

        let color = style.stroke.to_array();
        let opacity = alpha(f32::from(color[3]) / 255.0 * style.opacity * 0.53);
        for (x, y, pixel) in mask.enumerate_pixels() {
            let a = mul_alpha(pixel[3], opacity);
            if a == 0 {
                continue;
            }
            let dst = &mut self
                .target
                .get_pixel_mut(x + bounds.x as u32, y + bounds.y as u32)
                .0;
            let behind = 255 - dst[3];
            // Source-over with multiply blending. On alpha-free areas the mark
            // is translucent, while black text remains black on an opaque base.
            for i in 0..3 {
                let src = mul_alpha(color[i], a);
                dst[i] = mul_alpha(src, behind).saturating_add(mul_alpha(dst[i], 255 - a + src));
            }
            dst[3] = a + mul_alpha(dst[3], 255 - a);
        }
    }
}

fn spotlight(stage: &mut Stage<'_>, rect: Rect, dim: f32) {
    let Some((_, bounds)) = stage.region(stage.canvas) else {
        return;
    };
    let corner = 9.0_f32
        .min(rect.width / stage.map.sx / 2.0)
        .min(rect.height / stage.map.sy / 2.0);
    let rx = corner * stage.map.sx;
    let ry = corner * stage.map.sy;
    let cutout = Bounds::of(rect);
    for y in bounds.y..bounds.bottom {
        for x in bounds.x..bounds.right {
            let lit = if x >= cutout.x && x < cutout.right && y >= cutout.y && y < cutout.bottom {
                pixels::rounded_coverage(rect, rx, ry, x, y)
            } else {
                0.0
            };
            let factor = alpha(1.0 - dim * (1.0 - lit));
            let dst = &mut stage.target.get_pixel_mut(x as u32, y as u32).0;
            for channel in &mut dst[..3] {
                *channel = mul_alpha(*channel, factor);
            }
        }
    }
}

fn circle_rect(center: Point, radius: f32) -> Rect {
    Rect::new(
        center.x - radius,
        center.y - radius,
        radius * 2.0,
        radius * 2.0,
    )
}

fn magnifier(
    stage: &mut Stage<'_>,
    source: Point,
    lens: Rect,
    zoom: f32,
    style: &Style,
    sample: impl FnOnce(&RgbaImage, Bounds) -> Patch,
) {
    let device = stage.map.rect(lens);
    let radius = lens.width / 2.0;
    let Some((_, bounds)) = stage.region(device) else {
        return;
    };
    let origin = stage.map.point(source);
    let center = device.center();
    let at_x = |x: f32| origin.x + (x - center.x) / zoom;
    let at_y = |y: f32| origin.y + (y - center.y) / zoom;
    let needed = Bounds {
        x: at_x(bounds.x as f32).floor() as i32,
        y: at_y(bounds.y as f32).floor() as i32,
        right: at_x(bounds.right as f32).ceil() as i32,
        bottom: at_y(bounds.bottom as f32).ceil() as i32,
    }
    .inflate(1, 1);
    let patch = needed
        .intersect(Bounds::of(stage.canvas))
        .map(|bounds| sample(stage.target, bounds));

    if style.shadow {
        stage.begin();
        stage.painter.soft_rect(
            lens.translate(0.0, radius * 0.10),
            radius,
            (radius * 0.11).clamp(2.5, 12.0),
            Color::rgba(0, 0, 0, alpha(style.opacity * 0.42)),
        );
        stage.finish();
    }

    if let Some(patch) = patch {
        for y in bounds.y..bounds.bottom {
            for x in bounds.x..bounds.right {
                let cover =
                    pixels::rounded_coverage(device, device.width / 2.0, device.height / 2.0, x, y);
                if cover > 0.0 {
                    let src = patch.sample(at_x(x as f32 + 0.5), at_y(y as f32 + 0.5));
                    let dst = &mut stage.target.get_pixel_mut(x as u32, y as u32).0;
                    over(
                        dst,
                        src,
                        alpha(
                            style.opacity.min(1.0)
                                * cover
                                * pixels::rect_coverage(stage.clip, x, y),
                        ),
                    );
                }
            }
        }
    }

    stage.begin();
    stage.painter.magnifier_rim(lens, style);
    stage.finish();
}

fn pixelate(
    stage: &mut Stage<'_>,
    rect: Rect,
    block_x: f32,
    block_y: f32,
    opacity: f32,
    sample: impl FnOnce(&RgbaImage, Bounds) -> Patch,
) {
    let Some((visible, bounds)) = stage.region(rect) else {
        return;
    };
    let block_x = block_x.min(rect.width.max(1.0));
    let block_y = block_y.min(rect.height.max(1.0));
    let first_cell =
        |value: i32, origin: f32, block: f32| ((value as f32 + 0.5 - origin) / block).floor();
    let edge = |cell: f32, origin: f32, block: f32| (origin + cell * block - 0.5).ceil() as i32;
    let first_x = first_cell(bounds.x, rect.x, block_x);
    let first_y = first_cell(bounds.y, rect.y, block_y);
    let content = Bounds::of(rect.intersect(&stage.canvas).unwrap_or(visible));
    let needed = Bounds {
        x: edge(first_x, rect.x, block_x).min(bounds.x),
        y: edge(first_y, rect.y, block_y).min(bounds.y),
        right: edge(
            first_cell(bounds.right - 1, rect.x, block_x) + 1.0,
            rect.x,
            block_x,
        )
        .max(bounds.right),
        bottom: edge(
            first_cell(bounds.bottom - 1, rect.y, block_y) + 1.0,
            rect.y,
            block_y,
        )
        .max(bounds.bottom),
    }
    .intersect(content)
    .unwrap_or(bounds);
    let patch = sample(stage.target, needed);

    let mut y = bounds.y;
    while y < bounds.bottom {
        let cell_y = first_cell(y, rect.y, block_y);
        let top = edge(cell_y, rect.y, block_y).clamp(needed.y, y);
        let bottom = edge(cell_y + 1.0, rect.y, block_y).clamp(y + 1, needed.bottom);
        let mut x = bounds.x;
        while x < bounds.right {
            let cell_x = first_cell(x, rect.x, block_x);
            let left = edge(cell_x, rect.x, block_x).clamp(needed.x, x);
            let right = edge(cell_x + 1.0, rect.x, block_x).clamp(x + 1, needed.right);
            let mut sums = [0u64; 4];
            for sy in top..bottom {
                for sx in left..right {
                    for (sum, channel) in sums.iter_mut().zip(patch.pixel(sx, sy)) {
                        *sum += u64::from(channel);
                    }
                }
            }
            let total = (right - left) as u64 * (bottom - top) as u64;
            let color = sums.map(|sum| ((sum + total / 2) / total) as u8);
            for py in y..bottom.min(bounds.bottom) {
                for px in x..right.min(bounds.right) {
                    let dst = &mut stage.target.get_pixel_mut(px as u32, py as u32).0;
                    mix(
                        dst,
                        color,
                        alpha(opacity * pixels::rect_coverage(visible, px, py)),
                    );
                }
            }
            x = right;
        }
        y = bottom;
    }
}

/// Select three odd box widths with a combined variance close to sigma².
fn box_radii(sigma: f32, extent: f32) -> [i32; 3] {
    let sigma = sigma.min(extent.max(0.0) * 0.5).min(10_000.0);
    let ideal = (4.0 * sigma * sigma + 1.0).sqrt();
    let small = ((ideal.floor() as i32 - 1) / 2) * 2 + 1;
    let small_f = small as f32;
    let count = ((12.0 * sigma * sigma - 3.0 * small_f * small_f - 12.0 * small_f - 9.0)
        / (-4.0 * small_f - 4.0))
        .round()
        .clamp(0.0, 3.0) as usize;
    std::array::from_fn(|i| small / 2 + i32::from(i >= count))
}

fn box_blur(image: &mut RgbaImage, horizontal: [i32; 3], vertical: [i32; 3]) {
    let mut scratch = RgbaImage::new(image.width(), image.height());
    for (x, y) in horizontal.into_iter().zip(vertical) {
        if x > 0 {
            box_pass(image, &mut scratch, x, false);
            std::mem::swap(image, &mut scratch);
        }
        if y > 0 {
            box_pass(image, &mut scratch, y, true);
            std::mem::swap(image, &mut scratch);
        }
    }
}

fn box_pass(input: &RgbaImage, output: &mut RgbaImage, radius: i32, vertical: bool) {
    let (count, len, stride, step) = if vertical {
        (input.width(), input.height(), 1, input.width() as usize)
    } else {
        (input.height(), input.width(), input.width() as usize, 1)
    };
    let kernel = 2 * radius as u32 + 1;
    let input = input.as_raw().as_chunks::<4>().0;
    let output = output.as_mut().as_chunks_mut::<4>().0;
    for line in 0..count as usize {
        let base = line * stride;
        let index = |i: i32| base + i.clamp(0, len as i32 - 1) as usize * step;
        let mut sum = [0u32; 4];
        for i in -radius..=radius {
            for (sum, channel) in sum.iter_mut().zip(input[index(i)]) {
                *sum += u32::from(channel);
            }
        }
        for i in 0..len as i32 {
            output[base + i as usize * step] = sum.map(|s| ((s + kernel / 2) / kernel) as u8);
            let outgoing = input[index(i - radius)];
            let incoming = input[index(i + radius + 1)];
            for channel in 0..4 {
                sum[channel] += u32::from(incoming[channel]);
                sum[channel] -= u32::from(outgoing[channel]);
            }
        }
    }
}
