//! Global shortcuts. Owner: capture-ux agent.
//!
//! * macOS, Windows, X11: `global-hotkey`, registered from `settings.hotkeys`.
//! * Wayland: the xdg-desktop-portal GlobalShortcuts interface when the desktop offers it
//!   (KDE, GNOME 48+, Hyprland). The desktop asks the user once to confirm the bindings
//!   and lets them change the keys in its own settings. Without the portal, bind commands
//!   such as `snaptern area` in the desktop's keyboard settings; a running Snaptern picks
//!   them up instantly through the single-instance socket (see ipc.rs).
//!
//! Set `SNAPTERN_NO_GLOBAL_SHORTCUTS=1` to skip registration entirely.

use crate::app::App;
use crate::cli::{CaptureMode, Command};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use snaptern_core::settings::Hotkeys;
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::str::FromStr;

/// Stable ids for the bindable actions (also the portal shortcut ids).
const ACTIONS: &[(&str, &str)] = &[
    ("capture-area", "Capture an area"),
    ("capture-screen", "Capture the screen"),
    ("capture-window", "Capture a window"),
    ("repeat-area", "Capture the last area again"),
    ("record-screen", "Start or stop recording"),
    ("ocr-area", "Copy text from an area"),
    ("color-picker", "Pick a color"),
];

pub fn command_for(action: &str) -> Option<Command> {
    Some(match action {
        "capture-area" => Command::Capture(CaptureMode::Area, 0),
        "capture-screen" => Command::Capture(CaptureMode::Screen, 0),
        "capture-window" => Command::Capture(CaptureMode::Window, 0),
        "repeat-area" => Command::Capture(CaptureMode::RepeatArea, 0),
        "record-screen" => Command::Record,
        "ocr-area" => Command::Capture(CaptureMode::Ocr, 0),
        "color-picker" => Command::Capture(CaptureMode::ColorPicker, 0),
        _ => return None,
    })
}

fn accelerator<'a>(hotkeys: &'a Hotkeys, action: &str) -> &'a str {
    match action {
        "capture-area" => &hotkeys.capture_area,
        "capture-screen" => &hotkeys.capture_screen,
        "capture-window" => &hotkeys.capture_window,
        "repeat-area" => &hotkeys.repeat_area,
        "record-screen" => &hotkeys.record_screen,
        "ocr-area" => &hotkeys.ocr_area,
        "color-picker" => &hotkeys.color_picker,
        _ => "",
    }
}

/// "CmdOrCtrl+Shift+4" → the portal's preferred-trigger syntax ("CTRL+SHIFT+4").
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn portal_trigger(accel: &str) -> String {
    accel
        .split('+')
        .map(|part| match part.trim().to_ascii_lowercase().as_str() {
            "cmdorctrl" | "commandorcontrol" | "ctrl" | "control" => "CTRL".to_string(),
            "cmd" | "command" | "super" | "meta" | "win" => "LOGO".to_string(),
            "alt" | "option" => "ALT".to_string(),
            "shift" => "SHIFT".to_string(),
            other => other.to_ascii_uppercase(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

struct State {
    app: Weak<App>,
    manager: Option<GlobalHotKeyManager>,
    registered: Vec<(HotKey, &'static str)>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn disabled() -> bool {
    std::env::var_os("SNAPTERN_NO_GLOBAL_SHORTCUTS").is_some()
}

pub fn install(app: &Rc<App>) {
    if disabled() {
        return;
    }
    if snaptern_capture::is_wayland() {
        #[cfg(target_os = "linux")]
        portal::install(app);
        return;
    }
    let manager = match GlobalHotKeyManager::new() {
        Ok(m) => Some(m),
        Err(e) => {
            log::warn!("global shortcuts unavailable: {e}");
            None
        }
    };
    GlobalHotKeyEvent::set_event_handler(Some(|ev: GlobalHotKeyEvent| {
        if ev.state != HotKeyState::Pressed {
            return;
        }
        let _ = slint::invoke_from_event_loop(move || fire(ev.id));
    }));
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            app: Rc::downgrade(app),
            manager,
            registered: Vec::new(),
        })
    });
    reload(app);
}

/// Re-registers the shortcuts after `settings.hotkeys` changed.
pub fn reload(app: &Rc<App>) {
    if disabled() || snaptern_capture::is_wayland() {
        return;
    }
    let hotkeys = app.settings.borrow().hotkeys.clone();
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(state) = s.as_mut() else { return };
        let Some(manager) = state.manager.as_ref() else {
            return;
        };
        let old: Vec<HotKey> = state.registered.drain(..).map(|(h, _)| h).collect();
        let _ = manager.unregister_all(&old);
        for (action, _) in ACTIONS {
            let accel = accelerator(&hotkeys, action);
            if accel.trim().is_empty() {
                continue;
            }
            match HotKey::from_str(accel) {
                Ok(hk) => match manager.register(hk) {
                    Ok(()) => state.registered.push((hk, action)),
                    Err(e) => log::warn!("shortcut {accel} for {action}: {e}"),
                },
                Err(e) => log::warn!("invalid shortcut {accel:?} for {action}: {e}"),
            }
        }
    });
}

