//! Toolbar tooltips: titles, shortcuts, one-sentence descriptions and the short looping
//! previews shown after a long hover. Previews are rendered with `snaptern-render` on a
//! small synthetic screenshot, so they always match how the tools really draw.

use super::model::{Tool, default_style};
use image::RgbaImage;
use snaptern_core::{Color, Document, Point, Rect, Shape, Style, TextAlign};
use snaptern_render::{CanvasRenderer, Viewport};

/// Preview size in physical pixels (shown at 200 × 120 logical px on a 2× display).
pub const PREVIEW_W: u32 = 400;
pub const PREVIEW_H: u32 = 240;
/// Frames that animate, then frames that hold the finished result before looping.
const MOVING: usize = 20;
const HOLD: usize = 8;
pub const FRAME_MS: u64 = 70;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Preview {
    Tool(Tool),
    Undo,
    Redo,
    CopyText,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TipInfo {
    pub title: &'static str,
    pub shortcut: String,
    pub description: &'static str,
    pub preview: Option<Preview>,
}

/// Names one key the platform way: `"shift"` is `⇧` on macOS and `Shift` elsewhere,
/// `"backspace"` is `⌫` / `Backspace`, `"return"` is `↩` / `Enter`. Other keys are
/// upper-cased (`"z"` → `Z`).
pub fn key(name: &str) -> String {
    let mac = cfg!(target_os = "macos");
    let named = match name {
        "cmd" => Some(if mac { "⌘" } else { "Ctrl" }),
        "shift" => Some(if mac { "⇧" } else { "Shift" }),
        "alt" => Some(if mac { "⌥" } else { "Alt" }),
        "backspace" => Some(if mac { "⌫" } else { "Backspace" }),
        "delete" => Some(if mac { "⌦" } else { "Delete" }),
        "return" => Some(if mac { "↩" } else { "Enter" }),
        "escape" => Some(if mac { "⎋" } else { "Esc" }),
        "left" => Some("←"),
        "right" => Some("→"),
        _ => None,
    };
    named.map_or_else(|| name.to_uppercase(), str::to_string)
}

/// Formats a shortcut like `"cmd+shift+z"` the platform way (`⇧⌘Z` or `Ctrl+Shift+Z`).
/// This is the one place that turns shortcuts into text for tooltips and hints.
pub fn shortcut(spec: &str) -> String {
    let parts: Vec<&str> = spec.split('+').collect();
    let (mods, last) = parts.split_at(parts.len().saturating_sub(1));
    let last = key(last.first().copied().unwrap_or(""));
    let has = |m: &str| mods.contains(&m);
    // macOS order is ⌥⇧⌘ glued together; elsewhere Ctrl+Shift+Alt joined with "+".
    let order: &[&str] = if cfg!(target_os = "macos") {
        &["alt", "shift", "cmd"]
    } else {
        &["cmd", "shift", "alt"]
    };
    let mut out: Vec<String> = order.iter().filter(|m| has(m)).map(|m| key(m)).collect();
    out.push(last);
    out.join(if cfg!(target_os = "macos") { "" } else { "+" })
}

fn tool_description(tool: Tool) -> &'static str {
    match tool {
        Tool::Select => {
            "Select, move and resize annotations. Drag across text in the image to select it, double-click a line to edit it."
        }
        Tool::Arrow => {
            "Point at something with an arrow. Hold Shift to snap to 45°, drag the middle handle to curve it."
        }
        Tool::Line => "Draw a straight line. Hold Shift to snap to 45°.",
        Tool::Rect => "Outline an area with a rectangle. Hold Shift for a square.",
        Tool::Ellipse => "Circle something with an ellipse. Hold Shift for a perfect circle.",
        Tool::Pen => {
            "Draw freehand. Hold still at the end of a stroke and it snaps into a clean line, rectangle or ellipse."
        }
        Tool::Highlighter => "Mark text with a translucent marker, like on paper.",
        Tool::Text => "Click anywhere to type a label. Double-click existing text to edit it.",
        Tool::Counter => {
            "Click to drop numbered steps (1, 2, 3…) for walkthroughs and bug reports."
        }
        Tool::Blur => "Drag over private details to blur them before you share.",
        Tool::Pixelate => "Drag over an area to hide it behind large pixels.",
        Tool::Redact => "Cover content with a solid box that can't be recovered by sharpening.",
        Tool::Spotlight => "Keep one area bright and dim everything else to draw the eye.",
        Tool::Magnifier => "Press on a small detail and drag to place an enlarged loupe of it.",
        Tool::Ruler => "Measure distances in pixels or points, with the angle and Δx · Δy.",
        Tool::Crop => "Trim the image. Drag the handles, then press Return to apply.",
        Tool::ColorPicker => {
            "Click to copy a pixel's color as HEX. Drag over an area for its average color and a contrast check."
        }
    }
}

