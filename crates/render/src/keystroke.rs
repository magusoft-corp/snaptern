//! Keyboard shortcut label drawn at the bottom centre of a composed video frame.

use snaptern_core::video::KeystrokeStyle;
use snaptern_core::{Annotation, Color, Point, Shape, Style, TextAlign};

/// Seconds a label fades in and out.
const FADE_IN: f64 = 0.08;
const FADE_OUT: f64 = 0.25;

/// "Ctrl+Shift+K" → "Ctrl + Shift + K" (macOS: "⌃ ⇧ K" style symbols for modifiers).
pub fn display_label(keys: &str) -> String {
    let parts: Vec<&str> = keys.split('+').collect();
    if cfg!(target_os = "macos") {
        parts
            .iter()
            .map(|p| match *p {
                "Ctrl" => "⌃",
                "Alt" => "⌥",
                "Shift" => "⇧",
                "Cmd" | "Super" => "⌘",
                other => other,
            })
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        parts.join(" + ")
    }
}

/// Draws `keys` shown for `age` seconds onto `out` (`width × height` straight-alpha RGBA).
/// `raised` lifts the label above a caption shown at the bottom.
pub fn draw_keystroke(
    out: &mut [u8],
    width: u32,
    height: u32,
    keys: &str,
    age: f64,
    style: &KeystrokeStyle,
    raised: bool,
) {
    if width == 0 || height == 0 || age < 0.0 || age >= style.duration {
        return;
    }
    let fade = (age / FADE_IN)
        .min((style.duration - age) / FADE_OUT)
        .clamp(0.0, 1.0) as f32;
    let short = width.min(height) as f32;
    let font = (short * 0.05 * style.size.clamp(0.5, 2.0)).max(10.0);
    let bottom = short * if raised { 0.2 } else { 0.06 };
    draw_pill(out, width, height, &display_label(keys), font, bottom, fade);
}

/// Draws a caption line at the bottom of `out`.
pub fn draw_caption(
    out: &mut [u8],
    width: u32,
    height: u32,
    text: &str,
    style: &snaptern_core::video::CaptionStyle,
) {
    if width == 0 || height == 0 || text.is_empty() {
        return;
    }
    let short = width.min(height) as f32;
    let font = (short * 0.045 * style.size.clamp(0.5, 2.0)).max(10.0);
    draw_pill(out, width, height, text, font, short * 0.06, 1.0);
}

/// The rendered pill of `label` at `font` px, cropped to its drawn bounds. Rendering text
/// costs ~30 ms, so the last few pills are kept (a label stays on screen for many frames).
fn cached_pill(label: &str, font: f32) -> Option<std::rc::Rc<image::RgbaImage>> {
    use std::cell::RefCell;
    use std::rc::Rc;
    thread_local! {
        static PILLS: RefCell<Vec<(String, u32, Rc<image::RgbaImage>)>> =
            const { RefCell::new(Vec::new()) };
    }
    let key = font.to_bits();
    if let Some(hit) = PILLS.with_borrow(|p| {
        p.iter()
            .find(|(l, f, _)| l == label && *f == key)
            .map(|(_, _, img)| Rc::clone(img))
    }) {
        return Some(hit);
    }
    let pad = (font * 0.9).ceil();
    // Render on a roomy canvas, then crop the pill to its drawn bounds.
    let text_w = label.chars().count() as f32 * font * 0.75;
    let (cw, ch) = (
        (text_w + pad * 4.0).ceil() as u32,
        (font * 2.0 + pad * 2.0).ceil() as u32,
    );
    let text = Annotation::new(
        1,
        Shape::Text {
            origin: Point::new(pad, pad),
            text: label.to_string(),
            font_size: font,
            bold: true,
            align: TextAlign::Left,
            background: Some(Color::rgba(20, 20, 24, 215)),
        },
        Style {
            stroke: Color::WHITE,
            shadow: false,
            ..Style::default()
        },
    );
    let pill = crate::render_overlay(&[text], cw, ch, None);
    let (mut bx0, mut by0, mut bx1, mut by1) = (cw, ch, 0, 0);
    for (x, y, p) in pill.enumerate_pixels() {
        if p.0[3] > 0 {
            bx0 = bx0.min(x);
            by0 = by0.min(y);
            bx1 = bx1.max(x + 1);
            by1 = by1.max(y + 1);
        }
    }
    if bx1 <= bx0 || by1 <= by0 {
        return None;
    }
    let cropped =
        Rc::new(image::imageops::crop_imm(&pill, bx0, by0, bx1 - bx0, by1 - by0).to_image());
    PILLS.with_borrow_mut(|p| {
        if p.len() >= 8 {
            p.remove(0);
        }
        p.push((label.to_string(), key, Rc::clone(&cropped)));
    });
    Some(cropped)
}

