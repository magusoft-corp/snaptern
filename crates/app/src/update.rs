//! Updates: asks GitHub for the latest release ~30 s after startup and then once a day
//! while running. A newer version is announced once (notification) and shown on Home and
//! in Settings › General. "Update Now" downloads the package for this kind of install on
//! one worker thread, checks the signature of the release's checksum list and the package's
//! SHA-256 against that list, unpacks it next to the installation and, on "Restart to
//! Update" (or when quitting, with "Install on Quit"), swaps it in and opens the new
//! version. Installs that can't replace themselves (Flatpak, read-only folders, source
//! builds) get the download page instead. Nothing runs at idle; failures of the
//! background check are only logged.
//!
//! Design notes: docs/research/ota-updates.md.

pub mod cli;
pub mod install;
pub mod kind;
pub mod net;
pub mod release;
pub mod signature;

use crate::app::App;
use install::Staged;
use kind::{Blocked, Install};
pub use release::{Release, is_newer, parse_release};
use std::cell::{Cell, OnceCell, RefCell};
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const LATEST_URL: &str = "https://api.github.com/repos/magusoft-corp/snaptern/releases/latest";
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(30);
/// How often a running app re-evaluates whether a check is due.
const TICK: Duration = Duration::from_secs(3600);
const CHECK_EVERY: u64 = 24 * 3600;
const MAX_RESPONSE: u64 = 1 << 20;
const MAX_SUMS: u64 = 64 * 1024;
/// Progress reaches the UI at most this often.
const PROGRESS_EVERY: Duration = Duration::from_millis(150);

/// A check is due when none succeeded yet or the last one is a day old.
pub fn check_due(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|t| now.saturating_sub(t) >= CHECK_EVERY || t > now)
}

/// The API endpoint; `SNAPTERN_UPDATE_URL` overrides it (tests, mirrors).
pub fn endpoint() -> String {
    std::env::var("SNAPTERN_UPDATE_URL").unwrap_or_else(|_| LATEST_URL.to_string())
}

/// With `SNAPTERN_UPDATE_URL`, packages may also come from that server (scheme, host and
/// port must match); otherwise only GitHub over HTTPS.
pub fn extra_origin() -> Option<String> {
    std::env::var("SNAPTERN_UPDATE_URL")
        .ok()
        .and_then(|u| net::origin_of(&u))
}

/// Blocking request for the latest release (call off the UI thread).
pub fn fetch(url: &str) -> Result<Release, String> {
    fetch_with(url, extra_origin().as_deref())
}

pub fn fetch_with(url: &str, extra: Option<&str>) -> Result<Release, String> {
    let body = net::fetch_small(url, "application/vnd.github+json", MAX_RESPONSE, extra)?;
    parse_release(&body)
}

/// What the worker reports while it works.
pub enum Progress {
    Downloading(u64, u64),
    Preparing,
}

/// Downloads (or reuses) the package of `release` for `install`, checks it against the
/// published SHA-256 (in a list signed with `key`) and unpacks it next to the
/// installation. Blocking.
pub fn fetch_and_prepare(
    key: &str,
    release: &Release,
    install: &Install,
    dir: &Path,
    extra: Option<&str>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Staged, net::DownloadError> {
    use net::DownloadError::Failed;
    let package = install.package(kind::Os::current());
    let (asset, sums) = release::pick(release, package, kind::machine_arch()).ok_or_else(|| {
        Failed(format!(
            "Snaptern {} has no {} download for this computer.",
            release.version,
            package.extension()
        ))
    })?;
    let text = net::fetch_small(&sums.url, "text/plain", MAX_SUMS, extra)
        .map_err(|e| Failed(format!("Couldn't get the checksums: {e}")))?;
    let signature = release::signature(release)
        .ok_or_else(|| Failed(format!("Snaptern {} isn't signed.", release.version)))?;
    let signature = net::fetch_small(&signature.url, "text/plain", MAX_SUMS, extra)
        .map_err(|e| Failed(format!("Couldn't get the signature: {e}")))?;
    signature::verify(key, &text, &signature).map_err(|e| Failed(e.into()))?;
    let expected = release::checksum_for(&String::from_utf8_lossy(&text), &asset.name)
        .ok_or_else(|| Failed(format!("The release has no checksum for {}.", asset.name)))?;
    std::fs::create_dir_all(dir).map_err(|e| Failed(e.to_string()))?;
    let dest = dir.join(&asset.name);
    let reuse = dest.is_file() && net::sha256_file(&dest).is_ok_and(|h| h == expected);
    if reuse {
        log::info!("update: reusing {}", dest.display());
    } else {
        log::info!("update: downloading {}", asset.url);
        let mut report = |done, total| progress(Progress::Downloading(done, total));
        net::download(
            &asset.url,
            &dest,
            asset.size,
            &expected,
            extra,
            cancel,
            &mut report,
        )?;
        log::info!(
            "update: {} verified (SHA-256 {})",
            asset.name,
            release::hex(&expected)
        );
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(net::DownloadError::Cancelled);
    }
    progress(Progress::Preparing);
    let staged = install::prepare(install, &dest, &release.version).map_err(Failed)?;
    // The unpacked copy is what gets installed; the archive is only kept for an MSI.
    if !matches!(install, Install::Msi { .. }) {
        let _ = std::fs::remove_file(&dest);
    }
    Ok(staged)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    /// Nothing to offer.
    Idle,
    /// A newer release the user hasn't skipped.
    Available,
    Downloading {
        done: u64,
        total: u64,
    },
    /// Checking and unpacking the download.
    Preparing,
    /// Unpacked next to the installation; waiting for "Restart to Update".
    Ready,
    Failed(String),
}

/// What happens to a ready update when Snaptern quits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OnExit {
    Nothing,
    Install,
    InstallAndRelaunch,
}

