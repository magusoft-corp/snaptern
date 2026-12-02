//! First-run welcome: screen-capture permission, launch at login, shortcut overview.
//! Shown once (until `settings.onboarded`), in place of the Home window.

use crate::app::App;
use crate::{WelcomeShortcut, WelcomeWindow};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    static WINDOW: RefCell<Option<WelcomeWindow>> = const { RefCell::new(None) };
}

const ALLOWED: i32 = 1;
const PENDING: i32 = 2;
const DENIED: i32 = 3;

/// Whether the first-run welcome should be shown instead of the Home window.
pub fn needed(app: &App) -> bool {
    !app.settings.borrow().onboarded
}

fn screen_detail(state: i32) -> &'static str {
    if cfg!(target_os = "macos") {
        match state {
            ALLOWED => "Snaptern may capture your screen.",
            PENDING => {
                "Turn on Snaptern in System Settings › Privacy & Security › Screen & System Audio Recording."
            }
            _ => "macOS asks you once to let Snaptern capture the screen.",
        }
    } else if cfg!(target_os = "linux") && snaptern_capture::is_wayland() {
        match state {
            ALLOWED => "Your desktop allows Snaptern to take screenshots.",
            PENDING => "Confirm the request in your desktop's dialog…",
            DENIED => "The request was denied. Try again and choose Allow.",
            _ => "Your desktop asks you once to allow screenshots.",
        }
    } else {
        "No extra permission is needed on this system."
    }
}

fn initial_state() -> i32 {
    if cfg!(target_os = "macos") {
        if snaptern_capture::has_permission() {
            ALLOWED
        } else {
            0
        }
    } else if cfg!(target_os = "linux") && snaptern_capture::is_wayland() {
        0
    } else {
        ALLOWED
    }
}

fn set_state(w: &WelcomeWindow, state: i32) {
    w.set_screen_state(state);
    w.set_screen_detail(screen_detail(state).into());
}

/// `conflicts` in Settings › Shortcuts order (see [`crate::shortcut_conflicts::check`]).
fn shortcut_rows(
    app: &App,
    conflicts: &[Option<crate::shortcut_conflicts::Conflict>],
) -> Vec<WelcomeShortcut> {
    let h = app.settings.borrow().hotkeys.clone();
    [
        (h.capture_area, "Capture an area", 0),
        (h.capture_screen, "Capture the screen", 1),
        (h.capture_window, "Capture a window", 2),
        (h.repeat_area, "Capture the last area again", 3),
        (h.record_screen, "Record the screen", 4),
        (h.ocr_area, "Copy text from the screen", 5),
        (h.color_picker, "Pick a color", 6),
    ]
    .into_iter()
    .filter(|(keys, _, _)| !keys.is_empty())
    .map(|(keys, label, i)| WelcomeShortcut {
        keys: crate::settings_window::format_shortcut(&keys).into(),
        label: label.into(),
        warning: conflicts
            .get(i)
            .and_then(Option::as_ref)
            // Just the owner ("Used by GNOME"); Settings shows the details.
            .map(|c| format!("Used by {}", c.owner.split(" (").next().unwrap_or_default()))
            .unwrap_or_default()
            .into(),
    })
    .collect()
}

fn login_detail() -> &'static str {
    if cfg!(target_os = "macos") {
        "Start Snaptern quietly in the menu bar so the shortcuts always work."
    } else if cfg!(windows) {
        "Start Snaptern quietly in the system tray so the shortcuts always work."
    } else {
        "Start Snaptern quietly in the background so the shortcuts always work."
    }
}

fn shortcuts_detail() -> &'static str {
    if cfg!(target_os = "linux") && snaptern_capture::is_wayland() {
        "Your desktop may ask you to confirm them. Change them any time in Settings."
    } else {
        "They work from any app. Change them any time in Settings."
    }
}

