//! Scrolling capture: grab a fixed screen area repeatedly while the user scrolls, then
//! stitch the frames into one tall image. Owner: capture-ux agent.

use crate::ScrollingHud;
use crate::app::App;
use crate::window_flags::{Flags, with_flags};
use slint::ComponentHandle;
use snaptern_capture::DisplayInfo;
use snaptern_core::Rect;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

const INTERVAL: Duration = Duration::from_millis(120);
/// Upper bound on kept frames (memory guard: ~200 × a 1000×800 area ≈ 640 MB worst case
/// is avoided by also capping the stitched height in the capture crate).
const MAX_FRAMES: usize = 120;

enum Stitched {
    Cancelled,
    /// No frames, or frames that don't line up.
    Nothing,
    /// The stitched image; `true` when the frame limit ended the capture.
    Image(image::RgbaImage, bool),
}

type Outcome = Result<Stitched, String>;

struct Session {
    app: Rc<App>,
    hud: ScrollingHud,
    stop: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    frames: Arc<AtomicUsize>,
    height: Arc<AtomicUsize>,
    worker: Option<JoinHandle<Outcome>>,
    poll: slint::Timer,
    scale: f32,
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

pub fn start(app: &Rc<App>, display: DisplayInfo, rect: Rect, scale: f32) {
    if SESSION.with(|s| s.borrow().is_some()) {
        return;
    }
    // Inactive: Space, Page Down and the arrow keys must keep reaching the page that is
    // being scrolled. Done and Cancel stay clickable.
    let Ok(hud) = with_flags(Flags::TOAST, ScrollingHud::new) else {
        return;
    };
    // Below the area when there is room, else above it, else at the bottom of the screen.
    let hud_h = 76.0;
    let (dx, dy) = (display.x as f32, display.y as f32);
    let below = rect.bottom() + 8.0;
    let y = if below + hud_h <= display.height as f32 {
        below
    } else if rect.y - hud_h - 8.0 >= 0.0 {
        rect.y - hud_h - 8.0
    } else {
        display.height as f32 - hud_h - 24.0
    };
    hud.window().set_position(slint::LogicalPosition::new(
        dx + rect.x + (rect.width - 380.0).max(0.0) / 2.0,
        dy + y,
    ));
    hud.on_done(|| finish(false));
    hud.on_cancel(|| finish(true));
    if let Err(e) = with_flags(Flags::TOAST, || hud.show()) {
        log::warn!("scrolling HUD: {e}");
    }

    let stop = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));
    let frames = Arc::new(AtomicUsize::new(0));
    let height = Arc::new(AtomicUsize::new(0));
    let worker = {
        let (stop, cancelled, frames, height) = (
            stop.clone(),
            cancelled.clone(),
            frames.clone(),
            height.clone(),
        );
        let id = display.id;
        std::thread::Builder::new()
            .name("snaptern-scroll".into())
            .spawn(move || capture_loop(id, rect, scale, &stop, &cancelled, &frames, &height))
            .ok()
    };
    let poll = slint::Timer::default();
    poll.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(100),
        poll_worker,
    );
    SESSION.with(|s| {
        *s.borrow_mut() = Some(Session {
            app: app.clone(),
            hud,
            stop,
            cancelled,
            frames,
            height,
            worker,
            poll,
            scale,
        })
    });
}

