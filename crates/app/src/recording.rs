//! Screen recording session and its floating HUD (timer, pause, stop, discard).
//! Owner: capture-ux agent.

use crate::RecordingHud;
use crate::app::App;
use crate::window_flags::{Flags, with_flags};
use slint::ComponentHandle;
use snaptern_capture::{RecordConfig, RecordTarget, Recorder};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// Approximate HUD window size (logical px) used for placement before it is shown.
const HUD_SIZE: (f32, f32) = (262.0, 72.0);

struct Active {
    recorder: Recorder,
    hud: RecordingHud,
    timer: slint::Timer,
}

thread_local! {
    static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
}

pub fn is_active() -> bool {
    ACTIVE.with(|a| a.borrow().is_some())
}

/// Starts recording `target` with the recording settings and shows the HUD.
pub fn start(app: &Rc<App>, target: RecordTarget) {
    if is_active() {
        return;
    }
    let settings = app.settings.borrow().clone();
    let size = match &target {
        RecordTarget::Region { width, height, .. } => (*width, *height),
        _ => (0, 0),
    };
    let output =
        crate::capture_flow::save_path(&settings, "Recording", "mp4", size, chrono::Local::now());
    if let Some(dir) = output.parent()
        && let Err(e) = std::fs::create_dir_all(dir)
    {
        crate::toast::show(&format!("Can't create {}: {e}", dir.display()));
        return;
    }
    let config = RecordConfig {
        target: target.clone(),
        fps: settings.record_fps.clamp(1, 120),
        microphone: settings.record_microphone,
        system_audio: settings.record_system_audio,
        show_cursor: true,
        cursor: Some(settings.record_cursor),
        output,
    };
    let recorder = match Recorder::start(config) {
        Ok(r) => r,
        Err(e) => {
            crate::capture_flow::handle_error(app, e);
            return;
        }
    };
    // E.g. a Wayland compositor without cursor metadata (the cursor goes into the video).
    if let Some(w) = recorder.warnings().first() {
        crate::toast::show(&format!("Recording: {w}"));
    }
    app.settings.borrow_mut().counter = settings.counter + 1;
    app.save_settings();

    let Ok(hud) = with_flags(Flags::HUD, RecordingHud::new) else {
        return;
    };
    place_hud(&hud, &target);
    {
        let app = app.clone();
        hud.on_stop(move || {
            let app = app.clone();
            slint::Timer::single_shot(Duration::ZERO, move || stop(&app));
        });
    }
    hud.on_discard(|| slint::Timer::single_shot(Duration::ZERO, discard));
    hud.on_toggle_pause(toggle_pause);
    if let Err(e) = with_flags(Flags::HUD, || hud.show()) {
        log::warn!("recording HUD: {e}");
    }

    let blink = Rc::new(Cell::new(true));
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(500),
        move || {
            ACTIVE.with(|a| {
                if let Some(a) = a.borrow().as_ref() {
                    blink.set(!blink.get());
                    a.hud.set_blink(blink.get());
                    a.hud.set_paused(a.recorder.is_paused());
                    a.hud
                        .set_elapsed(format_elapsed(a.recorder.elapsed()).into());
                }
            })
        },
    );
    ACTIVE.with(|a| {
        *a.borrow_mut() = Some(Active {
            recorder,
            hud,
            timer,
        })
    });
    crate::tray::set_recording(true);
}

/// Top center of the recorded display, or just outside a recorded region.
fn place_hud(hud: &RecordingHud, target: &RecordTarget) {
    let displays = snaptern_capture::displays().unwrap_or_default();
    let _ = hud;
    let (w, h) = (HUD_SIZE.0, HUD_SIZE.1);
    let pos = match target {
        RecordTarget::Region {
            display,
            x,
            y,
            width,
            height,
        } => {
            let d = displays.iter().find(|d| d.id == *display);
            let bottom = d.map_or(f32::MAX, |d| (d.y + d.height as i32) as f32);
            let top = d.map_or(0.0, |d| d.y as f32);
            let cx = *x as f32 + *width as f32 / 2.0 - w / 2.0;
            let below = (*y + *height as i32) as f32 + 6.0;
            if below + h <= bottom {
                Some((cx, below))
            } else if *y as f32 - h - 6.0 >= top {
                Some((cx, *y as f32 - h - 6.0))
            } else {
                Some((cx, below.min(bottom - h - 12.0)))
            }
        }
        RecordTarget::Display(id) => displays
            .iter()
            .find(|d| d.id == *id)
            .map(|d| (d.x as f32 + (d.width as f32 - w) / 2.0, d.y as f32 + 36.0)),
        RecordTarget::Window(_) => crate::capture_flow::primary_display()
            .map(|d| (d.x as f32 + (d.width as f32 - w) / 2.0, d.y as f32 + 36.0)),
    };
    if let Some((x, y)) = pos {
        hud.window().set_position(slint::LogicalPosition::new(x, y));
    }
}

pub fn format_elapsed(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

fn toggle_pause() {
    ACTIVE.with(|a| {
        if let Some(a) = a.borrow_mut().as_mut() {
            if a.recorder.is_paused() {
                a.recorder.resume();
            } else {
                a.recorder.pause();
            }
            a.hud.set_paused(a.recorder.is_paused());
        }
    });
}

fn take() -> Option<Recorder> {
    let active = ACTIVE.with(|a| a.borrow_mut().take())?;
    active.timer.stop();
    let _ = active.hud.hide();
    crate::tray::set_recording(false);
    Some(active.recorder)
}

/// Stops the recording and opens it in the video editor.
pub fn stop(app: &Rc<App>) {
    let Some(recorder) = take() else { return };
    match recorder.stop() {
        Ok(path) => {
            app.add_recent(path.clone());
            crate::video::open(app, &path);
        }
        Err(e) => crate::toast::show(&format!("Recording failed: {e}")),
    }
}

/// Stops the recording and deletes the file.
pub fn discard() {
    let Some(recorder) = take() else { return };
    match recorder.stop() {
        Ok(path) => {
            let _ = std::fs::remove_file(&path);
            crate::toast::show("Recording discarded");
        }
        Err(e) => log::warn!("discarding recording: {e}"),
    }
}

/// Demo state for `--screenshots` (see shots.rs).
pub fn shots(app: &Rc<App>, shot: crate::shots::Shot) {
    let _ = app;
    if let Ok(w) = RecordingHud::new() {
        crate::settings_window::track_appearance(app, &w);
        w.set_elapsed("01:27".into());
        w.set_stage_width(320.0);
        w.set_stage_height(80.0);
        w.set_backdrop(crate::imaging::to_slint(&crate::shots::demo_image(
            640, 160,
        )));
        shot("recording-hud", w.window(), 320, 80);
        w.set_paused(true);
        shot("recording-hud-paused", w.window(), 320, 80);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_format() {
        assert_eq!(format_elapsed(Duration::from_secs(0)), "00:00");
        assert_eq!(format_elapsed(Duration::from_secs(87)), "01:27");
        assert_eq!(format_elapsed(Duration::from_secs(3725)), "1:02:05");
    }
}
