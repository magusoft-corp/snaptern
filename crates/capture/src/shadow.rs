//! macOS-style soft drop shadow around a window screenshot.

use image::RgbaImage;

/// Shadow blur (Gaussian sigma) in logical pixels.
const SIGMA: f32 = 14.0;
/// Downward shadow offset in logical pixels.
const OFFSET_Y: f32 = 10.0;
/// Peak shadow opacity.
const OPACITY: f32 = 0.45;

/// Transparent padding added on each side, in pixels, for a given scale factor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadowPadding {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

pub fn shadow_padding(scale: f32) -> ShadowPadding {
    let s = scale.max(0.5);
    let reach = 3.0 * SIGMA * s;
    let off = OFFSET_Y * s;
    ShadowPadding {
        left: reach.ceil() as u32,
        right: reach.ceil() as u32,
        top: (reach - off).max(0.0).ceil() as u32,
        bottom: (reach + off).ceil() as u32,
    }
}

/// Places `window` on a transparent canvas with a soft drop shadow, like macOS window captures.
/// The window's own alpha (rounded corners, CSD) is kept. `scale` is the display scale factor.
pub fn add_window_shadow(window: &RgbaImage, scale: f32) -> RgbaImage {
    let s = scale.max(0.5);
    let pad = shadow_padding(s);
    let (w, h) = window.dimensions();
    let out_w = w + pad.left + pad.right;
    let out_h = h + pad.top + pad.bottom;
    let sigma = SIGMA * s;
    let x0 = pad.left as f32;
    let y0 = pad.top as f32 + OFFSET_Y * s;
    // A Gaussian-blurred rectangle is separable: the product of two 1-D blurred box profiles.
    let fx = box_profile(out_w, x0, x0 + w as f32, sigma);
    let fy = box_profile(out_h, y0, y0 + h as f32, sigma);

    let mut out = RgbaImage::new(out_w, out_h);
    let src = window.as_raw();
    let row_bytes = out_w as usize * 4;
    for (y, row) in out.chunks_exact_mut(row_bytes).enumerate() {
        let wy = y as i64 - pad.top as i64;
        let in_window_row = wy >= 0 && wy < h as i64;
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let shadow = OPACITY * fx[x] * fy[y];
            let wx = x as i64 - pad.left as i64;
            let (sr, sg, sb, sa) = if in_window_row && wx >= 0 && wx < w as i64 {
                let i = (wy as usize * w as usize + wx as usize) * 4;
                (src[i], src[i + 1], src[i + 2], src[i + 3])
            } else {
                (0, 0, 0, 0)
            };
            if sa == 255 {
                *px = [sr, sg, sb, 255];
                continue;
            }
            // Source-over: window pixel over a black shadow of opacity `shadow`.
            let a_src = sa as f32 / 255.0;
            let a_out = a_src + shadow * (1.0 - a_src);
            if a_out <= 0.0 {
                continue;
            }
            let k = a_src / a_out;
            *px = [
                (sr as f32 * k).round() as u8,
                (sg as f32 * k).round() as u8,
                (sb as f32 * k).round() as u8,
                (a_out * 255.0).round() as u8,
            ];
        }
    }
    out
}

fn box_profile(len: u32, start: f32, end: f32, sigma: f32) -> Vec<f32> {
    let inv = 1.0 / (sigma * std::f32::consts::SQRT_2);
    (0..len)
        .map(|i| {
            let c = i as f32 + 0.5;
            0.5 * (erf((c - start) * inv) - erf((c - end) * inv))
        })
        .collect()
}

/// Abramowitz–Stegun 7.1.26 (max error 1.5e-7).
fn erf(x: f32) -> f32 {
    let sign = x.signum();
    let x = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let y = 1.0
        - (((((1.061_405_4 * t - 1.453_152_1) * t) + 1.421_413_8) * t - 0.284_496_74) * t
            + 0.254_829_6)
            * t
            * (-x * x).exp();
    sign * y
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pads_and_keeps_window_pixels() {
        let win = RgbaImage::from_pixel(40, 30, image::Rgba([200, 100, 50, 255]));
        let out = add_window_shadow(&win, 1.0);
        let pad = shadow_padding(1.0);
        assert_eq!(out.width(), 40 + pad.left + pad.right);
        assert_eq!(out.height(), 30 + pad.top + pad.bottom);
        assert_eq!(
            out.get_pixel(pad.left + 5, pad.top + 5).0,
            [200, 100, 50, 255]
        );
        // Corners fully transparent, shadow visible just below the window.
        assert_eq!(out.get_pixel(0, 0).0[3], 0);
        let below = out.get_pixel(pad.left + 20, pad.top + 30 + 8).0;
        assert!(below[3] > 40, "shadow below window: {below:?}");
        // Shadow stronger below than above (offset).
        let above = out.get_pixel(pad.left + 20, pad.top - 8).0;
        assert!(below[3] > above[3]);
    }

    #[test]
    fn erf_values() {
        assert!((erf(0.0)).abs() < 1e-6);
        assert!((erf(1.0) - 0.842_700_8).abs() < 1e-5);
        assert!((erf(-2.0) + 0.995_322_3).abs() < 1e-5);
    }
}