struct State {
    app: RefCell<Weak<App>>,
    /// The newer release on offer.
    release: RefCell<Option<Release>>,
    phase: RefCell<Phase>,
    /// "Later": the Home banner stays hidden until the next start or check.
    later: Cell<bool>,
    /// Started without a click (Download updates automatically): failures stay quiet.
    auto: Cell<bool>,
    install: OnceCell<Result<Install, Blocked>>,
    staged: RefCell<Option<Staged>>,
    cancel: RefCell<Option<Arc<AtomicBool>>>,
    on_exit: Cell<OnExit>,
    checking: Cell<bool>,
    timer: slint::Timer,
    /// The version the previous run updated to (shown in Settings).
    updated: RefCell<Option<String>>,
}

impl Default for State {
    fn default() -> Self {
        State {
            app: RefCell::default(),
            release: RefCell::default(),
            phase: RefCell::new(Phase::Idle),
            later: Cell::default(),
            auto: Cell::default(),
            install: OnceCell::new(),
            staged: RefCell::default(),
            cancel: RefCell::default(),
            on_exit: Cell::new(OnExit::Nothing),
            checking: Cell::default(),
            timer: slint::Timer::default(),
            updated: RefCell::default(),
        }
    }
}

thread_local! {
    static STATE: State = State::default();
}

/// How this copy is installed (detected once, on first use).
fn install_kind() -> Result<Install, Blocked> {
    STATE.with(|s| s.install.get_or_init(kind::detect).clone())
}

/// Schedules the checks and reports the result of an update the previous run installed.
/// Network-free and instant: safe during startup.
pub fn start(app: &Rc<App>) {
    let remembered = {
        let s = app.settings.borrow();
        let u = &s.updates;
        match (&u.latest_version, &u.latest_url) {
            (Some(v), Some(url))
                if u.enabled
                    && is_newer(v, current_version())
                    && u.skipped_version.as_deref() != Some(v) =>
            {
                Some(Release {
                    version: v.clone(),
                    url: url.clone(),
                    notes: u.latest_notes.clone().unwrap_or_default(),
                    assets: Vec::new(),
                })
            }
            _ => None,
        }
    };
    let outcome = install::take_outcome(&install::updates_dir(), current_version());
    STATE.with(|s| {
        *s.app.borrow_mut() = Rc::downgrade(app);
        if remembered.is_some() {
            *s.phase.borrow_mut() = Phase::Available;
        }
        *s.release.borrow_mut() = remembered;
    });
    match outcome {
        Some(install::Outcome::Updated(version)) => {
            log::info!("update: now running {version}");
            STATE.with(|s| *s.updated.borrow_mut() = Some(version));
        }
        Some(install::Outcome::Failed { version, error }) => {
            log::warn!("update to {version} failed: {error}");
            STATE.with(|s| {
                if s.release.borrow().is_none() {
                    *s.release.borrow_mut() = Some(Release {
                        version: version.clone(),
                        url: release::RELEASES_URL.to_string(),
                        ..Release::default()
                    });
                }
                *s.phase.borrow_mut() = Phase::Failed(error);
            });
        }
        None => {}
    }
    slint::Timer::single_shot(FIRST_CHECK_AFTER, || {
        check_if_due();
        STATE.with(|s| {
            s.timer
                .start(slint::TimerMode::Repeated, TICK, check_if_due)
        });
    });
}

fn app() -> Option<Rc<App>> {
    STATE.with(|s| s.app.borrow().upgrade())
}

fn check_if_due() {
    let Some(app) = app() else { return };
    let due = {
        let s = app.settings.borrow();
        s.updates.enabled && check_due(s.updates.last_check, now())
    };
    if due {
        check(false);
    } else if app.settings.borrow().updates.auto_download
        && matches!(phase(), Phase::Available)
        && install_kind().is_ok()
    {
        // Found by an earlier run but not downloaded yet.
        start_download(true);
    }
}

/// The release on offer, if any.
pub fn available() -> Option<Release> {
    STATE.with(|s| s.release.borrow().clone())
}

pub fn phase() -> Phase {
    STATE.with(|s| s.phase.borrow().clone())
}

