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
        "capture-area" => Command::Capture(CaptureMode::Area, None),
        "capture-screen" => Command::Capture(CaptureMode::Screen, None),
        "capture-window" => Command::Capture(CaptureMode::Window, None),
        "repeat-area" => Command::Capture(CaptureMode::RepeatArea, None),
        "record-screen" => Command::Record(None),
        "ocr-area" => Command::Capture(CaptureMode::Ocr, None),
        "color-picker" => Command::Capture(CaptureMode::ColorPicker, None),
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

/// Accelerators in [`ACTIONS`] order (the order of Settings › Shortcuts).
pub fn accelerators(hotkeys: &Hotkeys) -> Vec<String> {
    ACTIONS
        .iter()
        .map(|(action, _)| accelerator(hotkeys, action).to_string())
        .collect()
}

struct State {
    app: Weak<App>,
    manager: Option<GlobalHotKeyManager>,
    registered: Vec<(HotKey, &'static str)>,
    /// Accelerators the system refused, usually because another app registered them first.
    failed: Vec<String>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    /// While Settings records a shortcut, Snaptern's own shortcuts go here instead of
    /// running (the global grab would otherwise swallow the key press).
    static INTERCEPT: RefCell<Option<Interceptor>> = const { RefCell::new(None) };
}

/// Receives the action id of an intercepted shortcut.
pub type Interceptor = Rc<dyn Fn(&str)>;

/// Routes activations of Snaptern's shortcuts (by action id) to `f` instead of running them;
/// `None` restores normal behaviour.
pub fn intercept(f: Option<Interceptor>) {
    INTERCEPT.with(|i| *i.borrow_mut() = f);
}

/// Hands `action` to the interceptor, if one is set.
fn intercepted(action: &str) -> bool {
    let Some(f) = INTERCEPT.with(|i| i.borrow().clone()) else {
        return false;
    };
    f(action);
    true
}

pub fn disabled() -> bool {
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
            failed: Vec::new(),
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
        state.failed.clear();
        for (action, _) in ACTIONS {
            let accel = accelerator(&hotkeys, action);
            if accel.trim().is_empty() {
                continue;
            }
            match HotKey::from_str(accel) {
                Ok(hk) => match manager.register(hk) {
                    Ok(()) => state.registered.push((hk, action)),
                    Err(e) => {
                        log::warn!("shortcut {accel} for {action}: {e}");
                        state.failed.push(accel.to_string());
                    }
                },
                Err(e) => log::warn!("invalid shortcut {accel:?} for {action}: {e}"),
            }
        }
    });
}

/// Whether the system refused to register `accel` (Windows, X11, macOS).
pub fn registration_failed(accel: &str) -> bool {
    STATE.with(|s| {
        s.borrow()
            .as_ref()
            .is_some_and(|state| state.failed.iter().any(|f| f == accel))
    })
}

pub fn has_registration_failures() -> bool {
    STATE.with(|s| {
        s.borrow()
            .as_ref()
            .is_some_and(|state| !state.failed.is_empty())
    })
}

/// Binds the shortcuts again, e.g. after one that another app or the desktop used is free.
/// On Wayland this recreates the portal session; the desktop doesn't ask again for
/// shortcuts it already approved.
pub fn rebind(app: &Rc<App>) {
    if disabled() {
        return;
    }
    #[cfg(target_os = "linux")]
    if snaptern_capture::is_wayland() {
        portal::rebind();
        return;
    }
    reload(app);
}

fn fire(id: u32) {
    let found = STATE.with(|s| {
        let s = s.borrow();
        let state = s.as_ref()?;
        let action = state.registered.iter().find(|(h, _)| h.id() == id)?.1;
        Some((state.app.upgrade()?, action))
    });
    if let Some((app, action)) = found
        && !intercepted(action)
        && let Some(cmd) = command_for(action)
    {
        app.dispatch(cmd);
    }
}

#[cfg(target_os = "linux")]
mod portal {
    //! Wayland: the xdg-desktop-portal GlobalShortcuts interface.
    //!
    //! GNOME asks the user to confirm new shortcuts in a dialog that it only shows while
    //! the requesting app has keyboard focus, and remembers the answer per app id (see
    //! `snaptern_capture::start_portal_registration`). So the shortcuts are bound right
    //! away only when GNOME already knows them; otherwise binding waits until a Snaptern
    //! window is in front ([`super::bind_now`]: Home, the welcome window, Settings).
    //! Once the user cancels the dialog, only Settings › Shortcuts › Set Up Shortcuts…
    //! ([`super::set_up`]) asks again; otherwise the dialog would come straight back as
    //! soon as the Snaptern window behind it regains focus.

