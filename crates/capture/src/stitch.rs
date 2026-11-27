//! Scrolling-capture stitching: joins frames captured while scrolling into one tall image.
//!
//! Each row gets a compact descriptor (block-averaged luma, robust to small noise) and an
//! exact hash. Fixed headers/footers are rows that stay put across every frame; they are
//! kept once. Between them, the scroll offset of each consecutive pair is the shift that
//! best aligns the two bands, found by hash candidates first and a full descriptor search
//! as a fallback, then verified on raw pixels. Pairs that don't overlap are appended.

use image::RgbaImage;

/// Max mean per-block luma difference for two rows to count as equal.
const ROW_EQ: f32 = 2.0;
/// Max mean row distance for an overlap to be accepted.
const MATCH_MAX: f32 = 2.5;
/// Max mean absolute per-channel pixel difference when verifying an overlap.
const VERIFY_MAX: f32 = 8.0;

struct Frame<'a> {
    img: &'a RgbaImage,
    desc: Vec<u8>,
    hash: Vec<u64>,
    textured: Vec<bool>,
}

impl<'a> Frame<'a> {
    fn new(img: &'a RgbaImage, blocks: usize) -> Frame<'a> {
        let (w, h) = (img.width() as usize, img.height() as usize);
        let raw = img.as_raw();
        let mut desc = Vec::with_capacity(h * blocks);
        let mut hash = Vec::with_capacity(h);
        let mut textured = Vec::with_capacity(h);
        for y in 0..h {
            let row = &raw[y * w * 4..(y + 1) * w * 4];
            hash.push(row_hash(row));
            let start = desc.len();
            for b in 0..blocks {
                let x0 = b * w / blocks;
                let x1 = ((b + 1) * w / blocks).max(x0 + 1);
                let mut sum = 0u32;
                for px in row[x0 * 4..x1 * 4].as_chunks::<4>().0 {
                    sum += (px[0] as u32 + 2 * px[1] as u32 + px[2] as u32) / 4;
                }
                desc.push((sum / (x1 - x0) as u32) as u8);
            }
            let d = &desc[start..];
            let (lo, hi) = d
                .iter()
                .fold((255u8, 0u8), |(lo, hi), &v| (lo.min(v), hi.max(v)));
            textured.push(hi - lo > 8);
        }
        Frame {
            img,
            desc,
            hash,
            textured,
        }
    }

    fn row(&self, y: usize, blocks: usize) -> &[u8] {
        &self.desc[y * blocks..(y + 1) * blocks]
    }
}

fn row_hash(row: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let (chunks, rest) = row.as_chunks::<8>();
    for c in chunks {
        h = (h ^ u64::from_le_bytes(*c)).wrapping_mul(0x0000_0100_0000_01b3);
        h ^= h >> 29;
    }
    for &b in rest {
        h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn row_dist(a: &[u8], b: &[u8]) -> f32 {
    let sum: u32 = a.iter().zip(b).map(|(&x, &y)| x.abs_diff(y) as u32).sum();
    sum as f32 / a.len() as f32
}

/// Stitches frames captured while scrolling into one tall image.
/// Frames must share the first frame's size; others are skipped. Returns `None` for no frames.
pub fn stitch_vertical(frames: &[RgbaImage]) -> Option<RgbaImage> {
    let first = frames.first()?;
    let (w, h) = first.dimensions();
    if frames.len() == 1 || w == 0 || h == 0 {
        return Some(first.clone());
    }
    let blocks = (w as usize / 4).clamp(1, 48);
    let mut list: Vec<Frame> = Vec::with_capacity(frames.len());
    for img in frames {
        if img.dimensions() != (w, h) {
            log::warn!(
                "stitch: skipping frame with different size {:?}",
                img.dimensions()
            );
            continue;
        }
        let f = Frame::new(img, blocks);
        // Drop frames identical to the previous one (no scroll happened).
        if let Some(prev) = list.last()
            && (0..h as usize).all(|y| row_dist(prev.row(y, blocks), f.row(y, blocks)) <= ROW_EQ)
        {
            continue;
        }
        list.push(f);
    }
    if list.len() == 1 {
        return Some(list[0].img.clone());
    }

    let h = h as usize;
    let (top, bottom) = fixed_bands(&list, h, blocks);
    let m = h - top - bottom;

    let overlaps: Vec<Option<usize>> = list
        .windows(2)
        .map(|pair| find_overlap(&pair[0], &pair[1], top, m, blocks))
        .collect();
    if overlaps.iter().all(Option::is_none) {
        // Nothing lines up: the frames are unrelated, so rows that merely looked "fixed"
        // (e.g. blank margins) are not a header or footer. Stack the frames whole.
        let imgs: Vec<&RgbaImage> = list.iter().map(|f| f.img).collect();
        return Some(stack(&imgs));
    }
    let new_rows: Vec<usize> = overlaps.iter().map(|o| m - o.unwrap_or(0)).collect();

    let out_h = top + m + new_rows.iter().sum::<usize>() + bottom;
    let row_bytes = w as usize * 4;
    let mut out = Vec::with_capacity(out_h * row_bytes);
    let span = |from: usize, to: usize| from * row_bytes..to * row_bytes;
    out.extend_from_slice(&list[0].img.as_raw()[span(0, top + m)]);
    for (f, &n) in list[1..].iter().zip(&new_rows) {
        out.extend_from_slice(&f.img.as_raw()[span(top + m - n, top + m)]);
    }
    let last = list.last().expect("non-empty");
    out.extend_from_slice(&last.img.as_raw()[span(h - bottom, h)]);
    RgbaImage::from_raw(w, out_h as u32, out)
}

fn stack(imgs: &[&RgbaImage]) -> RgbaImage {
    let w = imgs[0].width();
    let mut out = Vec::new();
    for img in imgs {
        out.extend_from_slice(img.as_raw());
    }
    let h = (out.len() / (w as usize * 4)) as u32;
    RgbaImage::from_raw(w, h, out).expect("stacked size")
}

/// Heights of the header and footer rows that are identical in every frame.
fn fixed_bands(list: &[Frame], h: usize, blocks: usize) -> (usize, usize) {
    let mut top = h;
    let mut bottom = h;
    for pair in list.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let t = (0..h)
            .take_while(|&y| row_dist(a.row(y, blocks), b.row(y, blocks)) <= ROW_EQ)
            .count();
        let bt = (0..h)
            .rev()
            .take_while(|&y| row_dist(a.row(y, blocks), b.row(y, blocks)) <= ROW_EQ)
            .count();
        top = top.min(t);
        bottom = bottom.min(bt);
    }
    // Keep a scrolling band of at least a quarter of the frame.
    let min_band = (h / 4).max(1);
    while top + bottom + min_band > h {
        if top >= bottom && top > 0 {
            top -= 1;
        } else if bottom > 0 {
            bottom -= 1;
        } else {
            break;
        }
    }
    (top, bottom)
}

/// Rows of `b`'s band (starting at `top`, height `m`) already present at the end of `a`'s band.
fn find_overlap(a: &Frame, b: &Frame, top: usize, m: usize, blocks: usize) -> Option<usize> {
    const MIN_OVERLAP: usize = 8;
    const MIN_TEXTURED: usize = 2;
    if m <= MIN_OVERLAP {
        return None;
    }
    let max_d = m - MIN_OVERLAP;
    // textured_prefix[n] = textured rows among the first n rows of b's band.
    let mut textured_prefix = vec![0usize; m + 1];
    for r in 0..m {
        textured_prefix[r + 1] = textured_prefix[r] + b.textured[top + r] as usize;
    }
    // An overlap made only of blank rows says nothing about alignment.
    let informative = |d: usize| {
        let n = m - d;
        textured_prefix[n] >= MIN_TEXTURED || n >= m / 2
    };
    let cost = |d: usize, limit: f32| -> f32 {
        let n = m - d;
        let budget = limit * n as f32;
        let mut sum = 0.0;
        for r in 0..n {
            sum += row_dist(a.row(top + d + r, blocks), b.row(top + r, blocks));
            if sum > budget {
                return f32::INFINITY;
            }
        }
        sum / n as f32
    };

    // Smallest shift (largest overlap) wins ties: candidates are scanned in increasing `d`
    // and only a strictly lower cost replaces the best.
    let mut best: Option<(usize, f32)> = None;
    let mut consider = |d: usize, best: &mut Option<(usize, f32)>| {
        let limit = best.map_or(MATCH_MAX, |(_, c)| c);
        let c = cost(d, limit);
        if c < limit || (best.is_none() && c <= MATCH_MAX) {
            *best = Some((d, c));
        }
    };
    // Fast path: exact hash candidates anchored on the first textured row of b's band.
    if let Some(r0) = (0..max_d).find(|&r| b.textured[top + r]) {
        let target = b.hash[top + r0];
        for d in 1..m - r0 {
            if d <= max_d && informative(d) && a.hash[top + d + r0] == target {
                consider(d, &mut best);
                if best.is_some_and(|(_, c)| c == 0.0) {
                    break;
                }
            }
        }
    }
    // Fallback: full descriptor search (noisy frames, or no exact match).
    if best.is_none_or(|(_, c)| c > 0.0) {
        for d in 1..=max_d {
            if informative(d) {
                consider(d, &mut best);
            }
        }
    }
    let (d, _) = best?;
    let n = m - d;
    (pixel_diff(a.img, b.img, top + d, top, n) <= VERIFY_MAX).then_some(n)
}

fn pixel_diff(a: &RgbaImage, b: &RgbaImage, ya: usize, yb: usize, n: usize) -> f32 {
    let row_bytes = a.width() as usize * 4;
    let (ra, rb) = (a.as_raw(), b.as_raw());
    let step = (n / 64).max(1);
    let (mut sum, mut count) = (0u64, 0u64);
    for r in (0..n).step_by(step) {
        let pa = &ra[(ya + r) * row_bytes..(ya + r + 1) * row_bytes];
        let pb = &rb[(yb + r) * row_bytes..(yb + r + 1) * row_bytes];
        sum += pa
            .iter()
            .zip(pb)
            .map(|(&x, &y)| x.abs_diff(y) as u64)
            .sum::<u64>();
        count += row_bytes as u64;
    }
    if count == 0 {
        return 0.0;
    }
    sum as f32 / count as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (self.0 >> 33) as u32
        }
    }

