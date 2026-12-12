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

/// Where a shadowed annotation is drawn: the mapping, the clip and the size of the target.
type Placement = (Mapping, Rect, (u32, u32));

/// The patch of a shadowed annotation and its blurred alpha, which depend on the annotation
/// and where it is drawn but not on the pixels beneath.
#[derive(Debug)]
struct Rendered {
    patch: RgbaImage,
    mask: Option<Vec<u8>>,
}

/// Shadowed annotations as the last frame drew them. A video draws the same markups at the
/// same place frame after frame, so their patches are kept instead of blurred again.
#[derive(Debug, Default)]
pub(crate) struct CastCache {
    kept: Vec<(Annotation, Placement, Rendered, u64)>,
    frame: u64,
}

impl CastCache {
    /// Most patch and mask bytes held between frames.
    const BUDGET: usize = 8 << 20;

    /// Starts a frame, dropping what the frame before it did not draw.
    pub fn advance(&mut self) {
        self.kept.retain(|kept| kept.3 == self.frame);
        self.frame += 1;
    }

    fn take(&mut self, annotation: &Annotation, at: Placement) -> Option<(Annotation, Rendered)> {
        let index = self
            .kept
            .iter()
            .position(|kept| kept.1 == at && kept.0 == *annotation)?;
        let (owner, _, rendered, _) = self.kept.swap_remove(index);
        Some((owner, rendered))
    }

    fn keep(&mut self, annotation: Annotation, at: Placement, rendered: Rendered) {
        let bytes = |r: &Rendered| r.patch.as_raw().len() + r.mask.as_ref().map_or(0, Vec::len);
        let held: usize = self.kept.iter().map(|kept| bytes(&kept.2)).sum();
        if held + bytes(&rendered) <= Self::BUDGET {
            self.kept.push((annotation, at, rendered, self.frame));
        }
    }
}

/// A shadowed annotation rendered into a patch, ready to be laid over a target.
struct Cast<'a> {
    patch: &'a RgbaImage,
    /// Target area the patch covers.
    area: Bounds,
    /// Blurred alpha of the patch and the target area the shadow falls on.
    shadow: Option<(&'a [u8], Bounds)>,
    /// How far the shadow drops, in device pixels.
    dy: f32,
    /// Target area the annotation itself falls on.
    drawn: Option<Bounds>,
    clip: Rect,
}

