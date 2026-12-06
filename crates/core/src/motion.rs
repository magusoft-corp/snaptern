//! Motion maths for styled video (pure, deterministic): springs, output/source time
//! mapping, the zoom camera, auto zoom and the smoothed cursor path.
//!
//! Camera and cursor timelines are simulated along *output* time so motion stays
//! continuous across cuts and speed changes; `at(t)` lookups interpolate precomputed
//! samples, so seeking, playback and export agree exactly.

use crate::cursor::{CursorSample, CursorTrack, shape};
use crate::geom::Rect;
use crate::video::{
    ClickEffect, CursorMode, CursorSmoothing, CursorStyle, VideoProject, ZoomMotion, ZoomSegment,
    ZoomTarget,
};

/// Critically/under/over-damped spring parameterised like SwiftUI.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    /// Seconds for one undamped oscillation period.
    pub response: f32,
    /// 1 = critically damped, < 1 overshoots.
    pub damping_ratio: f32,
}

/// Position and velocity of one spring channel.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SpringState {
    pub value: f32,
    pub velocity: f32,
}

impl Spring {
    pub const ZOOM_FOCUSED: Spring = Spring::new(0.55, 1.0);
    pub const ZOOM_SMOOTH: Spring = Spring::new(0.9, 0.9);
    pub const CURSOR_RAPID: Spring = Spring::new(0.15, 1.0);
    pub const CURSOR_MEDIUM: Spring = Spring::new(0.28, 1.0);
    pub const CURSOR_SMOOTH: Spring = Spring::new(0.45, 0.9);

    pub const fn new(response: f32, damping_ratio: f32) -> Self {
        Self {
            response,
            damping_ratio,
        }
    }

    /// Angular frequency in rad/s.
    pub fn omega(&self) -> f32 {
        std::f32::consts::TAU / self.response
    }

    /// How far ahead (seconds) a chased target must be sampled to cancel the steady-state
    /// lag of this spring: `2 * damping_ratio / omega`.
    pub fn lead(&self) -> f32 {
        if self.response > 0.0 && self.response.is_finite() {
            2.0 * self.damping_ratio.max(0.0) / self.omega()
        } else {
            0.0
        }
    }

    /// Advances `state` towards `target` by `dt` seconds with the closed-form solution for
    /// the under-, critically and over-damped cases, so any `dt` is stable and stepping
    /// twice by `dt/2` equals stepping once by `dt` (within float error).
    pub fn step(&self, state: SpringState, target: f32, dt: f32) -> SpringState {
        if !(self.response > 0.0 && self.response.is_finite()) {
            return SpringState {
                value: target,
                velocity: 0.0,
            };
        }
        if dt <= 0.0 || !dt.is_finite() {
            return state;
        }
        let w = f64::from(self.omega());
        let z = f64::from(self.damping_ratio.max(0.0));
        let t = f64::from(dt);
        let x0 = f64::from(state.value) - f64::from(target);
        let v0 = f64::from(state.velocity);
        let (x, v) = if (z - 1.0).abs() < 1e-4 {
            let decay = (-w * t).exp();
            let b = v0 + w * x0;
            ((x0 + b * t) * decay, (b - w * (x0 + b * t)) * decay)
        } else if z < 1.0 {
            let wd = w * (1.0 - z * z).sqrt();
            let decay = (-z * w * t).exp();
            let (sin, cos) = (wd * t).sin_cos();
            let b = (v0 + z * w * x0) / wd;
            let x = decay * (x0 * cos + b * sin);
            let v = decay * ((b * wd - z * w * x0) * cos - (x0 * wd + z * w * b) * sin);
            (x, v)
        } else {
            let root = (z * z - 1.0).sqrt();
            let r1 = -w * (z - root);
            let r2 = -w * (z + root);
            let c2 = (v0 - r1 * x0) / (r2 - r1);
            let c1 = x0 - c2;
            let (e1, e2) = ((r1 * t).exp(), (r2 * t).exp());
            (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
        };
        SpringState {
            value: (x + f64::from(target)) as f32,
            velocity: v as f32,
        }
    }
}

/// One stretch of output time that plays source time linearly at `rate`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Piece {
    src_start: f64,
    src_end: f64,
    out_start: f64,
    rate: f64,
}

impl Piece {
    fn out_end(&self) -> f64 {
        self.out_start + (self.src_end - self.src_start) / self.rate
    }
}

/// Kept source ranges (trim, cuts) split by speed segments, laid out along output time.
fn pieces(project: &VideoProject) -> Vec<Piece> {
    let mut speeds: Vec<(f64, f64, f64)> = project
        .speeds
        .iter()
        .filter(|s| s.end > s.start && s.rate.is_finite() && s.rate > 0.0)
        .map(|s| (s.start, s.end, f64::from(s.rate.clamp(0.25, 16.0))))
        .collect();
    speeds.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    let mut o = 0.0;
    for (start, end) in project.segments() {
        let mut t = start;
        let mut push = |a: f64, b: f64, rate: f64, o: &mut f64| {
            if b > a {
                out.push(Piece {
                    src_start: a,
                    src_end: b,
                    out_start: *o,
                    rate,
                });
                *o += (b - a) / rate;
            }
        };
        for &(ss, se, rate) in &speeds {
            if se <= t || ss >= end {
                continue;
            }
            let ss = ss.max(t);
            push(t, ss, 1.0, &mut o);
            let se = se.min(end);
            push(ss, se, rate, &mut o);
            t = se;
        }
        push(t, end, 1.0, &mut o);
    }
    out
}

/// Kept source ranges `(start, end, rate)` in play order: trim and cuts applied, split
/// wherever a speed segment starts or ends.
pub fn rated_segments(project: &VideoProject) -> Vec<(f64, f64, f64)> {
    pieces(project)
        .into_iter()
        .map(|p| (p.src_start, p.src_end, p.rate))
        .collect()
}

/// Length of the exported video in seconds (trim, cuts and speed segments applied).
pub fn output_duration(project: &VideoProject) -> f64 {
    pieces(project).last().map_or(0.0, Piece::out_end)
}

fn piece_output_to_source(pieces: &[Piece], fallback: f64, t: f64) -> f64 {
    let Some(last) = pieces.last() else {
        return fallback;
    };
    let t = t.clamp(0.0, last.out_end());
    let i = pieces
        .partition_point(|p| p.out_end() <= t)
        .min(pieces.len() - 1);
    let p = &pieces[i];
    (p.src_start + (t - p.out_start) * p.rate).clamp(p.src_start, p.src_end)
}

/// Source time (seconds) shown at output time `t`, accounting for trim, cuts and speed
/// segments. Clamped to the kept range.
pub fn output_to_source(project: &VideoProject, t: f64) -> f64 {
    piece_output_to_source(&pieces(project), project.trim_start, t)
}

/// Output time at which source time `t` is shown; `None` when `t` is trimmed or cut.
pub fn source_to_output(project: &VideoProject, t: f64) -> Option<f64> {
    pieces(project)
        .iter()
        .find(|p| t >= p.src_start && t <= p.src_end)
        .map(|p| p.out_start + (t - p.src_start) / p.rate)
}

