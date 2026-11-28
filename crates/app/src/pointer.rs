//! "Include the mouse pointer" for screenshots: where the pointer was when the screen was
//! frozen, and a standard arrow pointer drawn into the capture there. Owner: capture-ux.
//!
//! Screenshot APIs leave the pointer out, so it is composited afterwards. Wayland doesn't
//! tell apps where the pointer is; there the setting is unavailable.

use snaptern_capture::DisplayInfo;
use snaptern_core::Point;

/// Arrow outline in logical pixels, tip at (0, 0).
const ARROW: [(f32, f32); 7] = [
    (0.0, 0.0),
    (0.0, 16.0),
    (4.0, 12.3),
    (6.8, 18.6),
    (9.4, 17.5),
    (6.7, 11.4),
    (11.6, 11.4),
];
/// White outline around the black arrow, in logical pixels.
const OUTLINE: f32 = 1.4;

/// The pointer position as (display id, position in that display's logical coordinates),
/// or `None` where it can't be read (Wayland) or lies outside every display.
pub fn locate(displays: &[DisplayInfo]) -> Option<(u32, Point)> {
    if snaptern_capture::is_wayland() {
        return None;
    }
    let (x, y) = match mouse_position::mouse_position::Mouse::get_mouse_position() {
        mouse_position::mouse_position::Mouse::Position { x, y } => (x as f32, y as f32),
        mouse_position::mouse_position::Mouse::Error => return None,
    };
    // macOS reports points (logical); X11 and Windows report physical pixels.
    let physical = !cfg!(target_os = "macos");
    locate_in(displays, x, y, physical)
}

fn locate_in(displays: &[DisplayInfo], x: f32, y: f32, physical: bool) -> Option<(u32, Point)> {
    displays.iter().find_map(|d| {
        let s = if physical {
            d.scale_factor.max(0.1)
        } else {
            1.0
        };
        let (lx, ly) = (x / s - d.x as f32, y / s - d.y as f32);
        let inside = lx >= 0.0 && ly >= 0.0 && lx < d.width as f32 && ly < d.height as f32;
        inside.then(|| (d.id, Point::new(lx, ly)))
    })
}

/// Draws the arrow pointer with its tip at `tip` (image pixels), `scale` image pixels per
/// logical pixel. Parts outside the image are clipped.
pub fn draw(img: &mut image::RgbaImage, tip: Point, scale: f32) {
    let poly: Vec<(f32, f32)> = ARROW
        .iter()
        .map(|(x, y)| (tip.x + x * scale, tip.y + y * scale))
        .collect();
    let pad = (OUTLINE * scale).ceil() + 1.0;
    let (min_x, max_x) = (tip.x - pad, tip.x + 12.0 * scale + pad);
    let (min_y, max_y) = (tip.y - pad, tip.y + 19.0 * scale + pad);
    let (w, h) = img.dimensions();
    let x0 = min_x.floor().max(0.0) as u32;
    let y0 = min_y.floor().max(0.0) as u32;
    let x1 = (max_x.ceil().max(0.0) as u32).min(w);
    let y1 = (max_y.ceil().max(0.0) as u32).min(h);
    let outline = OUTLINE * scale;
    const N: usize = 4;
    for py in y0..y1 {
        for px in x0..x1 {
            let (mut black, mut white) = (0.0f32, 0.0f32);
            for sy in 0..N {
                for sx in 0..N {
                    let fx = px as f32 + (sx as f32 + 0.5) / N as f32;
                    let fy = py as f32 + (sy as f32 + 0.5) / N as f32;
                    if inside(&poly, fx, fy) {
                        black += 1.0;
                    } else if distance_to_outline(&poly, fx, fy) <= outline {
                        white += 1.0;
                    }
                }
            }
            let total = (N * N) as f32;
            let (black, white) = (black / total, white / total);
            if black + white <= 0.0 {
                continue;
            }
            let p = img.get_pixel_mut(px, py);
            for channel in p.0.iter_mut().take(3) {
                let under = f32::from(*channel);
                *channel = (under * (1.0 - black - white) + 255.0 * white).round() as u8;
            }
            let a = f32::from(p.0[3]) / 255.0;
            p.0[3] = ((a + (black + white) * (1.0 - a)) * 255.0).round() as u8;
        }
    }
}

fn inside(poly: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut odd = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            odd = !odd;
        }
        j = i;
    }
    odd
}

fn distance_to_outline(poly: &[(f32, f32)], x: f32, y: f32) -> f32 {
    let mut best = f32::MAX;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (ax, ay) = poly[j];
        let (bx, by) = poly[i];
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = (dx * dx + dy * dy).max(f32::EPSILON);
        let t = (((x - ax) * dx + (y - ay) * dy) / len2).clamp(0.0, 1.0);
        let (cx, cy) = (ax + t * dx - x, ay + t * dy - y);
        best = best.min((cx * cx + cy * cy).sqrt());
        j = i;
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: u32, x: i32, width: u32, scale: f32) -> DisplayInfo {
        DisplayInfo {
            id,
            name: String::new(),
            x,
            y: 0,
            width,
            height: 800,
            scale_factor: scale,
            primary: id == 1,
        }
    }

    #[test]
    fn finds_the_display_and_local_position() {
        let displays = [display(1, 0, 1280, 2.0), display(2, 1280, 1920, 1.0)];
        assert_eq!(
            locate_in(&displays, 200.0, 100.0, true),
            Some((1, Point::new(100.0, 50.0)))
        );
        assert_eq!(
            locate_in(&displays, 1300.0, 10.0, false),
            Some((2, Point::new(20.0, 10.0)))
        );
        assert_eq!(locate_in(&displays, -5.0, 10.0, false), None);
    }

    #[test]
    fn draws_a_black_arrow_with_a_white_outline() {
        let gray = image::Rgba([128, 128, 128, 255]);
        let mut img = image::RgbaImage::from_pixel(80, 80, gray);
        draw(&mut img, Point::new(20.0, 20.0), 2.0);
        // Inside the arrow body.
        assert_eq!(img.get_pixel(24, 40).0[..3], [0, 0, 0]);
        // Just left of the arrow's straight edge: the outline.
        assert_eq!(img.get_pixel(18, 40).0[..3], [255, 255, 255]);
        // Far away: untouched.
        assert_eq!(*img.get_pixel(70, 10), gray);
        // Clipped at the image edge without panicking.
        draw(&mut img, Point::new(75.0, 75.0), 2.0);
        draw(&mut img, Point::new(-30.0, -30.0), 2.0);
    }
}