fn capture_loop(
    display: u32,
    rect: Rect,
    scale: f32,
    stop: &AtomicBool,
    cancelled: &AtomicBool,
    count: &AtomicUsize,
    height: &AtomicUsize,
) -> Outcome {
    // Give the HUD a moment to appear and the user to start scrolling.
    std::thread::sleep(Duration::from_millis(150));
    let mut frames: Vec<image::RgbaImage> = Vec::new();
    while !stop.load(Ordering::Relaxed) && frames.len() < MAX_FRAMES {
        let shot = snaptern_capture::capture_display(display).map_err(|e| e.to_string())?;
        let (iw, ih) = shot.image.dimensions();
        if let Some((x, y, w, h)) = crate::selection::to_physical(rect, scale, iw, ih) {
            let frame = image::imageops::crop_imm(&shot.image, x, y, w, h).to_image();
            if frames.last().is_none_or(|last| differs(last, &frame)) {
                frames.push(frame);
                count.store(frames.len(), Ordering::Relaxed);
                if frames.len() % 4 == 1
                    && let Some(st) = snaptern_capture::stitch_vertical(&frames)
                {
                    height.store(st.height() as usize, Ordering::Relaxed);
                }
            }
        }
        std::thread::sleep(INTERVAL);
    }
    if cancelled.load(Ordering::Relaxed) {
        return Ok(Stitched::Cancelled);
    }
    let truncated = frames.len() >= MAX_FRAMES;
    Ok(match snaptern_capture::stitch_vertical(&frames) {
        Some(img) => Stitched::Image(img, truncated),
        None => Stitched::Nothing,
    })
}

/// Cheap change detection on a sparse pixel grid.
fn differs(a: &image::RgbaImage, b: &image::RgbaImage) -> bool {
    if a.dimensions() != b.dimensions() {
        return true;
    }
    let (w, h) = a.dimensions();
    let step_x = (w / 64).max(1);
    let step_y = (h / 64).max(1);
    (0..h).step_by(step_y as usize).any(|y| {
        (0..w)
            .step_by(step_x as usize)
            .any(|x| a.get_pixel(x, y) != b.get_pixel(x, y))
    })
}

fn poll_worker() {
    let done = SESSION.with(|s| {
        let s = s.borrow();
        let Some(s) = s.as_ref() else { return false };
        s.hud.set_frames(s.frames.load(Ordering::Relaxed) as i32);
        s.hud.set_height_px(s.height.load(Ordering::Relaxed) as i32);
        s.worker.as_ref().is_none_or(|w| w.is_finished())
    });
    if done {
        // Defer: the poll timer can't be dropped from inside its own callback.
        slint::Timer::single_shot(Duration::ZERO, complete);
    }
}

fn finish(cancel: bool) {
    SESSION.with(|s| {
        if let Some(s) = s.borrow().as_ref() {
            s.cancelled.store(cancel, Ordering::Relaxed);
            s.stop.store(true, Ordering::Relaxed);
            let _ = s.hud.hide();
        }
    });
}

fn complete() {
    let Some(mut session) = SESSION.with(|s| s.borrow_mut().take()) else {
        return;
    };
    session.poll.stop();
    let _ = session.hud.hide();
    let outcome = session
        .worker
        .take()
        .map(|w| {
            w.join()
                .unwrap_or_else(|_| Err("capture thread panicked".into()))
        })
        .unwrap_or(Ok(Stitched::Nothing));
    match outcome {
        Ok(Stitched::Image(img, truncated)) => {
            crate::capture_flow::after_capture(&session.app, img, session.scale);
            if truncated {
                crate::toast::show_info(&format!(
                    "Scrolling capture stopped at its limit of {MAX_FRAMES} frames"
                ));
            }
        }
        Ok(Stitched::Cancelled) => {}
        Ok(Stitched::Nothing) => {
            crate::toast::show_error("Nothing to stitch — scroll the area slowly while capturing")
        }
        Err(e) => crate::toast::show_error(&format!("Scrolling capture failed: {e}")),
    }
}

/// Demo state for `--screenshots`.
pub fn shots(shot: crate::shots::Shot) {
    if let Ok(w) = ScrollingHud::new() {
        w.set_frames(14);
        w.set_stage_width(480.0);
        w.set_stage_height(80.0);
        w.set_height_px(4380);
        w.set_backdrop(crate::imaging::to_slint(&crate::shots::demo_image(
            960, 160,
        )));
        shot("scrolling-hud", w.window(), 480, 80);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn change_detection() {
        let a = image::RgbaImage::from_pixel(100, 100, image::Rgba([0, 0, 0, 255]));
        let mut b = a.clone();
        assert!(!differs(&a, &b));
        for x in 0..100 {
            b.put_pixel(x, 50, image::Rgba([255, 255, 255, 255]));
        }
        assert!(differs(&a, &b));
    }
}