/// Tooltip for a toolbar key: `tool:<index>` or an editor action name.
pub fn info(key: &str) -> Option<TipInfo> {
    if let Some(i) = key.strip_prefix("tool:") {
        let tool = Tool::from_index(i.parse().ok()?);
        return Some(TipInfo {
            title: tool.name(),
            shortcut: tool.shortcut().to_ascii_uppercase().to_string(),
            description: tool_description(tool),
            preview: Some(Preview::Tool(tool)),
        });
    }
    let (title, keys, description, preview) = match key {
        "undo" => (
            "Undo",
            "cmd+z",
            "Take back the last change.",
            Some(Preview::Undo),
        ),
        "redo" => (
            "Redo",
            "cmd+shift+z",
            "Bring back the change you just undid.",
            Some(Preview::Redo),
        ),
        "ocr" => (
            "Copy Text",
            "cmd+shift+t",
            "Recognize all text in the image, fully offline, then copy it, search it or redact sensitive details.",
            Some(Preview::CopyText),
        ),
        "pin" => (
            "Pin to Screen",
            "cmd+shift+p",
            "Float this image above all windows while you work.",
            None,
        ),
        "share-nearby" => (
            "Share Nearby",
            "",
            "Send the image to a phone or computer nearby with Quick Share, or with AirDrop on a Mac.",
            None,
        ),
        "copy" => (
            "Copy",
            "cmd+c",
            "Copy the image with its annotations to the clipboard.",
            None,
        ),
        "save" => (
            "Save",
            "cmd+s",
            "Save over the open file. A new capture is saved once to your screenshots folder, then updated there.",
            None,
        ),
        "more" => (
            "More",
            "",
            "Save a project, export a copy in another format, insert an image, rotate or remove the background.",
            None,
        ),
        "toggle-inspector" => (
            "Inspector",
            "cmd+alt+i",
            "Show or hide the panel with colors, line styles, crop and backdrop settings.",
            None,
        ),
        "zoom-in" => (
            "Zoom In",
            "cmd+=",
            "Look closer. Pinching or scrolling with the shortcut key held also zooms.",
            None,
        ),
        "zoom-out" => ("Zoom Out", "cmd+-", "See more of the image.", None),
        "zoom-fit" => (
            "Zoom to Fit",
            "cmd+9",
            "Fit the whole image into the window.",
            None,
        ),
        "prev-image" => (
            "Previous Image",
            "left",
            "Show the previous image in this folder.",
            None,
        ),
        "next-image" => (
            "Next Image",
            "right",
            "Show the next image in this folder.",
            None,
        ),
        _ => return None,
    };
    let shortcut = if keys.is_empty() {
        String::new()
    } else {
        shortcut(keys)
    };
    Some(TipInfo {
        title,
        shortcut,
        description,
        preview,
    })
}

// ----- previews --------------------------------------------------------------------------

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: Point, b: Point, t: f32) -> Point {
    Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}

