//! Nearby sharing: the "Share Nearby" sheet (Quick Share send, AirDrop hand-off), the
//! receiver (visible to nearby devices Off / 10 minutes / Always) and its incoming-request
//! panel. Protocol work happens in `snaptern-share`; this module only drives windows.
//!
//! Nothing runs while sharing is unused: discovery lives as long as the sheet is open,
//! the receiver only while receiving is on.

use crate::app::App;
use crate::{
    IncomingFileRow, IncomingWindow, NearbyDevice, NearbyWindow, ReceiveQrWindow, SettingsWindow,
};
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use snaptern_core::sharing::{ReceiveMode, TEMPORARY_RECEIVE_SECS};
use snaptern_share as share;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

thread_local! {
    static APP: RefCell<Weak<App>> = const { RefCell::new(Weak::new()) };
    static RECEIVING: RefCell<Option<Receiving>> = const { RefCell::new(None) };
    /// Receivers turned off, by generation: a request they reported just before is
    /// declined on them. Only the last few are kept; they hold no socket.
    static RETIRED: RefCell<Vec<(u64, Rc<share::Receiver>)>> = const { RefCell::new(Vec::new()) };
    static GENERATION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static INCOMING: RefCell<Vec<Incoming>> = const { RefCell::new(Vec::new()) };
    static SHEET: RefCell<Option<Rc<Sheet>>> = const { RefCell::new(None) };
    static SETTINGS_TIMER: slint::Timer = slint::Timer::default();
    static RECEIVE_QR: RefCell<Option<ReceiveQr>> = const { RefCell::new(None) };
}

fn app() -> Option<Rc<App>> {
    APP.with(|a| a.borrow().upgrade())
}

// ----- receiving with a QR code --------------------------------------------------------------

/// The "Receive with QR Code" window and its upload page.
struct ReceiveQr {
    window: ReceiveQrWindow,
    _web: share::WebShare,
    /// Tags this page's events, so a late one never reaches a newer window.
    session: u64,
    received: Vec<PathBuf>,
}