    use super::*;
    use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
    use async_channel::{Receiver, Sender};
    use futures_util::StreamExt;
    use futures_util::future::{Either, select};
    use std::sync::{Mutex, OnceLock};

    thread_local! {
        static APP: RefCell<Weak<App>> = const { RefCell::new(Weak::new()) };
    }

    /// Binding status, shown in Settings.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Status {
        Starting,
        /// Waiting for a Snaptern window to be in front to ask for approval.
        NeedsApproval,
        Asking,
        Active,
        /// No GlobalShortcuts portal (old desktop) or the user declined.
        Unavailable,
    }

    static STATUS: Mutex<Status> = Mutex::new(Status::Starting);
    static BIND: OnceLock<Sender<Msg>> = OnceLock::new();

    enum Msg {
        /// Bind now; `true` when the user asked for it (Set Up Shortcuts…).
        Bind(bool),
        /// Close the active session and bind again.
        Rebind,
    }

    pub fn status() -> Status {
        *STATUS.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_status(s: Status) {
        log::info!("global shortcuts: {s:?}");
        *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = s;
        let _ = slint::invoke_from_event_loop(crate::settings_window::refresh_shortcut_status);
    }

    /// Asks the portal to bind (and the desktop to confirm) the shortcuts now; call while a
    /// Snaptern window has focus. `explicit`: the user asked, so ask again after a cancel.
    pub fn request(explicit: bool) {
        // Queued while starting too: the request is used once approval turns out to be needed.
        if !matches!(status(), Status::Active | Status::Asking)
            && let Some(tx) = BIND.get()
        {
            let _ = tx.try_send(Msg::Bind(explicit));
        }
    }

    /// Recreates an active session, so the desktop grabs keys that were taken before.
    pub fn rebind() {
        if status() == Status::Active
            && let Some(tx) = BIND.get()
        {
            let _ = tx.try_send(Msg::Rebind);
        }
    }

    /// Whether GNOME already stored approved shortcuts for our app id (then binding shows
    /// no dialog). `None` off GNOME.
    fn gnome_knows_app() -> Option<bool> {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        if !desktop.to_ascii_lowercase().contains("gnome") {
            return None;
        }
        let out = std::process::Command::new("dconf")
            .args([
                "read",
                "/org/gnome/settings-daemon/global-shortcuts/applications",
            ])
            .output()
            .ok()?;
        let list = String::from_utf8_lossy(&out.stdout);
        Some(list.contains(&format!("'{}'", crate::desktop_entry::APP_ID)))
    }

    pub fn install(app: &Rc<App>) {
        APP.with(|a| *a.borrow_mut() = Rc::downgrade(app));
        let hotkeys = app.settings.borrow().hotkeys.clone();
        let shortcuts: Vec<NewShortcut> = ACTIONS
            .iter()
            .map(|(id, desc)| {
                let trigger = portal_trigger(accelerator(&hotkeys, id));
                NewShortcut::new(*id, *desc).preferred_trigger(Some(trigger.as_str()))
            })
            .collect();
        let (tx, rx) = async_channel::unbounded();
        let _ = BIND.set(tx);
        let spawned = std::thread::Builder::new()
            .name("snaptern-shortcuts".into())
            .spawn(move || run(shortcuts, rx));
        if let Err(e) = spawned {
            log::warn!("shortcut thread: {e}");
        }
    }

    fn run(shortcuts: Vec<NewShortcut>, bind: Receiver<Msg>) {
        snaptern_capture::wait_for_registration();
        let known = gnome_knows_app();
        if known == Some(false) {
            log::info!("global shortcuts need approval; asking when a Snaptern window is in front");
            set_status(Status::NeedsApproval);
            if bind.recv_blocking().is_err() {
                return;
            }
        }
        // Requests queued before the first attempt are answered by it.
        while bind.try_recv().is_ok() {}
        loop {
            set_status(Status::Asking);
            match ashpd::zbus::block_on(session(&shortcuts, &bind)) {
                Ok(true) => {
                    log::info!("global shortcuts: binding again");
                    // Let GNOME Shell finish applying the change that freed a key.
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    continue;
                }
                Ok(false) => return,
                Err(e) => {
                    log::warn!("global shortcuts not bound: {e}");
                    set_status(if known.is_some() {
                        Status::NeedsApproval
                    } else {
                        Status::Unavailable
                    });
                }
            }
            // Try again only when the user asks (Settings › Shortcuts › Set Up Shortcuts…).
            loop {
                match bind.recv_blocking() {
                    Ok(Msg::Bind(true)) => break,
                    Ok(_) => {}
                    Err(_) => return,
                }
            }
        }
    }

    /// Binds and dispatches activations until the stream ends (`false`) or a rebind is
    /// requested (`true`).
    async fn session(shortcuts: &[NewShortcut], bind: &Receiver<Msg>) -> ashpd::Result<bool> {
        let portal = GlobalShortcuts::new().await?;
        let session = portal.create_session(Default::default()).await?;
        let bound = portal
            .bind_shortcuts(&session, shortcuts, None, Default::default())
            .await?
            .response()?;
        if bound.shortcuts().is_empty() {
            return Err(ashpd::Error::Response(
                ashpd::desktop::ResponseError::Cancelled,
            ));
        }
        for s in bound.shortcuts() {
            log::info!("global shortcut {} = {}", s.id(), s.trigger_description());
        }
        set_status(Status::Active);
        // Requests sent before this session was active are answered by it.
        while bind.try_recv().is_ok() {}
        let mut activated = std::pin::pin!(portal.receive_activated().await?);
        loop {
            let ev = match select(activated.next(), std::pin::pin!(bind.recv())).await {
                Either::Left((Some(ev), _)) => ev,
                Either::Left((None, _)) | Either::Right((Err(_), _)) => return Ok(false),
                Either::Right((Ok(Msg::Rebind), _)) => {
                    let _ = session.close().await;
                    return Ok(true);
                }
                Either::Right((Ok(Msg::Bind(_)), _)) => continue,
            };
            let id = ev.shortcut_id().to_string();
            log::info!("global shortcut activated: {id}");
            let _ = slint::invoke_from_event_loop(move || {
                if super::intercepted(&id) {
                    return;
                }
                let app = APP.with(|a| a.borrow().upgrade());
                if let (Some(app), Some(cmd)) = (app, command_for(&id)) {
                    app.dispatch(cmd);
                }
            });
        }
    }
}

