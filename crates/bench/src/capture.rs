use image::{Rgba, RgbaImage};
use snaptern_capture::{Stitcher, stitch_vertical};

use crate::input::{digest, hash};
use crate::runner::{BenchDef, Runner};

const GROUP: &str = "capture";

const WIDTH: u32 = 1600;
const HEADER: u32 = 80;
const FOOTER: u32 = 40;
const VIEW: u32 = 880;

pub const BENCHES: &[BenchDef] = &[
    BenchDef {
        name: "capture/stitch/20",
        group: GROUP,
        about: "stitch_vertical of 20 scrolled 1600x1000 frames (sticky header and footer, 250-500 px steps)",
        run: |r| stitch(r, 20, 70),
    },
    BenchDef {
        name: "capture/stitch/60",
        group: GROUP,
        about: "stitch_vertical of 60 scrolled 1600x1000 frames (sticky header and footer, 250-500 px steps)",
        run: |r| stitch(r, 60, 25),
    },
    BenchDef {
        name: "capture/stitch/120",
        group: GROUP,
        about: "stitch_vertical of 120 scrolled 1600x1000 frames (sticky header and footer, 250-500 px steps)",
        run: |r| stitch(r, 120, 12),
    },
    BenchDef {
        name: "capture/stitch-live/20",
        group: GROUP,
        about: "Replica of crates/app/src/scrolling.rs capture_loop: 20 frames pushed into a Stitcher with a height readout after each, then the final image; total per session",
        run: |r| stitch_live(r, 20, 20),
    },
    BenchDef {
        name: "capture/stitch-live/60",
        group: GROUP,
        about: "Replica of crates/app/src/scrolling.rs capture_loop: 60 frames pushed into a Stitcher with a height readout after each, then the final image; total per session",
        run: |r| stitch_live(r, 60, 2),
    },
    BenchDef {
        name: "capture/stitch-live/120",
        group: GROUP,
        about: "Replica of crates/app/src/scrolling.rs capture_loop: 120 frames pushed into a Stitcher with a height readout after each, then the final image; total per session",
        run: |r| stitch_live(r, 120, 1),
    },
];

/// A pixel of an endless text page: lines of word-like runs whose layout is hashed per
/// line, so no two stretches of the page repeat, with the shading of the stitch tests.
fn page(x: u32, y: u32) -> [u8; 3] {
    let line = u64::from(y / 22);
    let row = y % 22;
    if line % 37 == 36 {
        return [60 + (x * 120 / WIDTH) as u8, 90 + (row * 4) as u8, 180];
    }
    let cell = u64::from(x / 48);
    let h = hash(line << 20 | cell);
    let len = 20 + (h >> 8) % 24;
    let indent = 12 + hash(line) % 40;
    let in_word = (4..16).contains(&row) && u64::from(x % 48) < len && u64::from(x) > indent;
    if in_word && !h.is_multiple_of(5) {
        let base = (hash(line) % 140) as u8;
        let shade = ((x * 7 + y * 13) % 9) as u8 * 6;
        [base + shade, base / 2, base]
    } else {
        [255, 255, 255]
    }
}

fn bar(y: u32, color: [u8; 3]) -> impl Fn(u32) -> [u8; 3] {
    move |x| {
        let v = ((x / 9 + y / 5) % 2) as u8 * 30;
        [color[0] + v, color[1], color[2]]
    }
}

/// Offsets of each frame into the page: random scroll steps of 250-500 px.
fn offsets(n: usize) -> Vec<u32> {
    let mut at = 0;
    (0..n)
        .map(|i| {
            let off = at;
            at += 250 + (hash(i as u64 + 77) % 251) as u32;
            off
        })
        .collect()
}

fn frames(n: usize) -> (Vec<RgbaImage>, u32) {
    let offs = offsets(n);
    let frames = offs
        .iter()
        .map(|&off| {
            RgbaImage::from_fn(WIDTH, HEADER + VIEW + FOOTER, |x, y| {
                let px = if y < HEADER {
                    bar(y, [30, 60, 200])(x)
                } else if y < HEADER + VIEW {
                    page(x, off + y - HEADER)
                } else {
                    bar(y, [200, 60, 30])(x)
                };
                Rgba([px[0], px[1], px[2], 255])
            })
        })
        .collect();
    let height = HEADER + offs[n - 1] + VIEW + FOOTER;
    (frames, height)
}

fn assert_plausible(out: &RgbaImage, expected: u32) {
    assert_eq!(out.width(), WIDTH);
    let diff = out.height().abs_diff(expected);
    assert!(
        diff * 100 <= expected,
        "stitched height {} is not within 1% of {expected}",
        out.height()
    );
}

fn stitch(r: &mut Runner, n: usize, iters: usize) {
    let (frames, expected) = frames(n);
    r.work(format!("{n} frames into about {WIDTH}x{expected}"));
    r.measure(1, iters, |_| {
        let out = stitch_vertical(&frames).expect("stitched");
        assert_plausible(&out, expected);
        digest(&out)
    });
}

fn stitch_live(r: &mut Runner, n: usize, iters: usize) {
    let (frames, expected) = frames(n);
    r.work(format!(
        "{n} height readouts plus 1 final image, {n} frames into about {WIDTH}x{expected}"
    ));
    r.measure(0, iters, |_| {
        let mut sum = 1;
        let mut stitcher = Stitcher::new();
        for frame in &frames {
            assert!(stitcher.push_ref(frame), "a scrolled frame was dropped");
            sum = hash(sum ^ u64::from(stitcher.height()));
        }
        let out = stitcher.stitched().expect("stitched");
        assert_plausible(&out, expected);
        hash(sum ^ digest(&out)) | 1
    });
}