thread_local! {
    static QR_SESSION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn next_qr_session() -> u64 {
    QR_SESSION.with(|g| {
        g.set(g.get() + 1);
        g.get()
    })
}

/// Opens the "Receive with QR Code" window (or brings it to the front).
pub fn open_receive_qr(app: &Rc<App>) {
    APP.with(|a| *a.borrow_mut() = Rc::downgrade(app));
    let open = RECEIVE_QR.with(|r| r.borrow().as_ref().map(|r| r.window.as_weak()));
    if let Some(w) = open.and_then(|w| w.upgrade()) {
        let _ = w.show();
        return;
    }
    let dir = app.settings.borrow().sharing.receive_dir();
    let session = next_qr_session();
    let web = match share::receive_files(dir, move |event| {
        let _ = slint::invoke_from_event_loop(move || on_receive_qr_event(session, event));
    }) {
        Ok(w) => w,
        Err(e) => {
            log::warn!("nearby: no upload page: {e}");
            crate::toast::show_error(&format!("Couldn't start receiving by QR code: {e}"));
            return;
        }
    };
    log::info!("nearby: upload page on {}", web.host());
    let Ok(w) = ReceiveQrWindow::new() else {
        return;
    };
    crate::chrome::install(&w);
    crate::settings_window::track_appearance(app, &w);
    w.set_qr_image(qr_image(web.url()));
    w.set_url(web.url().into());
    w.set_reveal_label(crate::settings_window::reveal_label().into());
    w.on_copy_url({
        let url = web.url().to_string();
        move || match crate::clipboard::copy_text(&url) {
            Ok(()) => crate::toast::show_info("Link copied"),
            Err(e) => crate::toast::show_error(&format!("Couldn't copy the link: {e}")),
        }
    });
    w.on_reveal(|| {
        let last =
            RECEIVE_QR.with(|r| r.borrow().as_ref().and_then(|r| r.received.last().cloned()));
        if let Some(p) = last {
            crate::settings_window::reveal_in_folder(&p);
        }
    });
    w.on_open_received(|| {
        let Some(app) = self::app() else { return };
        let media: Vec<PathBuf> = RECEIVE_QR.with(|r| {
            r.borrow()
                .as_ref()
                .map(|r| r.received.iter().filter(|p| is_media(p)).cloned().collect())
                .unwrap_or_default()
        });
        if !media.is_empty() {
            open_received(&app, &media, false);
        }
    });
    w.on_dismiss(close_receive_qr);
    w.window().on_close_requested(|| {
        close_receive_qr();
        slint::CloseRequestResponse::HideWindow
    });
    let _ = w.show();
    RECEIVE_QR.with(|r| {
        *r.borrow_mut() = Some(ReceiveQr {
            window: w,
            _web: web,
            session,
            received: Vec::new(),
        })
    });
}

fn close_receive_qr() {
    // Dropping the page cuts uploads still running; their partial files are removed.
    if let Some(r) = RECEIVE_QR.with(|r| r.borrow_mut().take()) {
        let _ = r.window.hide();
    }
}

/// Files arriving from the page are only listed: anyone who sees the QR code can send,
/// so nothing opens by itself.
fn on_receive_qr_event(session: u64, event: share::WebEvent) {
    let Some(app) = app() else { return };
    RECEIVE_QR.with(|r| {
        let mut r = r.borrow_mut();
        let Some(r) = r.as_mut().filter(|r| r.session == session) else {
            return;
        };
        match event {
            share::WebEvent::Opened { .. } => {
                if r.received.is_empty() {
                    r.window
                        .set_status("Page opened. Choose files on the phone…".into());
                }
            }
            share::WebEvent::Received { path, .. } => {
                if is_media(&path) {
                    app.add_recent(path.clone());
                    r.window.set_received_media(true);
                }
                r.received.push(path);
                let n = r.received.len();
                let folder = r
                    .received
                    .last()
                    .and_then(|p| p.parent())
                    .map(crate::settings_window::display_path)
                    .unwrap_or_default();
                r.window.set_received_any(true);
                r.window.set_status(
                    if n == 1 {
                        format!("Received 1 file, saved to {folder}")
                    } else {
                        format!("Received {n} files, saved to {folder}")
                    }
                    .into(),
                );
            }
            share::WebEvent::Downloaded { .. } => {}
        }
    });
}

// ----- receiving ----------------------------------------------------------------------------

struct Receiving {
    receiver: Rc<share::Receiver>,
    /// Tags this receiver's events.
    generation: u64,
    name: String,
    dir: PathBuf,
    /// When "10 Minutes" turns itself off.
    until: Option<Instant>,
    timer: slint::Timer,
}

/// Starts receiving at launch when it is set to "Always"; "10 Minutes" does not outlive a
/// restart.
pub fn install(app: &Rc<App>) {
    APP.with(|a| *a.borrow_mut() = Rc::downgrade(app));
    let mode = app.settings.borrow().sharing.receive;
    if mode == ReceiveMode::TenMinutes {
        app.settings.borrow_mut().sharing.receive = ReceiveMode::Off;
        app.save_settings();
    }
    if mode == ReceiveMode::Always {
        apply(app, false);
    }
}

/// At quit: withdraw this computer from the network so phones drop it now instead of
/// minutes later, and stop the share pages and Bluetooth signal.
pub fn on_exit() {
    stop_receiving();
    close_sheet();
    close_receive_qr();
    share::finish_goodbyes();
}

pub fn is_receiving() -> bool {
    RECEIVING.with(|r| r.borrow().is_some())
}

/// Tray "Receive from Nearby Devices": on uses the Settings choice ("Always" stays
/// always, otherwise 10 minutes); off turns receiving off.
pub fn set_receiving(app: &Rc<App>, on: bool) {
    {
        let mut s = app.settings.borrow_mut();
        s.sharing.receive = match (on, s.sharing.receive) {
            (false, _) => ReceiveMode::Off,
            (true, ReceiveMode::Always) => ReceiveMode::Always,
            (true, _) => ReceiveMode::TenMinutes,
        };
    }
    app.save_settings();
    apply(app, true);
    if on && is_receiving() {
        crate::toast::show_info(&format!(
            "Visible to nearby devices as “{}”",
            device_name(app)
        ));
    }
}

/// Brings the receiver in line with the settings. `restart_timer` restarts the 10-minute
/// countdown (the user just chose it).
pub fn apply(app: &Rc<App>, restart_timer: bool) {
    APP.with(|a| *a.borrow_mut() = Rc::downgrade(app));
    let (mode, dir) = {
        let s = app.settings.borrow();
        (s.sharing.receive, s.sharing.receive_dir())
    };
    let name = device_name(app);
    if mode == ReceiveMode::Off {
        stop_receiving();
    } else {
        let current =
            RECEIVING.with(|r| r.borrow().as_ref().map(|r| (r.name.clone(), r.dir.clone())));
        match current {
            Some((n, _)) if n != name => {
                stop_receiving();
                start_receiving(app, name, dir);
            }
            Some((_, d)) if d != dir => RECEIVING.with(|r| {
                if let Some(r) = r.borrow_mut().as_mut() {
                    r.receiver.set_save_dir(dir.clone());
                    r.dir = dir;
                }
            }),
            Some(_) => {}
            None => start_receiving(app, name, dir),
        }
        let ten = mode == ReceiveMode::TenMinutes;
        RECEIVING.with(|r| {
            let mut r = r.borrow_mut();
            let Some(r) = r.as_mut() else { return };
            if !ten {
                r.until = None;
                r.timer.stop();
            } else if restart_timer || r.until.is_none() {
                let secs = Duration::from_secs(TEMPORARY_RECEIVE_SECS);
                r.until = Some(Instant::now() + secs);
                r.timer.start(slint::TimerMode::SingleShot, secs, expire);
            }
        });
    }
    crate::tray::set_nearby_receiving(is_receiving());
    refresh_settings();
}

fn expire() {
    let Some(app) = app() else { return };
    if app.settings.borrow().sharing.receive != ReceiveMode::TenMinutes {
        return;
    }
    app.settings.borrow_mut().sharing.receive = ReceiveMode::Off;
    app.save_settings();
    apply(&app, false);
    crate::toast::show_info("No longer visible to nearby devices");
}

fn start_receiving(app: &Rc<App>, name: String, dir: PathBuf) {
    let config = share::ReceiverConfig::new(share::this_device(&name), dir.clone());
    let generation = GENERATION.with(|g| {
        g.set(g.get() + 1);
        g.get()
    });
    let started = share::Receiver::start(config, move |event| {
        let _ = slint::invoke_from_event_loop(move || on_receive_event(generation, event));
    });
    match started {
        Ok(receiver) => {
            log::info!(
                "nearby: receiving as {name:?} on port {} into {}",
                receiver.port(),
                dir.display()
            );
            RECEIVING.with(|r| {
                *r.borrow_mut() = Some(Receiving {
                    receiver: Rc::new(receiver),
                    generation,
                    name,
                    dir,
                    until: None,
                    timer: slint::Timer::default(),
                })
            });
        }
        Err(e) => {
            log::warn!("nearby: can't receive: {e}");
            app.settings.borrow_mut().sharing.receive = ReceiveMode::Off;
            app.save_settings();
            crate::toast::show_error(&format!("Couldn't turn on receiving: {e}"));
        }
    }
}

fn stop_receiving() {
    // Stop announcing and listening now; requests on screen keep their own handle and can
    // still be answered and finish.
    if let Some(r) = RECEIVING.with(|r| r.borrow_mut().take()) {
        r.receiver.retire();
        RETIRED.with(|list| {
            let mut list = list.borrow_mut();
            list.push((r.generation, r.receiver));
            if list.len() > 4 {
                list.remove(0);
            }
        });
    }
}

/// Someone is sending: "10 Minutes" counts again from now, so a second transfer right
/// after the first still finds this computer.
fn extend_visibility() {
    RECEIVING.with(|r| {
        let mut r = r.borrow_mut();
        let Some(r) = r.as_mut() else { return };
        if r.until.is_some() {
            let secs = Duration::from_secs(TEMPORARY_RECEIVE_SECS);
            r.until = Some(Instant::now() + secs);
            r.timer.start(slint::TimerMode::SingleShot, secs, expire);
        }
    });
    refresh_settings();
}

fn device_name(app: &Rc<App>) -> String {
    share::this_device(&app.settings.borrow().sharing.device_name).name
}

/// An incoming request and its panel.
struct Incoming {
    id: u64,
    window: IncomingWindow,
    receiver: Rc<share::Receiver>,
    sender: String,
    paths: Vec<PathBuf>,
}

fn with_incoming(id: u64, f: impl FnOnce(&mut Incoming)) {
    INCOMING.with(|list| {
        if let Some(i) = list.borrow_mut().iter_mut().find(|i| i.id == id) {
            f(i);
        }
    });
}

fn close_incoming(id: u64) {
    let removed = INCOMING.with(|list| {
        let mut list = list.borrow_mut();
        let pos = list.iter().position(|i| i.id == id)?;
        Some(list.remove(pos))
    });
    if let Some(i) = removed {
        let _ = i.window.hide();
    }
}

fn on_receive_event(generation: u64, event: share::ReceiveEvent) {
    match event {
        share::ReceiveEvent::Request(request) => {
            let current = RECEIVING.with(|r| {
                r.borrow()
                    .as_ref()
                    .is_some_and(|r| r.generation == generation)
            });
            if !current {
                // Receiving was turned off after this sender asked.
                let old = RETIRED.with(|l| {
                    l.borrow()
                        .iter()
                        .find(|(g, _)| *g == generation)
                        .map(|(_, r)| r.clone())
                });
                if let Some(old) = old {
                    old.respond(request.id, false);
                }
                return;
            }
            extend_visibility();
            show_request(request);
        }
        share::ReceiveEvent::Progress {
            id,
            received,
            total,
        } => with_incoming(id, |i| {
            i.window.set_state(1);
            i.window.set_progress(fraction(received, total));
            i.window.set_status(
                format!(
                    "Receiving… {} of {}",
                    format_size(received as f64),
                    format_size(total as f64)
                )
                .into(),
            );
        }),
        share::ReceiveEvent::Received { id, paths } => {
            extend_visibility();
            received(id, paths);
        }
        share::ReceiveEvent::Failed { id, error } => {
            let asking = INCOMING.with(|l| {
                l.borrow()
                    .iter()
                    .find(|i| i.id == id)
                    .map(|i| (i.window.get_state() == 0, i.sender.clone()))
            });
            match asking {
                Some((true, sender)) => {
                    close_incoming(id);
                    crate::toast::show_info(&format!("{sender} stopped sharing"));
                }
                Some((false, _)) => with_incoming(id, |i| {
                    i.window.set_state(3);
                    i.window.set_status(error.into());
                }),
                None => {}
            }
        }
    }
}

fn show_request(request: share::IncomingRequest) {
    let Some(app) = app() else { return };
    let Some(receiver) = RECEIVING.with(|r| r.borrow().as_ref().map(|r| r.receiver.clone())) else {
        return;
    };
    let Ok(w) = IncomingWindow::new() else { return };
    crate::chrome::install(&w);
    crate::settings_window::track_appearance(&app, &w);
    fill_request(&w, &request);
    w.set_reveal_label(crate::settings_window::reveal_label().into());
    let id = request.id;
    w.on_accept_request({
        let receiver = receiver.clone();
        let weak = w.as_weak();
        move || {
            receiver.respond(id, true);
            if let Some(w) = weak.upgrade() {
                w.set_state(1);
                w.set_progress(0.0);
                w.set_status("Waiting for the files…".into());
            }
        }
    });
    w.on_decline({
        let receiver = receiver.clone();
        move || {
            receiver.respond(id, false);
            close_incoming(id);
        }
    });
    w.on_cancel({
        let receiver = receiver.clone();
        move || {
            receiver.cancel(id);
            close_incoming(id);
        }
    });
    w.on_dismiss(move || close_incoming(id));
    w.on_reveal(move || {
        with_incoming(id, |i| {
            if let Some(p) = i.paths.first() {
                crate::settings_window::reveal_in_folder(p);
            }
        });
        close_incoming(id);
    });
    w.on_open(move || {
        let paths = INCOMING.with(|l| {
            l.borrow()
                .iter()
                .find(|i| i.id == id)
                .map(|i| i.paths.clone())
        });
        close_incoming(id);
        if let (Some(paths), Some(app)) = (paths, self::app()) {
            open_received(&app, &paths, true);
        }
    });
    w.window().on_close_requested(move || {
        // Closing the panel while asking means no.
        let asking = INCOMING.with(|l| {
            l.borrow()
                .iter()
                .any(|i| i.id == id && i.window.get_state() == 0)
        });
        if asking {
            with_incoming(id, |i| i.receiver.respond(id, false));
        }
        close_incoming(id);
        slint::CloseRequestResponse::HideWindow
    });
    let _ = w.show();
    w.window().with_winit_window(|win| win.focus_window());
    INCOMING.with(|l| {
        l.borrow_mut().push(Incoming {
            id,
            window: w,
            receiver,
            sender: request.from.name.clone(),
            paths: Vec::new(),
        })
    });
}

fn fill_request(w: &IncomingWindow, request: &share::IncomingRequest) {
    let name = &request.from.name;
    w.set_sender(name.as_str().into());
    w.set_initial(initial(name).into());
    w.set_tint(tint(name));
    w.set_kind(kind_code(request.from.kind));
    let n = request.files.len();
    let what = if n == 1 {
        "a file".to_string()
    } else {
        format!("{n} files")
    };
    w.set_summary(
        format!(
            "wants to send you {what} ({})",
            format_size(request.total_size() as f64)
        )
        .into(),
    );
    const SHOWN: usize = 4;
    let rows: Vec<IncomingFileRow> = request
        .files
        .iter()
        .take(SHOWN)
        .map(|f| IncomingFileRow {
            name: f.name.as_str().into(),
            detail: format_size(f.size as f64).into(),
            kind: if f.mime.starts_with("image/") {
                1
            } else if f.mime.starts_with("video/") {
                2
            } else {
                0
            },
        })
        .collect();
    w.set_files(ModelRc::new(VecModel::from(rows)));
    w.set_more(if n > SHOWN {
        format!("and {} more", n - SHOWN).into()
    } else {
        SharedString::new()
    });
    w.set_pin(request.pin.as_str().into());
    w.set_state(0);
}

fn received(id: u64, paths: Vec<PathBuf>) {
    let Some(app) = app() else { return };
    let Some(sender) = INCOMING.with(|l| {
        l.borrow()
            .iter()
            .find(|i| i.id == id)
            .map(|i| i.sender.clone())
    }) else {
        return;
    };
    let n = paths.len();
    let what = if n == 1 {
        "1 file".to_string()
    } else {
        format!("{n} files")
    };
    let auto_open = app.settings.borrow().sharing.open_received;
    if auto_open && paths.iter().any(|p| is_media(p)) {
        close_incoming(id);
        crate::toast::show(&format!("Received {what} from {sender}"));
        open_received(&app, &paths, false);
        return;
    }
    let folder = paths
        .first()
        .and_then(|p| p.parent())
        .map(crate::settings_window::display_path)
        .unwrap_or_default();
    with_incoming(id, |i| {
        i.paths = paths.clone();
        i.window.set_state(2);
        i.window.set_progress(1.0);
        i.window
            .set_status(format!("Received {what}. Saved to {folder}.").into());
    });
}

/// Opens received images and videos in Snaptern; with `everything`, other files open in
/// their default apps.
fn open_received(app: &Rc<App>, paths: &[PathBuf], everything: bool) {
    let (media, other): (Vec<PathBuf>, Vec<PathBuf>) =
        paths.iter().cloned().partition(|p| is_media(p));
    for p in &media {
        app.add_recent(p.clone());
    }
    if !media.is_empty() {
        app.open_paths(&media);
    }
    if everything {
        for p in other {
            let _ = open::that_detached(p);
        }
    }
}

fn is_media(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "gif"
            | "bmp"
            | "tif"
            | "tiff"
            | "mp4"
            | "mov"
            | "m4v"
            | "webm"
            | "mkv"
    )
}