/// Wayland: bind the global shortcuts now if they still need the desktop's approval
/// (call when a Snaptern window is in front). No-op elsewhere.
pub fn bind_now() {
    #[cfg(target_os = "linux")]
    if snaptern_capture::is_wayland() && !disabled() {
        portal::request(false);
    }
}

/// Wayland: the user asked to set up the global shortcuts (Settings › Shortcuts); asks the
/// desktop again even after an earlier cancel. No-op elsewhere.
pub fn set_up() {
    #[cfg(target_os = "linux")]
    if snaptern_capture::is_wayland() && !disabled() {
        portal::request(true);
    }
}

/// State of the Wayland global shortcuts as Settings shows it (`wayland-state` in settings.slint).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum WaylandState {
    Busy = 0,
    NeedsApproval = 1,
    Active = 2,
    /// No portal, or turned off: custom desktop shortcuts are the way.
    Unavailable = 3,
}

pub const NEEDS_APPROVAL_TEXT: &str =
    "Your desktop hasn't confirmed the shortcuts yet. Choose Set Up Shortcuts to confirm them.";
pub const ACTIVE_TEXT: &str = "The shortcuts work in every app.";
pub const UNAVAILABLE_TEXT: &str =
    "Your desktop doesn't offer global shortcuts to apps. Add them as custom shortcuts instead.";

/// State and one-line status of the Wayland global shortcuts for Settings; `None` off Wayland.
pub fn wayland_status() -> Option<(WaylandState, &'static str)> {
    #[cfg(target_os = "linux")]
    if snaptern_capture::is_wayland() {
        use portal::Status;
        return Some(match portal::status() {
            _ if disabled() => (
                WaylandState::Unavailable,
                "Global shortcuts are turned off (SNAPTERN_NO_GLOBAL_SHORTCUTS).",
            ),
            Status::Starting | Status::Asking => (
                WaylandState::Busy,
                "Registering the shortcuts with your desktop…",
            ),
            Status::NeedsApproval => (WaylandState::NeedsApproval, NEEDS_APPROVAL_TEXT),
            Status::Active => (WaylandState::Active, ACTIVE_TEXT),
            Status::Unavailable => (WaylandState::Unavailable, UNAVAILABLE_TEXT),
        });
    }
    None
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
