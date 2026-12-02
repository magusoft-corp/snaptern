//! Backdrop backgrounds (solid, gradient, mesh, procedural wallpapers, pictures), background
//! blur and the backdrop layer (background, shadow, inset, border) shared by image export,
//! the editor preview and the video compositor.
//!
//! Smooth backgrounds are evaluated on a coarse grid of float samples (a [`Field`]), blurred
//! there if asked, then upsampled bilinearly to full resolution with ordered dithering, so the
//! cost of a 1920×1200 wallpaper is dominated by one cheap full-resolution pass and gradients
//! don't band after 8-bit quantisation or H.264. Every generator works in a 16:10 "design
//! space" that is scaled to cover the canvas, so a thumbnail is the same picture as the
//! full-size render.

use image::{RgbaImage, imageops};
use snaptern_core::{Backdrop, Background, Color, ImageId, Rect};
use std::collections::BTreeMap;
use std::sync::Arc;

pub use crate::backdrop::{content_mask, edge_color, frame_content};

/// Pictures that `Background::Image` refers to, keyed like `Document::images`.
pub type Images = BTreeMap<ImageId, Arc<RgbaImage>>;

/// Stable lowercase names of the built-in procedural wallpapers, in display order
/// (part of the tools contract, like the gradient preset names). The first is the default
/// that unknown `Background::Wallpaper` names fall back to.
pub fn wallpaper_names() -> &'static [&'static str] {
    static NAMES: std::sync::LazyLock<Vec<&'static str>> =
        std::sync::LazyLock::new(|| WALLPAPERS.iter().map(|(name, _)| *name).collect());
    NAMES.as_slice()
}

/// Renders `bg` at `width × height`, blurred with Gaussian sigma `blur` (canvas px, 0 = off;
/// cost independent of sigma), dithered by ±0.5 LSB so gradients don't band after H.264.
/// Deterministic for the same inputs. A missing image or unknown wallpaper falls back to the
/// default preset; never panics on user data.
pub fn render_background(
    bg: &Background,
    blur: f32,
    width: u32,
    height: u32,
    images: &Images,
) -> RgbaImage {
    if width == 0 || height == 0 {
        return RgbaImage::new(width, height);
    }
    let blur = if blur.is_finite() { blur.max(0.0) } else { 0.0 };
    match bg {
        // Flat and linear backgrounds keep the vector path the renderer always used, so
        // existing documents export byte-identically; blurring them changes nothing visible.
        Background::Solid { .. } | Background::Gradient { .. } => {
            crate::backdrop::vector_background(bg, width, height)
        }
        Background::Image { image } => match images.get(image).filter(|i| !i.is_empty()) {
            Some(image) => picture(image, blur, width, height),
            None => wallpaper_by_name("", blur, width, height),
        },
        Background::Mesh { colors, seed } => match colors.len() {
            0 => wallpaper_by_name("", blur, width, height),
            1 => crate::backdrop::vector_background(
                &Background::Solid { color: colors[0] },
                width,
                height,
            ),
            _ => {
                let mesh = Mesh::seeded(colors, *seed);
                generate(&mesh, MESH_STEP, blur, width, height)
            }
        },
        Background::Wallpaper { name } => wallpaper_by_name(name, blur, width, height),
    }
}

/// Small preview tile of `bg` for the backdrop picker (fast: < 2 ms at 96×60).
pub fn background_thumbnail(
    bg: &Background,
    width: u32,
    height: u32,
    images: &Images,
) -> RgbaImage {
    render_background(bg, 0.0, width, height, images)
}

/// Background, shadow, inset fill and border for a canvas of `width × height` with the card at
/// `frame` (usually `Backdrop::layout(..).frame`, scaled to the canvas); the content area
/// (`frame` shrunk by `inset`) is left for the caller to draw the image into through the
/// rounded mask (see [`frame_content`]). Used by `export`, the editor preview and the video
/// compositor, so preview equals export. `inset_color: None` fills the inset with white;
/// callers that know the image resolve it first with [`edge_color`].
pub fn backdrop_layer(
    backdrop: &Backdrop,
    width: u32,
    height: u32,
    frame: Rect,
    images: &Images,
) -> RgbaImage {
    crate::backdrop::layer(backdrop, width, height, frame, images)
}

// ---------------------------------------------------------------------------------------------
// Colour helpers. Generators work in sRGB-encoded floats (0..1); the mesh blends in OKLab.

type Rgb = [f32; 3];