// ----- settings pane ------------------------------------------------------------------------

/// Copies the sharing settings into the Settings window.
pub fn populate_settings(app: &Rc<App>, w: &SettingsWindow) {
    let s = app.settings.borrow();
    w.set_receive_mode(match s.sharing.receive {
        ReceiveMode::Off => 0,
        ReceiveMode::TenMinutes => 1,
        ReceiveMode::Always => 2,
    });
    w.set_share_device_name(s.sharing.device_name.as_str().into());
    w.set_share_device_placeholder(share::default_device_name().into());
    w.set_receive_dir(crate::settings_window::display_path(&s.sharing.receive_dir()).into());
    w.set_open_received(s.sharing.open_received);
    drop(s);
    w.set_receive_status(receive_status().into());
    let (ok, text) = airdrop_status();
    w.set_airdrop_ok(ok);
    w.set_airdrop_status(text.into());
}

/// Callbacks of the Sharing pane that aren't plain values (those go through set-bool,
/// set-int and set-text).
pub fn connect_settings(app: &Rc<App>, w: &SettingsWindow) {
    w.on_choose_receive_dir({
        let app = app.clone();
        let weak = w.as_weak();
        move || {
            let current = app.settings.borrow().sharing.receive_dir();
            let dialog = rfd::AsyncFileDialog::new()
                .set_title("Choose where received files are saved")
                .set_directory(&current);
            let app = app.clone();
            let weak = weak.clone();
            let _ = slint::spawn_local(async move {
                let Some(folder) = dialog.pick_folder().await else {
                    return;
                };
                let path = folder.path().to_path_buf();
                app.settings.borrow_mut().sharing.save_dir = Some(path.clone());
                app.save_settings();
                apply(&app, false);
                if let Some(w) = weak.upgrade() {
                    w.set_receive_dir(crate::settings_window::display_path(&path).into());
                }
            });
        }
    });
    w.on_receive_qr({
        let app = app.clone();
        move || open_receive_qr(&app)
    });
    w.on_reveal_receive_dir({
        let app = app.clone();
        move || {
            let dir = app.settings.borrow().sharing.receive_dir();
            let _ = std::fs::create_dir_all(&dir);
            crate::settings_window::reveal_in_folder(&dir);
        }
    });
    w.on_sharing_learn_more(learn_more);
}

