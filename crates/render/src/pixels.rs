use std::sync::atomic::{AtomicBool, Ordering};

use image::RgbaImage;
use snaptern_core::{Point, Rect};
use vello_cpu::kurbo::Affine;

use crate::Viewport;

/// Canvas-to-device mapping. Patches shift the same pixel grid when an effect
/// needs to sample beyond the editor viewport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Mapping {
    pub sx: f32,
    pub sy: f32,
    tx: f32,
    ty: f32,
}

impl Mapping {
    pub const IDENTITY: Self = Self {
        sx: 1.0,
        sy: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    pub fn new(view: Viewport) -> Option<Self> {
        let sx = view.width as f32 / view.source.width;
        let sy = view.height as f32 / view.source.height;
        let tx = -view.source.x * sx;
        let ty = -view.source.y * sy;
        (sx.is_finite()
            && sy.is_finite()
            && sx > 0.0
            && sy > 0.0
            && tx.is_finite()
            && ty.is_finite())
        .then_some(Self { sx, sy, tx, ty })
    }

    pub fn point(self, p: Point) -> Point {
        Point::new(p.x * self.sx + self.tx, p.y * self.sy + self.ty)
    }

    pub fn rect(self, rect: Rect) -> Rect {
        let p = self.point(Point::new(rect.x, rect.y));
        Rect::new(p.x, p.y, rect.width * self.sx, rect.height * self.sy)
    }

    pub fn affine(self) -> Affine {
        Affine::new([
            self.sx.into(),
            0.0,
            0.0,
            self.sy.into(),
            self.tx.into(),
            self.ty.into(),
        ])
    }

    /// Inverse of [`Mapping::rect`]: device rect to canvas rect.
    pub fn canvas_rect(self, rect: Rect) -> Rect {
        Rect::new(
            (rect.x - self.tx) / self.sx,
            (rect.y - self.ty) / self.sy,
            rect.width / self.sx,
            rect.height / self.sy,
        )
    }

    /// Whole-pixel shift that takes a `width × height` device area drawn with `self`
    /// to where `other` draws it, if the two differ only by that shift.
    pub fn translation(self, other: Self, width: u32, height: u32) -> Option<(i32, i32)> {
        let shift = |x: f32, y: f32| {
            let canvas = Point::new((x - self.tx) / self.sx, (y - self.ty) / self.sy);
            let moved = other.point(canvas);
            (moved.x - x, moved.y - y)
        };
        let (ax, ay) = shift(0.0, 0.0);
        let (bx, by) = shift(width as f32, height as f32);
        let (dx, dy) = (ax.round(), ay.round());
        [ax - dx, bx - dx, ay - dy, by - dy]
            .iter()
            .all(|error| error.abs() < 0.01)
            .then_some((dx as i32, dy as i32))
    }

    pub fn shifted(self, x: i32, y: i32) -> Self {
        Self {
            tx: self.tx - x as f32,
            ty: self.ty - y as f32,
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Bounds {
    pub x: i32,
    pub y: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Bounds {
    pub fn of(rect: Rect) -> Self {
        Self {
            x: rect.x.floor() as i32,
            y: rect.y.floor() as i32,
            right: rect.right().ceil() as i32,
            bottom: rect.bottom().ceil() as i32,
        }
    }

    pub fn image(image: &RgbaImage) -> Self {
        Self {
            x: 0,
            y: 0,
            right: image.width() as i32,
            bottom: image.height() as i32,
        }
    }

    pub fn intersect(self, other: Self) -> Option<Self> {
        let bounds = Self {
            x: self.x.max(other.x),
            y: self.y.max(other.y),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        (bounds.x < bounds.right && bounds.y < bounds.bottom).then_some(bounds)
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            x: self.x.min(other.x),
            y: self.y.min(other.y),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub fn width(self) -> u32 {
        (self.right - self.x) as u32
    }

    pub fn height(self) -> u32 {
        (self.bottom - self.y) as u32
    }

    pub fn inflate(self, x: i32, y: i32) -> Self {
        Self {
            x: self.x.saturating_sub(x),
            y: self.y.saturating_sub(y),
            right: self.right.saturating_add(x),
            bottom: self.bottom.saturating_add(y),
        }
    }
}

#[inline]
pub(crate) fn mul_alpha(value: u8, alpha: u8) -> u8 {
    let product = u16::from(value) * u16::from(alpha) + 128;
    ((product + (product >> 8)) >> 8) as u8
}

pub(crate) fn alpha(fraction: f32) -> u8 {
    (fraction.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn premultiply([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    [mul_alpha(r, a), mul_alpha(g, a), mul_alpha(b, a), a]
}

/// Pixels tested at once for full opacity. Opaque pixels are the same in straight and
/// premultiplied alpha, so screenshots and video frames skip the per-pixel arithmetic.
const OPAQUE_RUN: usize = 16;

#[inline]
pub(crate) fn opaque(run: &[[u8; 4]]) -> bool {
    run.iter().fold(255, |all, px| all & px[3]) == 255
}

pub(crate) fn premultiply_image(image: &mut RgbaImage) {
    for run in image.as_mut().as_chunks_mut::<4>().0.chunks_mut(OPAQUE_RUN) {
        if opaque(run) {
            continue;
        }
        for px in run {
            *px = premultiply(*px);
        }
    }
}

pub(crate) fn straighten(image: &mut RgbaImage) {
    for run in image.as_mut().as_chunks_mut::<4>().0.chunks_mut(OPAQUE_RUN) {
        if opaque(run) {
            continue;
        }
        for [r, g, b, a] in run {
            if *a != 0 && *a != 255 {
                for channel in [r, g, b] {
                    *channel = ((255 * u32::from(*channel) + u32::from(*a) / 2) / u32::from(*a))
                        .min(255) as u8;
                }
            }
        }
    }
}

#[inline]
pub(crate) fn over(dst: &mut [u8; 4], src: [u8; 4], opacity: u8) {
    if src[3] == 0 || opacity == 0 {
        return;
    }
    let inverse = 255 - mul_alpha(src[3], opacity);
    for (dst, src) in dst.iter_mut().zip(src) {
        *dst = mul_alpha(src, opacity).saturating_add(mul_alpha(*dst, inverse));
    }
}

#[inline]
pub(crate) fn mix(dst: &mut [u8; 4], src: [u8; 4], amount: u8) {
    for (dst, src) in dst.iter_mut().zip(src) {
        let numerator =
            u16::from(*dst) * u16::from(255 - amount) + u16::from(src) * u16::from(amount);
        *dst = ((numerator + 127) / 255) as u8;
    }
}

pub(crate) fn rect_coverage(rect: Rect, x: i32, y: i32) -> f32 {
    let (x, y) = (x as f32, y as f32);
    (rect.right().min(x + 1.0) - rect.x.max(x)).clamp(0.0, 1.0)
        * (rect.bottom().min(y + 1.0) - rect.y.max(y)).clamp(0.0, 1.0)
}

pub(crate) fn rounded_coverage(rect: Rect, rx: f32, ry: f32, x: i32, y: i32) -> f32 {
    let dx = (x as f32 + 0.5 - rect.center().x).abs() - rect.width * 0.5;
    let dy = (y as f32 + 0.5 - rect.center().y).abs() - rect.height * 0.5;
    if rx <= 0.0 || ry <= 0.0 || dx <= -rx || dy <= -ry {
        return rect_coverage(rect, x, y);
    }
    let u = (dx + rx) / rx;
    let v = (dy + ry) / ry;
    let length = u.hypot(v);
    // Convert the ellipse's implicit distance to a local device-pixel distance.
    let gradient = (u / rx).hypot(v / ry);
    (0.5 + (1.0 - length) * length / gradient).clamp(0.0, 1.0)
}

/// The two samples around `at` on an axis of `len` samples, and the weight of the second.
#[inline]
fn taps(at: f32, len: u32) -> (u32, u32, f32) {
    let at = at.clamp(0.0, (len - 1) as f32);
    let first = at as u32;
    (first, (first + 1).min(len - 1), at - first as f32)
}

pub(crate) fn bilinear(image: &RgbaImage, x: f32, y: f32, straight: bool) -> [u8; 4] {
    let (left, right, fx) = taps(x, image.width());
    let (top, bottom, fy) = taps(y, image.height());
    let read = |x, y| {
        let pixel = image.get_pixel(x, y).0;
        if straight { premultiply(pixel) } else { pixel }
    };
    let a = read(left, top);
    let b = read(right, top);
    let c = read(left, bottom);
    let d = read(right, bottom);
    std::array::from_fn(|i| {
        let top = f32::from(a[i]) * (1.0 - fx) + f32::from(b[i]) * fx;
        let bottom = f32::from(c[i]) * (1.0 - fx) + f32::from(d[i]) * fx;
        (top * (1.0 - fy) + bottom * fy).round() as u8
    })
}

/// The source pixels a run of output columns samples from.
struct Columns {
    /// First source column that is read, and how many are read from there.
    first: usize,
    len: usize,
    /// Left and right source pixel of each output column, counted from `first`, and the
    /// weight of the right one.
    taps: Vec<(u32, u32, f32)>,
}

impl Columns {
    /// `xs` are the source positions of consecutive output columns, in ascending order.
    fn new(source: &RgbaImage, xs: impl Iterator<Item = f32>) -> Self {
        let mut taps: Vec<_> = xs.map(|x| taps(x, source.width())).collect();
        let first = taps.first().map_or(0, |tap| tap.0);
        let len = taps.last().map_or(0, |tap| tap.1 + 1 - first);
        for tap in &mut taps {
            tap.0 -= first;
            tap.1 -= first;
        }
        Self {
            first: first as usize,
            len: len as usize,
            taps,
        }
    }
}

/// [`bilinear`] of a straight-alpha image for whole rows at fixed columns, bit for bit.
/// The horizontal blend of a source row is kept, because consecutive output rows mostly
/// share their source rows.
struct RowSampler<'a> {
    source: &'a RgbaImage,
    columns: &'a Columns,
    /// The premultiplied source row being blended, as floats.
    wide: Vec<[f32; 4]>,
    blended: [(Option<u32>, Vec<f32>); 2],
}

impl<'a> RowSampler<'a> {
    fn new(source: &'a RgbaImage, columns: &'a Columns) -> Self {
        let row = || (None, vec![0.0; columns.taps.len() * 4]);
        Self {
            source,
            columns,
            wide: vec![[0.0; 4]; columns.len],
            blended: [row(), row()],
        }
    }

    /// Writes the premultiplied row at source height `y` into `out`.
    fn row(&mut self, y: f32, out: &mut [u8]) {
        let (top, bottom, fy) = taps(y, self.source.height());
        if self.blended[0].0 != Some(top) {
            self.blended.swap(0, 1);
        }
        self.blend(0, top);
        self.blend(1, bottom);
        let [(_, top), (_, bottom)] = &self.blended;
        for ((out, top), bottom) in out.iter_mut().zip(top).zip(bottom) {
            *out = (top * (1.0 - fy) + bottom * fy).round() as u8;
        }
    }

    fn blend(&mut self, slot: usize, y: u32) {
        let (held, out) = &mut self.blended[slot];
        if *held == Some(y) {
            return;
        }
        *held = Some(y);
        let start = (y as usize * self.source.width() as usize + self.columns.first) * 4;
        let row = self.source.as_raw()[start..][..self.columns.len * 4]
            .as_chunks::<4>()
            .0;
        // Two plain loops, so that the common opaque one is a straight widening.
        if row.iter().all(|pixel| pixel[3] == 255) {
            for (wide, pixel) in self.wide.iter_mut().zip(row) {
                *wide = pixel.map(f32::from);
            }
        } else {
            for (wide, pixel) in self.wide.iter_mut().zip(row) {
                *wide = premultiply(*pixel).map(f32::from);
            }
        }
        let out = out.as_chunks_mut::<4>().0;
        for (out, &(left, right, fx)) in out.iter_mut().zip(&self.columns.taps) {
            let (a, b) = (self.wide[left as usize], self.wide[right as usize]);
            *out = std::array::from_fn(|i| a[i] * (1.0 - fx) + b[i] * fx);
        }
    }
}

/// Worker count for `work` items that each cost about as much as sampling a pixel.
pub(crate) fn threads_for(work: usize) -> usize {
    if work < 120_000 {
        return 1;
    }
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, 6)
}

/// Runs `f(first_row, band)` over bands of whole rows of `data` (rows of `row_len` items),
/// one band per thread. Results must not depend on the split.
pub(crate) fn par_bands<T: Send>(
    data: &mut [T],
    row_len: usize,
    threads: usize,
    f: impl Fn(usize, &mut [T]) + Sync,
) {
    if row_len == 0 {
        return;
    }
    let rows = data.len() / row_len;
    let threads = threads.min(rows);
    if threads <= 1 {
        f(0, data);
        return;
    }
    let per = rows.div_ceil(threads);
    std::thread::scope(|scope| {
        for (band, chunk) in data.chunks_mut(per * row_len).enumerate() {
            let f = &f;
            scope.spawn(move || f(band * per, chunk));
        }
    });
}

pub(crate) struct Patch {
    pub bounds: Bounds,
    pub image: RgbaImage,
}

impl Patch {
    pub fn copy(image: &RgbaImage, bounds: Bounds) -> Self {
        let stride = image.width() as usize * 4;
        let len = bounds.width() as usize * 4;
        let mut raw = Vec::with_capacity(len * bounds.height() as usize);
        for y in bounds.y..bounds.bottom {
            let start = y as usize * stride + bounds.x as usize * 4;
            raw.extend_from_slice(&image.as_raw()[start..start + len]);
        }
        Self {
            bounds,
            image: RgbaImage::from_raw(bounds.width(), bounds.height(), raw)
                .expect("one row of the patch per copied row"),
        }
    }

    pub fn pixel(&self, x: i32, y: i32) -> [u8; 4] {
        self.image
            .get_pixel((x - self.bounds.x) as u32, (y - self.bounds.y) as u32)
            .0
    }

    pub fn sample(&self, x: f32, y: f32) -> [u8; 4] {
        bilinear(
            &self.image,
            x - self.bounds.x as f32 - 0.5,
            y - self.bounds.y as f32 - 0.5,
            false,
        )
    }
}

pub(crate) fn place_image(
    target: &mut RgbaImage,
    source: &RgbaImage,
    rect: Rect,
    clip: Rect,
    opacity: f32,
    replace: bool,
) -> bool {
    let Some(visible) = rect.intersect(&clip) else {
        return false;
    };
    let Some(bounds) = Bounds::of(visible).intersect(Bounds::image(target)) else {
        return false;
    };
    if source.is_empty() {
        return false;
    }
    let sx = source.width() as f32 / rect.width;
    let sy = source.height() as f32 / rect.height;
    let integer = |v: f32| v.fract() == 0.0;
    let aligned = [visible.x, visible.y, visible.right(), visible.bottom()]
        .into_iter()
        .all(integer);
    let mut opaque = replace && aligned && bounds == Bounds::image(target);
    if replace && sx == 1.0 && sy == 1.0 && aligned && integer(rect.x) && integer(rect.y) {
        let stride = target.width() as usize * 4;
        let source_stride = source.width() as usize * 4;
        let length = bounds.width() as usize * 4;
        for y in bounds.y..bounds.bottom {
            let dst = y as usize * stride + bounds.x as usize * 4;
            let src = (y - rect.y as i32) as usize * source_stride
                + (bounds.x - rect.x as i32) as usize * 4;
            let row = &mut target.as_mut()[dst..dst + length];
            row.copy_from_slice(&source.as_raw()[src..src + length]);
            for pixel in row.as_chunks_mut::<4>().0 {
                if pixel[3] != 255 {
                    opaque = false;
                    *pixel = premultiply(*pixel);
                }
            }
        }
        return opaque;
    }

    let columns = Columns::new(
        source,
        (bounds.x..bounds.right).map(|x| (x as f32 + 0.5 - rect.x) * sx - 0.5),
    );
    let stride = target.width() as usize * 4;
    let span = bounds.x as usize * 4..bounds.right as usize * 4;
    let rows = &mut target.as_mut()[bounds.y as usize * stride..bounds.bottom as usize * stride];
    let translucent = AtomicBool::new(false);
    let threads = threads_for(columns.taps.len() * bounds.height() as usize);
    par_bands(rows, stride, threads, |first, band| {
        let mut sampler = RowSampler::new(source, &columns);
        let mut sampled = vec![0; if replace { 0 } else { span.len() }];
        for (y, row) in (bounds.y + first as i32..).zip(band.chunks_mut(stride)) {
            let row = &mut row[span.clone()];
            let at = (y as f32 + 0.5 - rect.y) * sy - 0.5;
            let coverage = |x| {
                if aligned {
                    1.0
                } else {
                    rect_coverage(visible, x, y)
                }
            };
            if replace {
                sampler.row(at, row);
                let pixels = row.as_chunks_mut::<4>().0;
                if pixels.iter().any(|pixel| pixel[3] != 255) {
                    translucent.store(true, Ordering::Relaxed);
                }
                if !aligned {
                    for (pixel, x) in pixels.iter_mut().zip(bounds.x..) {
                        *pixel = pixel.map(|channel| mul_alpha(channel, alpha(coverage(x))));
                    }
                }
            } else {
                sampler.row(at, &mut sampled);
                let pixels = row.as_chunks_mut::<4>().0.iter_mut();
                for ((dst, src), x) in pixels.zip(sampled.as_chunks::<4>().0).zip(bounds.x..) {
                    over(dst, *src, alpha(opacity * coverage(x)));
                }
            }
        }
    });
    opaque && !translucent.into_inner()
}

pub(crate) fn checkerboard(image: &mut RgbaImage) {
    let bounds = Bounds::image(image);
    checkerboard_in(image, bounds);
}

/// Composites the transparency checkerboard under `bounds`, leaving it opaque.
/// The pattern is anchored to the image origin so partial updates line up.
pub(crate) fn checkerboard_in(image: &mut RgbaImage, bounds: Bounds) {
    let Some(bounds) = bounds.intersect(Bounds::image(image)) else {
        return;
    };
    let stride = image.width() as usize * 4;
    for y in bounds.y..bounds.bottom {
        let start = y as usize * stride + bounds.x as usize * 4;
        let row = &mut image.as_mut()[start..start + bounds.width() as usize * 4];
        for (i, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            if pixel[3] != 255 {
                let x = bounds.x as usize + i;
                let gray = if (x / 12 + y as usize / 12).is_multiple_of(2) {
                    236
                } else {
                    219
                };
                let background = mul_alpha(gray, 255 - pixel[3]);
                for channel in &mut pixel[..3] {
                    *channel = channel.saturating_add(background);
                }
                pixel[3] = 255;
            }
        }
    }
}

/// Copies `bounds` from `src` into the same place in `dst` (equal sizes).
pub(crate) fn copy_region(dst: &mut RgbaImage, src: &RgbaImage, bounds: Bounds) {
    debug_assert_eq!(dst.dimensions(), src.dimensions());
    let Some(bounds) = bounds.intersect(Bounds::image(dst)) else {
        return;
    };
    let stride = dst.width() as usize * 4;
    let length = bounds.width() as usize * 4;
    for y in bounds.y..bounds.bottom {
        let start = y as usize * stride + bounds.x as usize * 4;
        dst.as_mut()[start..start + length].copy_from_slice(&src.as_raw()[start..start + length]);
    }
}

/// Writes `patch` into `dst` with its top-left corner at `bounds.x, bounds.y`,
/// copying only the part inside `bounds`. `patch` covers `area`.
/// Runs `(row, first, end)` of pixels in `layer` that are not fully transparent.
pub(crate) fn visible_runs(layer: &RgbaImage) -> Vec<(u32, u32, u32)> {
    let mut runs = Vec::new();
    for (y, row) in layer.rows().enumerate() {
        let mut open = None;
        for (x, px) in row.enumerate() {
            match (px[3] != 0, open) {
                (true, None) => open = Some(x),
                (false, Some(first)) => {
                    runs.push((y as u32, first as u32, x as u32));
                    open = None;
                }
                _ => {}
            }
        }
        if let Some(first) = open {
            runs.push((y as u32, first as u32, layer.width()));
        }
    }
    runs
}

/// Source-over of the `runs` (see [`visible_runs`]) of premultiplied `layer`, placed at
/// `bounds` inside `dst`, onto straight-alpha `dst`.
pub(crate) fn blend_layer(
    dst: &mut RgbaImage,
    layer: &RgbaImage,
    runs: &[(u32, u32, u32)],
    bounds: Bounds,
) {
    let stride = dst.width() as usize * 4;
    let layer_stride = layer.width() as usize * 4;
    let (dst, src) = (dst.as_mut(), layer.as_raw());
    for &(y, a, b) in runs {
        let (y, a, b) = (y as usize, a as usize, b as usize);
        let at = (bounds.y as usize + y) * stride + (bounds.x as usize + a) * 4;
        let from = y * layer_stride + a * 4;
        let row = &mut dst[at..at + (b - a) * 4];
        let layer = &src[from..from + (b - a) * 4];
        for (dst, src) in row
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(layer.as_chunks::<4>().0)
        {
            match src[3] {
                0 => {}
                255 => *dst = *src,
                _ => {
                    let mut px = premultiply(*dst);
                    over(&mut px, *src, 255);
                    let [r, g, b, a] = &mut px;
                    if *a != 0 && *a != 255 {
                        for channel in [r, g, b] {
                            *channel = ((255 * u32::from(*channel) + u32::from(*a) / 2)
                                / u32::from(*a))
                            .min(255) as u8;
                        }
                    }
                    *dst = px;
                }
            }
        }
    }
}

pub(crate) fn blit(dst: &mut RgbaImage, patch: &RgbaImage, area: Bounds, bounds: Bounds) {
    let Some(bounds) = bounds
        .intersect(area)
        .and_then(|b| b.intersect(Bounds::image(dst)))
    else {
        return;
    };
    let stride = dst.width() as usize * 4;
    let patch_stride = patch.width() as usize * 4;
    let length = bounds.width() as usize * 4;
    for y in bounds.y..bounds.bottom {
        let start = y as usize * stride + bounds.x as usize * 4;
        let from = (y - area.y) as usize * patch_stride + (bounds.x - area.x) as usize * 4;
        dst.as_mut()[start..start + length].copy_from_slice(&patch.as_raw()[from..from + length]);
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    /// `place_image` one pixel at a time, as [`bilinear`] defines it.
    fn place_by_pixel(
        target: &mut RgbaImage,
        source: &RgbaImage,
        rect: Rect,
        clip: Rect,
        opacity: f32,
        replace: bool,
    ) -> bool {
        let visible = rect.intersect(&clip).expect("visible");
        let bounds = Bounds::of(visible)
            .intersect(Bounds::image(target))
            .expect("on target");
        let sx = source.width() as f32 / rect.width;
        let sy = source.height() as f32 / rect.height;
        let aligned = [visible.x, visible.y, visible.right(), visible.bottom()]
            .into_iter()
            .all(|v| v.fract() == 0.0);
        let mut opaque = replace && aligned && bounds == Bounds::image(target);
        for y in bounds.y..bounds.bottom {
            for x in bounds.x..bounds.right {
                let src = bilinear(
                    source,
                    (x as f32 + 0.5 - rect.x) * sx - 0.5,
                    (y as f32 + 0.5 - rect.y) * sy - 0.5,
                    true,
                );
                let coverage = if aligned {
                    1.0
                } else {
                    rect_coverage(visible, x, y)
                };
                let dst = &mut target.get_pixel_mut(x as u32, y as u32).0;
                if replace {
                    opaque &= src[3] == 255;
                    *dst = src.map(|channel| mul_alpha(channel, alpha(coverage)));
                } else {
                    over(dst, src, alpha(opacity * coverage));
                }
            }
        }
        opaque
    }

    fn noise(width: u32, height: u32, translucent: bool) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            let v = (x * 7919 + y * 104_729).wrapping_mul(2_654_435_761);
            let a = if translucent { (v >> 24) as u8 } else { 255 };
            Rgba([v as u8, (v >> 8) as u8, (v >> 16) as u8, a])
        })
    }

    #[test]
    fn alpha_conversions_match_the_per_pixel_loops() {
        // Opaque rows, translucent rows and rows that switch inside a run of 16 pixels;
        // the width leaves a partial run at the end of the buffer.
        let translucent = noise(203, 61, true);
        let image = RgbaImage::from_fn(203, 61, |x, y| {
            let mut px = *translucent.get_pixel(x, y);
            let mixed = (x / 5 + y) % 7 == 0;
            if y % 3 == 0 || (y % 3 == 1 && !mixed) {
                px.0[3] = 255;
            } else if mixed {
                px.0[3] = 0;
            }
            px
        });

        let mut expected = image.clone();
        for px in expected.pixels_mut() {
            px.0 = premultiply(px.0);
        }
        let mut actual = image.clone();
        premultiply_image(&mut actual);
        assert_eq!(actual.as_raw(), expected.as_raw(), "premultiply");

        for [r, g, b, a] in expected.as_mut().as_chunks_mut::<4>().0 {
            if *a != 0 && *a != 255 {
                for channel in [r, g, b] {
                    *channel = ((255 * u32::from(*channel) + u32::from(*a) / 2) / u32::from(*a))
                        .min(255) as u8;
                }
            }
        }
        straighten(&mut actual);
        assert_eq!(actual.as_raw(), expected.as_raw(), "straighten");
        assert_ne!(actual.as_raw(), image.as_raw(), "the round trip is lossy");
    }

    #[test]
    fn scaled_placement_matches_per_pixel_sampling() {
        let whole = Rect::new(0.0, 0.0, 520.0, 300.0);
        // (source size, translucent, rect, clip, opacity, replace); the target is large
        // enough to split the rows over threads.
        let cases = [
            ((640, 360), false, whole, whole, 1.0, true),
            ((640, 360), true, whole, whole, 1.0, true),
            ((200, 90), false, whole, whole, 1.0, true),
            (
                (640, 360),
                false,
                Rect::new(-37.25, -12.5, 610.5, 343.75),
                whole,
                1.0,
                true,
            ),
            (
                (300, 200),
                true,
                Rect::new(20.4, 10.7, 470.3, 270.9),
                Rect::new(31.5, 5.0, 480.0, 260.25),
                1.0,
                true,
            ),
            (
                (300, 200),
                true,
                Rect::new(20.4, 10.7, 470.3, 270.9),
                whole,
                0.6,
                false,
            ),
            (
                (90, 400),
                false,
                Rect::new(8.0, 4.0, 500.0, 290.0),
                whole,
                1.0,
                false,
            ),
        ];
        for ((sw, sh), translucent, rect, clip, opacity, replace) in cases {
            let source = noise(sw, sh, translucent);
            let mut expected = noise(520, 300, false);
            let mut actual = expected.clone();
            let opaque = place_by_pixel(&mut expected, &source, rect, clip, opacity, replace);
            assert_eq!(
                place_image(&mut actual, &source, rect, clip, opacity, replace),
                opaque,
                "opaque flag for {rect:?}"
            );
            assert!(
                actual == expected,
                "pixels differ for {rect:?} from {sw}x{sh}"
            );
        }
    }
}
