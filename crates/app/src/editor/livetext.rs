//! Live Text: recognized lines as selectable text over the image (like macOS Live Text).
//!
//! OCR only gives one box per line, so character positions are estimated from typical
//! glyph widths and spread across the line box. Everything here works in image pixels
//! of the base image; the editor converts from canvas space with the base offset.

use snaptern_core::{Color, Point, Rect};
use snaptern_ml::TextLine;

/// A caret position: before character `offset` of line `line`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    pub chars: Vec<char>,
    pub bbox: Rect,
    /// Caret x positions, `chars.len() + 1` entries from the left edge to the right edge.
    pub edges: Vec<f32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LiveText {
    pub lines: Vec<Line>,
    pub anchor: Option<Pos>,
    pub focus: Option<Pos>,
}

/// Relative advance of a character in a typical UI sans-serif font.
fn char_weight(c: char) -> f32 {
    match c {
        'i' | 'l' | 'j' | 'I' | '.' | ',' | ':' | ';' | '!' | '\'' | '|' | '`' => 0.45,
        'f' | 't' | 'r' | '(' | ')' | '[' | ']' | '{' | '}' | '"' | '/' | '\\' | '-' => 0.62,
        ' ' => 0.55,
        'm' | 'w' | 'M' | 'W' | '@' | '%' | '—' => 1.45,
        c if c.is_ascii_uppercase() => 1.18,
        c if c.is_ascii_digit() => 1.0,
        c if !c.is_ascii() && c.len_utf8() >= 3 => 1.7, // CJK and other wide scripts
        _ => 1.0,
    }
}

/// Caret x positions for `chars` spread proportionally over `[x0, x0 + width]`.
pub fn estimate_edges(chars: &[char], x0: f32, width: f32) -> Vec<f32> {
    let total: f32 = chars.iter().map(|c| char_weight(*c)).sum();
    let mut edges = Vec::with_capacity(chars.len() + 1);
    edges.push(x0);
    let mut acc = 0.0;
    for c in chars {
        acc += char_weight(*c);
        edges.push(x0 + width * acc / total.max(f32::EPSILON));
    }
    edges
}

impl Line {
    pub fn new(text: &str, bbox: Rect) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let edges = estimate_edges(&chars, bbox.x, bbox.width);
        Self {
            text: text.to_string(),
            chars,
            bbox,
            edges,
        }
    }

    /// Nearest caret offset for an x position.
    pub fn offset_at(&self, x: f32) -> usize {
        let mut best = 0;
        let mut dist = f32::MAX;
        for (i, e) in self.edges.iter().enumerate() {
            let d = (e - x).abs();
            if d < dist {
                dist = d;
                best = i;
            }
        }
        best
    }

    /// Box of the characters `from..to`.
    pub fn span_rect(&self, from: usize, to: usize) -> Rect {
        let (a, b) = (from.min(to), from.max(to).min(self.chars.len()));
        let x0 = self.edges[a.min(self.chars.len())];
        let x1 = self.edges[b];
        Rect::new(x0, self.bbox.y, (x1 - x0).max(0.0), self.bbox.height)
    }
}