/// A sharing value changed in Settings (already stored); applies it a moment later so
/// typing a device name doesn't restart the announcement on every key.
pub fn settings_changed(app: &Rc<App>, key: &str) {
    if key == "receive-mode" {
        apply(app, true);
        return;
    }
    let weak = Rc::downgrade(app);
    SETTINGS_TIMER.with(|t| {
        t.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(700),
            move || {
                if let Some(app) = weak.upgrade() {
                    apply(&app, false);
                }
            },
        )
    });
}

fn refresh_settings() {
    crate::settings_window::with_window(|w| {
        if let Some(app) = app() {
            let mode = app.settings.borrow().sharing.receive;
            w.set_receive_mode(match mode {
                ReceiveMode::Off => 0,
                ReceiveMode::TenMinutes => 1,
                ReceiveMode::Always => 2,
            });
        }
        w.set_receive_status(receive_status().into());
    });
}

/// Galaxy and Pixel phones leave Wi-Fi while their share sheet is open when sharing with
/// Apple devices is on, so they can't find computers on the network.
const PHONE_TIP: &str = " A phone that doesn't list this computer: close and reopen its share sheet, or turn off “Share with Apple devices” in its Quick Share settings so it stays on Wi-Fi.";

fn receive_status() -> String {
    let status = RECEIVING.with(|r| match r.borrow().as_ref() {
        None => "Off: nobody can send files to this computer.".into(),
        Some(r) => match r.until {
            Some(until) => {
                let left = until.saturating_duration_since(Instant::now()).as_secs();
                let minutes = left.div_ceil(60).max(1);
                format!(
                    "Visible as “{}” to everyone on this network for {minutes} more minute{}.",
                    r.name,
                    if minutes == 1 { "" } else { "s" }
                )
            }
            None => format!(
                "Visible as “{}” to everyone on this network while Snaptern runs.",
                r.name
            ),
        },
    });
    if RECEIVING.with(|r| r.borrow().is_some()) {
        status + PHONE_TIP
    } else {
        status
    }
}

fn airdrop_status() -> (bool, String) {
    match share::airdrop::availability() {
        share::airdrop::Availability::System => (
            true,
            "Use AirDrop… in the Share Nearby window. Files sent to this Mac arrive in Downloads."
                .into(),
        ),
        share::airdrop::Availability::OpenDrop => (
            true,
            "OpenDrop is ready: AirDrop devices appear in the Share Nearby window.".into(),
        ),
        share::airdrop::Availability::Unavailable(why) => (false, why),
    }
}

/// The sheet's footer has room for one short line; Settings › Sharing explains why.
const AIRDROP_SHORT_NOTE: &str = "iPhone or Mac? Use the QR code.";

fn learn_more() {
    if let Err(e) = open::that_detached(share::airdrop::DOCS_URL) {
        log::warn!("opening the sharing guide failed: {e}");
    }
}

// ----- the Share Nearby sheet ----------------------------------------------------------------

enum Target {
    QuickShare(share::Peer),
    #[cfg_attr(not(unix), allow(dead_code))]
    AirDrop(share::airdrop::AirDropPeer),
}

struct Entry {
    key: String,
    target: Target,
    transfer: Option<share::Transfer>,
    /// Same codes as `NearbyDevice.state`.
    state: i32,
}

struct Sheet {
    window: NearbyWindow,
    files: RefCell<Vec<PathBuf>>,
    devices: Rc<VecModel<NearbyDevice>>,
    entries: RefCell<Vec<Entry>>,
    discovery: RefCell<Option<share::Discovery>>,
    /// Bluetooth signal that makes nearby Android devices visible, while the sheet is open.
    wake: RefCell<Option<share::Wake>>,
    /// Download page for devices without Quick Share, started on "QR Code", and the
    /// session its events are tagged with.
    web: RefCell<Option<(share::WebShare, u64)>>,
    /// Quick Share devices nearby that are hidden from this computer.
    hidden: RefCell<std::collections::HashSet<String>>,
    #[cfg(unix)]
    airdrop_finder: RefCell<Option<share::airdrop::Finder>>,
}

/// Saves `image` as a PNG named `stem` in the cache and opens the sheet for it.
pub fn share_image(app: &Rc<App>, image: &image::RgbaImage, stem: &str) {
    let dir = snaptern_core::settings::cache_dir().join("nearby");
    // Earlier shares are no longer needed (a running transfer has the file open).
    if let Ok(old) = std::fs::read_dir(&dir) {
        for entry in old.flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("{}.png", share_file_stem(stem)));
    match crate::capture_flow::encode(image, snaptern_core::settings::ImageFormat::Png, 90, &path) {
        Ok(()) => share_files(app, vec![path]),
        Err(e) => crate::toast::show_error(&format!("Couldn't prepare the image: {e}")),
    }
}