/// Where the source range `start..end` plays in the exported video: one output range per
/// kept piece it overlaps (trimmed and cut parts dropped, speed changes applied), adjacent
/// ranges merged.
pub fn source_range_to_output(project: &VideoProject, start: f64, end: f64) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for p in pieces(project) {
        let (a, b) = (start.max(p.src_start), end.min(p.src_end));
        if b <= a {
            continue;
        }
        let range = (
            p.out_start + (a - p.src_start) / p.rate,
            p.out_start + (b - p.src_start) / p.rate,
        );
        match out.last_mut() {
            Some(last) if (range.0 - last.1).abs() < 1e-9 => last.1 = range.1,
            _ => out.push(range),
        }
    }
    out
}

/// Visible part of the cropped source: a rectangle of size `1/scale` (in 0..1 units)
/// centred on (`cx`, `cy`), always kept inside the source.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub scale: f32,
    pub cx: f32,
    pub cy: f32,
}

impl Camera {
    pub const IDENTITY: Camera = Camera {
        scale: 1.0,
        cx: 0.5,
        cy: 0.5,
    };

    /// Visible rectangle in 0..1 coordinates of the cropped source (clamped inside 0..1).
    pub fn visible(&self) -> Rect {
        let scale = if self.scale.is_finite() {
            self.scale.max(1.0)
        } else {
            1.0
        };
        let size = 1.0 / scale;
        let half = size * 0.5;
        let cx = clamp_centre(self.cx, half);
        let cy = clamp_centre(self.cy, half);
        Rect::new(cx - half, cy - half, size, size)
    }

    fn lerp(a: Camera, b: Camera, f: f32) -> Camera {
        Camera {
            scale: lerp(a.scale, b.scale, f),
            cx: lerp(a.cx, b.cx, f),
            cy: lerp(a.cy, b.cy, f),
        }
    }
}

impl Default for Camera {
    fn default() -> Self {
        Self::IDENTITY
    }
}

fn clamp_centre(c: f32, half: f32) -> f32 {
    let c = if c.is_finite() { c } else { 0.5 };
    if half >= 0.5 {
        0.5
    } else {
        c.clamp(half, 1.0 - half)
    }
}

fn lerp(a: f32, b: f32, f: f32) -> f32 {
    a + (b - a) * f
}

fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Sample rate of [`CameraTrack`] and [`CursorPath`] along output time.
pub const MOTION_HZ: f64 = 120.0;
const DT: f32 = 1.0 / MOTION_HZ as f32;

fn sample_count(duration: f64) -> usize {
    if duration.is_finite() && duration > 0.0 {
        (duration * MOTION_HZ).ceil() as usize + 1
    } else {
        1
    }
}

/// Index and fraction of output time `t` in a sample list of length `len`.
fn sample_pos(len: usize, t: f64) -> (usize, usize, f32) {
    let x = if t.is_finite() { t * MOTION_HZ } else { 0.0 };
    let x = x.clamp(0.0, (len - 1) as f64);
    let i = x.floor() as usize;
    let j = (i + 1).min(len - 1);
    (i, j, (x - i as f64) as f32)
}

/// Precomputed camera along output time (120 Hz samples).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CameraTrack {
    samples: Vec<Camera>,
}

/// Raw cursor positions in source pixels, with button-press bookkeeping.
struct RawTrack<'a> {
    samples: &'a [CursorSample],
    sx: f32,
    sy: f32,
    /// (source time, newly pressed button bits)
    presses: Vec<(f64, u8)>,
    /// Source times at which the button state changes.
    transitions: Vec<f64>,
    /// Where the last lookups landed: timelines query times in order, so the next answer
    /// is usually at or just after the previous one (see [`Hint`]).
    pos_hint: Hint,
    sample_hint: Hint,
    press_hint: Hint,
    transition_hint: Hint,
}

/// Remembers the last index found in a sorted list, so lookups for increasing times step
/// forward instead of searching the whole list; other lookups fall back to a binary search.
/// Gives the same answer as `partition_point`; a hint made with `ordered: false` (a track
/// whose times go back somewhere) always searches, as before.
struct Hint {
    last: std::cell::Cell<usize>,
    ordered: bool,
}

impl Hint {
    fn new(ordered: bool) -> Self {
        Self {
            last: std::cell::Cell::new(0),
            ordered,
        }
    }

    /// `list.partition_point(pred)`.
    fn partition_point<T>(&self, list: &[T], pred: impl Fn(&T) -> bool) -> usize {
        const STEPS: usize = 16;
        if !self.ordered {
            return list.partition_point(pred);
        }
        let mut i = self.last.get().min(list.len());
        // The answer is at or after `i` only when everything before `i` matches.
        if i == 0 || pred(&list[i - 1]) {
            let mut steps = 0;
            while i < list.len() && pred(&list[i]) {
                i += 1;
                steps += 1;
                if steps == STEPS {
                    i += list[i..].partition_point(&pred);
                    break;
                }
            }
        } else {
            i = list[..i].partition_point(&pred);
        }
        self.last.set(i);
        i
    }
}

impl<'a> RawTrack<'a> {
    fn new(track: &'a CursorTrack, project: &VideoProject) -> Self {
        let sx = if track.width > 0 && project.width > 0 {
            project.width as f32 / track.width as f32
        } else {
            1.0
        };
        let sy = if track.height > 0 && project.height > 0 {
            project.height as f32 / track.height as f32
        } else {
            1.0
        };
        let ordered = track.samples.windows(2).all(|w| w[0].t <= w[1].t);
        let mut presses = Vec::new();
        let mut transitions = Vec::new();
        let mut prev = 0u8;
        for s in &track.samples {
            if s.buttons != prev {
                transitions.push(s.t);
                let new = s.buttons & !prev;
                if new != 0 {
                    presses.push((s.t, new));
                }
                prev = s.buttons;
            }
        }
        Self {
            samples: &track.samples,
            sx,
            sy,
            presses,
            transitions,
            pos_hint: Hint::new(ordered),
            sample_hint: Hint::new(ordered),
            press_hint: Hint::new(ordered),
            transition_hint: Hint::new(ordered),
        }
    }

    /// Index of the last sample at or before `t` (0 when `t` precedes every sample).
    fn index(&self, hint: &Hint, t: f64) -> usize {
        hint.partition_point(self.samples, |s| s.t <= t)
            .saturating_sub(1)
    }

    fn sample(&self, t: f64) -> &CursorSample {
        &self.samples[self.index(&self.sample_hint, t)]
    }

