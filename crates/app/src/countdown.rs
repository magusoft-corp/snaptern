//! Big-number countdown HUD before delayed captures and recordings. Owner: capture-ux agent.

use crate::CountdownWindow;
use crate::window_flags::{Flags, with_flags};
use slint::ComponentHandle;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// Time between hiding the countdown and running the capture, so the HUD is gone from
/// the screen (compositor fade-out) before pixels are grabbed.
const SETTLE: Duration = Duration::from_millis(180);

thread_local! {
    /// The countdown on screen, its timer and its id.
    static ACTIVE: RefCell<Option<(CountdownWindow, slint::Timer, u64)>> =
        const { RefCell::new(None) };
    static NEXT_ID: Cell<u64> = const { Cell::new(1) };
}

pub fn is_running() -> bool {
    ACTIVE.with(|a| a.borrow().is_some())
}

/// The id of the countdown on screen (each [`run_with_hint`] starts a new one).
pub fn current() -> Option<u64> {
    ACTIVE.with(|a| a.borrow().as_ref().map(|(_, _, id)| *id))
}

/// Shows a `seconds` countdown (1–10) centered on the display under the cursor, then runs
/// `then`. Esc or a click cancels.
pub fn run(seconds: u32, then: impl FnOnce() + 'static) {
    run_with_hint(seconds, None, then);
}

/// Like [`run`], with a line of advice under the number (e.g. how to stop a recording).
pub fn run_with_hint(seconds: u32, hint: Option<String>, then: impl FnOnce() + 'static) {
    let seconds = seconds.clamp(1, 10);
    cancel();
    let Ok(window) = with_flags(Flags::HUD, CountdownWindow::new) else {
        then();
        return;
    };
    window.set_seconds(seconds as i32);
    window.set_total(seconds as i32);
    let (w, h) = if hint.is_some() {
        (300.0, 300.0)
    } else {
        (220.0, 220.0)
    };
    window.set_hint(hint.unwrap_or_default().into());
    if let Some(d) = crate::capture_flow::display_under_cursor() {
        window.window().set_position(slint::LogicalPosition::new(
            d.x as f32 + (d.width as f32 - w) / 2.0,
            d.y as f32 + (d.height as f32 - h) / 2.0,
        ));
    }
    window.on_cancel(|| {
        cancel();
        crate::recording::release_unused_camera();
    });
    if with_flags(Flags::HUD, || window.show()).is_err() {
        then();
        return;
    }
    let remaining = Rc::new(Cell::new(seconds));
    let then = RefCell::new(Some(then));
    let weak = window.as_weak();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(1),
        move || {
            let left = remaining.get().saturating_sub(1);
            remaining.set(left);
            if let Some(w) = weak.upgrade() {
                w.set_seconds(left as i32);
            }
            if left == 0 {
                let f = then.borrow_mut().take();
                if let Some(f) = f {
                    // Dropping the timer from inside its own callback is not allowed;
                    // defer the cleanup and the capture.
                    slint::Timer::single_shot(Duration::ZERO, cancel);
                    slint::Timer::single_shot(SETTLE, f);
                }
            }
        },
    );
    let id = NEXT_ID.with(|n| n.replace(n.get() + 1));
    ACTIVE.with(|a| *a.borrow_mut() = Some((window, timer, id)));
}

pub fn cancel() {
    if let Some((w, timer, _)) = ACTIVE.with(|a| a.borrow_mut().take()) {
        timer.stop();
        let _ = w.hide();
    }
}

/// Cancels the countdown `id` if it is still the one on screen.
pub fn cancel_if(id: u64) {
    if current() == Some(id) {
        cancel();
    }
}

/// Demo state for `--screenshots`.
pub fn shots(shot: crate::shots::Shot) {
    if let Ok(w) = CountdownWindow::new() {
        w.set_seconds(3);
        w.set_total(5);
        w.set_backdrop(crate::imaging::to_slint(&crate::shots::demo_image(
            640, 640,
        )));
        shot("countdown", w.window(), 320, 320);
        w.set_hint(
            "The recording controls stay hidden so they aren't recorded. \
             Press Ctrl+Shift+5 or use the tray icon to stop."
                .into(),
        );
        shot("countdown-hint", w.window(), 320, 320);
    }
}