    /// A tall "document": lines of word-like blocks with blank gaps between lines.
    fn document(w: u32, h: u32, seed: u64) -> RgbaImage {
        let mut rng = Lcg(seed);
        let mut img = RgbaImage::from_pixel(w, h, Rgba([255, 255, 255, 255]));
        let mut y = 4;
        while y + 14 < h {
            let line_h = 8 + rng.next() % 8;
            let mut x = 6 + rng.next() % 10;
            let color = Rgba([
                (rng.next() % 160) as u8,
                (rng.next() % 160) as u8,
                (rng.next() % 160) as u8,
                255,
            ]);
            while x + 10 < w {
                let word = 6 + rng.next() % 40;
                for yy in y..(y + line_h).min(h) {
                    for xx in x..(x + word).min(w - 4) {
                        let shade = ((xx * 7 + yy * 13) % 9) as u8 * 6;
                        let mut c = color;
                        c.0[0] = c.0[0].saturating_add(shade);
                        img.put_pixel(xx, yy, c);
                    }
                }
                x += word + 4 + rng.next() % 8;
            }
            y += line_h + 4 + rng.next() % 10;
        }
        img
    }

    fn bar(w: u32, h: u32, color: [u8; 3]) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let v = ((x / 9 + y / 5) % 2) as u8 * 30;
            Rgba([color[0].saturating_add(v), color[1], color[2], 255])
        })
    }

    /// Viewport frames: header + doc[off..off+view] + footer.
    fn frames(
        doc: &RgbaImage,
        offsets: &[u32],
        view: u32,
        header: &RgbaImage,
        footer: &RgbaImage,
    ) -> Vec<RgbaImage> {
        let w = doc.width();
        offsets
            .iter()
            .map(|&off| {
                let mut f = RgbaImage::new(w, header.height() + view + footer.height());
                image::imageops::replace(&mut f, header, 0, 0);
                let part = image::imageops::crop_imm(doc, 0, off, w, view).to_image();
                image::imageops::replace(&mut f, &part, 0, header.height() as i64);
                image::imageops::replace(&mut f, footer, 0, (header.height() + view) as i64);
                f
            })
            .collect()
    }

    fn expected(doc: &RgbaImage, end: u32, header: &RgbaImage, footer: &RgbaImage) -> RgbaImage {
        let w = doc.width();
        let mut e = RgbaImage::new(w, header.height() + end + footer.height());
        image::imageops::replace(&mut e, header, 0, 0);
        let part = image::imageops::crop_imm(doc, 0, 0, w, end).to_image();
        image::imageops::replace(&mut e, &part, 0, header.height() as i64);
        image::imageops::replace(&mut e, footer, 0, (header.height() + end) as i64);
        e
    }

    #[test]
    fn stitches_exact_with_sticky_header_and_footer() {
        let doc = document(420, 2400, 7);
        let header = bar(420, 44, [30, 60, 200]);
        let footer = bar(420, 28, [200, 60, 30]);
        let view = 430;
        let offsets = [0, 300, 650, 900, 1310, 1600, 1970];
        let fr = frames(&doc, &offsets, view, &header, &footer);
        let out = stitch_vertical(&fr).unwrap();
        let exp = expected(&doc, 1970 + view, &header, &footer);
        assert_eq!(out.dimensions(), exp.dimensions());
        assert!(out == exp, "stitched pixels differ");
    }

    #[test]
    fn stitches_without_fixed_bands() {
        let doc = document(300, 1500, 11);
        let empty = RgbaImage::new(300, 0);
        let fr = frames(&doc, &[0, 120, 400, 700, 1000], 500, &empty, &empty);
        let out = stitch_vertical(&fr).unwrap();
        let exp = expected(&doc, 1500, &empty, &empty);
        assert_eq!(out.dimensions(), exp.dimensions());
        assert!(out == exp);
    }

    #[test]
    fn robust_to_noise() {
        let doc = document(400, 1800, 3);
        let header = bar(400, 40, [20, 120, 60]);
        let empty = RgbaImage::new(400, 0);
        let mut fr = frames(&doc, &[0, 350, 700, 1000, 1320], 480, &header, &empty);
        let mut rng = Lcg(99);
        for f in &mut fr {
            for px in f.pixels_mut() {
                for c in &mut px.0[..3] {
                    let n = (rng.next() % 7) as i16 - 3;
                    *c = (*c as i16 + n).clamp(0, 255) as u8;
                }
            }
        }
        let out = stitch_vertical(&fr).unwrap();
        let exp = expected(&doc, 1320 + 480, &header, &empty);
        assert_eq!(out.dimensions(), exp.dimensions());
        let diff = pixel_diff(&out, &exp, 0, 0, exp.height() as usize);
        assert!(diff < 3.0, "mean diff {diff}");
    }

    #[test]
    fn appends_when_no_overlap() {
        let a = document(200, 300, 1);
        let b = document(200, 300, 2);
        let out = stitch_vertical(&[a.clone(), b.clone()]).unwrap();
        assert_eq!(out.height(), 600);
        assert_eq!(out.get_pixel(50, 10), a.get_pixel(50, 10));
        assert_eq!(out.get_pixel(50, 310), b.get_pixel(50, 10));
    }

    #[test]
    fn skips_duplicates_and_handles_trivial_input() {
        let doc = document(200, 900, 5);
        let empty = RgbaImage::new(200, 0);
        let fr = frames(&doc, &[0, 0, 250, 250, 500], 400, &empty, &empty);
        let out = stitch_vertical(&fr).unwrap();
        assert_eq!(out.height(), 900);
        assert!(stitch_vertical(&[]).is_none());
        assert_eq!(stitch_vertical(&fr[..1]).unwrap(), fr[0]);
    }
}
