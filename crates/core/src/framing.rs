//! Auto-centring of the webcam bubble: where the person is in a camera frame (from a
//! person matte) and a calm, camera-operator-like follow of that spot over time.
//!
//! Views are squares (in camera pixels) given as fractions of the camera frame:
//! `x`/`width` of its width, `y`/`height` of its height.

use crate::Rect;
use image::GrayImage;

/// Least share of the matte the person must cover to count as present.
const MIN_COVERAGE: f32 = 0.01;
/// The tightest view, as a share of the camera's shorter side (keeps the upscale sharp).
const MIN_SIDE: f32 = 0.55;
/// Head room above the head, as a share of the view.
const HEAD_ROOM: f32 = 0.12;
/// The view is this many head widths wide (head and shoulders).
const HEAD_TO_VIEW: f32 = 4.0;

/// The view the bubble shows when nothing is tracked: the centre square.
pub fn centered_view(camera_w: u32, camera_h: u32) -> Rect {
    let (w, h) = (camera_w.max(1) as f32, camera_h.max(1) as f32);
    let side = w.min(h);
    Rect::new(
        (w - side) / 2.0 / w,
        (h - side) / 2.0 / h,
        side / w,
        side / h,
    )
}

/// Head-and-shoulders view of the person in `matte` (any resolution, same aspect as the
/// camera frame; 255 = person), or `None` when nobody is in the picture.
pub fn person_view(matte: &GrayImage) -> Option<Rect> {
    let (mw, mh) = matte.dimensions();
    if mw < 4 || mh < 4 {
        return None;
    }
    let (w, h) = (mw as usize, mh as usize);
    let px = matte.as_raw();
    let rows: Vec<usize> = px
        .chunks_exact(w)
        .map(|row| row.iter().filter(|&&a| a >= 128).count())
        .collect();
    let total: usize = rows.iter().sum();
    if (total as f32) < MIN_COVERAGE * (w * h) as f32 {
        return None;
    }
    // Top of the head: the first row with a real run of person (ignores stray specks).
    let min_run = (w / 50).max(2);
    let top = rows.iter().position(|&n| n >= min_run)?;
    // The head: the band just below its top (arms and shoulders, which may stretch out to
    // one side, stay below it). Its centre is where the bubble centres, its width how far
    // the bubble zooms (head and shoulders fill the view).
    let head_end = (top + h / 7).min(h);
    let mut columns = vec![0u32; w];
    for y in top..head_end {
        for (x, &a) in px[y * w..(y + 1) * w].iter().enumerate() {
            if a >= 128 {
                columns[x] += 1;
            }
        }
    }
    let head: u32 = columns.iter().sum();
    if head == 0 {
        return None;
    }
    let (left, right) = percentile_span(&columns, head, 0.05);
    let cx = columns
        .iter()
        .enumerate()
        .map(|(x, &c)| (x as f64 + 0.5) * f64::from(c))
        .sum::<f64>()
        / f64::from(head);
    let short = w.min(h) as f32;
    let side = ((right - left) as f32 * HEAD_TO_VIEW).clamp(MIN_SIDE * short, short);
    let x0 = (cx as f32 - side / 2.0).clamp(0.0, w as f32 - side);
    let y0 = (top as f32 - HEAD_ROOM * side).clamp(0.0, h as f32 - side);
    Some(Rect::new(
        x0 / w as f32,
        y0 / h as f32,
        side / w as f32,
        side / h as f32,
    ))
}

/// Columns between the `p` and `1 - p` quantiles of `columns` (a histogram summing to `n`).
fn percentile_span(columns: &[u32], n: u32, p: f32) -> (usize, usize) {
    let lo = (n as f32 * p) as u32;
    let hi = (n as f32 * (1.0 - p)) as u32;
    let mut acc = 0;
    let (mut left, mut right) = (0, columns.len());
    for (x, &c) in columns.iter().enumerate() {
        if acc <= lo && acc + c > lo {
            left = x;
        }
        acc += c;
        if acc >= hi {
            right = x + 1;
            break;
        }
    }
    (left, right.max(left + 1))
}