    /// Position at source time `t`. Samples are stored only on change, so the cursor holds
    /// still between samples and moves over at most the last 1/30 s before the next one.
    fn pos(&self, t: f64) -> (f32, f32) {
        let i = self.index(&self.pos_hint, t);
        let a = &self.samples[i];
        let (mut x, mut y) = (a.x, a.y);
        if let Some(b) = self.samples.get(i + 1)
            && t > a.t
        {
            let gap = (b.t - a.t).min(1.0 / 30.0);
            let start = b.t - gap;
            if gap > 0.0 && t > start {
                let f = ((t - start) / gap).clamp(0.0, 1.0) as f32;
                x = lerp(a.x, b.x, f);
                y = lerp(a.y, b.y, f);
            }
        }
        (x * self.sx, y * self.sy)
    }

    fn buttons(&self, t: f64) -> u8 {
        if self.samples.first().is_some_and(|s| t < s.t) {
            0
        } else {
            self.sample(t).buttons
        }
    }

    /// Distance in seconds from `t` to the nearest button transition.
    fn transition_distance(&self, t: f64) -> f64 {
        nearest_distance(&self.transitions, t, &self.transition_hint)
    }

    /// Latest press at or before `t`.
    fn last_press(&self, t: f64) -> Option<(f64, u8)> {
        let i = self.press_hint.partition_point(&self.presses, |p| p.0 <= t);
        i.checked_sub(1).map(|i| self.presses[i])
    }
}

fn nearest_distance(times: &[f64], t: f64, hint: &Hint) -> f64 {
    let i = hint.partition_point(times, |&x| x < t);
    let mut d = f64::INFINITY;
    if let Some(&x) = times.get(i) {
        d = d.min(x - t);
    }
    if let Some(&x) = i.checked_sub(1).and_then(|i| times.get(i)) {
        d = d.min(t - x);
    }
    d
}

/// The crop rectangle in source pixels (whole frame when unset or degenerate).
fn crop_rect(project: &VideoProject) -> Rect {
    project
        .crop
        .filter(|c| c.width >= 1.0 && c.height >= 1.0)
        .unwrap_or_else(|| {
            Rect::new(
                0.0,
                0.0,
                project.width.max(1) as f32,
                project.height.max(1) as f32,
            )
        })
}

/// A focus point for one cluster of clicks in normalised cropped coordinates.
struct Cluster {
    start: f64,
    x: f32,
    y: f32,
}