impl Cast<'_> {
    /// Lays the shadow, then the annotation, over `target`.
    fn composite(&self, target: &mut RgbaImage, threads: usize) {
        let spans = [self.shadow.map(|shadow| shadow.1), self.drawn];
        let Some((first, end)) = spans
            .into_iter()
            .flatten()
            .map(|bounds| (bounds.y, bounds.bottom))
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
        else {
            return;
        };
        // Shadow colour is black at 63/255; the vertical offset is fractional.
        let cover_x: Vec<f32> = self.shadow.map_or(Vec::new(), |(_, dest)| {
            (dest.x..dest.right)
                .map(|x| pixels::rect_coverage(self.clip, x, dest.y.max(self.clip.y.ceil() as i32)))
                .collect()
        });
        let stride = target.width() as usize * 4;
        let rows = &mut target.as_mut()[first as usize * stride..end as usize * stride];
        pixels::par_bands(rows, stride, threads, |band, rows| {
            for (i, row) in rows.chunks_exact_mut(stride).enumerate() {
                let y = first + (band + i) as i32;
                self.shade(row, y, &cover_x);
                self.body(row, y);
            }
        });
    }

    fn shade(&self, target: &mut [u8], y: i32, cover_x: &[f32]) {
        let Some((mask, dest)) = self
            .shadow
            .filter(|(_, dest)| y >= dest.y && y < dest.bottom)
        else {
            return;
        };
        let (w, h) = (self.area.width() as usize, self.area.height() as i32);
        let source_y = y as f32 - self.dy - self.area.y as f32;
        let top = source_y.floor();
        let lower = ((source_y - top) * 256.0) as u32;
        let top = top as i32;
        let row = |y: i32| (0..h).contains(&y).then(|| &mask[y as usize * w..][..w]);
        let (upper_row, lower_row) = (row(top), row(top + 1));
        if upper_row.is_none() && lower_row.is_none() {
            return;
        }
        let cover_y = pixels::rect_coverage(self.clip, dest.x.max(self.clip.x.ceil() as i32), y);
        // 63/255 shadow alpha, row coverage and the 1/(256·255) interpolation
        // scale folded into one 24-bit fixed-point factor.
        let strength = 63.0 * cover_y / (256.0 * 255.0) * (1u32 << 24) as f32;
        for (i, x) in (dest.x..dest.right).enumerate() {
            let mx = (x - self.area.x) as usize;
            let a = upper_row.map_or(0, |r| u32::from(r[mx])) * (256 - lower)
                + lower_row.map_or(0, |r| u32::from(r[mx])) * lower;
            if a == 0 {
                continue;
            }
            let factor = (strength * cover_x[i]) as u64;
            let shade = ((u64::from(a) * factor + (1 << 23)) >> 24).min(255) as u8;
            let keep = 255 - shade;
            let dst = &mut target[x as usize * 4..][..4];
            for channel in &mut dst[..3] {
                *channel = mul_alpha(*channel, keep);
            }
            dst[3] = shade + mul_alpha(dst[3], keep);
        }
    }

    fn body(&self, target: &mut [u8], y: i32) {
        let Some(drawn) = self.drawn.filter(|drawn| y >= drawn.y && y < drawn.bottom) else {
            return;
        };
        let w = self.area.width() as usize;
        let from = ((y - self.area.y) as usize * w + (drawn.x - self.area.x) as usize) * 4;
        let len = drawn.width() as usize * 4;
        let source = self.patch.as_raw()[from..from + len].as_chunks::<4>().0;
        let target = target[drawn.x as usize * 4..][..len].as_chunks_mut::<4>().0;
        for (dst, src) in target.iter_mut().zip(source) {
            over(dst, *src, 255);
        }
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

    /// Draws a vector annotation with its drop shadow. The annotation is rendered
    /// into a small offscreen patch whose alpha is blurred, offset and tinted for
    /// the shadow, then the patch itself is composited on top. The cost scales
    /// with the annotation's visible size, not with the target's.
    pub fn shadowed(&mut self, annotation: &Annotation) {
        let sigma = vector::shadow_sigma(annotation.style.width.max(0.0));
        let dy = sigma * 0.72 * self.map.sy;
        let radii_x = box_radii(sigma * self.map.sx, f32::MAX);
        let radii_y = box_radii(sigma * self.map.sy, f32::MAX);
        let reach_x = radii_x.iter().sum::<i32>() + 1;
        let reach_y = radii_y.iter().sum::<i32>() + 1;
        let Some(visible) = Bounds::of(self.clip).intersect(Bounds::image(self.target)) else {
            return;
        };
        let body = Bounds::of(self.map.rect(vector::body_bounds(annotation)));
        let spread = body.inflate(reach_x, reach_y);
        let shadow = Bounds {
            y: spread.y + dy.floor() as i32,
            bottom: spread.bottom + dy.ceil() as i32,
            ..spread
        }
        .intersect(visible);
        let drawn = body.intersect(visible);
        // Patch pixels that can reach a visible shadow pixel, plus the visible body.
        let needed = shadow.map(|dest| {
            Bounds {
                y: dest.y - dy.ceil() as i32,
                bottom: dest.bottom - dy.floor() as i32,
                ..dest
            }
            .inflate(reach_x, reach_y)
        });
        let Some(area) = [needed, drawn]
            .into_iter()
            .flatten()
            .reduce(|a, b| Bounds {
                x: a.x.min(b.x),
                y: a.y.min(b.y),
                right: a.right.max(b.right),
                bottom: a.bottom.max(b.bottom),
            })
            .and_then(|b| b.intersect(spread))
        else {
            return;
        };

        let at = (self.map, self.clip, self.target.dimensions());
        let kept = self
            .painter
            .casts
            .as_mut()
            .and_then(|casts| casts.take(annotation, at));
        let (owner, rendered) = match kept {
            Some((owner, rendered)) => (Some(owner), rendered),
            None => {
                let mut patch = RgbaImage::new(area.width(), area.height());
                let clip = self.clip.translate(-area.x as f32, -area.y as f32);
                let scratch = self.painter.scratch();
                scratch.begin(&patch, self.map.shifted(area.x, area.y), Some(clip));
                scratch.annotation(annotation);
                scratch.finish(&mut patch);
                let mask = shadow.map(|_| {
                    let alphas = patch.as_raw().as_chunks::<4>().0;
                    let mut mask: Vec<u8> = alphas.iter().map(|pixel| pixel[3]).collect();
                    let (w, h) = (area.width() as usize, area.height() as usize);
                    blur_channel(&mut mask, w, h, radii_x, radii_y);
                    mask
                });
                (None, Rendered { patch, mask })
            }
        };
        let cast = Cast {
            patch: &rendered.patch,
            area,
            shadow: rendered.mask.as_deref().zip(shadow),
            dy,
            drawn,
            clip: self.clip,
        };
        let threads = pixels::threads_for(rendered.patch.as_raw().len() / 4);
        cast.composite(self.target, threads);
        if let Some(casts) = &mut self.painter.casts {
            let owner = owner.unwrap_or_else(|| annotation.clone());
            casts.keep(owner, at, rendered);
        }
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
    dim_around(stage.target, bounds, rect, rx, ry, dim);
}

/// Darkens the colours of `bounds` by `dim`, except inside the rounded `rect`.
fn dim_around(target: &mut RgbaImage, bounds: Bounds, rect: Rect, rx: f32, ry: f32, dim: f32) {
    let factor = |lit: f32| alpha(1.0 - dim * (1.0 - lit));
    let (dark, lit) = (factor(0.0), factor(1.0));
    let cutout = Bounds::of(rect);
    let cutout = (cutout.x < cutout.right && cutout.y < cutout.bottom).then_some(cutout);
    // Only the corners and the pixels the edges cross are partly lit. They all lie in a
    // frame this wide along the inside of the cutout.
    let frame = (rx.max(ry).ceil() as i32).max(0) + 1;
    let shade = |row: &mut [u8], from: i32, to: i32, factor: u8| {
        let (from, to) = (from.max(bounds.x), to.min(bounds.right));
        if from >= to || factor == 255 {
            return;
        }
        let pixels = &mut row[from as usize * 4..to as usize * 4];
        for pixel in pixels.as_chunks_mut::<4>().0 {
            for channel in &mut pixel[..3] {
                *channel = mul_alpha(*channel, factor);
            }
        }
    };
    let stride = target.width() as usize * 4;
    let rows = &mut target.as_mut()[bounds.y as usize * stride..bounds.bottom as usize * stride];
    let threads = pixels::threads_for((bounds.width() * bounds.height()) as usize);
    pixels::par_bands(rows, stride, threads, |first, band| {
        for (i, row) in band.chunks_exact_mut(stride).enumerate() {
            let y = bounds.y + (first + i) as i32;
            let Some(cutout) = cutout.filter(|cutout| y >= cutout.y && y < cutout.bottom) else {
                shade(row, bounds.x, bounds.right, dark);
                continue;
            };
            shade(row, bounds.x, cutout.x, dark);
            shade(row, cutout.right, bounds.right, dark);
            let edge = |row: &mut [u8], from: i32, to: i32| {
                for x in from.max(bounds.x)..to.min(bounds.right) {
                    let factor = factor(pixels::rounded_coverage(rect, rx, ry, x, y));
                    for channel in &mut row[x as usize * 4..][..3] {
                        *channel = mul_alpha(*channel, factor);
                    }
                }
            };
            let (left, right) = (cutout.x + frame, cutout.right - frame);
            if y < cutout.y + frame || y >= cutout.bottom - frame || left >= right {
                edge(row, cutout.x, cutout.right);
            } else {
                edge(row, cutout.x, left);
                shade(row, left, right, lit);
                edge(row, right, cutout.right);
            }
        }
    });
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

/// Separable three-box blur of a single 8-bit channel. Pixels outside the
/// buffer count as zero, which is exact when the buffer has a transparent margin
/// at least as wide as the combined radii.
/// Three box blurs of a one-channel image, in bands of rows on several threads. A band
/// is blurred together with the rows above and below that its result depends on.
fn blur_channel(data: &mut Vec<u8>, width: usize, height: usize, rx: [i32; 3], ry: [i32; 3]) {
    let reach = ry
        .iter()
        .map(|&radius| radius.max(0) as usize)
        .sum::<usize>();
    let threads = pixels::threads_for(data.len()).min(height / (2 * reach + 1));
    if threads <= 1 || width == 0 {
        return blur_band(data, width, height, rx, ry);
    }
    let input = std::mem::take(data);
    let mut output = vec![0u8; input.len()];
    pixels::par_bands(&mut output, width, threads, |first, band| {
        let from = first.saturating_sub(reach);
        let to = (first + band.len() / width + reach).min(height);
        let mut part = input[from * width..to * width].to_vec();
        blur_band(&mut part, width, to - from, rx, ry);
        band.copy_from_slice(&part[(first - from) * width..][..band.len()]);
    });
    *data = output;
}

fn blur_band(data: &mut Vec<u8>, width: usize, height: usize, rx: [i32; 3], ry: [i32; 3]) {
    let mut scratch = vec![0u8; data.len()];
    let mut sums = vec![0u32; width];
    for (x, y) in rx.into_iter().zip(ry) {
        if x > 0 {
            for (input, output) in data
                .chunks_exact(width)
                .zip(scratch.chunks_exact_mut(width))
            {
                box_row(input, output, x as usize);
            }
            std::mem::swap(data, &mut scratch);
        }
        if y > 0 {
            box_columns(data, &mut scratch, &mut sums, width, height, y as usize);
            std::mem::swap(data, &mut scratch);
        }
    }
}

/// Fixed-point reciprocal so the inner loops multiply instead of divide.
fn reciprocal(kernel: usize) -> u32 {
    ((1u64 << 24) / kernel as u64) as u32
}

fn box_row(input: &[u8], output: &mut [u8], radius: usize) {
    let len = input.len();
    let scale = reciprocal(2 * radius + 1);
    let mut sum: u32 = input[..len.min(radius + 1)]
        .iter()
        .map(|&v| u32::from(v))
        .sum();
    for (i, out) in output.iter_mut().enumerate() {
        *out = ((sum * scale + (1 << 23)) >> 24) as u8;
        if let Some(&incoming) = input.get(i + radius + 1) {
            sum += u32::from(incoming);
        }
        if i >= radius {
            sum -= u32::from(input[i - radius]);
        }
    }
}

fn box_columns(
    input: &[u8],
    output: &mut [u8],
    sums: &mut [u32],
    width: usize,
    height: usize,
    radius: usize,
) {
    let scale = reciprocal(2 * radius + 1);
    sums.fill(0);
    for row in input.chunks_exact(width).take(radius + 1) {
        for (sum, &v) in sums.iter_mut().zip(row) {
            *sum += u32::from(v);
        }
    }
    for y in 0..height {
        let out = &mut output[y * width..(y + 1) * width];
        for (out, sum) in out.iter_mut().zip(sums.iter()) {
            *out = ((sum * scale + (1 << 23)) >> 24) as u8;
        }
        if y + radius + 1 < height {
            let incoming = &input[(y + radius + 1) * width..(y + radius + 2) * width];
            for (sum, &v) in sums.iter_mut().zip(incoming) {
                *sum += u32::from(v);
            }
        }
        if y >= radius {
            let outgoing = &input[(y - radius) * width..(y - radius + 1) * width];
            for (sum, &v) in sums.iter_mut().zip(outgoing) {
                *sum -= u32::from(v);
            }
        }
    }
}

fn box_pass(input: &RgbaImage, output: &mut RgbaImage, radius: i32, vertical: bool) {
    let radius = radius as usize;
    let kernel = 2 * radius as u64 + 1;
    // Exact rounded division for every kernel from box_radii (at most 20,003).
    // Rounding up the reciprocal adds less than 256 * kernel / 2^40 to
    // the quotient, less than the distance 1/kernel to the next integer.
    let scale = (1_u64 << 40).div_ceil(kernel);
    let average = |sum: u32| (((u64::from(sum) + kernel / 2) * scale) >> 40) as u8;
    let width = input.width() as usize;
    let height = input.height() as usize;
    if width == 0 || height == 0 {
        return;
    }
    let stride = width * 4;
    if vertical {
        // Keep one running sum per byte so successive reads stay on the same row.
        let row = |y: usize| &input.as_raw()[y * stride..][..stride];
        let mut sums = vec![0u32; stride];
        for y in 0..=radius {
            for (sum, &v) in sums.iter_mut().zip(row(y.min(height - 1))) {
                *sum += u32::from(v);
            }
        }
        for (sum, &v) in sums.iter_mut().zip(row(0)) {
            *sum += radius as u32 * u32::from(v);
        }
        for (y, out) in output.as_mut().chunks_exact_mut(stride).enumerate() {
            let from = row(y.saturating_sub(radius));
            let to = row((y + radius + 1).min(height - 1));
            for i in 0..stride {
                out[i] = average(sums[i]);
                sums[i] += u32::from(to[i]);
                sums[i] -= u32::from(from[i]);
            }
        }
    } else {
        for (row, out) in input
            .as_raw()
            .chunks_exact(stride)
            .zip(output.as_mut().chunks_exact_mut(stride))
        {
            let row = row.as_chunks::<4>().0;
            let mut sum = row[0].map(|v| u32::from(v) * radius as u32);
            for x in 0..=radius {
                for (s, v) in sum.iter_mut().zip(row[x.min(width - 1)]) {
                    *s += u32::from(v);
                }
            }
            for (x, pixel) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *pixel = sum.map(average);
                let from = row[x.saturating_sub(radius)];
                let to = row[(x + radius + 1).min(width - 1)];
                for c in 0..4 {
                    sum[c] += u32::from(to[c]);
                    sum[c] -= u32::from(from[c]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    /// The dimming computed pixel by pixel, which the spans of `dim_around` must match.
    fn dim_by_pixel(
        target: &mut RgbaImage,
        bounds: Bounds,
        rect: Rect,
        rx: f32,
        ry: f32,
        dim: f32,
    ) {
        let cutout = Bounds::of(rect);
        for y in bounds.y..bounds.bottom {
            for x in bounds.x..bounds.right {
                let lit = if x >= cutout.x && x < cutout.right && y >= cutout.y && y < cutout.bottom
                {
                    pixels::rounded_coverage(rect, rx, ry, x, y)
                } else {
                    0.0
                };
                let factor = alpha(1.0 - dim * (1.0 - lit));
                let dst = &mut target.get_pixel_mut(x as u32, y as u32).0;
                for channel in &mut dst[..3] {
                    *channel = mul_alpha(*channel, factor);
                }
            }
        }
    }

    fn noise(w: u32, h: u32, seed: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let v = (x ^ seed)
                .wrapping_mul(2_654_435_761)
                .wrapping_add(y.wrapping_mul(40_503))
                >> 7;
            Rgba([v as u8, (v >> 8) as u8, (v >> 16) as u8, (v >> 3) as u8])
        })
    }

    #[test]
    fn rgba_box_pass_matches_clamped_pixel_averages() {
        for (w, h, radius) in [
            (1, 1, 10_001),
            (1, 9, 4),
            (7, 1, 9),
            (33, 17, 3),
            (9, 5, 37),
        ] {
            let input = noise(w, h, 42);
            for vertical in [false, true] {
                let mut output = RgbaImage::new(w, h);
                box_pass(&input, &mut output, radius, vertical);
                for (x, y, actual) in output.enumerate_pixels() {
                    let mut sums = [0u32; 4];
                    for i in -radius..=radius {
                        let offset = |p: u32, len: u32| p.saturating_add_signed(i).min(len - 1);
                        let sample = if vertical {
                            input.get_pixel(x, offset(y, h))
                        } else {
                            input.get_pixel(offset(x, w), y)
                        };
                        for (sum, byte) in sums.iter_mut().zip(sample.0) {
                            *sum += u32::from(byte);
                        }
                    }
                    let kernel = 2 * radius as u32 + 1;
                    assert_eq!(actual.0, sums.map(|s| ((s + kernel / 2) / kernel) as u8));
                }
            }
        }
    }

    #[test]
    fn banded_blur_matches_a_single_pass() {
        let (w, h) = (520, 300);
        let image = noise(w, h, 5);
        let mask: Vec<u8> = image.pixels().map(|pixel| pixel[3]).collect();
        for (rx, ry) in [
            ([3, 3, 2], [4, 3, 3]),
            ([0, 2, 0], [9, 0, 8]),
            ([5, 5, 4], [0, 0, 0]),
        ] {
            let (mut banded, mut whole) = (mask.clone(), mask.clone());
            blur_channel(&mut banded, w as usize, h as usize, rx, ry);
            blur_band(&mut whole, w as usize, h as usize, rx, ry);
            assert!(banded == whole, "radii {rx:?} {ry:?} differ");
        }
    }

    #[test]
    fn shadow_composite_does_not_depend_on_threads() {
        let target = noise(400, 300, 1);
        let patch = noise(200, 150, 2);
        let mask: Vec<u8> = noise(200, 150, 3).pixels().map(|pixel| pixel[1]).collect();
        let bounds = |x, y, right, bottom| Bounds {
            x,
            y,
            right,
            bottom,
        };
        let cast = Cast {
            patch: &patch,
            area: bounds(100, 80, 300, 230),
            shadow: Some((mask.as_slice(), bounds(104, 90, 300, 236))),
            dy: 5.3,
            drawn: Some(bounds(110, 85, 290, 225)),
            clip: Rect::new(20.5, 10.25, 350.0, 280.0),
        };
        let (mut single, mut threaded) = (target.clone(), target.clone());
        cast.composite(&mut single, 1);
        cast.composite(&mut threaded, 5);
        assert!(single != target);
        assert!(single == threaded);
    }

    #[test]
    fn spotlight_spans_match_per_pixel_dimming() {
        let (w, h) = (520, 300);
        let image = RgbaImage::from_fn(w, h, |x, y| {
            let v = x
                .wrapping_mul(2_654_435_761)
                .wrapping_add(y.wrapping_mul(40_503))
                >> 7;
            Rgba([
                v as u8,
                (v >> 8) as u8,
                (v >> 16) as u8,
                255 - (v % 3) as u8,
            ])
        });
        let whole = Bounds::image(&image);
        let part = Bounds {
            x: 37,
            y: 21,
            right: 400,
            bottom: 280,
        };
        let cases = [
            (whole, Rect::new(60.3, 40.7, 300.4, 150.2), 8.4, 8.4, 0.6),
            (whole, Rect::new(60.0, 40.0, 300.0, 150.0), 0.0, 0.0, 1.0),
            (part, Rect::new(10.5, 5.25, 420.0, 200.0), 12.0, 7.5, 0.35),
            (whole, Rect::new(-40.0, -30.0, 900.0, 600.0), 9.0, 9.0, 0.5),
            (whole, Rect::new(200.2, 100.9, 11.0, 6.5), 5.5, 3.25, 0.8),
            (whole, Rect::new(200.0, 100.0, 0.0, 0.0), 0.0, 0.0, 0.7),
            (
                whole,
                Rect::new(300.0, 200.0, -80.0, -50.0),
                -9.0,
                -9.0,
                0.7,
            ),
            (part, Rect::new(450.0, 290.0, 60.0, 40.0), 9.0, 9.0, 0.6),
            (whole, Rect::new(60.3, 40.7, 300.4, 150.2), 8.4, 8.4, 0.0),
        ];
        for (index, (bounds, rect, rx, ry, dim)) in cases.into_iter().enumerate() {
            let (mut spans, mut reference) = (image.clone(), image.clone());
            dim_around(&mut spans, bounds, rect, rx, ry, dim);
            dim_by_pixel(&mut reference, bounds, rect, rx, ry, dim);
            assert!(spans == reference, "case {index} differs");
        }
    }
}
