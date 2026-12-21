//! Click highlights drawn into the frames while recording (Wayland, where every frame passes
//! through Snaptern on its way to ffmpeg), so the saved video shows them without an export.
//!
//! Clicks come from Snaptern's GNOME Shell extension (any input device, also virtual ones)
//! or, without it, from the mice in `/dev/input` placed at the stream's cursor position.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a ring stays visible.
pub(crate) const MARK_LIFE: Duration = Duration::from_millis(900);
const RING_RGB: [u8; 3] = [255, 184, 0];

/// A click at stream pixel `x`, `y`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Mark {
    pub at: Instant,
    pub x: f32,
    pub y: f32,
}

pub(crate) type ClickMarks = Arc<Mutex<Vec<Mark>>>;

/// The marks visible at `now`; drops the expired ones.
pub(crate) fn live(marks: &ClickMarks, now: Instant) -> Vec<Mark> {
    let mut m = marks.lock().unwrap_or_else(|e| e.into_inner());
    m.retain(|k| now.saturating_duration_since(k.at) < MARK_LIFE);
    m.iter().copied().filter(|k| k.at <= now).collect()
}

/// Draws each mark as an expanding ring with a soft dot into a tightly packed 4-byte-per-pixel
/// frame: solid for the first 40 % of its life, then fading. A thin dark edge keeps it
/// visible on light, colored and amber backgrounds alike. `bgr` is true for BGRx/BGRA frames.
pub(crate) fn draw(frame: &mut [u8], width: usize, marks: &[Mark], now: Instant, bgr: bool) {
    if width == 0 {
        return;
    }
    let height = frame.len() / 4 / width;
    let scale = (width.max(height) as f32 / 1280.0).clamp(1.0, 3.0);
    let [r, g, b] = RING_RGB;
    let color = if bgr { [b, g, r] } else { [r, g, b] };
    for m in marks {
        let t = (now.saturating_duration_since(m.at).as_secs_f32() / MARK_LIFE.as_secs_f32())
            .clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - t) * (1.0 - t);
        let radius = (12.0 + 22.0 * ease) * scale;
        let half = 3.0 * scale;
        let edge = 1.5 * scale;
        let fade = if t < 0.4 { 1.0 } else { 1.0 - (t - 0.4) / 0.6 };
        let dot = 9.0 * scale;
        let reach = radius + half + edge + 1.0;
        let x0 = (m.x - reach).floor().max(0.0) as usize;
        let y0 = (m.y - reach).floor().max(0.0) as usize;
        let x1 = ((m.x + reach).ceil().max(0.0) as usize).min(width);
        let y1 = ((m.y + reach).ceil().max(0.0) as usize).min(height);
        for py in y0..y1 {
            for px in x0..x1 {
                let d = ((px as f32 + 0.5 - m.x).powi(2) + (py as f32 + 0.5 - m.y).powi(2)).sqrt();
                let off = (d - radius).abs();
                let ring = (half + 0.5 - off).clamp(0.0, 1.0) * 0.95 * fade;
                let dark = (half + edge + 0.5 - off).clamp(0.0, 1.0) * 0.4 * fade;
                let fill = (dot + 0.5 - d).clamp(0.0, 1.0) * 0.45 * fade;
                let i = (py * width + px) * 4;
                if dark > 0.0 {
                    for c in 0..3 {
                        let v = frame[i + c] as f32;
                        frame[i + c] = (v * (1.0 - dark)).round() as u8;
                    }
                }
                let a = ring.max(fill);
                if a <= 0.0 {
                    continue;
                }
                for c in 0..3 {
                    let v = frame[i + c] as f32;
                    frame[i + c] = (v + (color[c] as f32 - v) * a).round() as u8;
                }
            }
        }
    }
}

/// Maps compositor (stage) coordinates into stream pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct StageMap {
    pub x: f64,
    pub y: f64,
    pub sx: f64,
    pub sy: f64,
}

impl StageMap {
    /// The map for a stream of `width`×`height` pixels showing the stage rect `rect`.
    pub fn for_rect(rect: (i32, i32, i32, i32), width: u32, height: u32) -> StageMap {
        StageMap {
            x: rect.0 as f64,
            y: rect.1 as f64,
            sx: width as f64 / rect.2.max(1) as f64,
            sy: height as f64 / rect.3.max(1) as f64,
        }
    }

    fn apply(&self, x: f64, y: f64) -> (f32, f32) {
        (
            ((x - self.x) * self.sx) as f32,
            ((y - self.y) * self.sy) as f32,
        )
    }
}

/// Where clicks come from.
#[cfg(target_os = "linux")]
pub(crate) enum ClickSource {
    /// The GNOME Shell extension; positions in stage coordinates.
    Shell(StageMap),
    /// `/dev/input` buttons at the stream's cursor position (cursor metadata).
    Evdev(super::cursor::CursorFeed),
}