/// Follows the person's view over time like a calm camera operator: holds still for small
/// moves (no jitter while talking), glides to a new spot when the person really moves,
/// waits a moment before giving up on someone who left, and snaps on seeks.
#[derive(Debug, Clone, Default)]
pub struct ViewTracker {
    current: Option<Rect>,
    moving: bool,
    last_t: f64,
    /// When the person was last seen (camera seconds).
    seen_t: f64,
}

/// Time constant of the glide, seconds.
const GLIDE: f64 = 0.45;
/// Moves smaller than this share of the view are ignored…
const DEAD_ZONE: f32 = 0.07;
/// …and a glide stops once it is this close.
const SETTLED: f32 = 0.01;
/// How long to hold the last view after the person left the picture.
const HOLD: f64 = 1.5;
/// A time jump larger than this (or backwards) is a seek: snap instead of gliding.
const SEEK: f64 = 0.5;

impl ViewTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// The view to show at camera time `t`, given where the person is now (`None` when not
    /// found) and the view to fall back to.
    pub fn update(&mut self, person: Option<Rect>, fallback: Rect, t: f64) -> Rect {
        let dt = t - self.last_t;
        let seek = self.current.is_none() || !(0.0..=SEEK).contains(&dt);
        self.last_t = t;
        if person.is_some() || seek {
            self.seen_t = t;
        }
        let target = match person {
            Some(view) => view,
            None if !seek && t - self.seen_t < HOLD => self.current.unwrap_or(fallback),
            None => fallback,
        };
        let Some(current) = self.current.filter(|_| !seek) else {
            self.moving = false;
            self.current = Some(target);
            return target;
        };
        let off = difference(current, target);
        if !self.moving && off > DEAD_ZONE {
            self.moving = true;
        }
        if !self.moving {
            return current;
        }
        let k = (1.0 - (-dt / GLIDE).exp()) as f32;
        let next = lerp(current, target, k);
        if difference(next, target) < SETTLED {
            self.moving = false;
        }
        self.current = Some(next);
        next
    }
}

/// How far apart two views are, as a share of the larger one (position and size).
fn difference(a: Rect, b: Rect) -> f32 {
    let side = a.width.max(b.width).max(1e-6);
    let dx = (a.x + a.width / 2.0) - (b.x + b.width / 2.0);
    let dy = ((a.y + a.height / 2.0) - (b.y + b.height / 2.0)) * a.width / a.height.max(1e-6);
    let ds = a.width - b.width;
    dx.abs().max(dy.abs()).max(ds.abs()) / side
}