/// Greedy clusters of the presses inside `seg`: each cluster's bounding box stays within
/// 50 % × 70 % of the zoomed viewport.
fn clusters(raw: &RawTrack, seg: &ZoomSegment, crop: Rect) -> Vec<Cluster> {
    let view = 1.0 / seg.scale.max(1.0);
    let (max_w, max_h) = (view * 0.5, view * 0.7);
    let mut out = Vec::new();
    let mut bbox: Option<(f64, f32, f32, f32, f32)> = None;
    for &(t, _) in raw
        .presses
        .iter()
        .filter(|p| p.0 >= seg.start && p.0 <= seg.end)
    {
        let (px, py) = raw.pos(t);
        let x = (px - crop.x) / crop.width;
        let y = (py - crop.y) / crop.height;
        bbox = match bbox {
            Some((s, x0, y0, x1, y1)) => {
                let (nx0, ny0, nx1, ny1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                if nx1 - nx0 <= max_w && ny1 - ny0 <= max_h {
                    Some((s, nx0, ny0, nx1, ny1))
                } else {
                    out.push(Cluster {
                        start: s,
                        x: (x0 + x1) * 0.5,
                        y: (y0 + y1) * 0.5,
                    });
                    Some((t, x, y, x, y))
                }
            }
            None => Some((t, x, y, x, y)),
        };
    }
    if let Some((s, x0, y0, x1, y1)) = bbox {
        out.push(Cluster {
            start: s,
            x: (x0 + x1) * 0.5,
            y: (y0 + y1) * 0.5,
        });
    }
    out
}

/// Clamps a focus coordinate so the viewport stays inside the source, snapping to the edge
/// when the viewport would leave a margin smaller than 25 % of its size.
fn snap_focus(c: f32, scale: f32) -> f32 {
    let size = 1.0 / scale.max(1.0);
    let half = size * 0.5;
    let c = clamp_centre(c, half);
    if c - half < size * 0.25 {
        half
    } else if 1.0 - (c + half) < size * 0.25 {
        1.0 - half
    } else {
        c
    }
}

impl CameraTrack {
    /// Simulates the camera for the whole project: target `(1, centre)` outside zoom segments
    /// and `(segment.scale, focus)` inside; scale and centre are separate spring channels
    /// (preset from `project.motion.zoom`); while scale is within 0.0005 of 1 the centre
    /// jumps to its target; `instant` segments bypass the spring; disabled ones are ignored.
    /// `ZoomTarget::Cursor` focuses the current click cluster (or the smoothed cursor when
    /// there are no clicks, or the centre without a track), with edge snapping at 25 %.
    pub fn build(project: &VideoProject, cursor: Option<&CursorTrack>) -> CameraTrack {
        let pieces = pieces(project);
        let duration = pieces.last().map_or(0.0, Piece::out_end);
        let mut zooms: Vec<&ZoomSegment> = project
            .zooms
            .iter()
            .filter(|z| !z.disabled && z.end > z.start && z.scale.is_finite())
            .collect();
        zooms.sort_by(|a, b| a.start.total_cmp(&b.start));
        let spring = match project.motion.zoom {
            ZoomMotion::Focused => Spring::ZOOM_FOCUSED,
            ZoomMotion::Smooth => Spring::ZOOM_SMOOTH,
        };
        let crop = crop_rect(project);
        let raw = cursor
            .filter(|c| !c.samples.is_empty())
            .map(|c| RawTrack::new(c, project));
        let cluster_lists: Vec<Vec<Cluster>> = zooms
            .iter()
            .map(|z| match (&raw, z.target) {
                (Some(raw), ZoomTarget::Cursor) => clusters(raw, z, crop),
                _ => Vec::new(),
            })
            .collect();
        let follow = match (&raw, cursor) {
            (Some(_), Some(track))
                if zooms.iter().enumerate().any(|(i, z)| {
                    z.target == ZoomTarget::Cursor && cluster_lists[i].is_empty()
                }) =>
            {
                let style = CursorStyle {
                    smoothing: CursorSmoothing::Smooth,
                    hide_when_idle: false,
                    press_scale: false,
                    tilt: false,
                    loop_to_start: false,
                    click_effect: ClickEffect::None,
                    ..CursorStyle::default()
                };
                Some(CursorPath::build(track, &style, project))
            }
            _ => None,
        };

        let n = sample_count(duration);
        let mut samples = Vec::with_capacity(n);
        let mut scale = SpringState {
            value: 1.0,
            velocity: 0.0,
        };
        let mut cx = SpringState {
            value: 0.5,
            velocity: 0.0,
        };
        let mut cy = cx;
        let mut prev_instant = false;
        // Source time only grows with `k`: zooms that ended can be skipped for good, and
        // only those already started are candidates (the first match wins, as before).
        let (mut ended, mut started) = (0, 0);
        for k in 0..n {
            let t = k as f64 / MOTION_HZ;
            let s = piece_output_to_source(&pieces, project.trim_start, t);
            while ended < zooms.len() && zooms[ended].end <= s {
                ended += 1;
            }
            while started < zooms.len() && zooms[started].start <= s {
                started += 1;
            }
            let active = (ended..started).find(|&i| s >= zooms[i].start && s < zooms[i].end);
            let (target_scale, fx, fy, instant) = match active {
                None => (1.0, 0.5, 0.5, false),
                Some(i) => {
                    let z = zooms[i];
                    let target_scale = z.scale.clamp(1.0, 10.0);
                    let (fx, fy) = match z.target {
                        ZoomTarget::Point { x, y } => (x, y),
                        ZoomTarget::Cursor => {
                            let list = &cluster_lists[i];
                            if !list.is_empty() {
                                let ci = list
                                    .partition_point(|c| c.start - 0.3 <= s)
                                    .saturating_sub(1);
                                (list[ci].x, list[ci].y)
                            } else if let Some(state) = follow.as_ref().and_then(|f| f.sample(k)) {
                                (
                                    (state.x - crop.x) / crop.width,
                                    (state.y - crop.y) / crop.height,
                                )
                            } else {
                                (0.5, 0.5)
                            }
                        }
                    };
                    (
                        target_scale,
                        snap_focus(fx, target_scale),
                        snap_focus(fy, target_scale),
                        z.instant,
                    )
                }
            };
            let rest = |value| SpringState {
                value,
                velocity: 0.0,
            };
            if k == 0 || instant || prev_instant {
                scale = rest(if k == 0 && !instant {
                    1.0
                } else {
                    target_scale
                });
                cx = rest(fx);
                cy = rest(fy);
            } else {
                scale = spring.step(scale, target_scale, DT);
                if (scale.value - 1.0).abs() < 0.0005 {
                    cx = rest(fx);
                    cy = rest(fy);
                } else {
                    cx = spring.step(cx, fx, DT);
                    cy = spring.step(cy, fy, DT);
                }
            }
            prev_instant = instant;
            let sc = scale.value.max(1.0);
            let half = 0.5 / sc;
            samples.push(Camera {
                scale: sc,
                cx: clamp_centre(cx.value, half),
                cy: clamp_centre(cy.value, half),
            });
        }
        CameraTrack { samples }
    }

    /// Camera at output time `t` (lerp between samples; identity for an empty track).
    pub fn at(&self, t: f64) -> Camera {
        if self.samples.is_empty() {
            return Camera::IDENTITY;
        }
        let (i, j, f) = sample_pos(self.samples.len(), t);
        Camera::lerp(self.samples[i], self.samples[j], f)
    }

    /// Number of 120 Hz samples (0 for the default track).
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
}

const AUTO_LEAD: f64 = 0.3;
const AUTO_TAIL: f64 = 2.5;
const AUTO_MERGE_GAP: f64 = 2.5;
const AUTO_IGNORE_LAST: f64 = 1.0;
const AUTO_END_MARGIN: f64 = 0.8;
const AUTO_MIN_LEN: f64 = 0.5;
const DWELL_RADIUS: f32 = 0.02;
const DWELL_MIN: f64 = 0.45;
const DWELL_MAX: f64 = 2.6;
const DWELL_APART: f64 = 1.8;

/// Generated zoom segments (`target: Cursor`, magnification `scale`) for a source of
/// `duration` seconds. With clicks: each press opens `[t - 0.3, t + 2.5]`, gaps ≤ 2.5 s
/// merge, clicks in the last second are ignored, segments end ≥ 0.8 s before the end.
/// Without clicks: dwell detection (movement < 2 % of the frame for 0.45–2.6 s, ranked by
/// duration, ≥ 1.8 s apart). Ids start at 1; the caller renumbers to avoid clashes.
pub fn auto_zooms(track: &CursorTrack, duration: f64, scale: f32) -> Vec<ZoomSegment> {
    if !(duration.is_finite() && duration > 0.0) || track.samples.is_empty() {
        return Vec::new();
    }
    let scale = if scale.is_finite() {
        scale.clamp(1.2, 5.0)
    } else {
        2.0
    };
    let mut prev = 0u8;
    let mut presses = Vec::new();
    for s in &track.samples {
        if s.buttons & !prev != 0 && s.t <= duration - AUTO_IGNORE_LAST && s.t >= 0.0 {
            presses.push(s.t);
        }
        prev = s.buttons;
    }
    let ranges = if presses.is_empty() {
        dwell_ranges(track, duration)
    } else {
        let mut ranges: Vec<(f64, f64)> = Vec::new();
        for t in presses {
            let (s, e) = ((t - AUTO_LEAD).max(0.0), t + AUTO_TAIL);
            match ranges.last_mut() {
                Some(last) if s - last.1 <= AUTO_MERGE_GAP => last.1 = last.1.max(e),
                _ => ranges.push((s, e)),
            }
        }
        ranges
    };
    let limit = duration - AUTO_END_MARGIN;
    ranges
        .into_iter()
        .map(|(s, e)| (s, e.min(limit)))
        .filter(|(s, e)| e - s >= AUTO_MIN_LEN)
        .enumerate()
        .map(|(i, (start, end))| ZoomSegment {
            id: i as u64 + 1,
            start,
            end,
            scale,
            target: ZoomTarget::Cursor,
            instant: false,
            disabled: false,
        })
        .collect()
}

/// Zoom ranges around moments where the cursor rests, sorted by start.
fn dwell_ranges(track: &CursorTrack, duration: f64) -> Vec<(f64, f64)> {
    let samples = &track.samples;
    let frame = track.width.max(track.height).max(1) as f32;
    let radius = frame * DWELL_RADIUS;
    let mut candidates: Vec<(f64, f64)> = Vec::new();
    let mut i = 0;
    while i < samples.len() {
        let a = &samples[i];
        let mut j = i + 1;
        while j < samples.len() && (samples[j].x - a.x).hypot(samples[j].y - a.y) < radius {
            j += 1;
        }
        let end = samples.get(j).map_or(duration, |s| s.t).min(duration);
        let length = end - a.t;
        if (DWELL_MIN..=DWELL_MAX).contains(&length) && a.t <= duration - AUTO_IGNORE_LAST {
            candidates.push((a.t, end));
        }
        i = if length >= DWELL_MIN {
            j.max(i + 1)
        } else {
            i + 1
        };
    }
    candidates.sort_by(|a, b| {
        (b.1 - b.0)
            .total_cmp(&(a.1 - a.0))
            .then(a.0.total_cmp(&b.0))
    });
    let mut chosen: Vec<(f64, f64)> = Vec::new();
    for c in candidates {
        let apart = chosen
            .iter()
            .all(|o| c.0 >= o.1 + DWELL_APART || o.0 >= c.1 + DWELL_APART);
        if apart {
            chosen.push(c);
        }
    }
    chosen.sort_by(|a, b| a.0.total_cmp(&b.0));
    chosen
        .into_iter()
        .map(|(s, e)| ((s - AUTO_LEAD).max(0.0), e + 0.5))
        .collect()
}

/// The cursor as drawn at one instant.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CursorState {
    /// Tip position in (uncropped) source pixels.
    pub x: f32,
    pub y: f32,
    /// 0..1 (idle hiding).
    pub opacity: f32,
    /// Multiplier on top of `CursorStyle::size` (press scale).
    pub scale: f32,
    /// Lean in radians (0 unless `CursorStyle::tilt`).
    pub tilt: f32,
    /// A [`crate::cursor::shape`] id (arrow when `always_arrow`).
    pub shape: u8,
    /// Active click effect: progress 0..1 and button bit (1 left, 2 right, 4 middle).
    pub click: Option<(f32, u8)>,
}