/// The synthetic screenshot previews draw on: a window with a title bar and text lines.
pub fn scene() -> RgbaImage {
    let mut img = crate::shots::demo_image(PREVIEW_W, PREVIEW_H);
    // A colorful thumbnail inside the fake window, to make blur/pixelate visible.
    for y in 96..170u32 {
        for x in 244..322u32 {
            let t = (x - 244) as f32 / 78.0;
            let u = (y - 96) as f32 / 74.0;
            let c = [
                (255.0 * (1.0 - t * 0.6)) as u8,
                (120.0 + 100.0 * u) as u8,
                (60.0 + 180.0 * t) as u8,
                255,
            ];
            img.put_pixel(x, y, image::Rgba(c));
        }
    }
    img
}

/// Text line bars of [`scene`] (canvas space).
fn text_line(i: u32) -> Rect {
    let len = 300 * (55 + (i * 37) % 40) / 100;
    let len = (len as f32).min(300.0 - 64.0).min(150.0);
    Rect::new(82.0, 82.0 + i as f32 * 28.0, len, 10.0)
}

fn style(tool: Tool) -> Style {
    let mut s = default_style(tool);
    if matches!(
        tool,
        Tool::Arrow | Tool::Line | Tool::Rect | Tool::Ellipse | Tool::Pen
    ) {
        s.width = s.width.max(4.0);
    }
    s
}

fn wobbly_circle(c: Point, r: f32, upto: f32) -> Vec<Point> {
    let n = (64.0 * upto).max(2.0) as usize;
    (0..=n)
        .map(|i| {
            let a = i as f32 / 64.0 * std::f32::consts::TAU * 1.04 - 1.9;
            let wob = 1.0 + 0.07 * (a * 3.0).sin() + 0.03 * (a * 7.0).cos();
            Point::new(c.x + a.cos() * r * 1.35 * wob, c.y + a.sin() * r * wob)
        })
        .collect()
}

