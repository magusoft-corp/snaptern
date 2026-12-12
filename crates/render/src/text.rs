use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontWeight, Layout, LayoutContext,
    PositionedLayoutItem, StyleProperty,
};
use snaptern_core::{Point, Rect, TextAlign};
use vello_cpu::{Glyph, RenderContext, Resources, kurbo::Affine, peniko::Blob};

struct CachedLayout {
    text: String,
    size: f32,
    bold: bool,
    align: TextAlign,
    layout: Rc<Layout<()>>,
}

struct Shaper {
    fonts: FontContext,
    context: LayoutContext<()>,
    layouts: VecDeque<CachedLayout>,
}

impl Shaper {
    fn new() -> Self {
        let mut fonts = FontContext::new();
        for font in [
            include_bytes!("../fonts/Inter-Regular.ttf").as_slice(),
            include_bytes!("../fonts/Inter-Bold.ttf").as_slice(),
        ] {
            fonts
                .collection
                .register_fonts(Blob::new(std::sync::Arc::new(font)), None);
        }
        Self {
            fonts,
            context: LayoutContext::new(),
            layouts: VecDeque::new(),
        }
    }

    fn layout(&mut self, text: &str, size: f32, bold: bool, align: TextAlign) -> Rc<Layout<()>> {
        if let Some(index) = self.layouts.iter().position(|entry| {
            entry.size == size && entry.bold == bold && entry.align == align && entry.text == text
        }) {
            let entry = self.layouts.remove(index).unwrap();
            let layout = Rc::clone(&entry.layout);
            self.layouts.push_front(entry);
            return layout;
        }

        let mut builder = self
            .context
            .ranged_builder(&mut self.fonts, text, 1.0, true);
        builder.push_default(StyleProperty::FontFamily(FontFamily::from(
            "Inter, sans-serif",
        )));
        builder.push_default(StyleProperty::FontSize(size));
        builder.push_default(StyleProperty::FontWeight(if bold {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        }));
        let mut layout = builder.build(text);
        layout.set_alignment(
            match align {
                TextAlign::Left => Alignment::Left,
                TextAlign::Center => Alignment::Center,
                TextAlign::Right => Alignment::Right,
            },
            AlignmentOptions::default(),
        );
        layout.break_all_lines(None);
        let layout = Rc::new(layout);
        // The editor repeats short labels and counters as the canvas changes.
        // Keep memory bounded when a document contains long pieces of text.
        if text.len() <= 4096 {
            const CACHE_SIZE: usize = 32;
            if self.layouts.len() == CACHE_SIZE {
                self.layouts.pop_back();
            }
            self.layouts.push_front(CachedLayout {
                text: text.to_owned(),
                size,
                bold,
                align,
                layout: Rc::clone(&layout),
            });
        }
        layout
    }
}

thread_local! {
    static SHAPER: RefCell<Shaper> = RefCell::new(Shaper::new());
}

pub(crate) fn layout(text: &str, size: f32, bold: bool, align: TextAlign) -> Rc<Layout<()>> {
    SHAPER.with_borrow_mut(|shaper| shaper.layout(text, size, bold, align))
}

pub(crate) fn warm_up() {
    layout("Snaptern 0123456789", 16.0, false, TextAlign::Left);
    layout("Snaptern 0123456789", 16.0, true, TextAlign::Left);
}

pub(crate) fn size(text: &str, font_size: f32, bold: bool) -> (f32, f32) {
    if font_size <= 0.0 || !font_size.is_finite() {
        return (0.0, 0.0);
    }
    let layout = layout(text, font_size, bold, TextAlign::Left);
    (layout.width(), layout.height())
}

pub(crate) fn pill_rect(origin: Point, layout: &Layout<()>, font_size: f32) -> Rect {
    let (px, py) = (font_size * 0.42, font_size * 0.16);
    Rect::new(
        origin.x - px,
        origin.y - py,
        layout.width() + 2.0 * px,
        layout.height() + 2.0 * py,
    )
}

pub(crate) fn draw(
    ctx: &mut RenderContext,
    resources: &mut Resources,
    layout: &Layout<()>,
    origin: Point,
    sketch: Option<u64>,
) {
    for (index, line) in layout.lines().enumerate() {
        let tilt = sketch.map_or(0.0, |id| {
            let jitter = super::vector::noise(id.wrapping_add(index as u64));
            f64::from(jitter) * 0.08
        });
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyphs) = item else {
                continue;
            };
            let run = glyphs.run();
            let skew = run
                .synthesis()
                .skew()
                .map_or(tilt, |degrees| f64::from(degrees.to_radians().tan()) + tilt);
            let coords: Vec<_> = run
                .normalized_coords()
                .iter()
                .map(|coord| coord.to_bits())
                .collect();
            // Draw directly to avoid a 64 MiB atlas page per painter. Preserve
            // the atlas's four horizontal subpixel positions in device space.
            let [sx, b, c, sy, tx, _] = ctx.transform().as_coeffs();
            let position = |x: f32| {
                if skew != 0.0 || b != 0.0 || c != 0.0 || sx != sy || sx <= 0.0 {
                    return x;
                }
                let device = f64::from(x) * sx + tx;
                let bucket = ((device - device.floor()) * 4.0).round().min(3.0);
                ((device.floor() + bucket * 0.25 - tx) / sx) as f32
            };
            let mut builder = ctx
                .glyph_run(resources, run.font())
                .font_size(run.font_size())
                .normalized_coords(&coords);
            if skew != 0.0 {
                builder = builder.glyph_transform(Affine::skew(skew, 0.0));
            }
            // A broken system glyph must not keep the rest of an annotation from rendering.
            let _ = builder.fill_glyphs(glyphs.positioned_glyphs().map(|glyph| Glyph {
                id: glyph.id,
                x: position(origin.x + glyph.x),
                y: origin.y + glyph.y,
            }));
        }
    }
}
