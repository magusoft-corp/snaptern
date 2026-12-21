//! Default redaction for agents' screenshots: password fields are blurred before the image
//! is written, found by OCR as masked text (`••••••`) or as the short value next to a
//! "Password" label (a revealed password).

use image::RgbaImage;
use snaptern_core::Rect;
use snaptern_ml::TextLine;

const MASK_CHARS: &[char] = &[
    '•', '●', '∙', '·', '*', '⁕', '⦁', '◦', '○', '⚫', '⬤', '●', '•',
];

fn is_mask(text: &str) -> bool {
    let t: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let count = t.chars().count();
    if count < 4 {
        return false;
    }
    let masked = t.chars().filter(|c| MASK_CHARS.contains(c)).count();
    // OCR often reads bullets as dots or small letters: allow a little noise, and a long run
    // of dots on its own.
    masked * 10 >= count * 8 || (count >= 6 && t.chars().all(|c| c == '.' || c == '·'))
}

fn is_label(text: &str) -> bool {
    let t = text.trim().trim_end_matches([':', '*', ' ']).to_lowercase();
    [
        "password",
        "passwort",
        "passcode",
        "pin",
        "mot de passe",
        "contraseña",
        "senha",
        "hasło",
        "heslo",
        "parola",
        "wachtwoord",
        "lösenord",
        "current password",
        "new password",
        "confirm password",
        "repeat password",
        "api key",
        "secret",
        "token",
    ]
    .iter()
    .any(|l| t == *l || (t.starts_with(l) && t.len() <= l.len() + 12))
}

/// The value next to a label: on its right in the same row, or just below it.
fn value_of<'a>(label: &TextLine, lines: &'a [TextLine]) -> Option<&'a TextLine> {
    let l = label.bbox;
    let h = l.height.max(1.0);
    lines
        .iter()
        .filter(|v| !std::ptr::eq(*v, label) && !is_label(&v.text))
        .filter(|v| {
            let t = v.text.trim();
            !t.is_empty() && t.chars().count() <= 64 && !t.contains(char::is_whitespace)
        })
        .filter(|v| {
            let b = v.bbox;
            let same_row = (b.y + b.height / 2.0 - (l.y + l.height / 2.0)).abs() < h * 0.6
                && b.x >= l.x + l.width - h * 0.5
                && b.x - (l.x + l.width) < h * 12.0;
            let below = b.y >= l.y + l.height * 0.5
                && b.y - (l.y + l.height) < h * 2.5
                && b.x < l.x + l.width + h * 4.0
                && b.x + b.width > l.x - h * 4.0;
            same_row || below
        })
        .min_by(|a, b| {
            let d = |v: &TextLine| (v.bbox.x - l.x).abs() + (v.bbox.y - l.y).abs();
            d(a).total_cmp(&d(b))
        })
}

/// Boxes (image pixels) that hold passwords among OCR `lines`.
pub fn password_boxes(lines: &[TextLine]) -> Vec<Rect> {
    let mut out: Vec<Rect> = lines
        .iter()
        .filter(|l| is_mask(&l.text))
        .map(|l| l.bbox)
        .collect();
    for label in lines.iter().filter(|l| is_label(&l.text)) {
        match value_of(label, lines) {
            Some(v) if !out.contains(&v.bbox) => out.push(v.bbox),
            Some(_) => {}
            // Small bullets are often not read at all: hide the field area beside the label.
            None => out.push(field_right_of(label, lines)),
        }
    }
    out
}

/// Where an input field next to `label` would be: on its right in the same row, up to the
/// next text in that row (at most ten label heights wide).
fn field_right_of(label: &TextLine, lines: &[TextLine]) -> Rect {
    let l = label.bbox;
    let h = l.height.max(1.0);
    let start = l.x + l.width + h * 0.2;
    let end = lines
        .iter()
        .filter(|v| !std::ptr::eq(*v, label))
        .filter(|v| (v.bbox.y + v.bbox.height / 2.0 - (l.y + l.height / 2.0)).abs() < h * 0.6)
        .map(|v| v.bbox.x)
        .filter(|&x| x > start)
        .fold(start + h * 10.0, f32::min);
    Rect::new(
        start,
        l.y - h * 0.3,
        (end - start - h * 0.2).max(h),
        h * 1.6,
    )
}