/// Annotations of one preview frame at progress `t` (0..=1), plus the one to select.
fn frame_doc(preview: Preview, t: f32, doc: &mut Document) -> Option<u64> {
    let e = ease(t);
    let mut selected = None;
    match preview {
        Preview::Tool(tool) => match tool {
            Tool::Select => {
                let r = Rect::new(96.0 + 70.0 * e, 70.0 + 26.0 * e, 110.0, 62.0);
                let id = doc.add(
                    Shape::Rect {
                        rect: r,
                        corner_radius: super::rect_corner_radius(style(Tool::Rect).width),
                    },
                    style(Tool::Rect),
                );
                selected = Some(id);
            }
            Tool::Arrow => {
                let from = Point::new(330.0, 210.0);
                let to = Point::new(180.0, 110.0);
                doc.add(
                    Shape::Arrow {
                        from,
                        to: lerp(from, to, e.max(0.08)),
                        control: None,
                        double_headed: false,
                    },
                    style(Tool::Arrow),
                );
            }
            Tool::Line => {
                let from = Point::new(78.0, 196.0);
                doc.add(
                    Shape::Line {
                        from,
                        to: lerp(from, Point::new(322.0, 196.0), e.max(0.04)),
                    },
                    style(Tool::Line),
                );
            }
            Tool::Rect
            | Tool::Ellipse
            | Tool::Spotlight
            | Tool::Blur
            | Tool::Pixelate
            | Tool::Redact => {
                let target = match tool {
                    Tool::Rect | Tool::Ellipse => Rect::new(70.0, 68.0, 190.0, 70.0),
                    Tool::Spotlight => Rect::new(236.0, 88.0, 94.0, 90.0),
                    Tool::Blur | Tool::Pixelate => Rect::new(74.0, 74.0, 256.0, 100.0),
                    _ => text_line(1).union(&text_line(2)).inflate(6.0),
                };
                let rect = Rect::new(
                    target.x,
                    target.y,
                    (target.width * e).max(2.0),
                    (target.height * e.max(0.3)).max(2.0),
                );
                let shape = match tool {
                    Tool::Rect => Shape::Rect {
                        rect,
                        corner_radius: super::rect_corner_radius(style(Tool::Rect).width),
                    },
                    Tool::Ellipse => Shape::Ellipse { rect },
                    Tool::Spotlight => Shape::Spotlight { rect, dim: 0.6 },
                    Tool::Blur => Shape::Blur { rect, radius: 7.0 },
                    Tool::Pixelate => Shape::Pixelate { rect, block: 10.0 },
                    _ => Shape::Redact { rect },
                };
                doc.add(shape, style(tool));
            }
            Tool::Pen => {
                let c = Point::new(200.0, 124.0);
                if t < 0.72 {
                    doc.add(
                        Shape::Freehand {
                            points: wobbly_circle(c, 52.0, ease(t / 0.72)),
                        },
                        style(Tool::Pen),
                    );
                } else {
                    let shape =
                        snaptern_core::annotation::recognize_shape(&wobbly_circle(c, 52.0, 1.0))
                            .unwrap_or(Shape::Ellipse {
                                rect: Rect::new(c.x - 70.0, c.y - 52.0, 140.0, 104.0),
                            });
                    doc.add(shape, style(Tool::Pen));
                }
            }
            Tool::Highlighter => {
                let r = text_line(1);
                let n = (24.0 * e) as usize + 1;
                let points = (0..=n)
                    .map(|i| {
                        Point::new(r.x + 4.0 + (r.width - 8.0) * i as f32 / 24.0, r.center().y)
                    })
                    .collect();
                let s = Style {
                    width: 8.0,
                    ..style(Tool::Highlighter)
                };
                doc.add(Shape::Highlighter { points }, s);
            }
            Tool::Text => {
                let full = "Looks great!";
                let n = ((full.chars().count() as f32) * ease(t / 0.85)).round() as usize;
                let text: String = full.chars().take(n.max(1)).collect();
                let s = Style {
                    stroke: Color::RED,
                    ..style(Tool::Text)
                };
                doc.add(
                    Shape::Text {
                        origin: Point::new(96.0, 150.0),
                        text,
                        font_size: 30.0,
                        bold: true,
                        align: TextAlign::Left,
                        background: Some(Color::WHITE),
                    },
                    s,
                );
            }
            Tool::Counter => {
                for (i, (x, y)) in [(72.0, 87.0), (72.0, 115.0), (72.0, 143.0)]
                    .iter()
                    .enumerate()
                {
                    let appear = i as f32 * 0.3;
                    if t >= appear {
                        let pop = ((t - appear) / 0.12).min(1.0);
                        let radius = 11.0 * (0.6 + 0.4 * pop) + 2.0 * (1.0 - pop) * pop * 4.0;
                        doc.add(
                            Shape::Counter {
                                center: Point::new(*x, *y),
                                number: 0,
                                radius,
                            },
                            style(Tool::Counter),
                        );
                    }
                }
            }
            Tool::Magnifier => {
                let source = lerp(Point::new(66.0, 44.0), Point::new(110.0, 44.0), e);
                doc.add(
                    Shape::Magnifier {
                        source,
                        center: Point::new(150.0 + 40.0 * e, 130.0),
                        radius: 46.0,
                        zoom: 3.0,
                    },
                    style(Tool::Magnifier),
                );
            }
            Tool::Ruler => {
                let from = Point::new(82.0, 196.0);
                doc.add(
                    Shape::Measure {
                        from,
                        to: lerp(from, Point::new(318.0, 196.0), e.max(0.05)),
                    },
                    style(Tool::Ruler),
                );
            }
            Tool::ColorPicker => {
                let source = lerp(Point::new(66.0, 44.0), Point::new(106.0, 44.0), e);
                doc.add(
                    Shape::Magnifier {
                        source,
                        center: Point::new(source.x + 56.0, 110.0),
                        radius: 34.0,
                        zoom: 6.0,
                    },
                    Style {
                        stroke: Color::WHITE,
                        width: 3.0,
                        ..default_style(Tool::Magnifier)
                    },
                );
                if let Some(c) = sample(doc, source) {
                    doc.add(
                        Shape::Text {
                            origin: Point::new(source.x + 26.0, 152.0),
                            text: c.to_hex(),
                            font_size: 15.0,
                            bold: true,
                            align: TextAlign::Left,
                            background: Some(c),
                        },
                        Style {
                            stroke: if c.relative_luminance() > 0.5 {
                                Color::BLACK
                            } else {
                                Color::WHITE
                            },
                            shadow: true,
                            ..default_style(Tool::Text)
                        },
                    );
                }
            }
            Tool::Crop => {}
        },
        Preview::Undo | Preview::Redo => {
            let fade = if preview == Preview::Undo {
                1.0 - ease((t - 0.35) / 0.4)
            } else {
                ease((t - 0.35) / 0.4)
            };
            if fade > 0.02 {
                doc.add(
                    Shape::Arrow {
                        from: Point::new(330.0, 210.0),
                        to: Point::new(180.0, 110.0),
                        control: None,
                        double_headed: false,
                    },
                    Style {
                        opacity: fade,
                        ..style(Tool::Arrow)
                    },
                );
            }
        }
        Preview::CopyText => {
            let accent = Color::BLUE.with_alpha(80);
            let total = 3.0;
            for i in 0..3u32 {
                let p = (e * total - i as f32).clamp(0.0, 1.0);
                if p <= 0.0 {
                    continue;
                }
                let r = text_line(i).inflate(3.0);
                doc.add(
                    Shape::Redact {
                        rect: Rect::new(r.x, r.y, r.width * p, r.height),
                    },
                    Style {
                        stroke: accent,
                        fill: Some(accent),
                        shadow: false,
                        ..Style::default()
                    },
                );
            }
        }
    }
    selected
}