const fn rgb(hex: u32) -> Rgb {
    [
        ((hex >> 16) & 255) as f32 / 255.0,
        ((hex >> 8) & 255) as f32 / 255.0,
        (hex & 255) as f32 / 255.0,
    ]
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

fn add(a: Rgb, b: Rgb, k: f32) -> Rgb {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}

fn scale(a: Rgb, k: f32) -> Rgb {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(c: f32) -> f32 {
    let c = c.max(0.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn oklab(c: Rgb) -> Rgb {
    let [r, g, b] = c.map(to_linear);
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn from_oklab([l, a, b]: Rgb) -> Rgb {
    let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_,
        -1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_38 * s_,
        -0.004_196_086_3 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_,
    ]
    .map(to_srgb)
}

fn color_rgb(color: Color) -> Rgb {
    [color.r, color.g, color.b].map(|c| f32::from(c) / 255.0)
}

// ---------------------------------------------------------------------------------------------
// Deterministic noise.

fn hash(mut seed: u64) -> u64 {
    seed = (seed ^ (seed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    seed = (seed ^ (seed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    seed ^ (seed >> 31)
}

/// Uniform value in 0..1 for an integer lattice point.
fn lattice(x: i32, y: i32, seed: u32) -> f32 {
    let key = (x as u32 as u64) | ((y as u32 as u64) << 32);
    let h = hash(key ^ u64::from(seed).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    (h >> 40) as f32 / 16_777_216.0
}

/// Smooth 2D value noise in 0..1.
fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let (xi, yi) = (x.floor(), y.floor());
    let (fx, fy) = (x - xi, y - yi);
    let (u, v) = (
        fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0),
        fy * fy * fy * (fy * (fy * 6.0 - 15.0) + 10.0),
    );
    let (xi, yi) = (xi as i32, yi as i32);
    let a = lattice(xi, yi, seed);
    let b = lattice(xi + 1, yi, seed);
    let c = lattice(xi, yi + 1, seed);
    let d = lattice(xi + 1, yi + 1, seed);
    lerp(lerp(a, b, u), lerp(c, d, u), v)
}

/// Fractal value noise in roughly 0..1.
fn fbm(x: f32, y: f32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut amp, mut freq, mut norm) = (0.0, 0.5, 1.0, 0.0);
    for octave in 0..octaves {
        sum += amp * noise(x * freq, y * freq, seed.wrapping_add(octave * 7919));
        norm += amp;
        amp *= 0.5;
        freq *= 2.03;
    }
    sum / norm
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        (hash(self.0) >> 40) as f32 / 16_777_216.0
    }
}

// ---------------------------------------------------------------------------------------------
// Fields: coarse float grids, blurred and resolved to dithered 8-bit pixels.

/// Design space is 1.6 × 1.0; the canvas shows a centred crop that covers it.
const DESIGN_W: f32 = 1.6;
const DESIGN_H: f32 = 1.0;
/// Grid spacing in canvas px for very smooth sources.
const MESH_STEP: f32 = 8.0;

#[derive(Clone, Copy)]
struct Cover {
    /// Canvas px per design unit.
    scale: f32,
    cx: f32,
    cy: f32,
}

impl Cover {
    fn new(width: u32, height: u32) -> Self {
        let (w, h) = (width as f32, height as f32);
        Self {
            scale: (w / DESIGN_W).max(h / DESIGN_H),
            cx: w * 0.5,
            cy: h * 0.5,
        }
    }

    fn x(self, px: f32) -> f32 {
        (px - self.cx) / self.scale + DESIGN_W * 0.5
    }

    fn y(self, py: f32) -> f32 {
        (py - self.cy) / self.scale + DESIGN_H * 0.5
    }
}

/// Samples at canvas coordinates `(i * step, j * step)` (pixel centres sit at `p + 0.5`).
struct Field {
    w: usize,
    h: usize,
    step: f32,
    data: Vec<Rgb>,
}

impl Field {
    fn size_for(len: u32, step: f32) -> usize {
        (len as f32 / step).floor() as usize + 2
    }
}

/// A procedural picture. `column` precomputes per-x data (curves, ridges) once per grid
/// column; `sample` returns the sRGB colour at a design-space point.
trait Source: Sync {
    type Column: Copy + Default + Send + Sync;
    fn column(&self, _x: f32, _px_per_unit: f32) -> Self::Column {
        Self::Column::default()
    }
    fn sample(&self, column: &Self::Column, x: f32, y: f32) -> Rgb;
    /// Full-resolution detail (thin lines, dots) added after upsampling.
    fn detail(&self, _x: f32, _y: f32, _px_per_unit: f32, _color: &mut Rgb) {}
    fn has_detail(&self) -> bool {
        false
    }
}

pub(crate) fn threads_for(work: usize) -> usize {
    if work < 120_000 {
        return 1;
    }
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, 6)
}

/// Runs `f(row_index, row)` over the rows of `data` (rows of `row_len` items), in parallel
/// for large buffers. Results don't depend on the split.
pub(crate) fn par_rows<T: Send>(
    data: &mut [T],
    row_len: usize,
    f: impl Fn(usize, &mut [T]) + Sync,
) {
    if row_len == 0 {
        return;
    }
    let rows = data.len() / row_len;
    let threads = threads_for(data.len()).min(rows.max(1));
    if threads <= 1 {
        for (y, row) in data.chunks_mut(row_len).enumerate() {
            f(y, row);
        }
        return;
    }
    let per = rows.div_ceil(threads);
    std::thread::scope(|scope| {
        for (band, chunk) in data.chunks_mut(per * row_len).enumerate() {
            let f = &f;
            scope.spawn(move || {
                for (i, row) in chunk.chunks_mut(row_len).enumerate() {
                    f(band * per + i, row);
                }
            });
        }
    });
}

fn evaluate<S: Source>(source: &S, step: f32, width: u32, height: u32) -> Field {
    let cover = Cover::new(width, height);
    let (w, h) = (Field::size_for(width, step), Field::size_for(height, step));
    let columns: Vec<S::Column> = (0..w)
        .map(|i| source.column(cover.x(i as f32 * step), cover.scale))
        .collect();
    let mut data = vec![[0.0; 3]; w * h];
    par_rows(&mut data, w, |j, row| {
        let y = cover.y(j as f32 * step);
        for (i, out) in row.iter_mut().enumerate() {
            *out = source.sample(&columns[i], cover.x(i as f32 * step), y);
        }
    });
    Field { w, h, step, data }
}

fn generate<S: Source>(source: &S, step: f32, blur: f32, width: u32, height: u32) -> RgbaImage {
    if blur > 0.0 && source.has_detail() {
        // Fold the fine detail into the field before blurring it away.
        let step = (blur / 3.0).floor().clamp(1.0, step);
        let cover = Cover::new(width, height);
        let mut field = evaluate(source, step, width, height);
        let offsets = [-0.25, 0.25];
        par_rows(&mut field.data, field.w, |j, row| {
            for (i, out) in row.iter_mut().enumerate() {
                let mut sum = [0.0; 3];
                for dy in offsets {
                    for dx in offsets {
                        let mut c = *out;
                        source.detail(
                            cover.x((i as f32 + dx) * step),
                            cover.y((j as f32 + dy) * step),
                            cover.scale,
                            &mut c,
                        );
                        sum = add(sum, c, 0.25);
                    }
                }
                *out = sum;
            }
        });
        return resolve(&blur_field(field, blur), width, height, None::<&S>);
    }
    let field = blur_field(evaluate(source, step, width, height), blur);
    resolve(&field, width, height, source.has_detail().then_some(source))
}

/// 8×8 Bayer matrix; thresholds in 0..64.
const BAYER: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

fn dither(x: usize, y: usize) -> f32 {
    (f32::from(BAYER[y & 7][x & 7]) + 0.5) / 64.0 - 0.5
}

fn quantize(value: f32, threshold: f32) -> u8 {
    (value * 255.0 + threshold).round().clamp(0.0, 255.0) as u8
}

/// Bilinear upsampling of `field` to `width × height` with ordered dithering.
fn resolve<S: Source>(field: &Field, width: u32, height: u32, detail: Option<&S>) -> RgbaImage {
    let (w, h) = (width as usize, height as usize);
    let axis = |len: usize, max: usize| -> Vec<(usize, f32)> {
        (0..len)
            .map(|p| {
                let f = ((p as f32 + 0.5) / field.step).min((max - 1) as f32);
                let i = (f.floor() as usize).min(max - 2);
                (i, f - i as f32)
            })
            .collect()
    };
    let xs = axis(w, field.w);
    let ys = axis(h, field.h);
    let cover = Cover::new(width, height);
    let mut out = vec![0u8; w * h * 4];
    par_rows(&mut out, w * 4, |y, row| {
        let (j, fy) = ys[y];
        let top = &field.data[j * field.w..(j + 1) * field.w];
        let bottom = &field.data[(j + 1) * field.w..(j + 2) * field.w];
        let py = cover.y(y as f32 + 0.5);
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (i, fx) = xs[x];
            let mut c = [0.0; 3];
            for k in 0..3 {
                let t = lerp(top[i][k], top[i + 1][k], fx);
                let b = lerp(bottom[i][k], bottom[i + 1][k], fx);
                c[k] = lerp(t, b, fy);
            }
            if let Some(source) = detail {
                source.detail(cover.x(x as f32 + 0.5), py, cover.scale, &mut c);
            }
            let threshold = dither(x, y);
            pixel[0] = quantize(c[0], threshold);
            pixel[1] = quantize(c[1], threshold);
            pixel[2] = quantize(c[2], threshold);
            pixel[3] = 255;
        }
    });
    RgbaImage::from_raw(width, height, out).expect("buffer matches size")
}

/// Gaussian-like blur of a field with sigma in canvas px: the grid is first reduced so the
/// remaining sigma is a few samples, then three clamped box passes run in each direction.
fn blur_field(field: Field, sigma: f32) -> Field {
    let sigma_samples = sigma / field.step;
    if sigma_samples < 0.35 {
        return field;
    }
    let k = (sigma_samples / 3.0).floor().max(1.0) as usize;
    let mut field = if k > 1 { reduce(&field, k) } else { field };
    let sigma = sigma / field.step;
    let radii = box_radii(sigma);
    let (w, h) = (field.w, field.h);
    let mut scratch = vec![[0.0f32; 3]; w.max(h)];
    for radius in radii {
        for y in 0..h {
            box_pass(&mut field.data[y * w..(y + 1) * w], &mut scratch, radius);
        }
        let mut column = vec![[0.0f32; 3]; h];
        for x in 0..w {
            for (y, cell) in column.iter_mut().enumerate() {
                *cell = field.data[y * w + x];
            }
            box_pass(&mut column, &mut scratch, radius);
            for (y, cell) in column.iter().enumerate() {
                field.data[y * w + x] = *cell;
            }
        }
    }
    field
}

fn reduce(field: &Field, k: usize) -> Field {
    let (w, h) = (field.w.div_ceil(k) + 1, field.h.div_ceil(k) + 1);
    let half = (k / 2) as isize;
    let mut data = vec![[0.0; 3]; w * h];
    for j in 0..h {
        for i in 0..w {
            let mut sum = [0.0; 3];
            let mut n = 0.0;
            for dy in -half..=half {
                let y = (j as isize * k as isize + dy).clamp(0, field.h as isize - 1) as usize;
                for dx in -half..=half {
                    let x = (i as isize * k as isize + dx).clamp(0, field.w as isize - 1) as usize;
                    sum = add(sum, field.data[y * field.w + x], 1.0);
                    n += 1.0;
                }
            }
            data[j * w + i] = scale(sum, 1.0 / n);
        }
    }
    Field {
        w,
        h,
        step: field.step * k as f32,
        data,
    }
}

/// Box radii whose three-pass convolution approximates a Gaussian of `sigma`.
fn box_radii(sigma: f32) -> [usize; 3] {
    let n = 3.0;
    let ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut lower = ideal.floor() as i32;
    if lower % 2 == 0 {
        lower -= 1;
    }
    let lower = lower.max(1);
    let upper = lower + 2;
    let lf = lower as f32;
    let m = ((12.0 * sigma * sigma - n * lf * lf - 4.0 * n * lf - 3.0 * n) / (-4.0 * lf - 4.0))
        .round() as i32;
    std::array::from_fn(|i| {
        let size = if (i as i32) < m { lower } else { upper };
        ((size - 1) / 2) as usize
    })
}

fn box_pass(line: &mut [Rgb], scratch: &mut [Rgb], radius: usize) {
    let n = line.len();
    if radius == 0 || n == 0 {
        return;
    }
    let r = radius as isize;
    let at = |i: isize| line[i.clamp(0, n as isize - 1) as usize];
    let mut sum = [0.0; 3];
    for i in -r..=r {
        sum = add(sum, at(i), 1.0);
    }
    let inv = 1.0 / (2 * radius + 1) as f32;
    for i in 0..n as isize {
        scratch[i as usize] = scale(sum, inv);
        sum = add(sum, at(i + r + 1), 1.0);
        sum = add(sum, at(i - r), -1.0);
    }
    line.copy_from_slice(&scratch[..n]);
}

// ---------------------------------------------------------------------------------------------
// Pictures.

fn picture(image: &RgbaImage, blur: f32, width: u32, height: u32) -> RgbaImage {
    let (sw, sh) = image.dimensions();
    let ratio = (sw as f32 / width as f32).min(sh as f32 / height as f32);
    let cw = ((width as f32 * ratio).round() as u32).clamp(1, sw);
    let ch = ((height as f32 * ratio).round() as u32).clamp(1, sh);
    let crop = imageops::crop_imm(image, (sw - cw) / 2, (sh - ch) / 2, cw, ch).to_image();
    let mut covered = if (cw, ch) == (width, height) {
        crop
    } else if cw >= width && ch >= height {
        imageops::thumbnail(&crop, width, height)
    } else {
        imageops::resize(&crop, width, height, imageops::FilterType::CatmullRom)
    };
    for pixel in covered.pixels_mut() {
        // Backgrounds are opaque: flatten translucent pictures onto white.
        let a = u16::from(pixel[3]);
        if a != 255 {
            for c in 0..3 {
                pixel[c] = ((u16::from(pixel[c]) * a + 255 * (255 - a) + 127) / 255) as u8;
            }
            pixel[3] = 255;
        }
    }
    if blur <= 0.0 {
        return covered;
    }
    let step = (blur / 3.0).floor().max(1.0);
    let (w, h) = (Field::size_for(width, step), Field::size_for(height, step));
    let mut data = vec![[0.0; 3]; w * h];
    let half = (step / 2.0) as i64;
    par_rows(&mut data, w, |j, row| {
        for (i, out) in row.iter_mut().enumerate() {
            let (cx, cy) = ((i as f32 * step) as i64, (j as f32 * step) as i64);
            let mut sum = [0.0; 3];
            let mut n = 0.0;
            for y in (cy - half).max(0)..=(cy + half).min(i64::from(height) - 1) {
                for x in (cx - half).max(0)..=(cx + half).min(i64::from(width) - 1) {
                    let p = covered.get_pixel(x as u32, y as u32).0;
                    sum = add(sum, [p[0], p[1], p[2]].map(|c| f32::from(c) / 255.0), 1.0);
                    n += 1.0;
                }
            }
            *out = if n > 0.0 {
                scale(sum, 1.0 / n)
            } else {
                let p = covered
                    .get_pixel((cx as u32).min(width - 1), (cy as u32).min(height - 1))
                    .0;
                [p[0], p[1], p[2]].map(|c| f32::from(c) / 255.0)
            };
        }
    });
    drop(covered);
    let field = blur_field(Field { w, h, step, data }, blur);
    resolve(&field, width, height, None::<&Mesh>)
}

// ---------------------------------------------------------------------------------------------
// Mesh: Gaussian-weighted colour anchors in OKLab over a linear base.

#[derive(Clone, Copy)]
struct Anchor {
    x: f32,
    y: f32,
    r: f32,
    lab: Rgb,
}

struct Mesh {
    from: Rgb,
    to: Rgb,
    /// Unit direction of the base gradient in design space.
    dir: (f32, f32),
    anchors: Vec<Anchor>,
    warp: f32,
    seed: u32,
    /// Strength of the base relative to the anchors.
    base: f32,
    /// Soft brightening/darkening toward the edges (positive darkens corners).
    vignette: f32,
}

impl Mesh {
    fn seeded(colors: &[Color], seed: u32) -> Self {
        let colors: Vec<Rgb> = colors.iter().take(6).copied().map(color_rgb).collect();
        let mut rng = Rng(u64::from(seed) ^ 0x5eed_ba5e);
        let angle =
            (35.0 + rng.next() * 20.0 + if seed % 2 == 1 { 180.0 } else { 0.0 }).to_radians();
        let n = colors.len();
        let anchors = colors
            .iter()
            .enumerate()
            .map(|(i, &c)| {
                // Spread anchors along the base direction with seeded jitter, so the field
                // reads as a flowing gradient rather than random spots.
                let t = (i as f32 + 0.5) / n as f32;
                let along = (t - 0.5) * 1.3 + (rng.next() - 0.5) * 0.35;
                let across = (rng.next() - 0.5) * 0.8;
                let (dx, dy) = (angle.cos(), angle.sin());
                Anchor {
                    x: DESIGN_W * 0.5 + along * dx * DESIGN_W - across * dy * 0.6,
                    y: DESIGN_H * 0.5 + along * dy * DESIGN_H + across * dx * 0.6,
                    r: 0.32 + rng.next() * 0.22,
                    lab: oklab(c),
                }
            })
            .collect();
        Self {
            from: oklab(colors[0]),
            to: oklab(colors[n - 1]),
            dir: (angle.cos(), angle.sin()),
            anchors,
            warp: 0.07,
            seed,
            base: 0.25,
            vignette: 0.0,
        }
    }
}

impl Source for Mesh {
    type Column = ();

    fn sample(&self, _: &(), x: f32, y: f32) -> Rgb {
        let (mut x, mut y) = (x, y);
        if self.warp > 0.0 {
            let s = self.seed;
            let (wx, wy) = (
                fbm(x * 1.7, y * 1.7, 3, s ^ 0xa1) - 0.5,
                fbm(x * 1.7 + 5.2, y * 1.7 + 1.3, 3, s ^ 0xb2) - 0.5,
            );
            x += wx * self.warp * 2.0;
            y += wy * self.warp * 2.0;
        }
        let t = ((x - DESIGN_W * 0.5) * self.dir.0 + (y - DESIGN_H * 0.5) * self.dir.1)
            / (DESIGN_W * 0.5 * self.dir.0.abs() + DESIGN_H * 0.5 * self.dir.1.abs());
        let t = smoothstep(-1.0, 1.0, t);
        let mut acc = scale(mix(self.from, self.to, t), self.base);
        let mut total = self.base;
        for anchor in &self.anchors {
            let d2 = ((x - anchor.x).powi(2) + (y - anchor.y).powi(2)) / (anchor.r * anchor.r);
            let w = (-d2 * 1.4).exp();
            let w = w * w;
            acc = add(acc, anchor.lab, w);
            total += w;
        }
        let mut lab = scale(acc, 1.0 / total);
        if self.vignette != 0.0 {
            let d = ((x - DESIGN_W * 0.5) / DESIGN_W).powi(2) + (y - DESIGN_H * 0.5).powi(2);
            lab[0] *= 1.0 - self.vignette * d;
        }
        from_oklab(lab)
    }
}

// ---------------------------------------------------------------------------------------------
// Ribbons: stacked translucent silk bands with soft shading and shadows.

struct Band {
    /// Centre line height and two sine terms (amplitude, frequency, phase).
    y: f32,
    waves: [(f32, f32, f32); 2],
    /// Thickness and its variation (twist).
    thickness: f32,
    twist: (f32, f32, f32),
    colors: [Rgb; 2],
    opacity: f32,
}

struct Ribbons {
    sky: [Rgb; 3],
    bands: &'static [Band],
    shadow: f32,
    gloss: f32,
}

const MAX_BANDS: usize = 6;

impl Source for Ribbons {
    type Column = [(f32, f32); MAX_BANDS];

    fn column(&self, x: f32, _: f32) -> Self::Column {
        let mut out = [(0.0, 0.0); MAX_BANDS];
        for (band, slot) in self.bands.iter().zip(&mut out) {
            let centre = band.y
                + band
                    .waves
                    .iter()
                    .map(|(a, f, p)| a * (x * f + p).sin())
                    .sum::<f32>();
            let (a, f, p) = band.twist;
            let half = band.thickness * (1.0 + a * (x * f + p).sin()) * 0.5;
            *slot = (centre - half, centre + half);
        }
        out
    }

    fn sample(&self, column: &Self::Column, x: f32, y: f32) -> Rgb {
        let t = (y / DESIGN_H).clamp(0.0, 1.0);
        let mut c = if t < 0.5 {
            mix(self.sky[0], self.sky[1], t * 2.0)
        } else {
            mix(self.sky[1], self.sky[2], t * 2.0 - 1.0)
        };
        for (band, &(top, bottom)) in self.bands.iter().zip(column) {
            let thickness = (bottom - top).max(1e-4);
            // Soft contact shadow cast downward onto what lies beneath.
            if y > bottom && self.shadow > 0.0 {
                let d = (y - bottom) / (0.05 + thickness * 0.3);
                c = scale(c, 1.0 - self.shadow * (-d * d).exp() * band.opacity);
            }
            let edge = 0.0035;
            let coverage = smoothstep(top - edge, top + edge, y)
                * (1.0 - smoothstep(bottom - edge, bottom + edge, y));
            if coverage <= 0.0 {
                continue;
            }
            let u = ((y - top) / thickness).clamp(0.0, 1.0);
            let along = (x / DESIGN_W).clamp(0.0, 1.0);
            let mut fill = mix(band.colors[0], band.colors[1], smoothstep(0.0, 1.0, along));
            // Fabric shading: lit near the upper edge, rolling into shade below; thin
            // (twisted) parts catch more light.
            let thin = 1.0 - (thickness / 0.25).clamp(0.0, 1.0);
            let light = 1.0 + self.gloss * ((-u * 6.0).exp() * (0.6 + 0.6 * thin)) - 0.22 * u * u;
            fill = scale(fill, light);
            fill = add(
                fill,
                [1.0; 3],
                self.gloss * 0.35 * (-(u - 0.12).powi(2) * 90.0).exp(),
            );
            c = mix(c, fill, coverage * band.opacity);
        }
        c
    }
}

// ---------------------------------------------------------------------------------------------
// Aurora: domain-warped curtains of light over a night (or pale) sky.

struct Curtain {
    y: f32,
    sway: f32,
    height: f32,
    colors: [Rgb; 3],
    strength: f32,
}

struct Aurora {
    sky: [Rgb; 3],
    curtains: &'static [Curtain],
    additive: bool,
    seed: u32,
    stars: f32,
}

impl Source for Aurora {
    type Column = ();

    fn sample(&self, _: &(), x: f32, y: f32) -> Rgb {
        let t = (y / DESIGN_H).clamp(0.0, 1.0);
        let mut c = if t < 0.6 {
            mix(self.sky[0], self.sky[1], t / 0.6)
        } else {
            mix(self.sky[1], self.sky[2], (t - 0.6) / 0.4)
        };
        for (k, curtain) in self.curtains.iter().enumerate() {
            let s = self.seed.wrapping_add(k as u32 * 101);
            let warp = fbm(x * 1.3, y * 1.1, 3, s) - 0.5;
            let xw = x + warp * 0.35;
            let line = curtain.y + curtain.sway * (fbm(xw * 1.6, 0.0, 3, s ^ 0x55) - 0.5) * 2.0;
            let d = y - line;
            let shape = if d > 0.0 {
                (-(d / 0.035).powi(2)).exp()
            } else {
                (d / curtain.height).exp() * (1.0 - (-(d / 0.02).powi(2)).exp() * 0.25)
            };
            let rays = 0.3 + 0.7 * fbm(xw * 14.0, y * 0.6, 2, s ^ 0x99);
            let pulse = smoothstep(0.25, 0.75, fbm(xw * 2.2, 3.7, 2, s ^ 0x77));
            let fade = smoothstep(-0.1, 0.35, x) * (1.0 - smoothstep(1.25, 1.7, x));
            let intensity = (shape
                * rays
                * rays
                * curtain.strength
                * (0.25 + 0.75 * pulse)
                * (0.35 + 0.65 * fade)
                * 1.6)
                .min(1.2);
            if intensity <= 0.0 {
                continue;
            }
            let h = (-d / (curtain.height * 1.4)).clamp(0.0, 1.0);
            let col = if h < 0.5 {
                mix(curtain.colors[0], curtain.colors[1], h * 2.0)
            } else {
                mix(curtain.colors[1], curtain.colors[2], h * 2.0 - 1.0)
            };
            c = if self.additive {
                add(c, col, intensity * 0.85)
            } else {
                mix(c, col, intensity.min(1.0) * 0.8)
            };
        }
        if self.stars > 0.0 {
            // A faint speckle of stars, strongest high in the sky.
            let n = noise(x * 90.0, y * 90.0, self.seed ^ 0x51a5);
            let star = smoothstep(0.92, 1.0, n) * (1.0 - t) * self.stars;
            c = add(c, [1.0; 3], star);
        }
        c.map(|v| v.min(1.0))
    }
}

// ---------------------------------------------------------------------------------------------
// Dunes: layered sine ridges with directional light and aerial perspective.

struct Dune {
    y: f32,
    waves: [(f32, f32, f32); 3],
    colors: [Rgb; 2],
}

struct Dunes {
    sky: [Rgb; 2],
    sun: Option<(f32, f32, f32, Rgb)>,
    layers: &'static [Dune],
    haze: Rgb,
    light: f32,
}

const MAX_DUNES: usize = 6;

impl Source for Dunes {
    type Column = [(f32, f32); MAX_DUNES];

    fn column(&self, x: f32, _: f32) -> Self::Column {
        let mut out = [(0.0, 0.0); MAX_DUNES];
        for (layer, slot) in self.layers.iter().zip(&mut out) {
            let (mut y, mut slope) = (layer.y, 0.0);
            for &(a, f, p) in &layer.waves {
                // Asymmetric crest: gentle windward side, steeper lee.
                let s = (x * f + p).sin();
                let c = (x * f + p).cos();
                let shaped = s + 0.25 * (2.0 * (x * f + p)).sin();
                y -= a * shaped;
                slope -= a * f * (c + 0.5 * (2.0 * (x * f + p)).cos());
            }
            *slot = (y, slope);
        }
        out
    }

    fn sample(&self, column: &Self::Column, x: f32, y: f32) -> Rgb {
        let t = (y / DESIGN_H).clamp(0.0, 1.0);
        let mut c = mix(self.sky[0], self.sky[1], smoothstep(0.0, 1.0, t));
        if let Some((sx, sy, r, col)) = self.sun {
            let d = ((x - sx).powi(2) + (y - sy).powi(2)).sqrt();
            let halo = (-(d / r).powi(2)).exp();
            c = mix(c, col, halo * 0.55);
            c = add(c, col, (-(d / (r * 2.2)).powi(2)).exp() * 0.12);
            c = mix(
                c,
                add(col, [1.0; 3], 0.08),
                smoothstep(r * 0.3, r * 0.26, d),
            );
        }
        let n = self.layers.len().max(1) as f32;
        for (k, (layer, &(ridge, slope))) in self.layers.iter().zip(column).enumerate() {
            let edge = 0.0018;
            let coverage = smoothstep(ridge - edge, ridge + edge, y);
            if coverage <= 0.0 {
                continue;
            }
            let depth = (y - ridge).max(0.0);
            let mut fill = mix(
                layer.colors[0],
                layer.colors[1],
                (depth / 0.35).clamp(0.0, 1.0),
            );
            // Light from the upper left: faces sloping toward it are brighter.
            let lit = (-slope * 0.6).clamp(-1.0, 1.0);
            fill = scale(fill, 1.0 + self.light * lit * (-depth * 8.0).exp());
            // Crest highlight.
            fill = add(fill, [1.0; 3], 0.06 * self.light * (-depth * 120.0).exp());
            let far = 1.0 - (k as f32 + 1.0) / n;
            fill = mix(fill, self.haze, far * 0.45);
            c = mix(c, fill, coverage);
        }
        c
    }
}

// ---------------------------------------------------------------------------------------------
// Spotlight: soft radial glows with a vignette.

struct Glow {
    x: f32,
    y: f32,
    rx: f32,
    ry: f32,
    color: Rgb,
    strength: f32,
}

struct Spotlight {
    base: [Rgb; 2],
    glows: &'static [Glow],
    vignette: f32,
    seed: u32,
}

fn glow(g: &Glow, x: f32, y: f32) -> f32 {
    let d = ((x - g.x) / g.rx).powi(2) + ((y - g.y) / g.ry).powi(2);
    (-d).exp() * g.strength
}

impl Source for Spotlight {
    type Column = ();

    fn sample(&self, _: &(), x: f32, y: f32) -> Rgb {
        let t = (y / DESIGN_H).clamp(0.0, 1.0);
        let mut c = mix(self.base[0], self.base[1], t);
        for g in self.glows {
            let wobble = 0.85 + 0.3 * fbm(x * 2.0, y * 2.0, 2, self.seed);
            let k = glow(g, x, y) * wobble;
            // Screen blend keeps light glows from clipping into flat white.
            c = [0, 1, 2].map(|i| 1.0 - (1.0 - c[i]) * (1.0 - g.color[i] * k).max(0.0));
        }
        let d = ((x - DESIGN_W * 0.5) / (DESIGN_W * 0.5)).powi(2)
            + ((y - DESIGN_H * 0.5) / (DESIGN_H * 0.5)).powi(2);
        scale(c, 1.0 - self.vignette * smoothstep(0.2, 2.0, d))
    }
}

// ---------------------------------------------------------------------------------------------
// Grid: dots or lines on a dark (or paper) base, fading out from a soft glow.

struct Grid {
    base: [Rgb; 2],
    glow: Glow,
    ink: Rgb,
    opacity: f32,
    spacing: f32,
    dots: bool,
}

impl Source for Grid {
    type Column = ();

    fn sample(&self, _: &(), x: f32, y: f32) -> Rgb {
        let t = (y / DESIGN_H).clamp(0.0, 1.0);
        let c = mix(self.base[0], self.base[1], t);
        let k = glow(&self.glow, x, y);
        let c = mix(c, self.glow.color, k.min(1.0));
        let d = ((x - DESIGN_W * 0.5) / DESIGN_W).powi(2) + (y - DESIGN_H * 0.5).powi(2);
        scale(c, 1.0 - 0.25 * d)
    }

    fn has_detail(&self) -> bool {
        true
    }

    fn detail(&self, x: f32, y: f32, px_per_unit: f32, color: &mut Rgb) {
        let s = self.spacing;
        let (gx, gy) = (x / s, y / s);
        let (fx, fy) = (gx - gx.round(), gy - gy.round());
        // Fade the pattern out toward the edges so it frames the content.
        let dx = (x - DESIGN_W * 0.5) / (DESIGN_W * 0.62);
        let dy = (y - DESIGN_H * 0.5) / (DESIGN_H * 0.62);
        let fade = 1.0 - smoothstep(0.35, 1.0, (dx * dx + dy * dy).sqrt());
        if fade <= 0.0 {
            return;
        }
        let px = s * px_per_unit;
        let coverage = if self.dots {
            let radius = (0.075 * px).max(0.5);
            let d = (fx * fx + fy * fy).sqrt() * px;
            let area = (radius * radius * std::f32::consts::PI).min(1.0);
            (radius + 0.5 - d).clamp(0.0, area.max(radius.min(1.0)))
        } else {
            let half = (0.012 * px).max(0.35);
            let line = |f: f32, major: bool| {
                let h = if major { half * 1.6 } else { half };
                (h + 0.5 - f.abs() * px).clamp(0.0, (2.0 * h).min(1.0))
            };
            let major_x = (gx.round() as i32).rem_euclid(4) == 0;
            let major_y = (gy.round() as i32).rem_euclid(4) == 0;
            let a = line(fx, major_x) * if major_x { 1.0 } else { 0.55 };
            let b = line(fy, major_y) * if major_y { 1.0 } else { 0.55 };
            1.0 - (1.0 - a) * (1.0 - b)
        };
        *color = mix(*color, self.ink, coverage * fade * self.opacity);
    }
}

// ---------------------------------------------------------------------------------------------
// Presets.

enum Wallpaper {
    Blobs {
        base: [Rgb; 2],
        angle: f32,
        blobs: &'static [(f32, f32, f32, Rgb)],
        warp: f32,
        seed: u32,
        vignette: f32,
    },
    Ribbons(Ribbons),
    Aurora(Aurora),
    Dunes(Dunes),
    Spotlight(Spotlight),
    Grid(Grid),
}

fn wallpaper_by_name(name: &str, blur: f32, width: u32, height: u32) -> RgbaImage {
    let wallpaper = WALLPAPERS
        .iter()
        .find(|(n, _)| *n == name)
        .unwrap_or(&WALLPAPERS[0]);
    match &wallpaper.1 {
        Wallpaper::Blobs {
            base,
            angle,
            blobs,
            warp,
            seed,
            vignette,
        } => {
            let a = angle.to_radians();
            let mesh = Mesh {
                from: oklab(base[0]),
                to: oklab(base[1]),
                dir: (a.cos(), a.sin()),
                anchors: blobs
                    .iter()
                    .map(|&(x, y, r, c)| Anchor {
                        x,
                        y,
                        r,
                        lab: oklab(c),
                    })
                    .collect(),
                warp: *warp,
                seed: *seed,
                base: 0.35,
                vignette: *vignette,
            };
            generate(&mesh, MESH_STEP, blur, width, height)
        }
        Wallpaper::Ribbons(source) => generate(source, 2.0, blur, width, height),
        Wallpaper::Aurora(source) => generate(source, 4.0, blur, width, height),
        Wallpaper::Dunes(source) => generate(source, 2.0, blur, width, height),
        Wallpaper::Spotlight(source) => generate(source, MESH_STEP, blur, width, height),
        Wallpaper::Grid(source) => generate(source, MESH_STEP, blur, width, height),
    }
}

const fn band(
    y: f32,
    waves: [(f32, f32, f32); 2],
    thickness: f32,
    twist: (f32, f32, f32),
    colors: [u32; 2],
    opacity: f32,
) -> Band {
    Band {
        y,
        waves,
        thickness,
        twist,
        colors: [rgb(colors[0]), rgb(colors[1])],
        opacity,
    }
}

const fn dune(y: f32, waves: [(f32, f32, f32); 3], colors: [u32; 2]) -> Dune {
    Dune {
        y,
        waves,
        colors: [rgb(colors[0]), rgb(colors[1])],
    }
}

const fn curtain(y: f32, sway: f32, height: f32, colors: [u32; 3], strength: f32) -> Curtain {
    Curtain {
        y,
        sway,
        height,
        colors: [rgb(colors[0]), rgb(colors[1]), rgb(colors[2])],
        strength,
    }
}

const fn spot(x: f32, y: f32, rx: f32, ry: f32, color: u32, strength: f32) -> Glow {
    Glow {
        x,
        y,
        rx,
        ry,
        color: rgb(color),
        strength,
    }
}

const fn blob(x: f32, y: f32, r: f32, color: u32) -> (f32, f32, f32, Rgb) {
    (x, y, r, rgb(color))
}

static WALLPAPERS: [(&str, Wallpaper); 24] = [
    // Soft blobs.
    (
        "lagoon",
        Wallpaper::Blobs {
            base: [rgb(0x7FD6F5), rgb(0x2B59D9)],
            angle: 40.0,
            blobs: &[
                blob(0.15, 0.1, 0.45, 0xB8F1E6),
                blob(0.75, 0.25, 0.4, 0x5EC8F2),
                blob(1.35, 0.15, 0.4, 0x6D7BF2),
                blob(0.35, 0.85, 0.45, 0x2E8FE0),
                blob(1.25, 0.9, 0.5, 0x3A3FC4),
            ],
            warp: 0.08,
            seed: 11,
            vignette: 0.0,
        },
    ),
    (
        "apricot",
        Wallpaper::Blobs {
            base: [rgb(0xFFD3A5), rgb(0xFF6F91)],
            angle: 35.0,
            blobs: &[
                blob(0.1, 0.15, 0.45, 0xFFE8C2),
                blob(0.8, 0.1, 0.4, 0xFFB38A),
                blob(1.45, 0.3, 0.45, 0xFF8FA3),
                blob(0.45, 0.8, 0.4, 0xFF9966),
                blob(1.2, 0.95, 0.45, 0xE85D8A),
            ],
            warp: 0.08,
            seed: 23,
            vignette: 0.0,
        },
    ),
    (
        "orchid",
        Wallpaper::Blobs {
            base: [rgb(0xE6D4FF), rgb(0x7B6CF6)],
            angle: 45.0,
            blobs: &[
                blob(0.15, 0.2, 0.45, 0xF6D6F2),
                blob(0.85, 0.15, 0.4, 0xC9B6FF),
                blob(1.45, 0.25, 0.4, 0x9FB8FF),
                blob(0.4, 0.9, 0.45, 0xD08CF0),
                blob(1.2, 0.85, 0.45, 0x7062E8),
            ],
            warp: 0.09,
            seed: 37,
            vignette: 0.0,
        },
    ),
    (
        "nightfall",
        Wallpaper::Blobs {
            base: [rgb(0x141A3A), rgb(0x05060F)],
            angle: 50.0,
            blobs: &[
                blob(0.2, 0.15, 0.4, 0x2A2F7A),
                blob(1.3, 0.2, 0.42, 0x5B2A86),
                blob(0.9, 0.75, 0.38, 0x8A2F7E),
                blob(0.2, 0.95, 0.4, 0x0E3A66),
                blob(1.5, 0.95, 0.35, 0x0B0C24),
            ],
            warp: 0.1,
            seed: 41,
            vignette: 0.35,
        },
    ),
    // Ribbons.
    (
        "silk",
        Wallpaper::Ribbons(Ribbons {
            sky: [rgb(0xF4F1FB), rgb(0xE9E6F8), rgb(0xDCE3F7)],
            bands: &[
                band(
                    0.32,
                    [(0.08, 2.1, 0.4), (0.03, 4.3, 1.9)],
                    0.16,
                    (0.55, 2.7, 0.3),
                    [0xD9CCF6, 0xB9C7F4],
                    0.75,
                ),
                band(
                    0.55,
                    [(0.1, 1.7, 2.2), (0.04, 3.9, 0.1)],
                    0.2,
                    (0.6, 2.2, 1.4),
                    [0xC7B6F2, 0xA8BCF4],
                    0.8,
                ),
                band(
                    0.78,
                    [(0.07, 2.4, 4.0), (0.03, 5.1, 2.6)],
                    0.18,
                    (0.5, 3.1, 2.1),
                    [0xAFA0EC, 0x93AEF0],
                    0.85,
                ),
            ],
            shadow: 0.1,
            gloss: 0.18,
        }),
    ),
    (
        "tide",
        Wallpaper::Ribbons(Ribbons {
            sky: [rgb(0xD9F3FF), rgb(0x9ED8F5), rgb(0x4A9FE0)],
            bands: &[
                band(
                    0.28,
                    [(0.09, 1.9, 1.0), (0.03, 4.4, 0.4)],
                    0.15,
                    (0.6, 2.4, 0.8),
                    [0xA8E6F7, 0x7CC6F2],
                    0.7,
                ),
                band(
                    0.5,
                    [(0.1, 1.6, 2.8), (0.04, 3.6, 1.1)],
                    0.2,
                    (0.6, 2.0, 2.3),
                    [0x5FBDEB, 0x3C8FE0],
                    0.8,
                ),
                band(
                    0.72,
                    [(0.08, 2.2, 0.6), (0.03, 4.8, 3.0)],
                    0.2,
                    (0.55, 2.9, 1.2),
                    [0x2F86D9, 0x2A5FC8],
                    0.85,
                ),
                band(
                    0.95,
                    [(0.07, 1.8, 3.6), (0.03, 4.1, 0.9)],
                    0.2,
                    (0.5, 2.6, 0.2),
                    [0x234FB8, 0x1E3A99],
                    0.9,
                ),
            ],
            shadow: 0.18,
            gloss: 0.2,
        }),
    ),
    (
        "ember",
        Wallpaper::Ribbons(Ribbons {
            sky: [rgb(0x1A0C0A), rgb(0x120808), rgb(0x0A0505)],
            bands: &[
                band(
                    0.35,
                    [(0.1, 1.8, 0.2), (0.04, 4.2, 1.5)],
                    0.14,
                    (0.65, 2.5, 0.9),
                    [0x7A1E12, 0xC2410C],
                    0.85,
                ),
                band(
                    0.55,
                    [(0.11, 1.5, 2.0), (0.04, 3.7, 2.8)],
                    0.18,
                    (0.6, 2.1, 2.4),
                    [0xB4300F, 0xF97316],
                    0.9,
                ),
                band(
                    0.76,
                    [(0.08, 2.3, 3.9), (0.03, 5.0, 0.5)],
                    0.16,
                    (0.55, 3.0, 1.0),
                    [0xEA580C, 0xFBBF24],
                    0.92,
                ),
            ],
            shadow: 0.45,
            gloss: 0.3,
        }),
    ),
    (
        "velvet",
        Wallpaper::Ribbons(Ribbons {
            sky: [rgb(0x140B2E), rgb(0x0E0822), rgb(0x080414)],
            bands: &[
                band(
                    0.3,
                    [(0.09, 2.0, 1.3), (0.035, 4.6, 0.2)],
                    0.15,
                    (0.6, 2.6, 0.4),
                    [0x3B1D7A, 0x6D28D9],
                    0.85,
                ),
                band(
                    0.52,
                    [(0.11, 1.6, 3.1), (0.04, 3.8, 1.7)],
                    0.2,
                    (0.6, 2.1, 1.9),
                    [0x7C3AED, 0xC026D3],
                    0.9,
                ),
                band(
                    0.75,
                    [(0.08, 2.2, 0.8), (0.03, 5.2, 2.2)],
                    0.17,
                    (0.55, 2.8, 2.9),
                    [0xDB2777, 0xF472B6],
                    0.9,
                ),
            ],
            shadow: 0.4,
            gloss: 0.28,
        }),
    ),
    // Aurora.
    (
        "boreal",
        Wallpaper::Aurora(Aurora {
            sky: [rgb(0x030712), rgb(0x061A2B), rgb(0x0B2A3A)],
            curtains: &[
                curtain(0.55, 0.12, 0.28, [0x34D399, 0x10B981, 0x0E7490], 0.9),
                curtain(0.7, 0.08, 0.2, [0x6EE7B7, 0x2DD4BF, 0x6366F1], 0.6),
            ],
            additive: true,
            seed: 7,
            stars: 0.5,
        }),
    ),
    (
        "polar",
        Wallpaper::Aurora(Aurora {
            sky: [rgb(0x05051A), rgb(0x0C1030), rgb(0x1A1446)],
            curtains: &[
                curtain(0.5, 0.14, 0.3, [0x60A5FA, 0x818CF8, 0xC084FC], 0.85),
                curtain(0.68, 0.09, 0.22, [0x22D3EE, 0x6366F1, 0xA855F7], 0.55),
            ],
            additive: true,
            seed: 19,
            stars: 0.45,
        }),
    ),
    (
        "haze",
        Wallpaper::Aurora(Aurora {
            sky: [rgb(0xEEF4FF), rgb(0xF4F0FF), rgb(0xFFF1F6)],
            curtains: &[
                curtain(0.55, 0.12, 0.3, [0x5EEAD4, 0x93C5FD, 0xC4B5FD], 1.0),
                curtain(0.72, 0.08, 0.22, [0xF9A8D4, 0xA78BFA, 0x67E8F9], 0.7),
            ],
            additive: false,
            seed: 29,
            stars: 0.0,
        }),
    ),
    (
        "solstice",
        Wallpaper::Aurora(Aurora {
            sky: [rgb(0x0B0418), rgb(0x1E0A2E), rgb(0x2E0F2A)],
            curtains: &[
                curtain(0.56, 0.13, 0.28, [0xFB7185, 0xF472B6, 0xA855F7], 0.85),
                curtain(0.72, 0.08, 0.2, [0xFDBA74, 0xFB923C, 0xE11D48], 0.55),
            ],
            additive: true,
            seed: 47,
            stars: 0.35,
        }),
    ),
    // Dunes.
    (
        "sahara",
        Wallpaper::Dunes(Dunes {
            sky: [rgb(0xFFE7C7), rgb(0xFFC9A3)],
            sun: Some((1.15, 0.28, 0.22, rgb(0xFFF4DE))),
            layers: &[
                dune(
                    0.5,
                    [(0.04, 3.1, 0.3), (0.02, 6.7, 1.1), (0.008, 13.0, 2.0)],
                    [0xF7B98B, 0xEFA57A],
                ),
                dune(
                    0.62,
                    [(0.05, 2.4, 1.9), (0.02, 5.3, 0.2), (0.01, 11.0, 0.7)],
                    [0xF0A06E, 0xE08A5C],
                ),
                dune(
                    0.76,
                    [(0.05, 1.9, 0.8), (0.025, 4.6, 2.6), (0.01, 9.0, 1.4)],
                    [0xE2874F, 0xC96C3F],
                ),
                dune(
                    0.9,
                    [(0.05, 1.6, 2.9), (0.02, 3.8, 1.2), (0.008, 8.0, 0.3)],
                    [0xC9683A, 0xA9522E],
                ),
            ],
            haze: rgb(0xFFD9B5),
            light: 0.22,
        }),
    ),
    (
        "dusk",
        Wallpaper::Dunes(Dunes {
            sky: [rgb(0x2B1B5A), rgb(0xF29E9E)],
            sun: Some((0.55, 0.42, 0.2, rgb(0xFFD6A5))),
            layers: &[
                dune(
                    0.5,
                    [(0.04, 2.8, 0.6), (0.02, 6.1, 1.6), (0.008, 12.0, 0.4)],
                    [0xC0789E, 0xA8648F],
                ),
                dune(
                    0.62,
                    [(0.05, 2.2, 2.3), (0.02, 5.0, 0.8), (0.01, 10.0, 2.2)],
                    [0x8E4F86, 0x763F78],
                ),
                dune(
                    0.76,
                    [(0.05, 1.8, 1.1), (0.025, 4.3, 2.0), (0.01, 9.5, 0.9)],
                    [0x5E3270, 0x4A2660],
                ),
                dune(
                    0.9,
                    [(0.05, 1.5, 3.3), (0.02, 3.6, 0.5), (0.008, 7.5, 1.7)],
                    [0x35184F, 0x24103A],
                ),
            ],
            haze: rgb(0xE3A0B8),
            light: 0.18,
        }),
    ),
    (
        "glacier",
        Wallpaper::Dunes(Dunes {
            sky: [rgb(0xF3F8FF), rgb(0xCFE3F7)],
            sun: None,
            layers: &[
                dune(
                    0.48,
                    [(0.06, 2.6, 0.9), (0.03, 5.9, 0.1), (0.01, 12.5, 1.3)],
                    [0xDCEAF8, 0xC5DBF2],
                ),
                dune(
                    0.6,
                    [(0.06, 2.1, 2.6), (0.025, 4.9, 1.4), (0.01, 10.5, 0.2)],
                    [0xB4D0EE, 0x9DBDE6],
                ),
                dune(
                    0.74,
                    [(0.05, 1.7, 0.2), (0.025, 4.0, 2.3), (0.01, 8.5, 1.8)],
                    [0x88AEDF, 0x6F97D2],
                ),
                dune(
                    0.88,
                    [(0.05, 1.4, 2.0), (0.02, 3.4, 0.7), (0.008, 7.0, 2.5)],
                    [0x5A82C6, 0x4568B0],
                ),
            ],
            haze: rgb(0xE6F0FB),
            light: 0.25,
        }),
    ),
    (
        "canyon",
        Wallpaper::Dunes(Dunes {
            sky: [rgb(0x140A0A), rgb(0x4A1D12)],
            sun: Some((1.05, 0.48, 0.16, rgb(0xFF9A5A))),
            layers: &[
                dune(
                    0.52,
                    [(0.04, 3.0, 1.4), (0.02, 6.4, 0.3), (0.008, 13.0, 2.4)],
                    [0x8A3A22, 0x74301D],
                ),
                dune(
                    0.64,
                    [(0.05, 2.3, 0.4), (0.02, 5.2, 2.1), (0.01, 10.0, 1.0)],
                    [0x6B2818, 0x561F13],
                ),
                dune(
                    0.78,
                    [(0.05, 1.9, 2.4), (0.025, 4.4, 1.0), (0.01, 9.0, 0.6)],
                    [0x4A1A10, 0x3A140C],
                ),
                dune(
                    0.92,
                    [(0.05, 1.5, 0.9), (0.02, 3.7, 2.8), (0.008, 7.8, 1.5)],
                    [0x2A0F09, 0x1C0906],
                ),
            ],
            haze: rgb(0x6B2A1A),
            light: 0.3,
        }),
    ),
    // Spotlight.
    (
        "stage",
        Wallpaper::Spotlight(Spotlight {
            base: [rgb(0x15161C), rgb(0x0A0A0E)],
            glows: &[
                spot(0.8, -0.05, 0.55, 0.6, 0xFFE2B8, 0.55),
                spot(0.8, 0.95, 0.7, 0.18, 0x3A3340, 0.5),
            ],
            vignette: 0.55,
            seed: 3,
        }),
    ),
    (
        "halo",
        Wallpaper::Spotlight(Spotlight {
            base: [rgb(0xBFD4FF), rgb(0x7FA2F5)],
            glows: &[
                spot(0.8, 0.45, 0.55, 0.42, 0xFFFFFF, 0.75),
                spot(0.2, 0.9, 0.4, 0.3, 0xC9B8FF, 0.5),
                spot(1.45, 0.1, 0.35, 0.3, 0xB5F0FF, 0.45),
            ],
            vignette: 0.12,
            seed: 13,
        }),
    ),
    (
        "neon",
        Wallpaper::Spotlight(Spotlight {
            base: [rgb(0x0B0B1A), rgb(0x05050C)],
            glows: &[
                spot(0.25, 0.3, 0.5, 0.45, 0xFF2D95, 0.6),
                spot(1.35, 0.7, 0.55, 0.45, 0x00D4FF, 0.55),
                spot(0.85, 1.1, 0.5, 0.25, 0x7C3AED, 0.45),
            ],
            vignette: 0.4,
            seed: 31,
        }),
    ),
    (
        "sunrise",
        Wallpaper::Spotlight(Spotlight {
            base: [rgb(0xFFF1E0), rgb(0xFFC8A8)],
            glows: &[
                spot(0.8, 1.05, 0.75, 0.55, 0xFFB26B, 0.6),
                spot(0.8, 0.9, 0.35, 0.3, 0xFFF3C4, 0.7),
                spot(0.1, 0.05, 0.4, 0.35, 0xFFD1E8, 0.5),
            ],
            vignette: 0.08,
            seed: 17,
        }),
    ),
    // Grid.
    (
        "blueprint",
        Wallpaper::Grid(Grid {
            base: [rgb(0x0F2A5F), rgb(0x081A3D)],
            glow: spot(0.8, 0.4, 0.7, 0.5, 0x1F4FA8, 0.7),
            ink: rgb(0x9CC2FF),
            opacity: 0.35,
            spacing: 0.05,
            dots: false,
        }),
    ),
    (
        "slate",
        Wallpaper::Grid(Grid {
            base: [rgb(0x1C1C21), rgb(0x0D0D10)],
            glow: spot(0.8, 0.35, 0.75, 0.55, 0x33343D, 0.8),
            ink: rgb(0xA1A1AA),
            opacity: 0.55,
            spacing: 0.035,
            dots: true,
        }),
    ),
    (
        "terminal",
        Wallpaper::Grid(Grid {
            base: [rgb(0x05110C), rgb(0x020805)],
            glow: spot(0.8, 0.5, 0.65, 0.5, 0x0B3B26, 0.85),
            ink: rgb(0x4ADE80),
            opacity: 0.3,
            spacing: 0.045,
            dots: false,
        }),
    ),
    (
        "paper",
        Wallpaper::Grid(Grid {
            base: [rgb(0xFAFAF7), rgb(0xEFEEE9)],
            glow: spot(0.8, 0.4, 0.7, 0.55, 0xFFFFFF, 0.8),
            ink: rgb(0x9A9AA2),
            opacity: 0.6,
            spacing: 0.035,
            dots: true,
        }),
    ),
];