/// Blurs `rect` (grown a little) beyond recognition.
pub fn blur_rect(image: &mut RgbaImage, rect: Rect) {
    let pad = (rect.height * 0.25).max(3.0);
    let x0 = (rect.x - pad).floor().max(0.0) as u32;
    let y0 = (rect.y - pad).floor().max(0.0) as u32;
    let x1 = ((rect.x + rect.width + pad).ceil().max(0.0) as u32).min(image.width());
    let y1 = ((rect.y + rect.height + pad).ceil().max(0.0) as u32).min(image.height());
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (w, h) = (x1 - x0, y1 - y0);
    // Pixelate to a few blocks, then blur, so nothing of the text survives.
    let block = (h / 3).max(4);
    let small = image::imageops::resize(
        &image::imageops::crop_imm(image, x0, y0, w, h).to_image(),
        (w / block).max(1),
        (h / block).max(1),
        image::imageops::FilterType::Triangle,
    );
    let big = image::imageops::resize(&small, w, h, image::imageops::FilterType::Triangle);
    let soft = image::imageops::blur(&big, (h as f32 / 4.0).max(2.0));
    image::imageops::replace(image, &soft, x0 as i64, y0 as i64);
}

/// Blurs every password field found by OCR; returns how many. Without OCR models nothing
/// happens and `Err` says why.
pub fn redact_passwords(image: &mut RgbaImage) -> anyhow::Result<usize> {
    if !crate::image_ops::ocr_ready() {
        anyhow::bail!("OCR is not installed, so password fields could not be found");
    }
    let lines = snaptern_ml::recognize_text(image)?;
    let boxes = password_boxes(&lines);
    for b in &boxes {
        blur_rect(image, *b);
    }
    Ok(boxes.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x: f32, y: f32, w: f32) -> TextLine {
        TextLine {
            text: text.into(),
            bbox: Rect::new(x, y, w, 20.0),
            confidence: 0.9,
        }
    }

    #[test]
    fn finds_masked_and_revealed_passwords() {
        let lines = vec![
            line("Email", 10.0, 10.0, 60.0),
            line("ann@example.com", 100.0, 10.0, 160.0),
            line("Password", 10.0, 50.0, 90.0),
            line("hunter2!", 120.0, 50.0, 80.0),
            line("••••••••", 120.0, 90.0, 80.0),
            line("Sign in to continue", 10.0, 140.0, 200.0),
        ];
        let boxes = password_boxes(&lines);
        assert!(boxes.contains(&lines[3].bbox));
        assert!(boxes.contains(&lines[4].bbox));
        assert!(!boxes.contains(&lines[1].bbox));
        assert!(!boxes.contains(&lines[5].bbox));
        assert!(is_mask("* * * * * *"));
        assert!(!is_mask("Hello"));
        assert!(!is_mask("•••"));
    }

    #[test]
    fn unread_bullets_beside_a_label_are_hidden() {
        let lines = vec![
            line("Password", 10.0, 50.0, 90.0),
            line("Forgot?", 400.0, 50.0, 60.0),
        ];
        let boxes = password_boxes(&lines);
        assert_eq!(boxes.len(), 1);
        let b = boxes[0];
        assert!(
            b.x > 100.0 && b.x < 110.0 && b.x + b.width <= 400.0,
            "{b:?}"
        );
        assert!(b.y < 50.0 && b.y + b.height > 70.0, "{b:?}");
    }

    #[test]
    fn blur_changes_only_the_box() {
        let mut img = RgbaImage::from_fn(100, 60, |x, _| {
            if x % 2 == 0 {
                image::Rgba([0, 0, 0, 255])
            } else {
                image::Rgba([255, 255, 255, 255])
            }
        });
        let before = img.clone();
        blur_rect(&mut img, Rect::new(40.0, 20.0, 20.0, 10.0));
        assert_eq!(img.get_pixel(5, 5), before.get_pixel(5, 5));
        let p = img.get_pixel(50, 25).0[0];
        assert!(p > 40 && p < 215, "{p}");
    }
}