fn fire(id: u32) {
    let found = STATE.with(|s| {
        let s = s.borrow();
        let state = s.as_ref()?;
        let action = state.registered.iter().find(|(h, _)| h.id() == id)?.1;
        Some((state.app.upgrade()?, action))
    });
    if let Some((app, action)) = found
        && let Some(cmd) = command_for(action)
    {
        app.dispatch(cmd);
    }
}

#[cfg(target_os = "linux")]
mod portal {
    use super::*;
    use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
    use futures_util::StreamExt;

    thread_local! {
        static APP: RefCell<Weak<App>> = const { RefCell::new(Weak::new()) };
    }

    /// A session-bus connection registered as `com.magusoft.snaptern`. The portal finds a
    /// just-written desktop entry only after its file monitor noticed it, so registration
    /// is retried for a few seconds, each time on a fresh connection.
    async fn register_app_id() -> ashpd::Result<ashpd::zbus::Connection> {
        let app_id = crate::desktop_entry::APP_ID;
        let mut last = None;
        for attempt in 0..20 {
            let conn = ashpd::zbus::Connection::session().await?;
            let id = ashpd::AppID::try_from(app_id)?;
            match ashpd::register_host_app_with_connection(conn.clone(), id).await {
                Ok(()) => {
                    log::info!(
                        "registered portal app id {app_id} (attempt {})",
                        attempt + 1
                    );
                    return Ok(conn);
                }
                Err(e) => {
                    log::debug!("registering the portal app id: {e}");
                    last = Some(e);
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            }
        }
        if let Some(e) = &last {
            log::warn!("registering the portal app id {app_id} failed: {e}");
        }
        // Fall back to the portal's own guess (works when started from the app menu).
        ashpd::zbus::Connection::session().await.map_err(Into::into)
    }

    /// Binds the shortcuts through the portal on a background thread (non-blocking; the
    /// desktop may show a one-time confirmation dialog). Failures only log.
    ///
    /// GNOME remembers approved shortcuts per app ID. A host (non-Flatpak) app's ID is
    /// otherwise guessed from its systemd scope, which differs between autostart, the app
    /// menu and a terminal, so the shortcuts were lost or asked for again. The portal
    /// connection therefore first registers the fixed ID `com.magusoft.snaptern`
    /// (org.freedesktop.host.portal.Registry, needs the matching desktop entry).
    pub fn install(app: &Rc<App>) {
        let registered_id = crate::desktop_entry::ensure_allowed();
        APP.with(|a| *a.borrow_mut() = Rc::downgrade(app));
        let hotkeys = app.settings.borrow().hotkeys.clone();
        let shortcuts: Vec<NewShortcut> = ACTIONS
            .iter()
            .map(|(id, desc)| {
                let trigger = portal_trigger(accelerator(&hotkeys, id));
                NewShortcut::new(*id, *desc).preferred_trigger(Some(trigger.as_str()))
            })
            .collect();
        let spawned = std::thread::Builder::new()
            .name("snaptern-shortcuts".into())
            .spawn(move || {
                let result: ashpd::Result<()> = ashpd::zbus::block_on(async move {
                    // A connection of its own: the registration must be its first call.
                    let conn = if registered_id {
                        register_app_id().await?
                    } else {
                        ashpd::zbus::Connection::session().await?
                    };
                    let portal = GlobalShortcuts::with_connection(conn).await?;
                    let session = portal.create_session(Default::default()).await?;
                    let bound = portal
                        .bind_shortcuts(&session, &shortcuts, None, Default::default())
                        .await?
                        .response()?;
                    for s in bound.shortcuts() {
                        log::info!(
                            "global shortcut {} = {}",
                            s.id(),
                            s.trigger_description()
                        );
                    }
                    let mut activated = portal.receive_activated().await?;
                    while let Some(ev) = activated.next().await {
                        let id = ev.shortcut_id().to_string();
                        log::info!("global shortcut activated: {id}");
                        let _ = slint::invoke_from_event_loop(move || {
                            let app = APP.with(|a| a.borrow().upgrade());
                            if let (Some(app), Some(cmd)) = (app, command_for(&id)) {
                                app.dispatch(cmd);
                            }
                        });
                    }
                    drop(session);
                    Ok(())
                });
                if let Err(e) = result {
                    log::info!(
                        "GlobalShortcuts portal unavailable ({e}); bind `snaptern area` etc. in the desktop's keyboard settings"
                    );
                }
            });
        if let Err(e) = spawned {
            log::warn!("shortcut thread: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_hotkeys_parse() {
        let hk = Hotkeys::default();
        for (action, _) in ACTIONS {
            let accel = accelerator(&hk, action);
            assert!(HotKey::from_str(accel).is_ok(), "{accel}");
            assert!(command_for(action).is_some());
        }
    }

    #[test]
    fn portal_triggers() {
        assert_eq!(portal_trigger("CmdOrCtrl+Shift+4"), "CTRL+SHIFT+4");
        assert_eq!(portal_trigger("Alt+Super+c"), "ALT+LOGO+C");
    }
}