/// Precomputed smoothed cursor along output time.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CursorPath {
    samples: Vec<CursorState>,
}

const BLEND_WINDOW: f64 = 0.15;
const SHAKE_WINDOW: f64 = 0.1;
const SHAKE_RADIUS: f32 = 0.015;
const PRESS_SCALE_TIME: f64 = 0.15;
const PRESS_SCALE_MIN: f32 = 0.85;
const CLICK_EFFECT_TIME: f64 = 0.5;
const FADE_IN: f32 = 0.15;
const FADE_OUT: f32 = 0.3;
const LOOP_TIME: f64 = 0.7;
const MAX_TILT: f32 = 0.25;

/// Drops small back-and-forth jitter: a sample whose neighbours within 100 ms are both
/// within 1.5 % of the frame of the sample before it is pulled back to that sample.
fn remove_shakes(track: &CursorTrack) -> Vec<CursorSample> {
    let mut out = track.samples.clone();
    let radius = track.width.max(track.height).max(1) as f32 * SHAKE_RADIUS;
    for j in 1..out.len().saturating_sub(1) {
        let a = out[j - 1];
        let b = track.samples[j + 1];
        let c = out[j];
        if b.t - a.t <= SHAKE_WINDOW
            && c.buttons == a.buttons
            && (b.x - a.x).hypot(b.y - a.y) < radius
            && (c.x - a.x).hypot(c.y - a.y) < radius
        {
            out[j].x = a.x;
            out[j].y = a.y;
        }
    }
    out
}

impl CursorPath {
    /// What a composed frame draws of the cursor: the styled pointer when the track allows
    /// it (editable recording, `Styled`), otherwise only the click effects, centred where the
    /// recorded pointer clicked. `None` when there is nothing to draw.
    pub fn for_project(project: &VideoProject, track: Option<&CursorTrack>) -> Option<CursorPath> {
        let track = track.filter(|t| !t.samples.is_empty())?;
        if project.cursor.mode == CursorMode::Styled && !track.cursor_in_video {
            return Some(Self::build(track, &project.cursor, project));
        }
        if project.cursor.click_effect == ClickEffect::None {
            return None;
        }
        let style = CursorStyle {
            smoothing: CursorSmoothing::Off,
            hide_when_idle: false,
            loop_to_start: false,
            ..project.cursor
        };
        let mut path = Self::build(track, &style, project);
        for s in &mut path.samples {
            s.opacity = 0.0;
        }
        Some(path)
    }

    /// Filters shakes (reversals < 1.5 % within 100 ms), runs the spring chosen by
    /// `style.smoothing` with lag compensation, blends back to the raw position ±150 ms
    /// around button transitions and during drags (tip exact at every press), and applies
    /// idle hiding, press scale, tilt and loop-to-start from `style`.
    pub fn build(track: &CursorTrack, style: &CursorStyle, project: &VideoProject) -> CursorPath {
        if track.samples.is_empty() {
            return CursorPath::default();
        }
        let filtered = CursorTrack {
            version: track.version,
            width: track.width,
            height: track.height,
            samples: remove_shakes(track),
            cursor_in_video: track.cursor_in_video,
        };
        let raw = RawTrack::new(&filtered, project);
        let exact = RawTrack::new(track, project);
        let pieces = pieces(project);
        let duration = pieces.last().map_or(0.0, Piece::out_end);
        let src = |t: f64| piece_output_to_source(&pieces, project.trim_start, t);
        let spring = match style.smoothing {
            CursorSmoothing::Off => None,
            CursorSmoothing::Rapid => Some(Spring::CURSOR_RAPID),
            CursorSmoothing::Medium => Some(Spring::CURSOR_MEDIUM),
            CursorSmoothing::Smooth => Some(Spring::CURSOR_SMOOTH),
        };
        let lead = spring.map_or(0.0, |s| f64::from(s.lead()));
        let frame_w = project.width.max(1) as f32;
        let n = sample_count(duration);
        let mut samples = Vec::with_capacity(n);

        let (x0, y0) = raw.pos(src(0.0));
        let mut sx = SpringState {
            value: x0,
            velocity: 0.0,
        };
        let mut sy = SpringState {
            value: y0,
            velocity: 0.0,
        };
        let mut opacity = 1.0f32;
        let mut last_move = src(0.0);
        let mut last_raw = (x0, y0);
        let mut tilt = SpringState::default();
        for k in 0..n {
            let t = k as f64 / MOTION_HZ;
            let s = src(t);
            let exact_pos = exact.pos(s);
            let (mut x, mut y) = match spring {
                None => raw.pos(s),
                Some(spring) => {
                    let (tx, ty) = raw.pos(src(t + lead));
                    if k > 0 {
                        sx = spring.step(sx, tx, DT);
                        sy = spring.step(sy, ty, DT);
                    }
                    (sx.value, sy.value)
                }
            };
            // Exact tip around presses/releases and for the whole of a drag.
            let w = if raw.buttons(s) != 0 {
                1.0
            } else {
                1.0 - smoothstep((raw.transition_distance(s) / BLEND_WINDOW) as f32)
            };
            if w > 0.0 {
                x = lerp(x, exact_pos.0, w);
                y = lerp(y, exact_pos.1, w);
                sx.value = x;
                sy.value = y;
            }

            let mut opacity_now = 1.0;
            if style.hide_when_idle {
                let moved = (exact_pos.0 - last_raw.0).hypot(exact_pos.1 - last_raw.1) > 0.5
                    || raw.buttons(s) != 0;
                if moved || k == 0 {
                    last_move = s;
                }
                let target = if s - last_move > f64::from(style.idle_delay.max(0.0)) {
                    0.0
                } else {
                    1.0
                };
                if k > 0 {
                    let rate = if target > opacity {
                        DT / FADE_IN
                    } else {
                        DT / FADE_OUT
                    };
                    opacity = if target > opacity {
                        (opacity + rate).min(target)
                    } else {
                        (opacity - rate).max(target)
                    };
                }
                opacity_now = opacity;
            }
            last_raw = exact_pos;

            let press = raw.last_press(s);
            let mut scale = 1.0;
            if style.press_scale
                && let Some((tp, _)) = press
            {
                let p = (s - tp) / PRESS_SCALE_TIME;
                if (0.0..1.0).contains(&p) {
                    scale = 1.0 - (1.0 - PRESS_SCALE_MIN) * (std::f32::consts::PI * p as f32).sin();
                }
            }
            let click = match press {
                Some((tp, bits)) if style.click_effect != ClickEffect::None => {
                    let p = (s - tp) / CLICK_EFFECT_TIME;
                    (0.0..1.0)
                        .contains(&p)
                        .then(|| (p as f32, 1u8 << bits.trailing_zeros().min(7)))
                }
                _ => None,
            };

            let tilt_now = if style.tilt {
                let target = (sx.velocity / (frame_w * 1.5)).clamp(-1.0, 1.0) * MAX_TILT;
                if k > 0 {
                    tilt = Spring::CURSOR_MEDIUM.step(tilt, target, DT);
                }
                tilt.value
            } else {
                0.0
            };

            if style.loop_to_start && duration > 0.0 {
                let f = smoothstep(((t - (duration - LOOP_TIME)) / LOOP_TIME) as f32);
                if f > 0.0 {
                    x = lerp(x, x0, f);
                    y = lerp(y, y0, f);
                }
            }

            let shape = if style.always_arrow {
                shape::ARROW
            } else {
                exact.sample(s).shape
            };
            samples.push(CursorState {
                x,
                y,
                opacity: opacity_now,
                scale,
                tilt: tilt_now,
                shape,
                click,
            });
        }
        CursorPath { samples }
    }

