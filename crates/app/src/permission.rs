//! Explainer shown when the OS refuses screen capture. Owner: capture-ux agent.

use crate::PermissionWindow;
use crate::app::App;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    static WINDOW: RefCell<Option<PermissionWindow>> = const { RefCell::new(None) };
    /// What to capture once access was granted.
    static RETRY: RefCell<Option<(Rc<App>, Option<crate::cli::CaptureMode>)>> =
        const { RefCell::new(None) };
}

/// Wayland: takes one screenshot while this window is in front, so the desktop can show
/// its one-time permission dialog; on success continues with the capture that failed.
fn request_while_in_front(w: &PermissionWindow) {
    w.set_body("Waiting for your desktop's permission dialog…".into());
    let weak = w.as_weak();
    std::thread::spawn(move || {
        // The user asked for it here: let the desktop ask again even after an earlier Deny.
        #[cfg(target_os = "linux")]
        snaptern_capture::reset_denied_screenshot_permission(crate::desktop_entry::APP_ID);
        let ok = snaptern_capture::capture_all_displays().is_ok();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(w) = weak.upgrade() else { return };
            if !ok {
                w.set_body(
                    "Screenshots weren't allowed. Choose Allow Screenshots and then Allow in the system dialog."
                        .into(),
                );
                return;
            }
            let _ = w.hide();
            crate::toast::show("Screenshots allowed");
            if let Some((app, mode)) = RETRY.with(|r| r.borrow_mut().take()) {
                let mode = mode.unwrap_or(crate::cli::CaptureMode::Area);
                // Give the window time to disappear before the screen is frozen.
                slint::Timer::single_shot(std::time::Duration::from_millis(250), move || {
                    crate::capture_flow::start(&app, mode, Some(0));
                });
            }
        });
    });
}

struct Text {
    body: &'static str,
    steps: &'static [&'static str],
    primary: &'static str,
    can_open: bool,
}

fn platform_text() -> Text {
    if cfg!(target_os = "macos") {
        Text {
            body: "macOS only lets apps capture the screen after you allow it in System Settings.",
            steps: &[
                "Open System Settings › Privacy & Security › Screen & System Audio Recording.",
                "Turn on Snaptern.",
                "Quit and reopen Snaptern when macOS asks.",
            ],
            primary: "Open System Settings",
            can_open: true,
        }
    } else if cfg!(target_os = "linux") && snaptern_capture::is_wayland() {
        Text {
            body: "Your desktop asks once before an app may take screenshots, and it can only ask while that app is in front.",
            steps: &[
                "Choose Allow Screenshots below.",
                "Choose Allow in the system dialog. Snaptern then captures without asking again.",
            ],
            primary: "Allow Screenshots",
            can_open: true,
        }
    } else {
        Text {
            body: "The system refused to let Snaptern capture the screen.",
            steps: &[
                "Check that screen capture isn't blocked by a security or privacy policy.",
                "Choose Try Again.",
            ],
            primary: "",
            can_open: false,
        }
    }
}

fn fill(w: &PermissionWindow) {
    let t = platform_text();
    w.set_body(t.body.into());
    let steps: Vec<SharedString> = t.steps.iter().map(|s| (*s).into()).collect();
    w.set_steps(ModelRc::new(VecModel::from(steps)));
    w.set_primary_text(t.primary.into());
    w.set_can_open_settings(t.can_open);
}

/// Opens the explainer. `retry` runs when the user chooses Try Again.
pub fn show(app: &Rc<App>, retry: Option<crate::cli::CaptureMode>) {
    WINDOW.with(|cell| {
        if cell.borrow().is_none() {
            let Ok(w) = PermissionWindow::new() else {
                return;
            };
            fill(&w);
            let weak = w.as_weak();
            w.on_open_settings(move || {
                if cfg!(target_os = "linux") && snaptern_capture::is_wayland() {
                    if let Some(w) = weak.upgrade() {
                        request_while_in_front(&w);
                    }
                } else {
                    open_settings();
                }
            });
            let weak = w.as_weak();
            w.on_dismiss(move || {
                if let Some(w) = weak.upgrade() {
                    let _ = w.hide();
                }
            });
            *cell.borrow_mut() = Some(w);
        }
        let borrow = cell.borrow();
        let Some(w) = borrow.as_ref() else { return };
        RETRY.with(|r| *r.borrow_mut() = Some((app.clone(), retry)));
        let app = app.clone();
        let weak = w.as_weak();
        w.on_retry(move || {
            if let Some(w) = weak.upgrade() {
                let _ = w.hide();
            }
            let mode = retry.unwrap_or(crate::cli::CaptureMode::Area);
            crate::capture_flow::start(&app, mode, Some(0));
        });
        fill(w);
        let _ = w.show();
        {
            use slint::winit_030::WinitWindowAccessor;
            w.window().with_winit_window(|win| win.focus_window());
        }
    });
}

pub fn open_settings() {
    #[cfg(target_os = "macos")]
    {
        let url = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";
        if let Err(e) = std::process::Command::new("open").arg(url).spawn() {
            log::warn!("opening System Settings failed: {e}");
        }
    }
}

/// Demo state for `--screenshots`.
pub fn shots(shot: crate::shots::Shot) {
    if let Ok(w) = PermissionWindow::new() {
        // Always show the macOS wording: it's the platform where this window matters most.
        w.set_body(
            "macOS only lets apps capture the screen after you allow it in System Settings.".into(),
        );
        let steps: Vec<SharedString> = [
            "Open System Settings › Privacy & Security › Screen & System Audio Recording.",
            "Turn on Snaptern.",
            "Quit and reopen Snaptern when macOS asks.",
        ]
        .iter()
        .map(|s| (*s).into())
        .collect();
        w.set_steps(ModelRc::new(VecModel::from(steps)));
        shot("permission", w.window(), 480, 330);
    }
}