/// Starts a check in the background. `manual` (Settings › Check Now) reports the result
/// in Settings instead of showing a notification.
pub fn check(manual: bool) {
    if STATE.with(|s| s.checking.replace(true)) {
        return;
    }
    if manual {
        crate::settings_window::set_update_status("Checking for updates…");
    }
    let url = endpoint();
    std::thread::spawn(move || {
        let result = fetch(&url);
        let _ = slint::invoke_from_event_loop(move || finish(result, manual));
    });
}

/// "Snaptern is up to date · checked at 14:02" (the time of the last check, when known).
pub fn up_to_date_text(checked: Option<u64>) -> String {
    let when = checked
        .and_then(|t| chrono::DateTime::from_timestamp(t as i64, 0))
        .map(|t| {
            let local = t.with_timezone(&chrono::Local);
            if local.date_naive() == chrono::Local::now().date_naive() {
                format!(" · checked at {}", local.format("%H:%M"))
            } else {
                format!(" · checked {}", local.format("%Y-%m-%d"))
            }
        })
        .unwrap_or_default();
    format!("Snaptern is up to date{when}")
}

/// The line under the version in Settings when nothing is on offer.
pub fn status_text(last_check: Option<u64>) -> String {
    if let Some(version) = STATE.with(|s| s.updated.borrow().clone()) {
        return format!("Updated to Snaptern {version}");
    }
    match last_check {
        Some(t) => up_to_date_text(Some(t)),
        None => String::new(),
    }
}

fn finish(result: Result<Release, String>, manual: bool) {
    STATE.with(|s| s.checking.set(false));
    let Some(app) = app() else { return };
    let release = match result {
        Ok(r) => r,
        Err(e) => {
            log::info!("update check failed: {e}");
            if manual {
                crate::settings_window::set_update_status(
                    "Couldn't check for updates. Are you online?",
                );
            }
            return;
        }
    };
    let newer = is_newer(&release.version, current_version());
    log::info!(
        "update check: latest {} (running {}){}",
        release.version,
        current_version(),
        if newer { ", update available" } else { "" }
    );
    let (skipped, notify, auto_download) = {
        let mut s = app.settings.borrow_mut();
        let u = &mut s.updates;
        u.last_check = Some(now());
        u.latest_version = Some(release.version.clone());
        u.latest_url = Some(release.url.clone());
        u.latest_notes = Some(release.notes.clone()).filter(|n| !n.is_empty());
        let skipped = u.skipped_version.as_deref() == Some(release.version.as_str());
        let notify = newer
            && !manual
            && !skipped
            && u.notified_version.as_deref() != Some(release.version.as_str());
        (skipped, notify, u.auto_download)
    };
    app.save_settings();
    let offer = newer && (!skipped || manual);
    let same = available().is_some_and(|r| r.version == release.version);
    if !same {
        // A different (newer) release replaces whatever was in progress.
        reset();
    }
    STATE.with(|s| {
        if offer {
            *s.release.borrow_mut() = Some(release.clone());
            s.later.set(false);
            let mut phase = s.phase.borrow_mut();
            if matches!(*phase, Phase::Idle) || !same {
                *phase = Phase::Available;
            }
        } else {
            *s.release.borrow_mut() = None;
            *s.phase.borrow_mut() = Phase::Idle;
        }
    });
    refresh_ui();
    if !newer {
        crate::settings_window::set_update_status(&up_to_date_text(Some(now())));
        return;
    }
    let installable = install_kind().is_ok();
    let idle = matches!(phase(), Phase::Available);
    if offer && !skipped && auto_download && installable && idle {
        // Tell the user once it's ready to install instead.
        start_download(true);
    } else if notify {
        mark_notified(&release.version);
        crate::notice::update_available(&available_text(&release.version), false);
    }
}

fn mark_notified(version: &str) {
    if let Some(app) = app() {
        app.settings.borrow_mut().updates.notified_version = Some(version.to_string());
        app.save_settings();
    }
}

