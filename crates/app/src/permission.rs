//! Explainer shown when the OS refuses screen capture. Owner: capture-ux agent.

use crate::PermissionWindow;
use crate::app::App;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    static WINDOW: RefCell<Option<PermissionWindow>> = const { RefCell::new(None) };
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
            body: "On Wayland, screen capture goes through your desktop's screen-sharing dialog, and it was cancelled or denied.",
            steps: &[
                "Choose Try Again and allow screen sharing in the system dialog.",
                "If no dialog appears, install xdg-desktop-portal and the portal for your desktop (GNOME, KDE or wlroots).",
            ],
            primary: "",
            can_open: false,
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
            w.on_open_settings(|| {
                open_settings();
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
        let app = app.clone();
        let weak = w.as_weak();
        w.on_retry(move || {
            if let Some(w) = weak.upgrade() {
                let _ = w.hide();
            }
            let mode = retry.unwrap_or(crate::cli::CaptureMode::Area);
            crate::capture_flow::start(&app, mode, 0);
        });
        let _ = w.show();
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