    fn sample(&self, k: usize) -> Option<&CursorState> {
        self.samples.get(k.min(self.samples.len().checked_sub(1)?))
    }

    /// Cursor at output time `t`; `None` for an empty track.
    pub fn at(&self, t: f64) -> Option<CursorState> {
        if self.samples.is_empty() {
            return None;
        }
        let (i, j, f) = sample_pos(self.samples.len(), t);
        let (a, b) = (&self.samples[i], &self.samples[j]);
        let click = match (a.click, b.click) {
            (Some((pa, ba)), Some((pb, bb))) if ba == bb && pb >= pa => Some((lerp(pa, pb, f), ba)),
            (c, _) => c,
        };
        Some(CursorState {
            x: lerp(a.x, b.x, f),
            y: lerp(a.y, b.y, f),
            opacity: lerp(a.opacity, b.opacity, f),
            scale: lerp(a.scale, b.scale, f),
            tilt: lerp(a.tilt, b.tilt, f),
            shape: if f < 0.5 { a.shape } else { b.shape },
            click,
        })
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cursor::CURSOR_TRACK_VERSION;
    use crate::video::{CursorMode, SpeedSegment};

    #[test]
    fn hinted_lookups_match_a_binary_search() {
        let sorted: Vec<f64> = (0..200).map(|i| f64::from(i / 3)).collect();
        let shuffled = [0.0, 2.0, 1.0, 3.0];
        for (list, ordered) in [(&sorted[..], true), (&shuffled[..], false)] {
            let hint = Hint::new(ordered);
            let queries = (0..400).map(|i| f64::from(i) * 0.2 - 3.0);
            for t in queries
                .clone()
                .chain(queries.rev())
                .chain([1.0, 70.0, 0.5, 1.0])
            {
                assert_eq!(
                    hint.partition_point(list, |&x| x <= t),
                    list.partition_point(|&x| x <= t),
                    "t = {t}"
                );
            }
        }
    }

    fn project(duration: f64) -> VideoProject {
        VideoProject::new("a.mp4".into(), duration, 1920, 1080)
    }

    fn sample(t: f64, x: f32, y: f32, buttons: u8) -> CursorSample {
        CursorSample {
            t,
            x,
            y,
            buttons,
            shape: shape::ARROW,
        }
    }

    fn track(samples: Vec<CursorSample>) -> CursorTrack {
        CursorTrack {
            version: CURSOR_TRACK_VERSION,
            width: 1920,
            height: 1080,
            samples,
            cursor_in_video: false,
        }
    }

    /// 60 Hz track moving on a Lissajous path with a click every `click_every` seconds.
    fn moving_track(duration: f64, click_every: f64) -> CursorTrack {
        let n = (duration * 60.0) as usize;
        let mut samples = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f64 / 60.0;
            let x = 960.0 + 700.0 * (t * 0.7).sin() as f32;
            let y = 540.0 + 400.0 * (t * 1.1).cos() as f32;
            let phase = t % click_every;
            let buttons = u8::from(phase < 0.1);
            samples.push(sample(t, x, y, buttons));
        }
        track(samples)
    }

    fn zoom(id: u64, start: f64, end: f64, scale: f32, target: ZoomTarget) -> ZoomSegment {
        ZoomSegment {
            id,
            start,
            end,
            scale,
            target,
            instant: false,
            disabled: false,
        }
    }

    #[test]
    fn spring_converges_for_every_damping() {
        for spring in [
            Spring::ZOOM_FOCUSED,
            Spring::ZOOM_SMOOTH,
            Spring::CURSOR_RAPID,
            Spring::new(0.5, 0.3),
            Spring::new(0.5, 2.5),
        ] {
            let mut s = SpringState::default();
            for _ in 0..(120 * 6) {
                s = spring.step(s, 10.0, 1.0 / 120.0);
            }
            assert!((s.value - 10.0).abs() < 1e-3, "{spring:?} {s:?}");
            assert!(s.velocity.abs() < 1e-2, "{spring:?} {s:?}");
        }
    }

    #[test]
    fn spring_is_step_size_independent() {
        for spring in [
            Spring::ZOOM_FOCUSED,
            Spring::new(0.4, 0.5),
            Spring::new(0.4, 1.8),
        ] {
            let start = SpringState {
                value: 0.0,
                velocity: 3.0,
            };
            let once = spring.step(start, 1.0, 0.2);
            let mut many = start;
            for _ in 0..40 {
                many = spring.step(many, 1.0, 0.005);
            }
            assert!((once.value - many.value).abs() < 1e-4, "{spring:?}");
            assert!((once.velocity - many.velocity).abs() < 1e-3, "{spring:?}");
            let huge = spring.step(start, 1.0, 1e4);
            assert!(huge.value.is_finite() && (huge.value - 1.0).abs() < 1e-3);
        }
        let snap = Spring::new(0.0, 1.0).step(SpringState::default(), 4.0, 0.01);
        assert_eq!(snap.value, 4.0);
    }

