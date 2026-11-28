//! Update check: asks GitHub for the latest release ~30 s after startup and then once a
//! day while running. A newer version is announced once (notification) and shown as a
//! banner on Home and in Settings › General. Nothing is downloaded or installed; failures
//! (offline, rate limits) are only logged.

use crate::app::App;
use serde::Deserialize;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const LATEST_URL: &str = "https://api.github.com/repos/magusoft-corp/snaptern/releases/latest";
const RELEASES_URL: &str = "https://github.com/magusoft-corp/snaptern/releases/latest";
const USER_AGENT: &str = "Snaptern-update-check";
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(30);
/// How often a running app re-evaluates whether a check is due.
const TICK: Duration = Duration::from_secs(3600);
const CHECK_EVERY: u64 = 24 * 3600;
const MAX_RESPONSE: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// Version without the leading `v`, e.g. `0.4.0`.
    pub version: String,
    /// The release page.
    pub url: String,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// Parses the GitHub "latest release" JSON; drafts and pre-releases are ignored.
pub fn parse_release(json: &[u8]) -> Result<Release, String> {
    let r: GithubRelease = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    if r.draft || r.prerelease {
        return Err(format!("{} is a draft or pre-release", r.tag_name));
    }
    let version = r.tag_name.trim().trim_start_matches(['v', 'V']).to_string();
    semver::Version::parse(&version).map_err(|e| format!("tag {}: {e}", r.tag_name))?;
    let url = if r.html_url.starts_with("https://") {
        r.html_url
    } else {
        RELEASES_URL.to_string()
    };
    Ok(Release { version, url })
}

/// `true` when `latest` is a higher semantic version than `current`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (
        semver::Version::parse(latest.trim_start_matches('v')),
        semver::Version::parse(current.trim_start_matches('v')),
    ) {
        (Ok(l), Ok(c)) => l > c,
        _ => false,
    }
}

/// A check is due when none succeeded yet or the last one is a day old.
pub fn check_due(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|t| now.saturating_sub(t) >= CHECK_EVERY || t > now)
}

/// The API endpoint; `SNAPTERN_UPDATE_URL` overrides it (tests, mirrors).
fn endpoint() -> String {
    std::env::var("SNAPTERN_UPDATE_URL").unwrap_or_else(|_| LATEST_URL.to_string())
}

/// Blocking request for the latest release (call off the UI thread).
pub fn fetch(url: &str) -> Result<Release, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent(USER_AGENT)
        .build()
        .into();
    let mut response = agent
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| e.to_string())?;
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    parse_release(&body)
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

#[derive(Default)]
struct State {
    app: RefCell<Weak<App>>,
    /// A newer release the user hasn't skipped (drives the Home banner).
    available: RefCell<Option<Release>>,
    checking: Cell<bool>,
    timer: slint::Timer,
}

thread_local! {
    static STATE: State = State::default();
}

/// Schedules the checks. Network-free and instant: safe during startup.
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
                })
            }
            _ => None,
        }
    };
    STATE.with(|s| {
        *s.app.borrow_mut() = Rc::downgrade(app);
        *s.available.borrow_mut() = remembered;
    });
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
    }
}

/// The release shown on the Home banner, if any.
pub fn available() -> Option<Release> {
    STATE.with(|s| s.available.borrow().clone())
}