fn share_file_stem(stem: &str) -> String {
    let s: String = stem
        .chars()
        .map(|c| if "/\\:*?\"<>|".contains(c) { '-' } else { c })
        .collect();
    let s = s.trim();
    if s.is_empty() {
        "Screenshot".into()
    } else {
        s.to_string()
    }
}

/// Opens the Share Nearby sheet for `files` (or points the open one at them).
pub fn share_files(app: &Rc<App>, files: Vec<PathBuf>) {
    APP.with(|a| *a.borrow_mut() = Rc::downgrade(app));
    let files: Vec<PathBuf> = files.into_iter().filter(|p| p.is_file()).collect();
    if files.is_empty() {
        crate::toast::show_error("There's no file to share yet");
        return;
    }
    let sheet = SHEET.with(|s| s.borrow().clone()).unwrap_or_else(|| {
        let sheet = new_sheet(app);
        SHEET.with(|s| *s.borrow_mut() = Some(sheet.clone()));
        start_discovery(&sheet);
        sheet
    });
    set_files(&sheet, files);
    // Finished or failed tiles are fresh again for the new files.
    for i in 0..sheet.entries.borrow().len() {
        let state = sheet.entries.borrow()[i].state;
        if state >= 4 {
            set_entry_state(&sheet, i, 0, String::new(), 0.0);
        }
    }
    let _ = sheet.window.show();
    sheet.window.window().with_winit_window(|w| {
        w.set_minimized(false);
        w.focus_window();
    });
}

fn new_sheet(app: &Rc<App>) -> Rc<Sheet> {
    let window = NearbyWindow::new().expect("nearby window");
    crate::chrome::install(&window);
    crate::settings_window::track_appearance(app, &window);
    let devices = Rc::new(VecModel::<NearbyDevice>::default());
    window.set_devices(ModelRc::from(devices.clone()));
    match share::airdrop::availability() {
        share::airdrop::Availability::System => window.set_airdrop_mode(1),
        share::airdrop::Availability::OpenDrop => window.set_airdrop_mode(2),
        share::airdrop::Availability::Unavailable(_) => {
            window.set_airdrop_mode(0);
            window.set_airdrop_note(AIRDROP_SHORT_NOTE.into());
        }
    }
    let sheet = Rc::new(Sheet {
        window,
        files: RefCell::new(Vec::new()),
        devices,
        entries: RefCell::new(Vec::new()),
        discovery: RefCell::new(None),
        wake: RefCell::new(None),
        web: RefCell::new(None),
        hidden: RefCell::new(Default::default()),
        #[cfg(unix)]
        airdrop_finder: RefCell::new(None),
    });
    let w = &sheet.window;
    w.on_pick(|i| pick(i as usize));
    w.on_cancel(|i| {
        if let Some(sheet) = SHEET.with(|s| s.borrow().clone())
            && let Some(e) = sheet.entries.borrow().get(i as usize)
            && let Some(t) = &e.transfer
        {
            t.cancel();
        }
    });
    w.on_airdrop(|| {
        let Some(sheet) = SHEET.with(|s| s.borrow().clone()) else {
            return;
        };
        let files = sheet.files.borrow().clone();
        match share::airdrop::send_with_system(&files) {
            Ok(()) => close_sheet(),
            Err(e) => crate::toast::show_error(&e),
        }
    });
    w.on_learn_more(learn_more);
    w.on_show_qr(show_qr);
    w.on_copy_url(|| {
        let Some(sheet) = SHEET.with(|s| s.borrow().clone()) else {
            return;
        };
        let url = sheet.window.get_qr_url();
        match crate::clipboard::copy_text(&url) {
            Ok(()) => crate::toast::show_info("Link copied"),
            Err(e) => crate::toast::show_error(&format!("Couldn't copy the link: {e}")),
        }
    });
    w.on_dismiss(close_sheet);
    w.window().on_close_requested(|| {
        close_sheet();
        slint::CloseRequestResponse::HideWindow
    });
    sheet
}

fn close_sheet() {
    // Dropping the sheet stops discovery; transfers already running continue and report
    // the outcome with a toast.
    if let Some(sheet) = SHEET.with(|s| s.borrow_mut().take()) {
        let _ = sheet.window.hide();
        // Withdrawing the Bluetooth signal talks to BlueZ: never on the UI thread.
        if let Some(wake) = sheet.wake.borrow_mut().take() {
            // `Wake` only holds the advertisement on Linux; elsewhere it is empty.
            #[cfg_attr(not(target_os = "linux"), allow(clippy::drop_non_drop))]
            let _ = std::thread::Builder::new()
                .name("nearby-wake-stop".into())
                .spawn(move || drop(wake));
        }
    }
}

fn set_files(sheet: &Sheet, files: Vec<PathBuf>) {
    let w = &sheet.window;
    let total: u64 = files
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .sum();
    let first = &files[0];
    let video = is_video(first);
    if files.len() == 1 {
        w.set_file_title(
            first
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .as_ref()
                .into(),
        );
        w.set_file_detail(format!("{} · {}", kind_label(first), format_size(total as f64)).into());
    } else {
        w.set_file_title(format!("{} files", files.len()).into());
        w.set_file_detail(format_size(total as f64).into());
    }
    w.set_video(video);
    w.set_has_preview(false);
    if !video && is_media(first) {
        load_preview(first.clone());
    }
    let changed = *sheet.files.borrow() != files;
    *sheet.files.borrow_mut() = files;
    // A link given out for the old files must not serve the new ones: start a new page.
    if changed && sheet.web.borrow_mut().take().is_some() && sheet.window.get_qr_open() {
        show_qr();
    }
}

/// Shows the QR code of the download page, starting the page the first time.
fn show_qr() {
    let Some(sheet) = SHEET.with(|s| s.borrow().clone()) else {
        return;
    };
    if sheet.web.borrow().is_none() {
        let files = sheet.files.borrow().clone();
        let session = next_qr_session();
        let started = share::serve_files(files, move |event| {
            let _ = slint::invoke_from_event_loop(move || on_web_event(session, event));
        });
        match started {
            Ok(web) => {
                log::info!("nearby: download page on {}", web.host());
                sheet.window.set_qr_url(web.url().into());
                sheet.window.set_qr_image(qr_image(web.url()));
                sheet.window.set_qr_status(SharedString::new());
                *sheet.web.borrow_mut() = Some((web, session));
            }
            Err(e) => {
                log::warn!("nearby: no download page: {e}");
                crate::toast::show_error(&format!("Couldn't share by QR code: {e}"));
                return;
            }
        }
    }
    sheet.window.set_qr_open(true);
}

