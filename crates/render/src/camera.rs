//! Webcam bubble drawn over a composed video frame (picture-in-picture).

use image::RgbaImage;
use snaptern_core::Rect;
use snaptern_core::video::{CameraOverlay, CameraShape, Corner};

/// Where the bubble of `overlay` sits in a `width × height` output, in output pixels.
pub fn camera_rect(overlay: &CameraOverlay, width: u32, height: u32) -> Rect {
    let short = width.min(height) as f32;
    let side = (overlay.size.clamp(0.1, 0.5) * short).round().max(8.0);
    let margin = (overlay.margin.clamp(0.0, 0.2) * short).round();
    let (w, h) = (width as f32, height as f32);
    let x = match overlay.corner {
        Corner::TopLeft | Corner::BottomLeft => margin,
        Corner::TopRight | Corner::BottomRight => w - margin - side,
    };
    let y = match overlay.corner {
        Corner::TopLeft | Corner::TopRight => margin,
        Corner::BottomLeft | Corner::BottomRight => h - margin - side,
    };
    Rect::new(x, y, side, side)
}

/// Signed distance (pixels, negative inside) from `(px, py)` to the bubble outline.
fn distance(shape: CameraShape, r: Rect, px: f32, py: f32) -> f32 {
    let (cx, cy) = (r.x + r.width / 2.0, r.y + r.height / 2.0);
    let half = r.width / 2.0;
    let radius = match shape {
        CameraShape::Circle => half,
        CameraShape::Rounded => r.width * 0.18,
        CameraShape::Square => r.width * 0.04,
    };
    let (dx, dy) = (
        (px - cx).abs() - (half - radius),
        (py - cy).abs() - (half - radius),
    );
    let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
    outside + dx.max(dy).min(0.0) - radius
}

/// Draws `camera` (any size; the centre square is used) as a bubble with a soft shadow and a
/// thin light rim onto `out`, a `width × height` straight-alpha RGBA frame.
pub fn draw_camera(
    out: &mut [u8],
    width: u32,
    height: u32,
    camera: &RgbaImage,
    overlay: &CameraOverlay,
) {
    if camera.width() == 0 || camera.height() == 0 || width == 0 || height == 0 {
        return;
    }
    debug_assert_eq!(out.len(), (width * height * 4) as usize);
    let r = camera_rect(overlay, width, height);
    let shadow = (r.width * 0.06).max(2.0);
    let x0 = (r.x - shadow * 2.0).floor().max(0.0) as u32;
    let y0 = (r.y - shadow * 1.5).floor().max(0.0) as u32;
    let x1 = ((r.right() + shadow * 2.0).ceil() as u32).min(width);
    let y1 = ((r.bottom() + shadow * 3.0).ceil() as u32).min(height);
    let (cw, ch) = (camera.width() as f32, camera.height() as f32);
    let crop = cw.min(ch);
    let (sx0, sy0) = ((cw - crop) / 2.0, (ch - crop) / 2.0);
    let k = crop / r.width;
    for y in y0..y1 {
        for x in x0..x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = distance(overlay.shape, r, px, py);
            let i = ((y * width + x) * 4) as usize;
            let dst = &mut out[i..i + 4];
            // Shadow below the bubble (offset down a little), under everything else.
            let ds = distance(overlay.shape, r, px, py - shadow * 0.5);
            if ds > -1.0 {
                let a = 0.32 * (-(ds.max(0.0) / shadow).powi(2)).exp();
                blend(dst, [0, 0, 0], a);
            }
            let cover = (0.5 - d).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let mut u = (px - r.x) * k;
            if overlay.mirror {
                u = crop - u;
            }
            let v = (py - r.y) * k;
            let c = crate::pixels::bilinear(camera, sx0 + u - 0.5, sy0 + v - 0.5, true);
            blend(dst, [c[0], c[1], c[2]], cover * f32::from(c[3]) / 255.0);
            // Thin light rim just inside the outline.
            let rim = (1.5 - (d + 1.5).abs()).clamp(0.0, 1.0) * 0.35;
            if rim > 0.0 {
                blend(dst, [255, 255, 255], rim * cover);
            }
        }
    }
}

fn blend(dst: &mut [u8], rgb: [u8; 3], a: f32) {
    if a <= 0.0 {
        return;
    }
    let a = a.min(1.0);
    for c in 0..3 {
        dst[c] = (f32::from(dst[c]) * (1.0 - a) + f32::from(rgb[c]) * a).round() as u8;
    }
    dst[3] = (f32::from(dst[3]) + (255.0 - f32::from(dst[3])) * a).round() as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubble_sits_in_its_corner() {
        let o = CameraOverlay {
            size: 0.25,
            margin: 0.05,
            ..Default::default()
        };
        let r = camera_rect(&o, 1920, 1080);
        assert_eq!((r.width, r.height), (270.0, 270.0));
        assert_eq!((r.right(), r.bottom()), (1920.0 - 54.0, 1080.0 - 54.0));
        let r = camera_rect(
            &CameraOverlay {
                corner: Corner::TopLeft,
                ..o
            },
            1920,
            1080,
        );
        assert_eq!((r.x, r.y), (54.0, 54.0));
    }

    #[test]
    fn draws_the_camera_inside_a_circle_only() {
        let (w, h) = (400u32, 300u32);
        let mut out = vec![0u8; (w * h * 4) as usize];
        for px in out.chunks_mut(4) {
            px.copy_from_slice(&[10, 20, 30, 255]);
        }
        let camera = RgbaImage::from_pixel(64, 48, image::Rgba([200, 40, 40, 255]));
        let o = CameraOverlay::default();
        draw_camera(&mut out, w, h, &camera, &o);
        let r = camera_rect(&o, w, h);
        let at = |x: f32, y: f32| {
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            [out[i], out[i + 1], out[i + 2]]
        };
        let c = at(r.x + r.width / 2.0, r.y + r.height / 2.0);
        assert!(c[0] > 180 && c[1] < 70, "centre shows the camera: {c:?}");
        // The bubble's bounding-box corner is outside the circle: background (maybe shadowed).
        let corner = at(r.x + 1.0, r.y + 1.0);
        assert!(corner[0] < 40, "corner stays background: {corner:?}");
        // Far away is untouched.
        assert_eq!(at(5.0, 5.0), [10, 20, 30]);
    }
}