pub fn open(app: &Rc<App>) {
    WINDOW.with(|cell| {
        if let Some(w) = cell.borrow().as_ref() {
            let _ = w.show();
            return;
        }
        let Ok(w) = WelcomeWindow::new() else {
            crate::home::open(app);
            return;
        };
        crate::chrome::install(&w);
        crate::settings_window::track_appearance(app, &w);
        set_state(&w, initial_state());
        w.set_launch_at_login(app.settings.borrow().launch_at_login);
        let conflicts = crate::shortcut_conflicts::check(app);
        w.set_shortcuts(ModelRc::new(VecModel::from(shortcut_rows(app, &conflicts))));
        w.set_shortcuts_detail(shortcuts_detail().into());
        w.set_login_detail(login_detail().into());
        w.set_can_open_settings(cfg!(target_os = "macos"));
        let agents = Rc::new(crate::agents::welcome_offer());
        if !agents.is_empty() {
            w.set_agents_offer(true);
            w.set_agents_detail(crate::agents::welcome_detail(&agents).into());
        }

        let weak = w.as_weak();
        w.on_request_screen(move || {
            let Some(w) = weak.upgrade() else { return };
            request_screen(&w);
        });
        w.on_open_settings(crate::permission::open_settings);
        let app4 = app.clone();
        let weak = w.as_weak();
        let offered = agents.clone();
        w.on_relaunch(move || {
            if let Some(w) = weak.upgrade() {
                finish(&app4, w.get_launch_at_login());
                finish_agents(&app4, &offered, w.get_agents_enabled());
            }
            app4.relaunch();
        });
        let weak = w.as_weak();
        let app2 = app.clone();
        w.on_done(move || {
            if let Some(w) = weak.upgrade() {
                finish(&app2, w.get_launch_at_login());
                finish_agents(&app2, &agents, w.get_agents_enabled());
                let _ = w.hide();
            }
        });
        let app3 = app.clone();
        w.window().on_close_requested(move || {
            let on = WINDOW.with(|c| c.borrow().as_ref().is_none_or(|w| w.get_launch_at_login()));
            finish(&app3, on);
            slint::CloseRequestResponse::HideWindow
        });
        let _ = w.show();
        // In front on first launch: the desktop may ask to confirm the shortcuts now.
        #[cfg(target_os = "linux")]
        crate::wl_clipboard::attach(w.window());
        crate::hotkeys::bind_now();
        // The window manager places the window after it is shown.
        let weak = w.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(700), move || {
            if let Some(w) = weak.upgrade() {
                let win = w.window();
                let pos = win.position().to_logical(win.scale_factor());
                let size = win.size().to_logical(win.scale_factor());
                log::info!(
                    "welcome window shown at {},{} size {}x{}",
                    pos.x,
                    pos.y,
                    size.width,
                    size.height
                );
            }
        });
        *cell.borrow_mut() = Some(w);
    });
}

fn request_screen(w: &WelcomeWindow) {
    if cfg!(target_os = "macos") {
        if snaptern_capture::request_permission() {
            set_state(w, ALLOWED);
        } else {
            // macOS shows its prompt (first time) or expects the user in System Settings;
            // the grant only takes effect after a restart.
            set_state(w, PENDING);
            w.set_needs_restart(true);
        }
        return;
    }
    // Wayland: a first portal screenshot makes the desktop ask (and remember) the grant.
    set_state(w, PENDING);
    let weak = w.as_weak();
    std::thread::spawn(move || {
        #[cfg(target_os = "linux")]
        snaptern_capture::reset_denied_screenshot_permission(crate::desktop_entry::APP_ID);
        let ok = snaptern_capture::capture_all_displays().is_ok();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(w) = weak.upgrade() {
                set_state(&w, if ok { ALLOWED } else { DENIED });
            }
        });
    });
}

/// Sets Snaptern up in the offered agents when the step was left on ("Get Started" is the
/// click; closing the window registers nothing).
fn finish_agents(app: &Rc<App>, offered: &[&'static snaptern_agents::Client], enabled: bool) {
    if !offered.is_empty() {
        crate::agents::welcome_finish(app, offered.to_vec(), enabled);
    }
}

fn finish(app: &Rc<App>, launch_at_login: bool) {
    if app.settings.borrow().onboarded {
        return;
    }
    {
        let mut s = app.settings.borrow_mut();
        s.onboarded = true;
        s.launch_at_login = launch_at_login;
    }
    log::info!("welcome finished: launch at login = {launch_at_login}");
    if !crate::settings_window::set_launch_at_login(launch_at_login) {
        log::warn!("could not change the login item");
    }
    app.save_settings();
    crate::home::open(app);
}

/// Demo state for `--screenshots`.
pub fn shots(app: &Rc<App>, shot: crate::shots::Shot) {
    if let Ok(w) = WelcomeWindow::new() {
        set_state(&w, 0);
        // Show the macOS-style first-run state: permission still to be granted.
        w.set_screen_detail("macOS asks you once to let Snaptern capture the screen.".into());
        w.set_shortcuts(ModelRc::new(VecModel::from(shortcut_rows(app, &[]))));
        w.set_shortcuts_detail(shortcuts_detail().into());
        w.set_login_detail(login_detail().into());
        shot("welcome", w.window(), 540, 600);
        set_state(&w, ALLOWED);
        shot("welcome-allowed", w.window(), 540, 600);
        // macOS after asking: the grant needs a restart.
        w.set_screen_state(PENDING);
        w.set_can_open_settings(true);
        w.set_screen_detail(
            "Turn on Snaptern in System Settings › Privacy & Security › Screen & System Audio Recording."
                .into(),
        );
        w.set_needs_restart(true);
        shot("welcome-restart", w.window(), 540, 600);
        let mut conflicts = vec![None; 7];
        conflicts[0] = Some(crate::shortcut_conflicts::Conflict::demo(
            "GNOME (Take a screenshot interactively)",
        ));
        w.set_shortcuts(ModelRc::new(VecModel::from(shortcut_rows(app, &conflicts))));
        shot("welcome-shortcut-conflict", w.window(), 540, 600);
        w.set_shortcuts(ModelRc::new(VecModel::from(shortcut_rows(app, &[]))));
        set_state(&w, ALLOWED);
        w.set_needs_restart(false);
        let agents = crate::agents::demo_welcome();
        w.set_agents_offer(true);
        w.set_agents_detail(crate::agents::welcome_detail(&agents).into());
        shot("welcome-agents", w.window(), 540, 680);
    }
}