    #[test]
    fn time_mapping_with_trim_cuts_and_speed() {
        let mut p = project(20.0);
        p.set_trim(1.0, 19.0);
        p.add_cut(5.0, 7.0);
        p.speeds.push(SpeedSegment {
            start: 10.0,
            end: 14.0,
            rate: 2.0,
        });
        // 1..5 (4 s), 7..10 (3 s), 10..14 at 2x (2 s), 14..19 (5 s)
        assert!((output_duration(&p) - 14.0).abs() < 1e-9);
        assert!((p.output_duration() - 14.0).abs() < 1e-9);
        assert_eq!(output_to_source(&p, 0.0), 1.0);
        assert!((output_to_source(&p, 4.5) - 7.5).abs() < 1e-9);
        assert!((output_to_source(&p, 8.0) - 12.0).abs() < 1e-9);
        assert!((output_to_source(&p, 10.0) - 15.0).abs() < 1e-9);
        assert_eq!(output_to_source(&p, 100.0), 19.0);
        assert_eq!(output_to_source(&p, -3.0), 1.0);
        assert_eq!(source_to_output(&p, 6.0), None);
        assert_eq!(source_to_output(&p, 0.5), None);
        for t in [0.0, 2.0, 4.5, 7.25, 9.0, 13.9] {
            let s = output_to_source(&p, t);
            assert!((source_to_output(&p, s).unwrap() - t).abs() < 1e-9, "{t}");
        }
        let plain = project(10.0);
        assert_eq!(output_to_source(&plain, 3.0), 3.0);
        assert_eq!(source_to_output(&plain, 3.0), Some(3.0));
    }

    #[test]
    fn camera_visible_stays_inside() {
        let c = Camera {
            scale: 2.0,
            cx: 0.95,
            cy: -1.0,
        };
        assert_eq!(c.visible(), Rect::new(0.5, 0.0, 0.5, 0.5));
        assert_eq!(Camera::IDENTITY.visible(), Rect::new(0.0, 0.0, 1.0, 1.0));
        let shrink = Camera {
            scale: 0.5,
            cx: 0.1,
            cy: 0.9,
        };
        assert_eq!(shrink.visible(), Rect::new(0.0, 0.0, 1.0, 1.0));
    }

    #[test]
    fn camera_zooms_in_and_out_and_never_leaves_the_source() {
        let mut p = project(12.0);
        p.zooms
            .push(zoom(1, 2.0, 6.0, 2.5, ZoomTarget::Point { x: 0.9, y: 0.1 }));
        let track = moving_track(12.0, 1.7);
        p.zooms.push(zoom(2, 8.0, 11.0, 3.0, ZoomTarget::Cursor));
        let cam = CameraTrack::build(&p, Some(&track));
        assert_eq!(cam.at(0.0), Camera::IDENTITY);
        assert_eq!(cam.at(1.9), Camera::IDENTITY);
        let mid = cam.at(5.0);
        assert!((mid.scale - 2.5).abs() < 0.01, "{mid:?}");
        // Point (0.9, 0.1) snaps to the top-right corner.
        let v = mid.visible();
        assert!((v.right() - 1.0).abs() < 1e-3 && v.y.abs() < 1e-3, "{v:?}");
        assert!((cam.at(7.9).scale - 1.0).abs() < 0.01);
        for (k, &c) in cam.samples.iter().enumerate() {
            let half = 0.5 / c.scale;
            assert!(c.scale >= 1.0);
            assert!(
                c.cx - half >= -1e-6 && c.cx + half <= 1.0 + 1e-6,
                "{k} {c:?}"
            );
            assert!(
                c.cy - half >= -1e-6 && c.cy + half <= 1.0 + 1e-6,
                "{k} {c:?}"
            );
        }
    }

    #[test]
    fn camera_sequential_and_random_access_agree() {
        let mut p = project(10.0);
        p.add_cut(3.0, 4.0);
        p.zooms.push(zoom(1, 1.0, 5.0, 2.0, ZoomTarget::Cursor));
        let track = moving_track(10.0, 0.9);
        let cam = CameraTrack::build(&p, Some(&track));
        let times: Vec<f64> = (0..900).map(|i| i as f64 / 97.0).collect();
        let seq: Vec<Camera> = times.iter().map(|&t| cam.at(t)).collect();
        let mut order: Vec<usize> = (0..times.len()).collect();
        order.sort_by_key(|&i| (i * 7919) % times.len());
        for i in order {
            assert_eq!(cam.at(times[i]), seq[i]);
        }
        assert_eq!(CameraTrack::build(&p, Some(&track)), cam);
        assert_eq!(CameraTrack::default().at(3.0), Camera::IDENTITY);
    }

    #[test]
    fn instant_and_disabled_segments() {
        let mut p = project(6.0);
        let mut z = zoom(1, 1.0, 3.0, 2.0, ZoomTarget::Point { x: 0.5, y: 0.5 });
        z.instant = true;
        p.zooms.push(z);
        p.zooms.push(ZoomSegment {
            disabled: true,
            ..zoom(2, 4.0, 5.0, 4.0, ZoomTarget::Cursor)
        });
        let cam = CameraTrack::build(&p, None);
        assert_eq!(cam.at(1.0).scale, 2.0);
        assert_eq!(cam.at(3.0).scale, 1.0);
        assert_eq!(cam.at(4.5), Camera::IDENTITY);
    }

    #[test]
    fn cursor_zoom_targets_click_cluster() {
        let mut p = project(10.0);
        p.zooms.push(zoom(1, 1.0, 6.0, 2.0, ZoomTarget::Cursor));
        let mut samples = vec![sample(0.0, 100.0, 100.0, 0)];
        // Two clicks close together near (0.6, 0.4) of the frame.
        for (t, x, y) in [(2.0, 1150.0, 430.0), (3.0, 1170.0, 450.0)] {
            samples.push(sample(t, x, y, 1));
            samples.push(sample(t + 0.1, x, y, 0));
        }
        samples.push(sample(3.5, 10.0, 10.0, 0));
        let cam = CameraTrack::build(&p, Some(&track(samples)));
        let c = cam.at(5.5);
        assert!((c.cx - 1160.0 / 1920.0).abs() < 0.01, "{c:?}");
        assert!((c.cy - 440.0 / 1080.0).abs() < 0.01, "{c:?}");
    }

    #[test]
    fn auto_zoom_single_click() {
        let t = track(vec![
            sample(0.0, 10.0, 10.0, 0),
            sample(4.0, 10.0, 10.0, 1),
            sample(4.1, 10.0, 10.0, 0),
        ]);
        let z = auto_zooms(&t, 20.0, 2.0);
        assert_eq!(z.len(), 1);
        assert!((z[0].start - 3.7).abs() < 1e-9 && (z[0].end - 6.5).abs() < 1e-9);
        assert_eq!(
            (z[0].id, z[0].scale, z[0].target),
            (1, 2.0, ZoomTarget::Cursor)
        );
    }

