//! Labels drawn over a composed video frame: the keyboard shortcut at the bottom centre,
//! captions at the bottom and step notes at the top.

use snaptern_core::video::{
    CaptionKind, CaptionStyle, KeystrokeStyle, NotePlacement, VideoProject,
};
use snaptern_core::{Annotation, Color, Point, Shape, Style, TextAlign};

/// Behind shortcuts, speech and sound captions.
const LABEL_BACKGROUND: Color = Color::rgba(20, 20, 24, 215);
/// Behind step notes (system blue), so they read as instructions rather than speech.
const NOTE_BACKGROUND: Color = Color::rgba(10, 132, 255, 235);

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
/// `raised` lifts the label above a one-line caption shown at the bottom.
pub fn draw_keystroke(
    out: &mut [u8],
    width: u32,
    height: u32,
    keys: &str,
    age: f64,
    style: &KeystrokeStyle,
    raised: bool,
) {
    let short = width.min(height) as f32;
    let bottom = short * if raised { 0.2 } else { 0.06 };
    draw_keystroke_at(out, width, height, keys, age, style, bottom);
}

/// Like [`draw_keystroke`], with the label's lower edge `bottom` pixels above the frame's
/// (e.g. just above the captions, see [`draw_captions`]).
pub fn draw_keystroke_at(
    out: &mut [u8],
    width: u32,
    height: u32,
    keys: &str,
    age: f64,
    style: &KeystrokeStyle,
    bottom: f32,
) {
    if width == 0 || height == 0 || age < 0.0 || age >= style.duration {
        return;
    }
    let fade = (age / FADE_IN)
        .min((style.duration - age) / FADE_OUT)
        .clamp(0.0, 1.0) as f32;
    let short = width.min(height) as f32;
    let font = (short * 0.05 * style.size.clamp(0.5, 2.0)).max(10.0);
    let pill = Pill {
        label: &display_label(keys),
        font,
        background: LABEL_BACKGROUND,
    };
    pill.draw(out, width, height, Anchor::Bottom(bottom), fade);
}

/// Draws a caption at the bottom of `out`; a line break in `text` starts a second line.
pub fn draw_caption(out: &mut [u8], width: u32, height: u32, text: &str, style: &CaptionStyle) {
    draw_captions(out, width, height, Some(text), None, style);
}

/// Draws the captions shown at one moment: `bottom` (speech or a sound description) and
/// `note` (a step note: a banner at the top, or above the bottom caption when
/// `style.notes` is [`NotePlacement::Bottom`]). Returns how far the bottom captions reach
/// up from the lower edge in pixels (0 when none), so a shortcut label can sit above them.
pub fn draw_captions(
    out: &mut [u8],
    width: u32,
    height: u32,
    bottom: Option<&str>,
    note: Option<&str>,
    style: &CaptionStyle,
) -> f32 {
    if width == 0 || height == 0 {
        return 0.0;
    }
    let short = width.min(height) as f32;
    let font = (short * 0.045 * style.size.clamp(0.5, 2.0)).max(10.0);
    let margin = short * 0.06;
    let mut reach = 0.0;
    let text = |t: Option<&str>| t.map(str::trim).filter(|t| !t.is_empty()).map(clean);
    if let Some(label) = text(bottom) {
        let pill = Pill {
            label: &label,
            font,
            background: LABEL_BACKGROUND,
        };
        reach = margin + pill.draw(out, width, height, Anchor::Bottom(margin), 1.0);
    }
    if let Some(label) = text(note) {
        let pill = Pill {
            label: &label,
            font,
            background: NOTE_BACKGROUND,
        };
        match style.notes {
            NotePlacement::Top => {
                pill.draw(out, width, height, Anchor::Top(margin), 1.0);
            }
            NotePlacement::Bottom => {
                let at = if reach > 0.0 {
                    reach + font * 0.4
                } else {
                    margin
                };
                reach = at + pill.draw(out, width, height, Anchor::Bottom(at), 1.0);
            }
        }
    }
    reach
}