fn lerp(a: Rect, b: Rect, k: f32) -> Rect {
    let mix = |p: f32, q: f32| p + (q - p) * k;
    Rect::new(
        mix(a.x, b.x),
        mix(a.y, b.y),
        mix(a.width, b.width),
        mix(a.height, b.height),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 160×90 matte with a head (circle) at `cx`, shoulders below it and an arm stretched
    /// out to the left.
    fn person_at(cx: f32) -> GrayImage {
        GrayImage::from_fn(160, 90, |x, y| {
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            let head = (x - cx).powi(2) + (y - 30.0).powi(2) < 9.0f32.powi(2);
            let body = y > 42.0 && (x - cx).abs() < 22.0 + (y - 42.0) * 0.3;
            let arm = (44.0..50.0).contains(&y) && x < cx && x > cx - 60.0;
            image::Luma([if head || body || arm { 255 } else { 0 }])
        })
    }

    fn centre(r: Rect) -> f32 {
        r.x + r.width / 2.0
    }

    #[test]
    fn centred_view_is_the_middle_square() {
        let v = centered_view(1280, 720);
        assert!((v.x - 0.21875).abs() < 1e-4 && v.y == 0.0);
        assert!((v.width * 1280.0 - 720.0).abs() < 0.01 && v.height == 1.0);
    }

    #[test]
    fn finds_a_person_on_the_side_and_centres_them() {
        let v = person_view(&person_at(40.0)).expect("person found");
        assert!((centre(v) * 160.0 - 40.0).abs() < 4.0, "{v:?}");
        // Square in pixels, inside the frame, tighter than the full height.
        assert!((v.width * 160.0 - v.height * 90.0).abs() < 0.01);
        assert!(v.x >= 0.0 && v.right() <= 1.0001 && v.bottom() <= 1.0001);
        assert!(v.height < 1.0 && v.height >= MIN_SIDE - 1e-4);
        // Head room: the top of the head sits a little below the view's top.
        assert!(v.y * 90.0 < 21.0 && v.y * 90.0 > 8.0, "{v:?}");
    }

    #[test]
    fn clamps_to_the_frame_at_the_edge() {
        let v = person_view(&person_at(4.0)).expect("person found");
        assert_eq!(v.x, 0.0);
    }

    #[test]
    fn nobody_in_the_picture() {
        assert_eq!(person_view(&GrayImage::new(160, 90)), None);
        let specks = GrayImage::from_fn(160, 90, |x, y| {
            image::Luma([if (x * 7 + y * 3) % 97 == 0 { 255 } else { 0 }])
        });
        assert_eq!(person_view(&specks), None);
    }

    #[test]
    fn tracker_ignores_small_moves_and_glides_to_big_ones() {
        let fallback = centered_view(160, 90);
        let left = person_view(&person_at(50.0)).unwrap();
        let near = person_view(&person_at(52.0)).unwrap();
        let right = person_view(&person_at(110.0)).unwrap();
        let mut t = ViewTracker::new();
        assert_eq!(
            t.update(Some(left), fallback, 0.0),
            left,
            "first frame snaps"
        );
        let mut time = 0.0;
        for _ in 0..30 {
            time += 1.0 / 30.0;
            assert_eq!(
                t.update(Some(near), fallback, time),
                left,
                "dead zone holds"
            );
        }
        let mut last = left;
        let mut steps = 0;
        for _ in 0..90 {
            time += 1.0 / 30.0;
            let v = t.update(Some(right), fallback, time);
            assert!(centre(v) >= centre(last) - 1e-6, "moves one way only");
            if v != last {
                steps += 1;
            }
            // Never jumps: at most a small share of the distance per frame.
            assert!((centre(v) - centre(last)).abs() < 0.08);
            last = v;
        }
        assert!(steps > 10, "glides over many frames");
        assert!((centre(last) - centre(right)).abs() < 0.02, "arrives");
    }

    #[test]
    fn tracker_holds_then_returns_when_the_person_leaves() {
        let fallback = centered_view(160, 90);
        let left = person_view(&person_at(40.0)).unwrap();
        let mut t = ViewTracker::new();
        t.update(Some(left), fallback, 0.0);
        let mut time = 0.0;
        while time < 1.0 {
            time += 1.0 / 30.0;
            assert_eq!(t.update(None, fallback, time), left, "holds a moment");
        }
        while time < 5.0 {
            time += 1.0 / 30.0;
            t.update(None, fallback, time);
        }
        assert!(difference(t.update(None, fallback, time + 0.03), fallback) < 0.02);
    }

    #[test]
    fn tracker_snaps_on_seek() {
        let fallback = centered_view(160, 90);
        let left = person_view(&person_at(40.0)).unwrap();
        let right = person_view(&person_at(120.0)).unwrap();
        let mut t = ViewTracker::new();
        t.update(Some(left), fallback, 10.0);
        assert_eq!(t.update(Some(right), fallback, 3.0), right);
        assert_eq!(t.update(Some(left), fallback, 30.0), left);
    }
}