/// Starts a check in the background. `manual` (Settings › Check Now) reports the result
/// in Settings instead of showing a notification.
pub fn check(manual: bool) {
    if STATE.with(|s| s.checking.replace(true)) {
        return;
    }
    if manual {
        crate::settings_window::set_update_status("Checking for updates…", false);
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

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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
                    false,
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
    let (skipped, notify) = {
        let mut s = app.settings.borrow_mut();
        let u = &mut s.updates;
        u.last_check = Some(now());
        u.latest_version = Some(release.version.clone());
        u.latest_url = Some(release.url.clone());
        let skipped = u.skipped_version.as_deref() == Some(release.version.as_str());
        let notify = newer
            && !manual
            && !skipped
            && u.notified_version.as_deref() != Some(release.version.as_str());
        if notify {
            u.notified_version = Some(release.version.clone());
        }
        (skipped, notify)
    };
    app.save_settings();
    let shown = (newer && (!skipped || manual)).then(|| release.clone());
    STATE.with(|s| *s.available.borrow_mut() = shown);
    crate::home::refresh_update();
    if newer {
        crate::settings_window::set_update_status(&available_text(&release.version), true);
    } else {
        crate::settings_window::set_update_status(&up_to_date_text(Some(now_secs())), false);
    }
    if notify {
        crate::notice::update_available(&release.version);
    }
}

pub fn available_text(version: &str) -> String {
    format!("Snaptern {version} is available")
}

/// Opens the release page of the newest version in the browser.
pub fn download() {
    let url = available()
        .map(|r| r.url)
        .or_else(|| app().and_then(|a| a.settings.borrow().updates.latest_url.clone()))
        .unwrap_or_else(|| RELEASES_URL.to_string());
    if let Err(e) = open::that_detached(&url) {
        log::warn!("opening {url} failed: {e}");
    }
}

/// Turning automatic checks off also hides the banner.
pub fn set_enabled(enabled: bool) {
    if !enabled {
        STATE.with(|s| s.available.borrow_mut().take());
        crate::home::refresh_update();
    }
}

/// "Skip this version": hides the banner until a newer release appears.
pub fn skip() {
    let Some(release) = STATE.with(|s| s.available.borrow_mut().take()) else {
        return;
    };
    if let Some(app) = app() {
        app.settings.borrow_mut().updates.skipped_version = Some(release.version);
        app.save_settings();
    }
    crate::home::refresh_update();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const RELEASE: &str = r#"{
        "tag_name": "v1.4.2",
        "name": "Snaptern 1.4.2",
        "html_url": "https://github.com/magusoft-corp/snaptern/releases/tag/v1.4.2",
        "draft": false,
        "prerelease": false,
        "assets": [{"name": "Snaptern-1.4.2-x86_64.AppImage"}]
    }"#;

    #[test]
    fn compares_versions() {
        assert!(is_newer("0.4.0", "0.3.0"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(is_newer("0.3.1", "0.3.0"));
        assert!(is_newer("0.4.0", "0.4.0-dev"));
        assert!(!is_newer("0.3.0", "0.3.0"));
        assert!(!is_newer("0.2.9", "0.3.0"));
        assert!(!is_newer("0.10.0", "0.10.1"));
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(!is_newer("nonsense", "0.3.0"));
    }

    #[test]
    fn parses_github_json() {
        let r = parse_release(RELEASE.as_bytes()).unwrap();
        assert_eq!(r.version, "1.4.2");
        assert!(r.url.ends_with("/releases/tag/v1.4.2"));
        let draft = RELEASE.replace(r#""draft": false"#, r#""draft": true"#);
        assert!(parse_release(draft.as_bytes()).is_err());
        let pre = RELEASE.replace(r#""prerelease": false"#, r#""prerelease": true"#);
        assert!(parse_release(pre.as_bytes()).is_err());
        let bare = parse_release(br#"{"tag_name": "2.0.0"}"#).unwrap();
        assert_eq!(bare.version, "2.0.0");
        assert_eq!(bare.url, RELEASES_URL);
        let odd_url = parse_release(br#"{"tag_name": "2.0.0", "html_url": "file:///etc"}"#);
        assert_eq!(odd_url.unwrap().url, RELEASES_URL);
        assert!(parse_release(br#"{"tag_name": "nightly"}"#).is_err());
        assert!(parse_release(b"<html>rate limited</html>").is_err());
    }

    #[test]
    fn checks_once_a_day() {
        assert!(check_due(None, 1_000_000));
        assert!(!check_due(Some(1_000_000), 1_000_000 + 3600));
        assert!(check_due(Some(1_000_000), 1_000_000 + CHECK_EVERY));
        // A clock that went backwards doesn't block checks forever.
        assert!(check_due(Some(2_000_000), 1_000_000));
    }

    /// Serves one canned HTTP response per connection; returns the URL and the requests.
    fn serve(
        status: &'static str,
        body: &'static str,
    ) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://{}/repos/x/y/releases/latest",
            listener.local_addr().unwrap()
        );
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 4096];
                let mut request = Vec::new();
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                let _ = tx.send(String::from_utf8_lossy(&request).into_owned());
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        (url, rx)
    }

    #[test]
    fn fetches_from_a_local_server() {
        let (url, requests) = serve("200 OK", RELEASE);
        let release = fetch(&url).unwrap();
        assert_eq!(release.version, "1.4.2");
        assert!(is_newer(&release.version, current_version()));
        let request = requests.recv().unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /repos/x/y/releases/latest"));
        assert!(request.contains("user-agent: snaptern-update-check"));
        assert!(request.contains("accept: application/vnd.github+json"));
    }

    #[test]
    fn server_errors_and_offline_fail_quietly() {
        let (url, _requests) = serve("403 Forbidden", r#"{"message": "API rate limit exceeded"}"#);
        assert!(fetch(&url).is_err());
        // Nothing listens on this port any more.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert!(fetch(&format!("http://127.0.0.1:{port}/")).is_err());
    }
}