/// Draws everything `project` shows as text at source time `t`: captions and step notes
/// (when captions are on) and the keyboard shortcut label, which sits above the captions
/// at the bottom.
pub fn draw_text_overlays(out: &mut [u8], width: u32, height: u32, project: &VideoProject, t: f64) {
    let v = project.captions_at(t);
    // A note alone at the bottom keeps its note colour.
    let (bottom, note) = match v.bottom {
        Some(c) if c.kind == CaptionKind::Note => (None, Some(c)),
        bottom => (bottom, v.top),
    };
    let reach = draw_captions(
        out,
        width,
        height,
        bottom.map(|c| c.text.as_str()),
        note.map(|c| c.text.as_str()),
        &project.caption_style,
    );
    if let Some((key, age)) = project.keystrokes.visible_at(&project.keys, t) {
        let short = width.min(height) as f32;
        let at = if reach > 0.0 {
            reach + short * 0.02
        } else {
            short * 0.06
        };
        draw_keystroke_at(out, width, height, &key.keys, age, &project.keystrokes, at);
    }
}

/// At most two lines, each trimmed.
fn clean(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(2)
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Clone, Copy)]
enum Anchor {
    /// Lower edge this many pixels above the frame's lower edge.
    Bottom(f32),
    /// Upper edge this many pixels below the frame's upper edge.
    Top(f32),
}

/// White bold text centred on a rounded `background`.
struct Pill<'a> {
    label: &'a str,
    font: f32,
    background: Color,
}