fn on_web_event(session: u64, event: share::WebEvent) {
    let Some(sheet) = SHEET.with(|s| s.borrow().clone()) else {
        return;
    };
    if sheet.web.borrow().as_ref().map(|w| w.1) != Some(session) {
        return;
    }
    let status = match event {
        share::WebEvent::Opened { .. } => "Opened on a device. Waiting for the download…".into(),
        share::WebEvent::Downloaded { name, .. } => format!("Downloaded “{name}”"),
        share::WebEvent::Received { .. } => return,
    };
    sheet.window.set_qr_status(status.into());
}

/// Black-on-white QR code, one pixel per module plus a quiet zone; the window scales it
/// up without smoothing.
fn qr_image(text: &str) -> slint::Image {
    let Ok(code) = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::M) else {
        return slint::Image::default();
    };
    let width = code.width();
    let quiet = 2;
    let size = (width + 2 * quiet) as u32;
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(size, size);
    let colors = code.to_colors();
    for (i, px) in buf.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i % size as usize, i / size as usize);
        let dark = x >= quiet
            && y >= quiet
            && x < quiet + width
            && y < quiet + width
            && colors[(y - quiet) * width + (x - quiet)] == qrcode::Color::Dark;
        let v = if dark { 0 } else { 255 };
        *px = slint::Rgba8Pixel {
            r: v,
            g: v,
            b: v,
            a: 255,
        };
    }
    slint::Image::from_rgba8(buf)
}

/// Decodes a small preview off the UI thread.
fn load_preview(path: PathBuf) {
    std::thread::spawn(move || {
        let Ok(img) = snaptern_media::image_codec::open_image(&path) else {
            return;
        };
        let img = image::DynamicImage::ImageRgba8(img);
        let thumb = img.thumbnail(112, 112).to_rgba8();
        let (w, h) = thumb.dimensions();
        let raw = thumb.into_raw();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(sheet) = SHEET.with(|s| s.borrow().clone()) else {
                return;
            };
            if sheet.files.borrow().first() != Some(&path) {
                return;
            }
            let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&raw, w, h);
            sheet.window.set_preview(slint::Image::from_rgba8(buf));
            sheet.window.set_has_preview(true);
        });
    });
}

/// Sends the Bluetooth wake-up off the UI thread (D-Bus calls) and keeps it with the sheet.
fn start_wake(sheet: &Rc<Sheet>) {
    let window = sheet.window.as_weak();
    std::thread::Builder::new()
        .name("nearby-wake".into())
        .spawn(move || {
            let wake = match share::wake_nearby_devices() {
                Ok(w) => w,
                Err(e) => return log::info!("nearby: no Bluetooth wake-up: {e}"),
            };
            log::info!("nearby: Bluetooth wake-up on {}", wake.adapter());
            let _ = slint::invoke_from_event_loop(move || {
                let Some(sheet) = SHEET.with(|s| s.borrow().clone()) else {
                    return;
                };
                if window.upgrade().is_none() {
                    return;
                }
                sheet.window.set_hint(WAKE_HINT.into());
                *sheet.wake.borrow_mut() = Some(wake);
            });
        })
        .ok();
}

/// The empty-list hint while Bluetooth wakes devices up.
const WAKE_HINT: &str = "Nearby Android phones and tablets appear by themselves when their Quick Share is visible to everyone. Others: open Quick Share on the device you want to send to.";

fn hidden_note(count: usize) -> String {
    match count {
        0 => String::new(),
        // Phones set to Everyone also announce themselves hidden until the Bluetooth
        // wake-up reaches them, which takes a few seconds.
        1 => "A device nearby is hidden. If its Quick Share is visible to everyone, it appears in a few seconds; otherwise open Quick Share on it and set who can share with it to Everyone.".into(),
        n => format!("{n} devices nearby are hidden. Those visible to everyone appear in a few seconds; on the others, open Quick Share and set who can share with it to Everyone."),
    }
}

fn set_hidden(sheet: &Sheet, id: String, hidden: bool) {
    let mut set = sheet.hidden.borrow_mut();
    let changed = if hidden {
        set.insert(id)
    } else {
        set.remove(&id)
    };
    if changed {
        sheet.window.set_hidden_note(hidden_note(set.len()).into());
    }
}

fn start_discovery(sheet: &Rc<Sheet>) {
    start_wake(sheet);
    match share::discover(|event| {
        let _ = slint::invoke_from_event_loop(move || on_discovery(event));
    }) {
        Ok(d) => *sheet.discovery.borrow_mut() = Some(d),
        Err(e) => {
            log::warn!("nearby: discovery failed: {e}");
            sheet
                .window
                .set_problem("Snaptern can't search this network for devices.".into());
        }
    }
    #[cfg(unix)]
    if matches!(
        share::airdrop::availability(),
        share::airdrop::Availability::OpenDrop
    ) {
        match share::airdrop::find(|peer| {
            let _ = slint::invoke_from_event_loop(move || {
                add_device(
                    format!("airdrop:{}", peer.id),
                    Target::AirDrop(peer.clone()),
                    &peer.name,
                    0,
                    true,
                );
            });
        }) {
            Ok(f) => *sheet.airdrop_finder.borrow_mut() = Some(f),
            Err(e) => log::warn!("nearby: OpenDrop failed: {e}"),
        }
    }
}

fn on_discovery(event: share::DiscoveryEvent) {
    let own = RECEIVING.with(|r| r.borrow().as_ref().map(|r| r.receiver.endpoint_id()));
    match event {
        share::DiscoveryEvent::Found(peer) => {
            if Some(&peer.id) == own.as_ref() {
                return;
            }
            if let Some(sheet) = SHEET.with(|s| s.borrow().clone()) {
                // It switched to visible.
                set_hidden(&sheet, peer.id.clone(), false);
            }
            let name = peer.device.name.clone();
            let kind = kind_code(peer.device.kind);
            add_device(
                peer.id.clone(),
                Target::QuickShare(peer),
                &name,
                kind,
                false,
            );
        }
        share::DiscoveryEvent::Hidden(id) => {
            if Some(&id) == own.as_ref() {
                return;
            }
            let Some(sheet) = SHEET.with(|s| s.borrow().clone()) else {
                return;
            };
            // Visible before, hidden now: it can't receive any more.
            let pos = sheet
                .entries
                .borrow()
                .iter()
                .position(|e| e.key == id && e.state == 0);
            if let Some(i) = pos {
                sheet.entries.borrow_mut().remove(i);
                sheet.devices.remove(i);
            }
            set_hidden(&sheet, id, true);
        }
        share::DiscoveryEvent::Lost(id) => {
            let Some(sheet) = SHEET.with(|s| s.borrow().clone()) else {
                return;
            };
            set_hidden(&sheet, id.clone(), false);
            let pos = sheet
                .entries
                .borrow()
                .iter()
                .position(|e| e.key == id && e.state == 0);
            if let Some(i) = pos {
                sheet.entries.borrow_mut().remove(i);
                sheet.devices.remove(i);
            }
        }
    }
}

