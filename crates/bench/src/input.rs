use image::{Rgba, RgbaImage};
use snaptern_core::{AnnotationId, Color, Document, Point, Rect, Shape, Style, TextAlign};
use snaptern_render::Viewport;

pub const P1080: (u32, u32) = (1920, 1080);
pub const K4: (u32, u32) = (3840, 2160);
pub const K5: (u32, u32) = (5120, 2880);

/// A retina MacBook editor window in device pixels.
pub const RETINA_WINDOW: (u32, u32) = (3600, 2200);

pub fn hash(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^ (x >> 33)
}

/// Dimensions plus 64 sampled pixels: cheap next to the work, and different for a wrong
/// size or an untouched buffer. Never 0.
pub fn digest(img: &RgbaImage) -> u64 {
    let (w, h) = img.dimensions();
    let mut sum = hash(u64::from(w) << 32 | u64::from(h));
    if w > 0 && h > 0 {
        for i in 0..64u64 {
            let x = (hash(i) % u64::from(w)) as u32;
            let y = (hash(i + 1000) % u64::from(h)) as u32;
            sum = hash(sum ^ u64::from(u32::from_le_bytes(img.get_pixel(x, y).0)));
        }
    }
    sum | 1
}

/// A deterministic "app window" screenshot: title bar, sidebar with rows, text-like glyph
/// runs, coloured cards, a gradient photo card with noise. Never flat, so PNG and scaling
/// costs are realistic.
pub fn screenshot((w, h): (u32, u32)) -> RgbaImage {
    let s = (w as f32 / 1920.0).max(0.25);
    let title = (52.0 * s) as u32;
    let sidebar = w * 18 / 100;
    let pitch = ((22.0 * s) as u32).max(8);
    let glyph = ((7.0 * s) as u32).max(2);
    let photo = (w * 58 / 100, h * 12 / 100, w * 38 / 100, h * 34 / 100);
    RgbaImage::from_fn(w, h, |x, y| {
        if y < title {
            let t = 236 - (y * 8 / title.max(1)) as u8;
            let dot = x < (90.0 * s) as u32 && y > title / 3 && y < title * 2 / 3;
            return if dot && (x / (22.0 * s).max(1.0) as u32) < 3 {
                Rgba([255, 95 + (x % 3) as u8 * 50, 87, 255])
            } else {
                Rgba([t, t, t + 4, 255])
            };
        }
        let in_photo =
            x >= photo.0 && x < photo.0 + photo.2 && y >= photo.1 && y < photo.1 + photo.3;
        if in_photo {
            let u = (x - photo.0) as f32 / photo.2 as f32;
            let v = (y - photo.1) as f32 / photo.3 as f32;
            let n = (hash(u64::from(x) << 32 | u64::from(y)) % 9) as f32 - 4.0;
            let r = 40.0 + 180.0 * u + n;
            let g = 90.0 + 120.0 * (1.0 - v) + n;
            let b = 160.0 + 80.0 * (u * v).sqrt() + n;
            return Rgba([r as u8, g as u8, b.min(255.0) as u8, 255]);
        }
        let (bg, left) = if x < sidebar {
            ([243u8, 244, 247], 0)
        } else {
            ([250u8, 250, 252], sidebar)
        };
        let line = (y - title) / pitch;
        let row = (y - title) % pitch;
        let card = x >= sidebar && (line / 6) % 3 == 1 && (x - sidebar) / (w / 5).max(1) % 2 == 0;
        let mut px = if card {
            let tint = (hash(u64::from(line / 6) * 31 + u64::from(x / (w / 5).max(1))) % 5) as u8;
            [220 - tint * 18, 232 - tint * 6, 252 - tint * 3]
        } else {
            bg
        };
        let line_len = (hash(u64::from(line) * 7919) % 70 + 25) as u32;
        let col = (x - left) / glyph.max(1);
        let in_band = row >= pitch / 5 && row < pitch * 7 / 10;
        if in_band
            && col > 2
            && col < line_len
            && !hash(u64::from(line) << 20 | u64::from(col)).is_multiple_of(6)
        {
            let stroke = hash(u64::from(x >> 1) << 32 | u64::from(y >> 1) ^ 0x5bd1);
            if !stroke.is_multiple_of(3) {
                let ink = 30 + (stroke >> 8) as u8 % 90;
                px = [ink, ink, ink + 10];
            }
        }
        if row == pitch - 1 && x >= sidebar {
            px = [px[0] - 14, px[1] - 14, px[2] - 10];
        }
        Rgba([px[0], px[1], px[2], 255])
    })
}

fn p(x: f32, y: f32) -> Point {
    Point::new(x, y)
}

fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::new(x, y, w, h)
}

pub fn ink(stroke: Color, width: f32) -> Style {
    Style {
        stroke,
        width,
        ..Style::default()
    }
}

pub fn text(at: Point, value: &str, size: f32, background: Option<Color>) -> Shape {
    Shape::Text {
        origin: at,
        text: value.into(),
        font_size: size,
        bold: true,
        align: TextAlign::Left,
        background,
    }
}

/// The mix of `crates/render/tests/editor.rs` `timing_doc`, scaled to the canvas: four in
/// five are arrows, rects, ellipses and text in a grid, the rest are highlighters, blurs,
/// magnifiers and measures along the bottom. Index 1 is a rect.
pub fn mixed_doc(base: RgbaImage, count: usize) -> (Document, Vec<AnnotationId>) {
    let (w, h) = (base.width() as f32, base.height() as f32);
    let s = w / 1920.0;
    let mut doc = Document::new(base);
    let effects = count / 5;
    let grid = count - effects;
    let cols = ((grid as f32 * 1.6).sqrt().ceil() as usize).max(1);
    let rows = grid.div_ceil(cols);
    let cell_w = w / cols as f32;
    let cell_h = h * 0.82 / rows as f32;
    let mut ids = Vec::with_capacity(count);
    for index in 0..grid {
        let x = (index % cols) as f32 * cell_w + cell_w * 0.12;
        let y = (index / cols) as f32 * cell_h + cell_h * 0.15 + 40.0 * s;
        let (cw, ch) = (cell_w * 0.6, cell_h * 0.55);
        let shape = match index % 4 {
            0 => Shape::Arrow {
                from: p(x, y + ch),
                to: p(x + cw, y),
                control: Some(p(x + cw * 0.7, y + ch * 1.2)),
                double_headed: true,
            },
            1 => Shape::Rect {
                rect: r(x, y, cw, ch),
                corner_radius: 18.0 * s,
            },
            2 => Shape::Ellipse {
                rect: r(x, y, cw, ch),
            },
            _ => text(
                p(x, y),
                "Review capture\nTeam access",
                (ch / 4.0).clamp(10.0, 25.0 * s),
                Some(Color::from_hex("#CAE5FF").expect("valid hex")),
            ),
        };
        ids.push(doc.add(
            shape,
            ink(Color::from_hex("#226CD7").expect("valid hex"), 4.0 * s),
        ));
    }
    let band = h * 0.88;
    let slot = w / effects.max(1) as f32;
    for index in 0..effects {
        let x = index as f32 * slot + slot * 0.1;
        let (shape, style) = match index % 4 {
            0 => (
                Shape::Highlighter {
                    points: vec![
                        p(x, band),
                        p(x + slot * 0.3, band + 2.0),
                        p(x + slot * 0.7, band - 5.0),
                    ],
                },
                ink(Color::YELLOW, 7.0 * s),
            ),
            1 => (
                Shape::Blur {
                    rect: r(x, band - 30.0 * s, slot * 0.6, 64.0 * s),
                    radius: 12.0 * s,
                },
                ink(Color::BLUE, 3.0 * s),
            ),
            2 => (
                Shape::Magnifier {
                    source: p(x + slot * 0.3, band - 250.0 * s),
                    center: p(x + slot * 0.3, band),
                    radius: (49.0 * s).min(slot * 0.4),
                    zoom: 2.0,
                },
                ink(Color::BLUE, 4.0 * s),
            ),
            _ => (
                Shape::Measure {
                    from: p(x, band),
                    to: p(x + slot * 0.7, band + 40.0 * s),
                },
                ink(Color::PURPLE, 3.0 * s),
            ),
        };
        ids.push(doc.add(shape, style));
    }
    (doc, ids)
}

/// The image fitted into `window` at its aspect ratio, as the editor view does
/// (`crates/app/src/editor/view.rs` `render_plan`).
pub fn fitted(doc: &Document, (ww, wh): (u32, u32)) -> Viewport {
    let source = doc.canvas_rect();
    let scale = (ww as f32 / source.width).min(wh as f32 / source.height);
    Viewport {
        source,
        width: (source.width * scale).round() as u32,
        height: (source.height * scale).round() as u32,
    }
}

/// Offsets for a drag that oscillates so it never leaves the canvas.
pub fn drag_step(i: usize) -> (f32, f32) {
    if (i / 100).is_multiple_of(2) {
        (1.5, 0.7)
    } else {
        (-1.5, -0.7)
    }
}

pub fn label((w, h): (u32, u32)) -> String {
    format!("{w}x{h}")
}