/// `label` in white on a dark pill, centred, `bottom` pixels above the lower edge.
fn draw_pill(
    out: &mut [u8],
    width: u32,
    height: u32,
    label: &str,
    font: f32,
    bottom: f32,
    fade: f32,
) {
    let font = font.round().max(1.0);
    let Some(pill) = cached_pill(label, font) else {
        return;
    };
    let (pw, ph) = pill.dimensions();
    let (pw, ph) = (pw.min(width), ph.min(height));
    let x0 = (width - pw) / 2;
    let y0 = height.saturating_sub(ph + bottom as u32);
    for y in 0..ph {
        for x in 0..pw {
            let src = pill.get_pixel(x, y).0;
            let a = f32::from(src[3]) / 255.0 * fade;
            if a <= 0.0 {
                continue;
            }
            let i = (((y0 + y) * width + x0 + x) * 4) as usize;
            for c in 0..3 {
                out[i + c] =
                    (f32::from(out[i + c]) * (1.0 - a) + f32::from(src[c]) * a).round() as u8;
            }
            out[i + 3] =
                (f32::from(out[i + 3]) + (255.0 - f32::from(out[i + 3])) * a).round() as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_is_drawn_bottom_centre_and_fades() {
        let (w, h) = (640u32, 360u32);
        let style = KeystrokeStyle {
            enabled: true,
            ..Default::default()
        };
        let blank = vec![255u8; (w * h * 4) as usize];
        let mut out = blank.clone();
        draw_keystroke(&mut out, w, h, "Ctrl+S", 0.5, &style, false);
        let dark = |o: &[u8], x: u32, y: u32| o[((y * w + x) * 4) as usize] < 128;
        assert!(
            dark(&out, w / 2, h - 40) || dark(&out, w / 2 - 30, h - 40),
            "pill near the bottom"
        );
        assert!(!dark(&out, w / 2, 20), "top untouched");
        let mut gone = blank.clone();
        draw_keystroke(
            &mut gone,
            w,
            h,
            "Ctrl+S",
            style.duration + 0.1,
            &style,
            false,
        );
        assert_eq!(gone, blank);
    }

    #[test]
    fn labels_read_naturally() {
        if !cfg!(target_os = "macos") {
            assert_eq!(display_label("Ctrl+Shift+K"), "Ctrl + Shift + K");
        }
    }
}

#[cfg(test)]
mod timing {
    use super::*;

    #[test]
    #[ignore = "timing; run with --release --ignored --nocapture"]
    fn label_cost() {
        let (w, h) = (1200u32, 750u32);
        let mut out = vec![0u8; (w * h * 4) as usize];
        let style = KeystrokeStyle {
            enabled: true,
            ..Default::default()
        };
        crate::text::warm_up();
        for i in 0..5 {
            let t = std::time::Instant::now();
            draw_keystroke(&mut out, w, h, "Ctrl+S", 0.5, &style, false);
            eprintln!("frame {i}: {:?}", t.elapsed());
        }
    }
}