/// Drops a download in progress or a staged update (a newer release, Skip, turning
/// updates off).
fn reset() {
    STATE.with(|s| {
        if let Some(cancel) = s.cancel.borrow_mut().take() {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(staged) = s.staged.borrow_mut().take() {
            std::thread::spawn(move || install::discard(&staged));
        }
        s.on_exit.set(OnExit::Nothing);
        if !matches!(*s.phase.borrow(), Phase::Idle) {
            *s.phase.borrow_mut() = Phase::Available;
        }
    });
}

pub fn available_text(version: &str) -> String {
    format!("Snaptern {version} is available")
}

/// Opens the release page of the newest version in the browser.
pub fn open_release_page() {
    let url = available()
        .map(|r| r.url)
        .filter(|u| !u.is_empty())
        .or_else(|| app().and_then(|a| a.settings.borrow().updates.latest_url.clone()))
        .unwrap_or_else(|| release::RELEASES_URL.to_string());
    if let Err(e) = open::that_detached(&url) {
        log::warn!("opening {url} failed: {e}");
    }
}

/// Turning automatic checks off also hides the banner.
pub fn set_enabled(enabled: bool) {
    if !enabled {
        reset();
        STATE.with(|s| {
            s.release.borrow_mut().take();
            *s.phase.borrow_mut() = Phase::Idle;
        });
        refresh_ui();
    }
}

/// "Skip This Version": hides the offer until a newer release appears.
pub fn skip() {
    reset();
    let Some(release) = STATE.with(|s| {
        *s.phase.borrow_mut() = Phase::Idle;
        s.release.borrow_mut().take()
    }) else {
        return;
    };
    if let Some(app) = app() {
        app.settings.borrow_mut().updates.skipped_version = Some(release.version);
        app.save_settings();
    }
    refresh_ui();
}

/// The buttons of the banner, Settings and the notification.
pub fn action(id: &str) {
    match id {
        "now" | "retry" => update_now(),
        "later" => {
            STATE.with(|s| s.later.set(true));
            refresh_ui();
        }
        "skip" => skip(),
        "cancel" => {
            reset();
            refresh_ui();
        }
        "restart" => restart_to_update(),
        "on-quit" => {
            STATE.with(|s| s.on_exit.set(OnExit::Install));
            refresh_ui();
        }
        "page" => open_release_page(),
        "show" => {
            if let Some(app) = app() {
                crate::home::open(&app);
            }
        }
        other => log::warn!("unknown update action {other}"),
    }
}

/// The main action of a notification: install a ready update, else start it.
pub fn primary_action() {
    match phase() {
        Phase::Ready => restart_to_update(),
        Phase::Downloading { .. } | Phase::Preparing => action("show"),
        _ => update_now(),
    }
}

/// "Update Now": download and prepare, or the download page where that isn't possible.
pub fn update_now() {
    if available().is_none() {
        return;
    }
    if install_kind().is_err() {
        open_release_page();
        return;
    }
    if matches!(phase(), Phase::Ready) {
        return;
    }
    start_download(false);
}

fn start_download(auto: bool) {
    let Some(release) = available() else { return };
    let Ok(install) = install_kind() else { return };
    if matches!(phase(), Phase::Downloading { .. } | Phase::Preparing) {
        return;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    STATE.with(|s| {
        *s.cancel.borrow_mut() = Some(cancel.clone());
        *s.phase.borrow_mut() = Phase::Downloading { done: 0, total: 0 };
        s.auto.set(auto);
    });
    refresh_ui();
    let dir = install::updates_dir();
    std::thread::spawn(move || {
        // A release remembered from an earlier run has no file list yet.
        let release = if release.assets.is_empty() {
            match fetch(&endpoint()) {
                Ok(r) if r.version == release.version => r,
                Ok(r) => {
                    let msg = format!("Snaptern {} is the latest version now.", r.version);
                    let _ = slint::invoke_from_event_loop(move || {
                        finish_download(Err(net::DownloadError::Failed(msg)), cancel_token(), None)
                    });
                    return;
                }
                Err(e) => {
                    let _ = slint::invoke_from_event_loop(move || {
                        finish_download(
                            Err(net::DownloadError::Failed(format!(
                                "Couldn't reach GitHub: {e}"
                            ))),
                            cancel_token(),
                            None,
                        )
                    });
                    return;
                }
            }
        } else {
            release
        };
        let mut last = Instant::now() - PROGRESS_EVERY;
        let token = cancel.clone();
        let mut progress = |p: Progress| {
            let phase = match p {
                Progress::Downloading(done, total) => {
                    if last.elapsed() < PROGRESS_EVERY && done != total {
                        return;
                    }
                    last = Instant::now();
                    Phase::Downloading { done, total }
                }
                Progress::Preparing => Phase::Preparing,
            };
            let token = token.clone();
            let _ = slint::invoke_from_event_loop(move || set_progress(&token, phase));
        };
        let extra = extra_origin();
        let result = fetch_and_prepare(
            signature::PUBLIC_KEY,
            &release,
            &install,
            &dir,
            extra.as_deref(),
            &cancel,
            &mut progress,
        );
        let notes = release.notes.clone();
        let _ = slint::invoke_from_event_loop(move || finish_download(result, cancel, Some(notes)));
    });
}

/// The token of the job in progress (for messages that don't carry one).
fn cancel_token() -> Arc<AtomicBool> {
    STATE
        .with(|s| s.cancel.borrow().clone())
        .unwrap_or_default()
}

/// Progress of the current job (ignored once it was cancelled or replaced).
fn set_progress(token: &Arc<AtomicBool>, phase: Phase) {
    let current = STATE.with(|s| {
        s.cancel
            .borrow()
            .as_ref()
            .is_some_and(|c| Arc::ptr_eq(c, token))
    });
    if current && !token.load(Ordering::Relaxed) {
        STATE.with(|s| *s.phase.borrow_mut() = phase);
        refresh_ui();
    }
}

fn finish_download(
    result: Result<Staged, net::DownloadError>,
    token: Arc<AtomicBool>,
    notes: Option<String>,
) {
    let current = STATE.with(|s| {
        s.cancel
            .borrow()
            .as_ref()
            .is_some_and(|c| Arc::ptr_eq(c, &token))
    });
    if !current || token.load(Ordering::Relaxed) {
        // Cancelled or replaced meanwhile: throw the result away.
        if let Ok(staged) = result {
            std::thread::spawn(move || install::discard(&staged));
        }
        return;
    }
    let auto = STATE.with(|s| {
        s.cancel.borrow_mut().take();
        s.auto.get()
    });
    match result {
        Ok(staged) => {
            log::info!("update: {} is ready to install", staged.version);
            let version = staged.version.clone();
            STATE.with(|s| {
                if let (Some(notes), Some(r)) = (notes, s.release.borrow_mut().as_mut())
                    && r.notes.is_empty()
                {
                    r.notes = notes;
                }
                *s.staged.borrow_mut() = Some(staged);
                *s.phase.borrow_mut() = Phase::Ready;
            });
            let notify = auto
                && app().is_some_and(|a| {
                    a.settings.borrow().updates.notified_version.as_deref() != Some(&version)
                });
            if notify {
                mark_notified(&version);
                crate::notice::update_available(&format!("Snaptern {version} is ready"), true);
            }
        }
        Err(net::DownloadError::Cancelled) => {
            STATE.with(|s| *s.phase.borrow_mut() = Phase::Available);
        }
        Err(net::DownloadError::Failed(e)) => {
            log::warn!("update failed: {e}");
            let phase = if auto {
                Phase::Available
            } else {
                Phase::Failed(e)
            };
            STATE.with(|s| *s.phase.borrow_mut() = phase);
        }
    }
    refresh_ui();
}

fn ready_text(version: &str) -> String {
    format!("Snaptern {version} is ready to install")
}

/// "Restart to Update": close windows (asking about unsaved work), install, reopen.
pub fn restart_to_update() {
    crate::editor::confirm_close_all(Box::new(|quit| {
        if quit {
            crate::video::confirm_close_all(Box::new(|quit| {
                if quit {
                    install_now(true);
                }
            }));
        }
    }));
}

/// Swaps in the staged version and quits; shows the error (and keeps running) if that
/// fails. `relaunch` opens the new version once this process has exited.
fn install_now(relaunch: bool) {
    let Some(staged) = STATE.with(|s| s.staged.borrow().clone()) else {
        return;
    };
    match install_staged(&staged, relaunch) {
        Ok(()) => {
            STATE.with(|s| s.on_exit.set(OnExit::Nothing));
            let _ = slint::quit_event_loop();
        }
        Err(e) => {
            log::warn!("installing {} failed: {e}", staged.version);
            STATE.with(|s| {
                s.staged.borrow_mut().take();
                *s.phase.borrow_mut() = Phase::Failed(e);
            });
            std::thread::spawn(move || install::discard(&staged));
            refresh_ui();
        }
    }
}

/// Records what is about to happen, swaps the files and starts the program that opens
/// Snaptern again (or, for an MSI, the helper that installs it after Snaptern exits).
fn install_staged(staged: &Staged, relaunch: bool) -> Result<(), String> {
    let dir = install::updates_dir();
    let mut marker = install::Marker {
        from: current_version().to_string(),
        to: staged.version.clone(),
        ..Default::default()
    };
    install::write_marker(&dir, &marker);
    let windows = cfg!(windows);
    let helper = if windows {
        Some(install::windows_helper(staged, relaunch).inspect_err(|_| {
            let _ = std::fs::remove_file(dir.join("result.json"));
        })?)
    } else {
        None
    };
    match install::apply(staged) {
        Ok(cleanup) => {
            marker.cleanup = cleanup;
            install::write_marker(&dir, &marker);
        }
        Err(e) => {
            let _ = std::fs::remove_file(dir.join("result.json"));
            return Err(e);
        }
    }
    log::info!(
        "update: installed {} ({:?})",
        staged.version,
        staged.install
    );
    let command = match helper {
        Some(cmd) => Some(cmd),
        None if relaunch => Some(install::relaunch_command(&staged.install)),
        None => None,
    };
    if let Some(mut cmd) = command
        && let Err(e) = cmd.spawn()
    {
        // Installed, but Snaptern won't reopen by itself.
        log::warn!("starting the new version failed: {e}");
    }
    Ok(())
}

/// Called once the event loop has ended: installs a ready update if the user chose
/// "Install on Quit".
pub fn on_exit() {
    let action = STATE.with(|s| s.on_exit.replace(OnExit::Nothing));
    if action == OnExit::Nothing {
        return;
    }
    let Some(staged) = STATE.with(|s| s.staged.borrow().clone()) else {
        return;
    };
    if let Err(e) = install_staged(&staged, action == OnExit::InstallAndRelaunch) {
        log::warn!("installing {} on quit failed: {e}", staged.version);
        let dir = install::updates_dir();
        install::write_marker(
            &dir,
            &install::Marker {
                from: current_version().to_string(),
                to: staged.version.clone(),
                cleanup: Vec::new(),
                error: Some(e),
            },
        );
        install::discard(&staged);
    }
}

/// Download updates in the background as soon as they are found (Settings).
pub fn set_auto_download(on: bool) {
    if on && matches!(phase(), Phase::Available) && install_kind().is_ok() {
        start_download(true);
    }
}

fn refresh_ui() {
    crate::home::refresh_update();
    crate::settings_window::refresh_update();
}

/// Words and numbers for the UI, from the state (pure, see [`describe`]).
pub fn view(for_home: bool) -> crate::UpdateState {
    STATE.with(|s| {
        let release = s.release.borrow();
        let Some(release) = release.as_ref() else {
            return crate::UpdateState::default();
        };
        let phase = s.phase.borrow().clone();
        if for_home && s.later.get() && phase == Phase::Available {
            return crate::UpdateState::default();
        }
        let install = if phase == Phase::Idle {
            None
        } else {
            Some(install_kind())
        };
        let mut view = describe(
            &phase,
            &release.version,
            current_version(),
            &release.notes,
            install.as_ref(),
            s.on_exit.get() != OnExit::Nothing,
        );
        if for_home && view.detail.is_empty() {
            view.detail = first_note(&release.notes).into();
        }
        view
    })
}

/// Example states for `--screenshots` (Home banner when `for_home`, else Settings).
pub fn demo_states(for_home: bool) -> Vec<(&'static str, crate::UpdateState)> {
    let notes = "Highlights\n• Updates install from inside the app\n• Faster OCR on large screenshots\n• Fixed a crash when pasting huge images";
    let folder: Result<Install, Blocked> = Ok(Install::Folder {
        dir: "/opt/Snaptern".into(),
    });
    let flatpak: Result<Install, Blocked> = Err(Blocked::Flatpak);
    let d = |phase: Phase, install: &Result<Install, Blocked>, on_quit: bool| {
        let mut v = describe(&phase, "0.6.0", "0.5.0", notes, Some(install), on_quit);
        if for_home && v.detail.is_empty() {
            v.detail = first_note(notes).into();
        }
        v
    };
    vec![
        ("update", d(Phase::Available, &folder, false)),
        (
            "update-downloading",
            d(
                Phase::Downloading {
                    done: 52_300_000,
                    total: 137_750_072,
                },
                &folder,
                false,
            ),
        ),
        ("update-ready", d(Phase::Ready, &folder, false)),
        (
            "update-failed",
            d(
                Phase::Failed("The download doesn't match its published checksum.".into()),
                &folder,
                false,
            ),
        ),
        ("update-flatpak", d(Phase::Available, &flatpak, false)),
        ("update-on-quit", d(Phase::Ready, &folder, true)),
    ]
}

/// The one-line banner shows the first change from the notes (not a heading).
pub fn first_note(notes: &str) -> &str {
    notes
        .lines()
        .find_map(|l| l.strip_prefix("• "))
        .or_else(|| notes.lines().next())
        .unwrap_or("")
}

/// "12.3 of 48.0 MB".
pub fn megabytes(done: u64, total: u64) -> String {
    let mb = |b: u64| b as f64 / 1_000_000.0;
    if total > 0 {
        format!("{:.1} of {:.1} MB", mb(done), mb(total))
    } else {
        format!("{:.1} MB", mb(done))
    }
}

pub fn describe(
    phase: &Phase,
    version: &str,
    current: &str,
    notes: &str,
    install: Option<&Result<Install, Blocked>>,
    on_quit: bool,
) -> crate::UpdateState {
    let msi = matches!(install, Some(Ok(Install::Msi { .. })));
    let blocked = match install {
        Some(Err(b)) => Some(b.reason()),
        _ => None,
    };
    let (code, title, detail, progress) = match phase {
        Phase::Idle => return crate::UpdateState::default(),
        Phase::Available => (
            1,
            format!("Snaptern {version} is available — you have {current}"),
            match blocked {
                Some(reason) => reason.to_string(),
                None if msi => "Windows will ask for permission to install it.".to_string(),
                None => String::new(),
            },
            0.0,
        ),
        Phase::Downloading { done, total } => (
            2,
            format!("Downloading Snaptern {version}…"),
            megabytes(*done, *total),
            if *total > 0 {
                (*done as f32 / *total as f32).clamp(0.0, 1.0)
            } else {
                -1.0
            },
        ),
        Phase::Preparing => (
            2,
            format!("Preparing Snaptern {version}…"),
            "Checking and unpacking the download".to_string(),
            -1.0,
        ),
        Phase::Ready => (
            3,
            ready_text(version),
            if on_quit {
                "It will be installed when you quit Snaptern.".to_string()
            } else if msi {
                "Snaptern will quit, Windows will ask for permission, then Snaptern opens again."
                    .to_string()
            } else {
                "Snaptern will quit and open again.".to_string()
            },
            1.0,
        ),
        Phase::Failed(e) => (
            4,
            format!("Couldn't update to Snaptern {version}"),
            e.clone(),
            0.0,
        ),
    };
    crate::UpdateState {
        phase: code,
        version: version.into(),
        title: title.into(),
        detail: detail.into(),
        notes: notes.into(),
        progress,
        can_install: blocked.is_none(),
        primary_label: match install {
            Some(Err(Blocked::Flatpak)) => "Release Notes",
            Some(Err(_)) => "Download",
            _ => "Update Now",
        }
        .into(),
        install_on_quit: on_quit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn checks_once_a_day() {
        assert!(check_due(None, 1_000_000));
        assert!(!check_due(Some(1_000_000), 1_000_000 + 3600));
        assert!(check_due(Some(1_000_000), 1_000_000 + CHECK_EVERY));
        // A clock that went backwards doesn't block checks forever.
        assert!(check_due(Some(2_000_000), 1_000_000));
    }

    #[test]
    fn describes_every_state() {
        let folder: Result<Install, Blocked> = Ok(Install::Folder {
            dir: PathBuf::from("/opt/s"),
        });
        let msi: Result<Install, Blocked> = Ok(Install::Msi {
            exe: PathBuf::from("C:/s.exe"),
        });
        let flatpak: Result<Install, Blocked> = Err(Blocked::Flatpak);
        let d = |phase, install, on_quit| {
            describe(&phase, "0.6.0", "0.5.0", "• New", Some(install), on_quit)
        };

        let v = d(Phase::Available, &folder, false);
        assert_eq!((v.phase, v.can_install), (1, true));
        assert_eq!(v.title, "Snaptern 0.6.0 is available — you have 0.5.0");
        assert_eq!(v.detail, "");
        assert_eq!(v.notes, "• New");
        assert!(
            d(Phase::Available, &msi, false)
                .detail
                .contains("permission")
        );
        assert_eq!(
            d(Phase::Available, &folder, false).primary_label,
            "Update Now"
        );
        let v = d(Phase::Available, &flatpak, false);
        assert!(!v.can_install && v.detail.contains("flatpak update"));
        assert_eq!(v.primary_label, "Release Notes");
        let ro: Result<Install, Blocked> = Err(Blocked::ReadOnly);
        assert_eq!(d(Phase::Available, &ro, false).primary_label, "Download");
        assert_eq!(first_note("Highlights\n• Faster\n• Smaller"), "Faster");
        assert_eq!(first_note("Just text"), "Just text");

        let v = d(
            Phase::Downloading {
                done: 12_300_000,
                total: 48_000_000,
            },
            &folder,
            false,
        );
        assert_eq!(v.phase, 2);
        assert_eq!(v.detail, "12.3 of 48.0 MB");
        assert!((v.progress - 0.256).abs() < 0.001);
        assert_eq!(
            d(Phase::Downloading { done: 5, total: 0 }, &folder, false).progress,
            -1.0
        );
        assert_eq!(d(Phase::Preparing, &folder, false).progress, -1.0);

        let v = d(Phase::Ready, &folder, false);
        assert_eq!(
            (v.phase, v.title.as_str()),
            (3, "Snaptern 0.6.0 is ready to install")
        );
        assert_eq!(v.detail, "Snaptern will quit and open again.");
        assert!(d(Phase::Ready, &folder, true).install_on_quit);
        assert!(
            d(Phase::Ready, &msi, false)
                .detail
                .contains("Windows will ask")
        );

        let v = d(
            Phase::Failed("The download doesn't match".into()),
            &folder,
            false,
        );
        assert_eq!(
            (v.phase, v.title.as_str()),
            (4, "Couldn't update to Snaptern 0.6.0")
        );
        assert_eq!(d(Phase::Idle, &folder, false).phase, 0);
    }

    #[test]
    fn fetches_from_a_local_server() {
        let body = br#"{"tag_name": "v1.4.2", "body": "* Faster", "assets": []}"#.to_vec();
        let base = net::tests::serve(vec![
            ("/repos/x/y/releases/latest", "200 OK", String::new(), body),
            (
                "/limited",
                "403 Forbidden",
                String::new(),
                br#"{"message": "API rate limit exceeded"}"#.to_vec(),
            ),
        ]);
        let extra = net::origin_of(&base);
        let release = fetch_with(
            &format!("{base}/repos/x/y/releases/latest"),
            extra.as_deref(),
        )
        .unwrap();
        assert_eq!(release.version, "1.4.2");
        assert_eq!(release.notes, "• Faster");
        assert!(is_newer(&release.version, current_version()));
        assert!(fetch_with(&format!("{base}/limited"), extra.as_deref()).is_err());
        // Plain HTTP to anything but the configured feed is refused.
        assert!(fetch_with(&format!("{base}/repos/x/y/releases/latest"), None).is_err());
        // Nothing listens on this port any more.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let offline = format!("http://127.0.0.1:{port}/");
        assert!(fetch_with(&offline, net::origin_of(&offline).as_deref()).is_err());
    }

    #[test]
    fn sizes_in_megabytes() {
        assert_eq!(megabytes(0, 0), "0.0 MB");
        assert_eq!(megabytes(137_750_072, 137_750_072), "137.8 of 137.8 MB");
    }

    /// The whole pipeline against a local fake release: download, signature,
    /// checksum, unpack.
    #[cfg(unix)]
    #[test]
    fn fetches_and_prepares_from_a_local_release() {
        let tmp = tempfile::tempdir().unwrap();
        let install_dir = tmp.path().join("apps/Snaptern");
        for f in ["snaptern", "snaptern-cli", "THIRD_PARTY_LICENSES"] {
            std::fs::create_dir_all(&install_dir).unwrap();
            std::fs::write(install_dir.join(f), "old").unwrap();
        }
        // A package like packaging/linux/package.sh builds.
        let src = tmp.path().join("src/Snaptern-9.0.0-linux-x64");
        std::fs::create_dir_all(src.join("models")).unwrap();
        for f in [
            "snaptern",
            "snaptern-cli",
            "THIRD_PARTY_LICENSES",
            "models/det.onnx",
        ] {
            std::fs::write(src.join(f), "new").unwrap();
        }
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        tar.append_dir_all("Snaptern-9.0.0-linux-x64", &src)
            .unwrap();
        let package = tar.into_inner().unwrap().finish().unwrap();
        let arch = release::arch_name(kind::machine_arch()).unwrap();
        let name = format!("Snaptern-9.0.0-linux-{arch}.tar.gz");
        let digest = release::hex(ring::digest::digest(&ring::digest::SHA256, &package).as_ref());
        let good_sums = format!("{digest}  {name}\n");
        let bad_sums = format!("{}  {name}\n", "0".repeat(64));
        let key = signature::tests::Key::new();
        let other_key = signature::tests::Key::new();
        let file = |path, body: &str| (path, "200 OK", String::new(), body.as_bytes().to_vec());
        let base = net::tests::serve(vec![
            ("/pkg", "200 OK", String::new(), package.clone()),
            file("/sums", &good_sums),
            file("/sums.minisig", &key.sign(&good_sums)),
            file("/other.minisig", &other_key.sign(&good_sums)),
            file("/bad-sums", &bad_sums),
            file("/bad-sums.minisig", &key.sign(&bad_sums)),
        ]);
        let release = |sums: &str, signature: Option<&str>| {
            let mut assets = vec![
                release::Asset {
                    name: name.clone(),
                    url: format!("{base}/pkg"),
                    size: package.len() as u64,
                },
                release::Asset {
                    name: "Snaptern-9.0.0-SHA256SUMS.txt".into(),
                    url: format!("{base}{sums}"),
                    size: 0,
                },
            ];
            assets.extend(signature.map(|path| release::Asset {
                name: "Snaptern-9.0.0-SHA256SUMS.txt.minisig".into(),
                url: format!("{base}{path}"),
                size: 0,
            }));
            Release {
                version: "9.0.0".into(),
                url: String::new(),
                notes: String::new(),
                assets,
            }
        };
        let extra = net::origin_of(&base);
        let install = Install::Folder {
            dir: install_dir.clone(),
        };
        let downloads = tmp.path().join("cache");
        let cancel = AtomicBool::new(false);

        // Refused with nothing changed. An empty key is a build without one.
        for (key, sums, signature, why) in [
            (key.public(), "/sums", None, "isn't signed"),
            (key.public(), "/sums", Some("/gone"), "get the signature"),
            (
                key.public(),
                "/bad-sums",
                Some("/sums.minisig"),
                "don't match their signature",
            ),
            (
                key.public(),
                "/sums",
                Some("/other.minisig"),
                "a different key",
            ),
            (String::new(), "/sums", Some("/sums.minisig"), "has no key"),
            (
                key.public(),
                "/bad-sums",
                Some("/bad-sums.minisig"),
                "checksum",
            ),
        ] {
            let result = fetch_and_prepare(
                &key,
                &release(sums, signature),
                &install,
                &downloads,
                extra.as_deref(),
                &cancel,
                &mut |_| {},
            );
            let Err(net::DownloadError::Failed(message)) = result else {
                panic!("{why}: not refused");
            };
            assert!(message.contains(why), "{why}: {message}");
            assert!(!downloads.join(&name).exists(), "{why}");
            assert_eq!(
                std::fs::read_to_string(install_dir.join("snaptern")).unwrap(),
                "old"
            );
            assert!(!tmp.path().join("apps/.snaptern-update-9.0.0").exists());
        }

        let mut steps = Vec::new();
        let staged = fetch_and_prepare(
            &key.public(),
            &release("/sums", Some("/sums.minisig")),
            &install,
            &downloads,
            extra.as_deref(),
            &cancel,
            &mut |p| steps.push(matches!(p, Progress::Preparing)),
        )
        .unwrap();
        assert_eq!(steps.last(), Some(&true));
        assert!(steps.len() >= 2);
        assert_eq!(
            staged.path,
            tmp.path()
                .join("apps/.snaptern-update-9.0.0/Snaptern-9.0.0-linux-x64")
        );
        let cleanup = install::apply(&staged).unwrap();
        assert_eq!(
            std::fs::read_to_string(install_dir.join("snaptern")).unwrap(),
            "new"
        );
        install::cleanup(&cleanup);
        assert!(!tmp.path().join("apps/.snaptern-update-9.0.0").exists());
    }
}