fn add_device(key: String, target: Target, name: &str, kind: i32, airdrop: bool) {
    let Some(sheet) = SHEET.with(|s| s.borrow().clone()) else {
        return;
    };
    let existing = sheet.entries.borrow().iter().position(|e| e.key == key);
    let row = NearbyDevice {
        name: name.into(),
        initial: initial(name).into(),
        tint: tint(name),
        kind,
        airdrop,
        state: 0,
        status: if airdrop { "AirDrop" } else { "" }.into(),
        progress: 0.0,
    };
    match existing {
        Some(i) => {
            // Same device, maybe a new address: keep the tile and any running transfer.
            let mut entries = sheet.entries.borrow_mut();
            entries[i].target = target;
            if entries[i].state == 0 {
                sheet.devices.set_row_data(i, row);
            }
        }
        None => {
            sheet.entries.borrow_mut().push(Entry {
                key,
                target,
                transfer: None,
                state: 0,
            });
            sheet.devices.push(row);
        }
    }
}

fn set_entry_state(sheet: &Sheet, i: usize, state: i32, status: String, progress: f32) {
    if let Some(e) = sheet.entries.borrow_mut().get_mut(i) {
        e.state = state;
        if state >= 4 {
            e.transfer = None;
        }
    }
    if let Some(mut row) = sheet.devices.row_data(i) {
        row.state = state;
        row.status = if state == 0 && row.airdrop {
            "AirDrop".into()
        } else {
            status.into()
        };
        row.progress = progress;
        sheet.devices.set_row_data(i, row);
    }
}

fn pick(i: usize) {
    let Some(app) = app() else { return };
    let Some(sheet) = SHEET.with(|s| s.borrow().clone()) else {
        return;
    };
    let files = sheet.files.borrow().clone();
    let (key, target_name) = {
        let entries = sheet.entries.borrow();
        let Some(e) = entries.get(i) else { return };
        if (1..=3).contains(&e.state) {
            return;
        }
        let name = match &e.target {
            Target::QuickShare(p) => p.device.name.clone(),
            Target::AirDrop(p) => p.name.clone(),
        };
        (e.key.clone(), name)
    };
    set_entry_state(&sheet, i, 1, "Connecting…".into(), 0.0);
    let on_event = {
        let key = key.clone();
        move |event: share::SendEvent| {
            let key = key.clone();
            let name = target_name.clone();
            let _ = slint::invoke_from_event_loop(move || on_send_event(&key, &name, event));
        }
    };
    let transfer = match &sheet.entries.borrow()[i].target {
        Target::QuickShare(peer) => Some(share::send_files(
            peer.addrs.clone(),
            share::this_device(&app.settings.borrow().sharing.device_name),
            peer.device.clone(),
            files,
            on_event,
        )),
        #[cfg(unix)]
        Target::AirDrop(peer) => {
            // OpenDrop sends from the list `find` saves when it stops.
            if let Some(f) = sheet.airdrop_finder.borrow_mut().take() {
                f.stop();
            }
            share::airdrop::send_with_opendrop(peer.id.clone(), files, on_event);
            None
        }
        #[cfg(not(unix))]
        Target::AirDrop(_) => None,
    };
    if let Some(e) = sheet.entries.borrow_mut().get_mut(i) {
        e.transfer = transfer;
    }
}

fn on_send_event(key: &str, name: &str, event: share::SendEvent) {
    let sheet = SHEET.with(|s| s.borrow().clone());
    let index = sheet
        .as_ref()
        .and_then(|s| s.entries.borrow().iter().position(|e| e.key == key));
    let (state, status, progress) = match &event {
        share::SendEvent::Connecting => (1, "Connecting…".to_string(), 0.0),
        share::SendEvent::WaitingForAccept { pin } => (2, format!("Waiting · PIN {pin}"), 0.0),
        share::SendEvent::Sending { sent, total } => {
            (3, "Sending…".to_string(), fraction(*sent, *total))
        }
        share::SendEvent::Sent => (4, "Sent".to_string(), 1.0),
        share::SendEvent::Declined(_) => (5, "Declined".to_string(), 0.0),
        share::SendEvent::Cancelled => (0, String::new(), 0.0),
        share::SendEvent::Failed(e) => {
            log::warn!("nearby: sending to {name} failed: {e}");
            (5, "Couldn't send".to_string(), 0.0)
        }
    };
    match (sheet, index) {
        (Some(sheet), Some(i)) => set_entry_state(&sheet, i, state, status, progress),
        // The sheet was closed: report the outcome.
        _ => match event {
            share::SendEvent::Sent => crate::toast::show(&format!("Sent to {name}")),
            share::SendEvent::Declined(_) => crate::toast::show_info(&format!("{name} declined")),
            share::SendEvent::Failed(_) => {
                crate::toast::show_error(&format!("Couldn't send to {name}"))
            }
            _ => {}
        },
    }
}

// ----- helpers --------------------------------------------------------------------------------

fn fraction(done: u64, total: u64) -> f32 {
    if total == 0 {
        1.0
    } else {
        (done as f64 / total as f64) as f32
    }
}

fn kind_code(kind: share::DeviceKind) -> i32 {
    match kind {
        share::DeviceKind::Unknown => 0,
        share::DeviceKind::Phone => 1,
        share::DeviceKind::Tablet => 2,
        share::DeviceKind::Laptop => 3,
    }
}

fn initial(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".into())
}

/// A stable avatar color per device name (macOS system colors).
fn tint(name: &str) -> slint::Color {
    const COLORS: [u32; 8] = [
        0x5e5ce6, 0xff9f0a, 0x30b0c7, 0x34c759, 0xff375f, 0xbf5af2, 0x0a84ff, 0xac8e68,
    ];
    let hash = name.bytes().fold(2166136261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16777619)
    });
    slint::Color::from_argb_encoded(0xff00_0000 | COLORS[hash as usize % COLORS.len()])
}

fn is_video(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "mp4" | "mov" | "m4v" | "webm" | "mkv"
    )
}

fn kind_label(path: &Path) -> String {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_uppercase();
    if is_video(path) {
        format!("{ext} video")
    } else if is_media(path) {
        format!("{ext} image")
    } else if ext.is_empty() {
        "File".into()
    } else {
        format!("{ext} file")
    }
}

/// Approximate file size: `850 KB`, `12 MB`, `1.4 GB`.
fn format_size(bytes: f64) -> String {
    let mb = bytes / 1e6;
    if mb < 1.0 {
        format!("{} KB", ((bytes / 1e3).round() as u64).max(1))
    } else if mb < 10.0 {
        format!("{mb:.1} MB")
    } else if mb < 1000.0 {
        format!("{} MB", mb.round() as u64)
    } else {
        format!("{:.1} GB", mb / 1000.0)
    }
}