    #[test]
    fn auto_zoom_merges_close_clicks_and_ignores_trailing() {
        let t = track(vec![
            sample(1.0, 0.0, 0.0, 1),
            sample(1.1, 0.0, 0.0, 0),
            sample(5.0, 0.0, 0.0, 1),
            sample(5.1, 0.0, 0.0, 0),
            sample(12.0, 0.0, 0.0, 2),
            sample(12.1, 0.0, 0.0, 0),
            sample(19.5, 0.0, 0.0, 1),
            sample(19.6, 0.0, 0.0, 0),
        ]);
        let z = auto_zooms(&t, 20.0, 9.0);
        let ranges: Vec<(f64, f64)> = z.iter().map(|z| (z.start, z.end)).collect();
        assert_eq!(ranges.len(), 2, "{ranges:?}");
        assert!((ranges[0].0 - 0.7).abs() < 1e-9 && (ranges[0].1 - 7.5).abs() < 1e-9);
        assert!((ranges[1].0 - 11.7).abs() < 1e-9 && (ranges[1].1 - 14.5).abs() < 1e-9);
        assert_eq!(z[1].id, 2);
        assert_eq!(z[0].scale, 5.0);
        // A click near the end is capped 0.8 s before the end.
        let late = track(vec![sample(17.5, 0.0, 0.0, 1), sample(17.6, 0.0, 0.0, 0)]);
        let z = auto_zooms(&late, 20.0, 2.0);
        assert!((z[0].end - 19.2).abs() < 1e-9);
    }

    #[test]
    fn auto_zoom_without_clicks_uses_dwell() {
        let mut samples = Vec::new();
        let mut t = 0.0;
        // Moving, then resting 1.5 s at (500, 500), moving, resting 0.2 s, moving, resting
        // 1.0 s, then idle for a long time (longer than 2.6 s is not a dwell).
        let mut push_move = |t: &mut f64, from: f32, to: f32| {
            for i in 0..30 {
                let x = from + (to - from) * i as f32 / 29.0;
                samples.push(sample(*t, x, x, 0));
                *t += 1.0 / 60.0;
            }
        };
        push_move(&mut t, 0.0, 500.0);
        t += 1.5;
        push_move(&mut t, 500.0, 900.0);
        t += 0.2;
        push_move(&mut t, 900.0, 1300.0);
        push_move(&mut t, 1300.0, 600.0);
        push_move(&mut t, 600.0, 1300.0);
        t += 1.0;
        push_move(&mut t, 1300.0, 200.0);
        let rest1 = samples[29].t;
        let tr = track(samples);
        assert!(!tr.has_clicks());
        let z = auto_zooms(&tr, t + 10.0, 2.0);
        assert_eq!(z.len(), 2, "{z:?}");
        assert!((z[0].start - (rest1 - 0.3)).abs() < 0.05, "{z:?}");
        assert!(z[0].end < z[1].start);
        assert!(auto_zooms(&track(vec![]), 10.0, 2.0).is_empty());
    }

    #[test]
    fn cursor_tip_is_exact_at_presses() {
        let p = project(30.0);
        let tr = moving_track(30.0, 1.3);
        for smoothing in [
            CursorSmoothing::Rapid,
            CursorSmoothing::Medium,
            CursorSmoothing::Smooth,
        ] {
            let style = CursorStyle {
                mode: CursorMode::Styled,
                smoothing,
                ..CursorStyle::default()
            };
            let path = CursorPath::build(&tr, &style, &p);
            let raw = RawTrack::new(&tr, &p);
            for &(t, _) in &raw.presses {
                let c = path.at(t).unwrap();
                let (x, y) = raw.pos(t);
                let d = (c.x - x).hypot(c.y - y);
                assert!(d <= 2.0, "{smoothing:?} t={t} off by {d}");
                assert!(c.scale <= 1.0);
            }
        }
    }

    #[test]
    fn cursor_smoothing_follows_without_lag() {
        let p = project(10.0);
        let tr = moving_track(10.0, 100.0);
        let style = CursorStyle {
            smoothing: CursorSmoothing::Medium,
            press_scale: false,
            ..CursorStyle::default()
        };
        let path = CursorPath::build(&tr, &style, &p);
        let raw = RawTrack::new(&tr, &p);
        let mut worst = 0.0f32;
        for i in 120..1100 {
            let t = i as f64 / 120.0;
            let c = path.at(t).unwrap();
            let (x, y) = raw.pos(t);
            worst = worst.max((c.x - x).hypot(c.y - y));
        }
        // ~550 px/s motion: lag compensation keeps the smoothed tip close to the raw one.
        assert!(worst < 25.0, "worst {worst}");
    }

    #[test]
    fn cursor_idle_hiding_click_effect_and_loop() {
        let p = project(10.0);
        let tr = track(vec![
            sample(0.0, 100.0, 100.0, 0),
            sample(0.5, 200.0, 200.0, 0),
            sample(6.0, 210.0, 200.0, 1),
            sample(6.05, 210.0, 200.0, 0),
            sample(6.5, 800.0, 600.0, 0),
        ]);
        let style = CursorStyle {
            mode: CursorMode::Styled,
            hide_when_idle: true,
            idle_delay: 2.0,
            click_effect: ClickEffect::Ripple,
            loop_to_start: true,
            ..CursorStyle::default()
        };
        let path = CursorPath::build(&tr, &style, &p);
        assert_eq!(path.at(1.0).unwrap().opacity, 1.0);
        assert_eq!(path.at(4.0).unwrap().opacity, 0.0);
        assert!(path.at(6.3).unwrap().opacity > 0.9);
        let c = path.at(6.25).unwrap();
        assert_eq!(c.click.map(|c| c.1), Some(1));
        assert!((c.click.unwrap().0 - 0.5).abs() < 0.02);
        assert_eq!(path.at(7.0).unwrap().click, None);
        let end = path.at(10.0).unwrap();
        assert!((end.x - 100.0).abs() < 0.5 && (end.y - 100.0).abs() < 0.5);
        assert_eq!(CursorPath::default().at(1.0), None);
        assert!(CursorPath::build(&track(vec![]), &style, &p).is_empty());
    }

    #[test]
    fn shakes_are_filtered() {
        let mut samples = vec![sample(0.0, 500.0, 500.0, 0)];
        for i in 1..30 {
            let jitter = if i % 2 == 0 { 0.0 } else { 6.0 };
            samples.push(sample(i as f64 / 60.0, 500.0 + jitter, 500.0, 0));
        }
        samples.push(sample(0.5, 500.0, 500.0, 0));
        let filtered = remove_shakes(&track(samples));
        assert!(filtered.iter().all(|s| s.x == 500.0));
    }

    #[test]
    fn ten_minute_timelines_build_quickly() {
        let mut p = project(600.0);
        let tr = moving_track(600.0, 3.0);
        p.zooms = auto_zooms(&tr, 600.0, 2.0);
        assert!(!p.zooms.is_empty());
        p.cursor.mode = CursorMode::Styled;
        let start = std::time::Instant::now();
        let cam = CameraTrack::build(&p, Some(&tr));
        let path = CursorPath::build(&tr, &p.cursor, &p);
        let elapsed = start.elapsed();
        assert_eq!(cam.len(), path.len());
        // Target is 50 ms optimised (measured ~25 ms); generous bound for loaded CI machines.
        let budget = if cfg!(debug_assertions) { 3000 } else { 150 };
        eprintln!("10-minute timelines: {elapsed:?}");
        assert!(elapsed.as_millis() < budget, "{elapsed:?}");
    }
}