/// Collects clicks into [`ClickMarks`] on a thread until dropped.
#[cfg(target_os = "linux")]
pub(crate) struct ClickPoller {
    stop: Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

#[cfg(target_os = "linux")]
impl ClickPoller {
    /// The best click source here: the Shell extension when `stage` is known, else evdev with
    /// the stream's cursor `feed`. `None` when neither works.
    pub fn source(
        stage: Option<StageMap>,
        feed: Option<&super::cursor::CursorFeed>,
    ) -> Option<ClickSource> {
        if let Some(map) = stage
            && crate::gnome_shell::available()
        {
            return Some(ClickSource::Shell(map));
        }
        let feed = feed?;
        super::cursor::evdev::Buttons::open().map(|_| ClickSource::Evdev(Arc::clone(feed)))
    }

    pub fn start(source: ClickSource, marks: ClickMarks) -> Option<ClickPoller> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("click-marks".into())
            .spawn(move || {
                let push = |m: Mark| marks.lock().unwrap_or_else(|e| e.into_inner()).push(m);
                match source {
                    ClickSource::Shell(map) => {
                        log::debug!("click highlights from GNOME Shell, stage map {map:?}");
                        let mut failures = 0;
                        while !flag.load(Ordering::Relaxed) {
                            match crate::gnome_shell::pointer() {
                                Ok(state) => {
                                    failures = 0;
                                    for e in state.edges.iter().filter(|e| e.down && e.bit <= 2) {
                                        let (x, y) = map.apply(e.x, e.y);
                                        log::debug!(
                                            "click at stage {},{} → frame {x:.0},{y:.0}",
                                            e.x,
                                            e.y
                                        );
                                        push(Mark {
                                            at: e.instant(&state),
                                            x,
                                            y,
                                        });
                                    }
                                }
                                Err(e) => {
                                    log::debug!("pointer: {e}");
                                    failures += 1;
                                    if failures == 20 {
                                        log::warn!("click highlights stopped: {e}");
                                        return;
                                    }
                                }
                            }
                            std::thread::sleep(Duration::from_millis(40));
                        }
                    }
                    ClickSource::Evdev(feed) => {
                        let Some(mut buttons) = super::cursor::evdev::Buttons::open() else {
                            return;
                        };
                        while !flag.load(Ordering::Relaxed) {
                            let (_, edges) = buttons.poll();
                            if edges.iter().any(|e| e.down && e.bit <= 2) {
                                let f = *feed.lock().unwrap_or_else(|e| e.into_inner());
                                if f.valid {
                                    push(Mark {
                                        at: Instant::now(),
                                        x: f.x as f32,
                                        y: f.y as f32,
                                    });
                                }
                            }
                            std::thread::sleep(Duration::from_millis(16));
                        }
                    }
                }
            })
            .ok()?;
        Some(ClickPoller {
            stop,
            handle: Some(handle),
        })
    }
}

#[cfg(target_os = "linux")]
impl Drop for ClickPoller {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rings_are_drawn_around_the_click_and_fade_out() {
        let (w, h) = (200usize, 120usize);
        let start = Instant::now();
        let marks = [Mark {
            at: start,
            x: 100.0,
            y: 60.0,
        }];
        let mut frame = vec![0u8; w * h * 4];
        draw(
            &mut frame,
            w,
            &marks,
            start + Duration::from_millis(100),
            false,
        );
        let px = |f: &[u8], x: usize, y: usize| {
            let i = (y * w + x) * 4;
            [f[i], f[i + 1], f[i + 2]]
        };
        // The dot at the center is tinted toward the ring color (red channel strongest).
        let c = px(&frame, 100, 60);
        assert!(c[0] > 60 && c[0] > c[2], "{c:?}");
        // Far corners stay untouched.
        assert_eq!(px(&frame, 0, 0), [0, 0, 0]);
        // Somewhere on the ring the color is strong.
        let strongest = (0..w).map(|x| px(&frame, x, 60)[0]).max().unwrap();
        assert!(strongest > 150);
        // BGR frames get the channels swapped.
        let mut bgr = vec![0u8; w * h * 4];
        draw(
            &mut bgr,
            w,
            &marks,
            start + Duration::from_millis(100),
            true,
        );
        assert_eq!(px(&bgr, 100, 60)[2], c[0]);
        // After its life the mark is gone.
        let shared: ClickMarks = Arc::new(Mutex::new(marks.to_vec()));
        assert!(live(&shared, start + MARK_LIFE + Duration::from_millis(1)).is_empty());
        assert_eq!(live(&shared, start).len(), 0);
    }

    #[test]
    fn clicks_near_edges_do_not_panic() {
        let mut frame = vec![0u8; 10 * 10 * 4];
        let now = Instant::now();
        for (x, y) in [(-5.0, -5.0), (9.9, 9.9), (500.0, 3.0)] {
            draw(&mut frame, 10, &[Mark { at: now, x, y }], now, false);
        }
    }

    #[test]
    fn stage_map_scales_into_the_stream() {
        let m = StageMap::for_rect((100, 50, 400, 300), 800, 600);
        assert_eq!(m.apply(300.0, 200.0), (400.0, 300.0));
    }
}