impl Pill<'_> {
    /// The rendered pill, cropped to its drawn bounds. Rendering text costs ~30 ms, so the
    /// last few pills are kept (a label stays on screen for many frames).
    fn image(&self, font: f32) -> Option<std::rc::Rc<image::RgbaImage>> {
        use std::cell::RefCell;
        use std::rc::Rc;
        type Key = (String, u32, [u8; 4]);
        thread_local! {
            static PILLS: RefCell<Vec<(Key, Rc<image::RgbaImage>)>> =
                const { RefCell::new(Vec::new()) };
        }
        let bg = self.background;
        let key: Key = (
            self.label.to_string(),
            font.to_bits(),
            [bg.r, bg.g, bg.b, bg.a],
        );
        if let Some(hit) =
            PILLS.with_borrow(|p| p.iter().find(|(k, _)| *k == key).map(|(_, i)| Rc::clone(i)))
        {
            return Some(hit);
        }
        let pad = (font * 0.9).ceil();
        let (tw, th) = crate::text::size(self.label, font, true);
        let (cw, ch) = (
            (tw + pad * 2.0).ceil().max(1.0) as u32,
            (th + pad * 2.0).ceil().max(1.0) as u32,
        );
        let text = Annotation::new(
            1,
            Shape::Text {
                origin: Point::new(pad, pad),
                text: self.label.to_string(),
                font_size: font,
                bold: true,
                align: TextAlign::Center,
                background: Some(bg),
            },
            Style {
                stroke: Color::WHITE,
                shadow: false,
                ..Style::default()
            },
        );
        thread_local! {
            static PAINTER: RefCell<crate::vector::Painter> = RefCell::default();
        }
        let pill =
            PAINTER.with_borrow_mut(|p| crate::render_overlay_with(p, &[text], cw, ch, None));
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
            p.push((key, Rc::clone(&cropped)));
        });
        Some(cropped)
    }

    /// Blends the pill, centred horizontally, at `anchor`. Returns its height in pixels.
    fn draw(&self, out: &mut [u8], width: u32, height: u32, anchor: Anchor, fade: f32) -> f32 {
        let font = self.font.round().max(1.0);
        let Some(pill) = self.image(font) else {
            return 0.0;
        };
        let (pw, ph) = pill.dimensions();
        let (pw, ph) = (pw.min(width), ph.min(height));
        let x0 = (width - pw) / 2;
        let y0 = match anchor {
            Anchor::Bottom(px) => height.saturating_sub(ph + px.max(0.0) as u32),
            Anchor::Top(px) => (px.max(0.0) as u32).min(height - ph),
        };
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
        ph as f32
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
    fn captions_stack_and_notes_sit_on_top() {
        let (w, h) = (640u32, 360u32);
        let blank = vec![255u8; (w * h * 4) as usize];
        let rows = |o: &[u8]| -> Vec<u32> {
            (0..h)
                .filter(|&y| (0..w).any(|x| o[((y * w + x) * 4) as usize] < 200))
                .collect()
        };
        let style = CaptionStyle::default();
        let mut one = blank.clone();
        let reach_one = draw_captions(&mut one, w, h, Some("One line"), None, &style);
        let mut two = blank.clone();
        let reach_two = draw_captions(
            &mut two,
            w,
            h,
            Some("First line\nsecond line"),
            None,
            &style,
        );
        assert!(reach_two > reach_one * 1.3, "{reach_one} {reach_two}");
        let (r1, r2) = (rows(&one), rows(&two));
        assert!(r2.len() > r1.len() * 3 / 2, "two lines are taller");
        assert!(*r1.first().unwrap() > h / 2 && *r2.first().unwrap() > h / 2);
        assert!((h as f32 - *r2.first().unwrap() as f32 - reach_two).abs() <= 2.0);

        let mut note = blank.clone();
        let reach = draw_captions(&mut note, w, h, None, Some("Click “Export”"), &style);
        assert_eq!(reach, 0.0, "a top note leaves the bottom free");
        let r = rows(&note);
        assert!(*r.last().unwrap() < h / 3, "note at the top: {r:?}");
        let blue = |o: &[u8]| {
            o.chunks(4)
                .any(|p| p[2] > 200 && p[0] < 80 && p[1] > 100 && p[1] < 160)
        };
        assert!(blue(&note), "notes use the accent colour");

        let bottom_notes = CaptionStyle {
            notes: NotePlacement::Bottom,
            ..style
        };
        let mut both = blank.clone();
        let stacked = draw_captions(&mut both, w, h, Some("Speech"), Some("Note"), &bottom_notes);
        let pill = reach_one - h as f32 * 0.06;
        assert!(
            stacked - reach_one > pill * 0.9,
            "the note sits above the speech: {reach_one} {stacked}"
        );
        assert!(rows(&both).iter().all(|&y| y > h / 2));
    }

    #[test]
    fn shortcuts_sit_above_captions_and_lone_notes_stay_blue() {
        use snaptern_core::video::{Caption, CaptionKind};
        let (w, h) = (640u32, 360u32);
        let blank = vec![255u8; (w * h * 4) as usize];
        let top_row = |o: &[u8]| {
            (0..h)
                .find(|&y| (0..w).any(|x| o[((y * w + x) * 4) as usize] < 200))
                .unwrap()
        };
        let mut p = VideoProject::new("a.mp4".into(), 10.0, w, h);
        p.keys = vec![snaptern_core::keys::KeyStroke {
            t: 1.0,
            keys: "Ctrl+S".into(),
        }];
        p.keystrokes.enabled = true;
        let mut alone = blank.clone();
        draw_text_overlays(&mut alone, w, h, &p, 1.5);
        p.caption_style.enabled = true;
        p.captions = vec![Caption::speech(0.0, 5.0, "First line\nsecond line")];
        let mut raised = blank.clone();
        draw_text_overlays(&mut raised, w, h, &p, 1.5);
        assert!(top_row(&raised) + 30 < top_row(&alone), "label moved up");

        p.keys.clear();
        p.caption_style.notes = NotePlacement::Bottom;
        p.captions = vec![Caption::new(0.0, 5.0, "Click Export", CaptionKind::Note)];
        let mut note = blank.clone();
        draw_text_overlays(&mut note, w, h, &p, 1.5);
        assert!(top_row(&note) > h / 2, "note at the bottom");
        assert!(
            note.chunks(4).any(|px| px[2] > 200 && px[0] < 80),
            "in the note colour"
        );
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
