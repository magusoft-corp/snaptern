use image::RgbaImage;
use snaptern_core::{Point, Rect};
use vello_cpu::kurbo::Affine;

use crate::Viewport;

/// Canvas-to-device mapping. Patches shift the same pixel grid when an effect
/// needs to sample beyond the editor viewport.
#[derive(Clone, Copy, Debug)]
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

pub(crate) fn straighten(image: &mut RgbaImage) {
    for [r, g, b, a] in image.as_mut().as_chunks_mut::<4>().0 {
        if *a != 0 && *a != 255 {
            for channel in [r, g, b] {
                *channel = ((255 * u32::from(*channel) + u32::from(*a) / 2) / u32::from(*a))
                    .min(255) as u8;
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

pub(crate) fn bilinear(image: &RgbaImage, x: f32, y: f32, straight: bool) -> [u8; 4] {
    let x = x.clamp(0.0, (image.width() - 1) as f32);
    let y = y.clamp(0.0, (image.height() - 1) as f32);
    let (left, top) = (x as u32, y as u32);
    let right = (left + 1).min(image.width() - 1);
    let bottom = (top + 1).min(image.height() - 1);
    let (fx, fy) = (x - left as f32, y - top as f32);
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

pub(crate) struct Patch {
    pub bounds: Bounds,
    pub image: RgbaImage,
}

impl Patch {
    pub fn copy(image: &RgbaImage, bounds: Bounds) -> Self {
        Self {
            bounds,
            image: image::imageops::crop_imm(
                image,
                bounds.x as u32,
                bounds.y as u32,
                bounds.width(),
                bounds.height(),
            )
            .to_image(),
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