impl LiveText {
    /// Builds lines in reading order (top to bottom, left to right within a row).
    pub fn new(lines: &[TextLine]) -> Self {
        let mut lines: Vec<&TextLine> = lines
            .iter()
            .filter(|l| !l.text.trim().is_empty() && l.bbox.width > 0.0 && l.bbox.height > 0.0)
            .collect();
        // Rows first (a total order: sort by center, then group), then left to right.
        // A pairwise "same row" comparison isn't transitive and makes `sort_by` panic.
        lines.sort_by(|a, b| a.bbox.center().y.total_cmp(&b.bbox.center().y));
        let mut rows: Vec<Vec<&TextLine>> = Vec::new();
        for line in lines {
            let joins = rows
                .last()
                .and_then(|row| row.first())
                .is_some_and(|first| {
                    (line.bbox.center().y - first.bbox.center().y).abs()
                        < line.bbox.height.min(first.bbox.height) * 0.5
                });
            match rows.last_mut() {
                Some(row) if joins => row.push(line),
                _ => rows.push(vec![line]),
            }
        }
        for row in &mut rows {
            row.sort_by(|a, b| a.bbox.x.total_cmp(&b.bbox.x));
        }
        Self {
            lines: rows
                .into_iter()
                .flatten()
                .map(|l| Line::new(&l.text, l.bbox))
                .collect(),
            anchor: None,
            focus: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Line whose box (grown by `tol`) contains `p`.
    pub fn line_at(&self, p: Point, tol: f32) -> Option<usize> {
        self.lines
            .iter()
            .position(|l| l.bbox.inflate(tol).contains(p))
    }

    /// Nearest caret position to `p` anywhere (used while dragging a selection).
    pub fn nearest(&self, p: Point) -> Option<Pos> {
        let dist = |r: &Rect| {
            let dx = (r.x - p.x).max(p.x - r.right()).max(0.0);
            let dy = (r.y - p.y).max(p.y - r.bottom()).max(0.0);
            (dy, dx)
        };
        let line = (0..self.lines.len()).min_by(|a, b| {
            let (da, db) = (dist(&self.lines[*a].bbox), dist(&self.lines[*b].bbox));
            da.0.total_cmp(&db.0).then(da.1.total_cmp(&db.1))
        })?;
        Some(Pos {
            line,
            offset: self.lines[line].offset_at(p.x),
        })
    }

    pub fn begin(&mut self, at: Pos) {
        self.anchor = Some(at);
        self.focus = Some(at);
    }

    pub fn extend(&mut self, to: Pos) -> bool {
        if self.anchor.is_none() || self.focus == Some(to) {
            return false;
        }
        self.focus = Some(to);
        true
    }

    pub fn clear_selection(&mut self) -> bool {
        let had = self.has_selection();
        self.anchor = None;
        self.focus = None;
        had
    }

    pub fn select_all(&mut self) {
        if let Some(last) = self.lines.len().checked_sub(1) {
            self.anchor = Some(Pos { line: 0, offset: 0 });
            self.focus = Some(Pos {
                line: last,
                offset: self.lines[last].chars.len(),
            });
        }
    }

    fn range(&self) -> Option<(Pos, Pos)> {
        let (a, f) = (self.anchor?, self.focus?);
        (a != f).then(|| (a.min(f), a.max(f)))
    }

    pub fn has_selection(&self) -> bool {
        self.range().is_some()
    }

    /// Per-line `(line, from, to)` character ranges of the selection.
    fn spans(&self) -> Vec<(usize, usize, usize)> {
        let Some((s, e)) = self.range() else {
            return Vec::new();
        };
        (s.line..=e.line)
            .filter_map(|i| {
                let n = self.lines.get(i)?.chars.len();
                let from = if i == s.line { s.offset.min(n) } else { 0 };
                let to = if i == e.line { e.offset.min(n) } else { n };
                (to > from).then_some((i, from, to))
            })
            .collect()
    }

    pub fn selected_text(&self) -> String {
        let spans = self.spans();
        let mut out = String::new();
        let mut prev: Option<usize> = None;
        for (i, from, to) in spans {
            if let Some(p) = prev {
                // Lines on the same row (columns) join with a space, rows with a newline.
                let (a, b) = (&self.lines[p].bbox, &self.lines[i].bbox);
                let same_row = (a.center().y - b.center().y).abs() < a.height.min(b.height) * 0.5;
                out.push(if same_row { ' ' } else { '\n' });
            }
            out.extend(&self.lines[i].chars[from..to]);
            prev = Some(i);
        }
        out
    }

    /// Highlight boxes of the selection, one per line.
    pub fn selection_rects(&self) -> Vec<Rect> {
        self.spans()
            .into_iter()
            .map(|(i, from, to)| self.lines[i].span_rect(from, to))
            .collect()
    }
}

/// Font size that makes `text` fill a recognized line box of `bbox` (image pixels).
/// `measure(font_size)` returns the laid-out text width.
pub fn fit_font_size(bbox: Rect, measure: impl Fn(f32) -> f32) -> f32 {
    let by_height = (bbox.height * 0.74).max(6.0);
    let w = measure(by_height);
    let by_width = if w > 0.0 {
        by_height * bbox.width * 0.98 / w
    } else {
        by_height
    };
    by_height.min(by_width).clamp(6.0, 400.0).round()
}

/// Background and text color of a recognized line at `rect` in `img`. The background is
/// the most common color of a thin ring around the line box (the box itself can be
/// tightly filled by glyphs); the text color is the dominant color among the
/// pixels that differ most from the background.
pub fn sample_text_colors(img: &image::RgbaImage, rect: Rect) -> Option<(Color, Color)> {
    let size = snaptern_core::Size::new(img.width(), img.height());
    let (x, y, w, h) = rect.to_pixels(size)?;
    let rgb = |xx: u32, yy: u32| {
        let p = img.get_pixel(xx, yy).0;
        [p[0], p[1], p[2]]
    };
    let px: Vec<[u8; 3]> = (y..y + h)
        .flat_map(|yy| (x..x + w).map(move |xx| (xx, yy)))
        .map(|(xx, yy)| rgb(xx, yy))
        .collect();
    if px.is_empty() {
        return None;
    }
    let pad = (rect.height * 0.3).clamp(2.0, 12.0);
    let ring: Vec<[u8; 3]> = rect
        .inflate(pad)
        .to_pixels(size)
        .map(|(ox, oy, ow, oh)| {
            (oy..oy + oh)
                .flat_map(|yy| (ox..ox + ow).map(move |xx| (xx, yy)))
                .filter(|&(xx, yy)| xx < x || xx >= x + w || yy < y || yy >= y + h)
                .map(|(xx, yy)| rgb(xx, yy))
                .collect()
        })
        .unwrap_or_default();
    let bucket = |c: &[u8; 3]| {
        ((c[0] as usize >> 4) << 8) | ((c[1] as usize >> 4) << 4) | (c[2] as usize >> 4)
    };
    let dominant = |pixels: &[&[u8; 3]]| -> Option<Color> {
        let mut counts = vec![0u32; 4096];
        for c in pixels {
            counts[bucket(c)] += 1;
        }
        let (best, _) = counts.iter().enumerate().max_by_key(|(_, n)| **n)?;
        let mut sum = [0u64; 3];
        let mut n = 0u64;
        for c in pixels.iter().filter(|c| bucket(c) == best) {
            for k in 0..3 {
                sum[k] += c[k] as u64;
            }
            n += 1;
        }
        (n > 0).then(|| Color::rgb((sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8))
    };
    let around: Vec<&[u8; 3]> = if ring.is_empty() {
        px.iter().collect()
    } else {
        ring.iter().collect()
    };
    let bg = dominant(&around)?;
    let dist = |c: &[u8; 3]| {
        let d = [
            c[0] as f32 - bg.r as f32,
            c[1] as f32 - bg.g as f32,
            c[2] as f32 - bg.b as f32,
        ];
        (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
    };
    let max = px.iter().map(dist).fold(0.0f32, f32::max);
    let fg = if max < 24.0 {
        None
    } else {
        // Glyph cores, skipping anti-aliased edges.
        let far: Vec<&[u8; 3]> = px.iter().filter(|c| dist(c) >= max * 0.6).collect();
        dominant(&far)
    };
    let fg = fg.unwrap_or(if bg.relative_luminance() > 0.5 {
        Color::BLACK
    } else {
        Color::WHITE
    });
    Some((fg, bg))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tl(text: &str, x: f32, y: f32, w: f32) -> TextLine {
        TextLine {
            text: text.into(),
            bbox: Rect::new(x, y, w, 20.0),
            confidence: 0.9,
        }
    }

    #[test]
    fn reading_order_survives_staircase_lines() {
        // Each line overlaps its neighbour's row but not the one after: a non-transitive
        // "same row" relation, which used to panic in sort_by (seen on Windows).
        let mut lines: Vec<TextLine> = (0..40)
            .map(|i| {
                tl(
                    &format!("w{i}"),
                    ((i * 37) % 500) as f32,
                    i as f32 * 8.0,
                    60.0,
                )
            })
            .collect();
        lines.extend((0..40).map(|i| {
            tl(
                &format!("z{i}"),
                600.0 - i as f32,
                1000.0 - i as f32 * 9.0,
                30.0,
            )
        }));
        let live = LiveText::new(&lines);
        assert_eq!(live.lines.len(), 80);
        // Rows run top to bottom.
        let ys: Vec<f32> = live.lines.iter().map(|l| l.bbox.y).collect();
        assert!(ys.first() < ys.last());
        let row = LiveText::new(&[tl("right", 300.0, 10.0, 50.0), tl("left", 10.0, 12.0, 50.0)]);
        assert_eq!(row.lines[0].text, "left");
    }

    #[test]
    fn reading_order_never_panics_on_random_layouts() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = |max: f32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 10_000) as f32 / 10_000.0 * max
        };
        for _ in 0..300 {
            let lines: Vec<TextLine> = (0..60)
                .map(|i| TextLine {
                    text: format!("t{i}"),
                    bbox: Rect::new(rnd(900.0), rnd(700.0), 10.0 + rnd(200.0), 8.0 + rnd(30.0)),
                    confidence: 0.9,
                })
                .collect();
            assert_eq!(LiveText::new(&lines).lines.len(), 60);
        }
    }

    fn sample() -> LiveText {
        LiveText::new(&[
            tl("second line", 10.0, 50.0, 110.0),
            tl("Hello world", 10.0, 10.0, 110.0),
        ])
    }

    #[test]
    fn edges_span_the_box_and_grow() {
        let chars: Vec<char> = "Will it fit".chars().collect();
        let e = estimate_edges(&chars, 10.0, 100.0);
        assert_eq!(e.len(), chars.len() + 1);
        assert_eq!(e[0], 10.0);
        assert!((e[chars.len()] - 110.0).abs() < 1e-3);
        assert!(e.windows(2).all(|w| w[1] > w[0]));
        // A narrow 'i' takes less room than a wide 'W'.
        assert!(e[2] - e[1] < e[1] - e[0]);
    }

    #[test]
    fn lines_are_in_reading_order() {
        let lt = sample();
        assert_eq!(lt.lines[0].text, "Hello world");
        assert_eq!(lt.lines[1].text, "second line");
    }

    #[test]
    fn hit_testing_finds_the_caret() {
        let lt = sample();
        assert_eq!(lt.line_at(Point::new(5.0, 20.0), 1.0), None);
        assert_eq!(lt.line_at(Point::new(10.5, 20.0), 1.0), Some(0));
        let p = lt.nearest(Point::new(10.5, 20.0)).unwrap();
        assert_eq!(p, Pos { line: 0, offset: 0 });
        let end = lt.nearest(Point::new(119.0, 60.0)).unwrap();
        assert_eq!(
            end,
            Pos {
                line: 1,
                offset: 11
            }
        );
        // Between lines nothing is hit, but dragging picks the nearest line.
        assert_eq!(lt.line_at(Point::new(50.0, 40.0), 1.0), None);
        assert_eq!(lt.nearest(Point::new(50.0, 45.0)).unwrap().line, 1);
        assert_eq!(lt.nearest(Point::new(500.0, 15.0)).unwrap().offset, 11);
    }

    #[test]
    fn selection_across_lines() {
        let mut lt = sample();
        let start = Pos { line: 0, offset: 6 };
        lt.begin(start);
        assert!(!lt.has_selection());
        lt.extend(Pos { line: 1, offset: 6 });
        assert_eq!(lt.selected_text(), "world\nsecond");
        assert_eq!(lt.selection_rects().len(), 2);
        // Dragging backwards selects the same text.
        lt.anchor = Some(Pos { line: 1, offset: 6 });
        lt.focus = Some(start);
        assert_eq!(lt.selected_text(), "world\nsecond");
        lt.select_all();
        assert_eq!(lt.selected_text(), "Hello world\nsecond line");
        assert!(lt.clear_selection());
        assert!(lt.selected_text().is_empty());
    }

    #[test]
    fn columns_on_one_row_join_with_space() {
        let mut lt = LiveText::new(&[tl("right", 200.0, 10.0, 50.0), tl("left", 10.0, 12.0, 40.0)]);
        lt.select_all();
        assert_eq!(lt.selected_text(), "left right");
    }

    #[test]
    fn font_size_fits_width_and_height() {
        let bbox = Rect::new(0.0, 0.0, 100.0, 20.0);
        // Text that is very wide at the height-based size gets shrunk to the box width.
        let fs = fit_font_size(bbox, |fs| fs * 10.0);
        assert!(fs <= 10.0, "{fs}");
        // Narrow text keeps the height-based size.
        let fs = fit_font_size(bbox, |fs| fs * 2.0);
        assert_eq!(fs, 15.0);
    }

    #[test]
    fn samples_dark_text_on_light_background() {
        let mut img = image::RgbaImage::from_pixel(60, 20, image::Rgba([250, 250, 250, 255]));
        for x in (5..55).step_by(4) {
            for y in 5..15 {
                img.put_pixel(x, y, image::Rgba([20, 30, 40, 255]));
                // Anti-aliased neighbours.
                img.put_pixel(x + 1, y, image::Rgba([140, 140, 140, 255]));
            }
        }
        let (fg, bg) = sample_text_colors(&img, Rect::new(0.0, 0.0, 60.0, 20.0)).unwrap();
        assert!(bg.r > 240 && bg.g > 240);
        assert!(fg.r < 40 && fg.b < 60, "{fg:?}");
    }

    #[test]
    fn background_comes_from_around_a_tight_box() {
        // A box completely filled by a gray bar on a white page.
        let mut img = image::RgbaImage::from_pixel(60, 30, image::Rgba([255, 255, 255, 255]));
        for x in 10..50 {
            for y in 10..20 {
                img.put_pixel(x, y, image::Rgba([200, 204, 212, 255]));
            }
        }
        let (fg, bg) = sample_text_colors(&img, Rect::new(10.0, 10.0, 40.0, 10.0)).unwrap();
        assert_eq!(bg, Color::WHITE);
        assert_eq!(fg, Color::rgb(200, 204, 212));
    }

    #[test]
    fn plain_box_gets_contrasting_text() {
        let img = image::RgbaImage::from_pixel(10, 10, image::Rgba([10, 10, 10, 255]));
        let (fg, _) = sample_text_colors(&img, Rect::new(0.0, 0.0, 10.0, 10.0)).unwrap();
        assert_eq!(fg, Color::WHITE);
    }
}