// ----- screenshots ------------------------------------------------------------------------------

/// Demo states for `--screenshots` (see shots.rs).
pub fn shots(app: &Rc<App>, shot: crate::shots::Shot) {
    let w = NearbyWindow::new().expect("nearby window");
    crate::settings_window::track_appearance(app, &w);
    let thumb = crate::shots::demo_image(224, 140);
    let thumb = image::DynamicImage::ImageRgba8(thumb)
        .thumbnail(112, 112)
        .to_rgba8();
    let (tw, th) = thumb.dimensions();
    w.set_preview(slint::Image::from_rgba8(
        slint::SharedPixelBuffer::clone_from_slice(thumb.as_raw(), tw, th),
    ));
    w.set_has_preview(true);
    w.set_file_title("Screenshot 2026-11-29 at 10.42.07.png".into());
    w.set_file_detail("PNG image · 1.2 MB".into());
    w.set_airdrop_mode(0);
    w.set_airdrop_note(AIRDROP_SHORT_NOTE.into());
    let devices = Rc::new(VecModel::<NearbyDevice>::default());
    w.set_devices(ModelRc::from(devices.clone()));
    shot("nearby-searching", w.window(), 480, 400);
    w.set_hint(WAKE_HINT.into());
    shot("nearby-searching-bluetooth", w.window(), 480, 400);
    w.set_hidden_note(hidden_note(1).into());
    shot("nearby-searching-hidden", w.window(), 480, 400);

    let row = |name: &str, kind: i32, state: i32, status: &str, progress: f32| NearbyDevice {
        name: name.into(),
        initial: initial(name).into(),
        tint: tint(name),
        kind,
        airdrop: false,
        state,
        status: status.into(),
        progress,
    };
    devices.set_vec(vec![
        row("Pixel 9 Pro", 1, 2, "Waiting · PIN 4821", 0.0),
        row("Galaxy Tab S9", 2, 3, "Sending…", 0.62),
        row("Office ThinkPad", 3, 4, "Sent", 1.0),
        row("Anna’s Phone", 1, 5, "Declined", 0.0),
        row("Chromebook", 3, 0, "", 0.0),
    ]);
    w.set_hidden_note(SharedString::new());
    shot("nearby-devices", w.window(), 480, 400);
    w.set_hidden_note(hidden_note(2).into());
    shot("nearby-devices-hidden", w.window(), 480, 520);
    w.set_hidden_note(SharedString::new());
    w.set_qr_url("http://10.1.20.96:47824/Zm9vYmFyYmF6cXV4/".into());
    w.set_qr_image(qr_image("http://10.1.20.96:47824/Zm9vYmFyYmF6cXV4/"));
    w.set_qr_open(true);
    shot("nearby-qr", w.window(), 480, 400);
    w.set_qr_status("Downloaded “Screenshot 2026-11-29 at 10.42.07.png”".into());
    shot("nearby-qr-downloaded", w.window(), 480, 400);
    w.set_qr_open(false);
    w.set_airdrop_mode(1);
    w.set_airdrop_note(SharedString::new());
    w.global::<crate::Theme>().invoke_set_appearance(2);
    shot("nearby-devices-dark-macos", w.window(), 480, 400);
    w.global::<crate::Theme>().invoke_set_appearance(0);

    let q = ReceiveQrWindow::new().expect("receive qr window");
    crate::settings_window::track_appearance(app, &q);
    q.set_qr_image(qr_image("http://10.1.20.96:47824/Zm9vYmFyYmF6cXV4/"));
    q.set_url("http://10.1.20.96:47824/Zm9vYmFyYmF6cXV4/".into());
    shot("nearby-receive-qr", q.window(), 400, 470);
    q.set_status("Received 3 files, saved to ~/Downloads".into());
    q.set_received_any(true);
    q.set_received_media(true);
    shot("nearby-receive-qr-received", q.window(), 400, 470);

    let r = IncomingWindow::new().expect("incoming window");
    crate::settings_window::track_appearance(app, &r);
    let request = share::IncomingRequest {
        id: 1,
        from: share::DeviceInfo {
            name: "Pixel 9 Pro".into(),
            kind: share::DeviceKind::Phone,
        },
        pin: "4821".into(),
        files: vec![
            share::IncomingFile {
                name: "PXL_20261129_104207.jpg".into(),
                size: 3_400_000,
                mime: "image/jpeg".into(),
            },
            share::IncomingFile {
                name: "PXL_20261129_104311.mp4".into(),
                size: 48_200_000,
                mime: "video/mp4".into(),
            },
        ],
    };
    fill_request(&r, &request);
    r.set_reveal_label(crate::settings_window::reveal_label().into());
    shot("nearby-incoming", r.window(), 400, 290);
    r.set_state(1);
    r.set_progress(0.37);
    r.set_status("Receiving… 19 MB of 52 MB".into());
    shot("nearby-incoming-receiving", r.window(), 400, 290);
    r.set_state(2);
    r.set_progress(1.0);
    r.set_status("Received 2 files. Saved to ~/Downloads.".into());
    shot("nearby-incoming-received", r.window(), 400, 290);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_codes_scan_back_to_the_link() {
        let url = "http://10.1.20.96:47824/Zm9vYmFyYmF6cXV4/";
        let img = qr_image(url);
        let px = img.to_rgba8().expect("pixel image");
        let small =
            image::RgbaImage::from_raw(px.width(), px.height(), px.as_bytes().to_vec()).unwrap();
        let big = image::imageops::resize(
            &small,
            small.width() * 8,
            small.height() * 8,
            image::imageops::FilterType::Nearest,
        );
        let found = snaptern_ml::decode_qr(&big);
        assert_eq!(found.first().map(|q| q.text.as_str()), Some(url));
    }

    #[test]
    fn settings_name_the_port_the_receiver_uses() {
        let ui = include_str!("../ui/settings.slint");
        assert!(ui.contains(&format!(
            "allow TCP ports {} and {}",
            share::DEFAULT_PORT,
            share::WEB_PORT
        )));
    }

    #[test]
    fn avatars_have_stable_initials_and_colors() {
        assert_eq!(initial("pixel 9"), "P");
        assert_eq!(initial("  ’Anna"), "A");
        assert_eq!(initial("…"), "?");
        assert_eq!(tint("Pixel"), tint("Pixel"));
    }

    #[test]
    fn shared_image_names_are_safe() {
        assert_eq!(share_file_stem("a/b:c"), "a-b-c");
        assert_eq!(share_file_stem("  "), "Screenshot");
    }

    #[test]
    fn sizes_and_fractions() {
        assert_eq!(format_size(850_000.0), "850 KB");
        assert_eq!(format_size(1_200_000.0), "1.2 MB");
        assert_eq!(fraction(0, 0), 1.0);
        assert_eq!(fraction(1, 4), 0.25);
    }
}