fn sample(doc: &Document, p: Point) -> Option<Color> {
    let (x, y) = (p.x as u32, p.y as u32);
    (x < doc.base.width() && y < doc.base.height()).then(|| {
        let c = doc.base.get_pixel(x, y).0;
        Color::rgb(c[0], c[1], c[2])
    })
}

/// Crop preview: dim outside a shrinking crop box with white frame and corner grips.
fn draw_crop(img: &mut RgbaImage, t: f32) {
    let e = ease(t);
    let r = Rect::new(
        20.0 + 40.0 * e,
        14.0 + 22.0 * e,
        360.0 - 110.0 * e,
        212.0 - 70.0 * e,
    );
    let (x0, y0, x1, y1) = (r.x as i32, r.y as i32, r.right() as i32, r.bottom() as i32);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (x, y) = (x as i32, y as i32);
        let inside = x >= x0 && x < x1 && y >= y0 && y < y1;
        if !inside {
            for c in &mut p.0[..3] {
                *c = (*c as f32 * 0.45) as u8;
            }
        }
        let on_frame = (x >= x0 - 1 && x <= x1 && y >= y0 - 1 && y <= y1)
            && (x <= x0 || x >= x1 - 1 || y <= y0 || y >= y1 - 1);
        let grip = 22;
        let near_corner_x = x - x0 < grip || x1 - x < grip;
        let near_corner_y = y - y0 < grip || y1 - y < grip;
        let thick = (x >= x0 - 4 && x <= x1 + 3 && y >= y0 - 4 && y <= y1 + 3)
            && ((x < x0 + 1 || x > x1 - 2) && near_corner_y
                || (y < y0 + 1 || y > y1 - 2) && near_corner_x);
        if on_frame || thick {
            *p = image::Rgba([255, 255, 255, 255]);
        }
    }
}

