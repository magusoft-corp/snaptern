//! Floating confirmation toast ("Copied to clipboard") shown after captures that leave no
//! window open. Owner: capture-ux agent.

use crate::ToastWindow;
use crate::window_flags::{Flags, with_flags};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::time::Duration;

/// How long a toast stays up: errors and notes need more reading time than "Copied".
const DONE_FOR: Duration = Duration::from_millis(1800);
const INFO_FOR: Duration = Duration::from_millis(3200);
const ERROR_FOR: Duration = Duration::from_millis(4500);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Done = 0,
    Error = 1,
    Info = 2,
}

struct State {
    window: ToastWindow,
    timer: slint::Timer,
}

thread_local! {
    static TOAST: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Toast confirming that something was done (green check mark).
pub fn show(text: &str) {
    show_styled(text, None, Kind::Done);
}

/// Toast for something that went wrong (red warning glyph, stays up longer).
pub fn show_error(text: &str) {
    show_styled(text, None, Kind::Error);
}

/// Neutral note: nothing failed, but nothing was done either ("No text found").
pub fn show_info(text: &str) {
    show_styled(text, None, Kind::Info);
}

/// Toast with a color dot instead of the check mark (color picker).
pub fn show_with_swatch(text: &str, swatch: Option<slint::Color>) {
    show_styled(text, swatch, Kind::Done);
}

fn show_styled(text: &str, swatch: Option<slint::Color>, kind: Kind) {
    if kind == Kind::Error {
        log::warn!("{text}");
    } else {
        log::info!("{text}");
    }
    let visible_for = match kind {
        Kind::Done => DONE_FOR,
        Kind::Info => INFO_FOR,
        Kind::Error => ERROR_FOR,
    };
    TOAST.with(|t| {
        let mut t = t.borrow_mut();
        if t.is_none() {
            let Ok(window) = with_flags(Flags::TOAST, ToastWindow::new) else {
                return;
            };
            *t = Some(State {
                window,
                timer: slint::Timer::default(),
            });
        }
        let Some(state) = t.as_ref() else { return };
        let w = &state.window;
        w.set_text(text.into());
        w.set_kind(kind as i32);
        w.set_swatch(swatch.unwrap_or(slint::Color::from_argb_u8(0, 0, 0, 0)));
        w.set_shown(true);
        if let Err(e) = with_flags(Flags::TOAST, || w.show()) {
            log::warn!("toast: {e}");
            return;
        }
        if let Some(d) = crate::capture_flow::display_under_cursor() {
            let win = w.window();
            let width = win.size().to_logical(win.scale_factor()).width.max(160.0);
            win.set_position(slint::LogicalPosition::new(
                d.x as f32 + (d.width as f32 - width) / 2.0,
                d.y as f32 + d.height as f32 - 140.0,
            ));
        }
        let weak = w.as_weak();
        state
            .timer
            .start(slint::TimerMode::SingleShot, visible_for, move || {
                if let Some(w) = weak.upgrade() {
                    let _ = w.hide();
                }
            });
    });
}

/// Demo state for `--screenshots`.
pub fn shots(shot: crate::shots::Shot) {
    if let Ok(w) = ToastWindow::new() {
        w.set_text("Copied to clipboard".into());
        w.set_stage_width(360.0);
        w.set_stage_height(80.0);
        w.set_backdrop(crate::imaging::to_slint(&crate::shots::demo_image(
            720, 160,
        )));
        shot("toast", w.window(), 360, 80);
        w.set_text("Copied #FF3B30".into());
        w.set_swatch(slint::Color::from_rgb_u8(0xff, 0x3b, 0x30));
        shot("toast-color", w.window(), 360, 80);
        w.set_swatch(slint::Color::from_argb_u8(0, 0, 0, 0));
        w.set_kind(Kind::Info as i32);
        w.set_text("No text found".into());
        shot("toast-info", w.window(), 360, 80);
        w.set_kind(Kind::Error as i32);
        w.set_stage_width(560.0);
        w.set_stage_height(100.0);
        w.set_text(
            "Snaptern isn't allowed to save in ~/Pictures/Screenshots. Choose another folder in Settings › General."
                .into(),
        );
        shot("toast-error", w.window(), 560, 100);
    }
}