/// Renders the looping frames of a preview (`MOVING` animated + `HOLD` final).
pub fn frames(preview: Preview) -> Vec<RgbaImage> {
    let base = scene();
    let mut renderer = CanvasRenderer::new();
    let mut out = Vec::with_capacity(MOVING + HOLD);
    for i in 0..MOVING {
        let t = i as f32 / (MOVING - 1) as f32;
        let mut doc = Document::new(base.clone());
        let selected = frame_doc(preview, t, &mut doc);
        let viewport = Viewport {
            source: doc.canvas_rect(),
            width: PREVIEW_W,
            height: PREVIEW_H,
        };
        let mut img = renderer.render(&doc, viewport, selected, None);
        if preview == Preview::Tool(Tool::Crop) {
            draw_crop(&mut img, t);
        }
        out.push(img);
    }
    if let Some(last) = out.last().cloned() {
        out.extend(std::iter::repeat_n(last, HOLD));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_toolbar_item_has_a_tip() {
        for i in 0..Tool::ALL.len() {
            let tip = info(&format!("tool:{i}")).unwrap();
            assert!(!tip.description.is_empty());
            assert_eq!(tip.shortcut.chars().count(), 1);
            assert!(tip.preview.is_some());
        }
        for key in [
            "undo",
            "redo",
            "ocr",
            "pin",
            "copy",
            "save",
            "more",
            "toggle-inspector",
            "zoom-in",
            "zoom-out",
            "zoom-fit",
            "prev-image",
            "next-image",
        ] {
            assert!(info(key).is_some(), "{key}");
        }
        assert!(info("nope").is_none());
    }

    #[test]
    fn shortcuts_follow_the_platform() {
        let s = shortcut("cmd+shift+z");
        if cfg!(target_os = "macos") {
            assert_eq!(s, "⇧⌘Z");
            assert_eq!(shortcut("cmd+return"), "⌘↩");
            assert_eq!(shortcut("cmd+alt+i"), "⌥⌘I");
        } else {
            assert_eq!(s, "Ctrl+Shift+Z");
            assert_eq!(shortcut("cmd+return"), "Ctrl+Enter");
            assert_eq!(shortcut("cmd+alt+i"), "Ctrl+Alt+I");
            assert_eq!(key("backspace"), "Backspace");
            assert_eq!(key("shift"), "Shift");
        }
        assert_eq!(shortcut("left"), "←");
        assert_eq!(shortcut("v"), "V");
    }

    #[test]
    fn tooltips_carry_no_foreign_key_glyphs() {
        if cfg!(target_os = "macos") {
            return;
        }
        for key in [
            "undo",
            "redo",
            "zoom-in",
            "zoom-out",
            "zoom-fit",
            "toggle-inspector",
        ] {
            let tip = info(key).unwrap();
            assert!(tip.shortcut.starts_with("Ctrl+"), "{key}: {}", tip.shortcut);
        }
    }

    /// `SNAPTERN_TIP_SHEET=/tmp/tips.png cargo test -p snaptern tip_contact_sheet -- --ignored`
    /// writes the middle and last frame of every preview side by side, to look at them.
    #[test]
    #[ignore]
    fn tip_contact_sheet() {
        let Ok(out) = std::env::var("SNAPTERN_TIP_SHEET") else {
            return;
        };
        let mut previews: Vec<Preview> = Tool::ALL.iter().map(|t| Preview::Tool(*t)).collect();
        previews.extend([Preview::Undo, Preview::Redo, Preview::CopyText]);
        let mut sheet = RgbaImage::new(PREVIEW_W * 2, PREVIEW_H * previews.len() as u32);
        for (row, p) in previews.iter().enumerate() {
            let f = frames(*p);
            let y = row as i64 * PREVIEW_H as i64;
            image::imageops::overlay(&mut sheet, &f[MOVING / 2], 0, y);
            image::imageops::overlay(&mut sheet, &f[MOVING - 1], PREVIEW_W as i64, y);
        }
        sheet.save(out).unwrap();
    }

    #[test]
    fn previews_animate() {
        for preview in [
            Preview::Tool(Tool::Arrow),
            Preview::Tool(Tool::Crop),
            Preview::Tool(Tool::Pen),
            Preview::Undo,
            Preview::CopyText,
        ] {
            let f = frames(preview);
            assert_eq!(f.len(), MOVING + HOLD);
            assert_eq!(f[0].dimensions(), (PREVIEW_W, PREVIEW_H));
            assert_ne!(f[0], f[MOVING - 1], "{preview:?} does not change");
        }
    }
}
