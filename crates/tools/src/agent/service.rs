//! The request handler inside the running Snaptern: resolves targets, applies the user's
//! policy, captures, redacts, saves, records and writes the audit log. UI work (the
//! recording indicator) goes through [`Host`].

use super::policy::{self, AuditEntry, Policy};
use super::target::{self, Resolved, TargetInfo};
use super::{
    AgentError, DEFAULT_RECORDING_SECS, ErrorCode, MAX_RECORDING_SECS, Op, RecordStartArgs,
    Request, Response, ScreenshotArgs, capture_error,
};
use serde::Serialize;
use serde_json::{Value, json};
use snaptern_capture::{RecordConfig, RecordCursor, RecordTarget, Recorder};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// What the app does around agent captures.
pub trait Host: Send + Sync + 'static {
    /// An agent recording started: show the on-screen indicator.
    fn recording_started(&self, _rec: &RecordingInfo) {}
    /// It stopped (by the agent, its time limit, or the user).
    fn recording_finished(&self, _id: &str) {}
    /// The user's agent settings (policy).
    fn prefs(&self) -> snaptern_core::settings::AgentPrefs {
        snaptern_core::settings::Settings::load().agents
    }
    /// The Wayland portal restore tokens changed (granted or revoked): persist them.
    fn tokens_changed(&self) {}
}

/// A host without UI (tests, headless use).
pub struct NoUi;
impl Host for NoUi {}

#[derive(Debug, Clone, Serialize)]
pub struct RecordingInfo {
    pub id: String,
    pub path: PathBuf,
    pub client: String,
    pub target: TargetInfo,
    pub max_secs: f64,
    pub show_clicks: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct StopResult {
    pub id: String,
    pub path: PathBuf,
    /// Seconds of video.
    pub duration: f64,
    /// Bytes.
    pub size: u64,
    pub width: u32,
    pub height: u32,
    /// "agent" (record stop), "limit" (max_secs) or "source_ended" (the user stopped the
    /// screen cast).
    pub stopped_by: &'static str,
    /// Password fields blurred (each over the time it was seen).
    pub redacted_passwords: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

struct Active {
    recorder: Recorder,
    info: RecordingInfo,
    started: Instant,
    passwords: Option<PasswordWatch>,
}

/// How often a recording is checked for password fields.
const PASSWORD_CHECK_EVERY: Duration = Duration::from_millis(1500);

/// Password fields seen in one check: when (seconds since the start), the size of the
/// captured image and the fields in its pixels.
#[derive(Debug, Clone, PartialEq)]
struct PasswordSample {
    t: f64,
    size: (u32, u32),
    boxes: Vec<snaptern_core::Rect>,
}

/// Looks for password fields in the recorded target while it records (the same OCR check
/// as screenshots), so they can be blurred in the video when it stops.
struct PasswordWatch {
    stop: Arc<std::sync::atomic::AtomicBool>,
    samples: Arc<Mutex<Vec<PasswordSample>>>,
}

impl PasswordWatch {
    fn start(target: Resolved) -> Option<PasswordWatch> {
        if !crate::image_ops::ocr_ready() {
            return None;
        }
        let watch = PasswordWatch {
            stop: Arc::default(),
            samples: Arc::default(),
        };
        let (stop, samples) = (Arc::clone(&watch.stop), Arc::clone(&watch.samples));
        let started = Instant::now();
        std::thread::Builder::new()
            .name("agent-passwords".into())
            .spawn(move || {
                use std::sync::atomic::Ordering;
                while !stop.load(Ordering::Relaxed) {
                    let next = Instant::now() + PASSWORD_CHECK_EVERY;
                    let t = started.elapsed().as_secs_f64();
                    match capture(&target, false, &[])
                        .map_err(|e| e.message)
                        .and_then(|img| {
                            snaptern_ml::recognize_text(&img)
                                .map(|lines| {
                                    (img.dimensions(), super::redact::password_boxes(&lines))
                                })
                                .map_err(|e| e.to_string())
                        }) {
                        Ok((size, boxes)) => samples
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(PasswordSample { t, size, boxes }),
                        Err(e) => log::debug!("password check: {e}"),
                    }
                    while Instant::now() < next && !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            })
            .ok()?;
        Some(watch)
    }

    /// Stops checking (a check under way is not waited for) and returns what was seen.
    fn finish(self) -> Vec<PasswordSample> {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.samples
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// Timed blur overlays (`EditParams::overlays`) for a `video` px, `duration` s video: each
/// field seen in a check is hidden from the check before it to the check after it.
fn password_overlays(
    samples: &[PasswordSample],
    video: (u32, u32),
    duration: f64,
) -> Vec<super::finish::Blur> {
    let mut out: Vec<(f64, f64, [f32; 4])> = Vec::new();
    for (i, s) in samples.iter().enumerate() {
        let start = if i == 0 { 0.0 } else { samples[i - 1].t };
        let end = samples.get(i + 1).map_or(duration, |n| n.t).min(duration);
        if s.boxes.is_empty() || end <= start {
            continue;
        }
        let kx = video.0 as f32 / s.size.0.max(1) as f32;
        let ky = video.1 as f32 / s.size.1.max(1) as f32;
        for b in &s.boxes {
            let pad = 4.0;
            let rect = [
                ((b.x - pad) * kx).max(0.0),
                ((b.y - pad) * ky).max(0.0),
                (b.width + 2.0 * pad) * kx,
                (b.height + 2.0 * pad) * ky,
            ];
            // The same field seen again: one longer blur instead of many short ones.
            let same = |o: &(f64, f64, [f32; 4])| {
                o.1 >= start && o.2.iter().zip(&rect).all(|(a, b)| (a - b).abs() <= 6.0)
            };
            match out.iter_mut().find(|o| same(o)) {
                Some(o) => o.1 = o.1.max(end),
                None => out.push((start, end, rect)),
            }
        }
    }
    out
}

#[derive(Default)]
struct State {
    active: HashMap<String, Active>,
    /// Stopped by their limit or the user and not yet collected by `record stop`.
    finished: HashMap<String, Result<StopResult, AgentError>>,
    next: u32,
}

pub struct Service {
    host: Arc<dyn Host>,
    state: Mutex<State>,
    me: Weak<Service>,
}

impl Service {
    pub fn new(host: Arc<dyn Host>) -> Arc<Service> {
        Arc::new_cyclic(|me| Service {
            host,
            state: Mutex::new(State::default()),
            me: me.clone(),
        })
    }

    /// The handler for [`super::ipc::serve`].
    pub fn handler(self: &Arc<Self>) -> super::ipc::Handler {
        let me = Arc::clone(self);
        Arc::new(move |req| me.handle(req))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn handle(&self, req: Request) -> Response {
        let client = req.client.clone().unwrap_or_else(|| "unknown".into());
        let result = match req.op {
            Op::Ping => Ok(ping()),
            Op::ListTargets => list_targets(&self.policy()),
            Op::Screenshot(args) => self.screenshot(&client, &args),
            Op::RecordStart(args) => self.record_start(&client, &args),
            Op::RecordStop { id } => self.record_stop(&client, id.as_deref()),
            Op::RecordStatus { id } => Ok(self.record_status(id.as_deref())),
            Op::Grant => self.grant(),
            Op::Revoke => Ok(self.revoke()),
        };
        result.into()
    }

    fn policy(&self) -> Policy {
        Policy::from_prefs(&self.host.prefs())
    }

    /// Whether an agent recording runs (the app keeps the user's own recording apart).
    pub fn recording(&self) -> bool {
        !self.lock().active.is_empty()
    }

    /// Stops every agent recording (the user pressed Stop on the indicator, or quits).
    pub fn stop_all(&self) {
        let ids: Vec<String> = self.lock().active.keys().cloned().collect();
        for id in ids {
            self.finish(&id, "user");
        }
    }

    // ----- the user's one-time grant ------------------------------------------------------

    fn grant(&self) -> Result<Value, AgentError> {
        let mut steps: Vec<String> = Vec::new();
        let mut needs: Option<String> = None;
        #[cfg(target_os = "linux")]
        if snaptern_capture::is_wayland() {
            use snaptern_capture::gnome_shell::{self, ExtensionStatus};
            let sandboxed = std::path::Path::new("/.flatpak-info").exists()
                || std::env::var_os("SNAP").is_some();
            let shell = if sandboxed {
                ExtensionStatus::NotGnome
            } else {
                gnome_shell::install().map_err(capture_error)?
            };
            match shell {
                ExtensionStatus::Active(_) => {
                    steps.push(
                        "GNOME Shell helper active: windows, screenshots and recordings \
                                need no dialog"
                            .into(),
                    );
                }
                ExtensionStatus::NeedsLogin | ExtensionStatus::Outdated(_) => {
                    steps.push("GNOME Shell helper installed".into());
                    needs = Some(
                        "log out and back in once: GNOME loads new Shell extensions only at login"
                            .into(),
                    );
                }
                ExtensionStatus::Disabled => {
                    needs = Some(
                        "enable “Snaptern” in the Extensions app (user extensions are switched \
                         off)"
                            .into(),
                    );
                }
                ExtensionStatus::NotGnome | ExtensionStatus::NotInstalled => {
                    // The portal asks once; "remember" (persist mode 2) keeps the answer.
                    self.portal_grant(&mut steps)?;
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            if snaptern_capture::has_permission() {
                steps.push("Screen Recording permission granted".into());
            } else {
                snaptern_capture::request_permission();
                needs = Some(
                    "allow Snaptern in System Settings › Privacy & Security › Screen Recording, \
                     then quit and reopen Snaptern"
                        .into(),
                );
            }
        }
        if steps.is_empty() && needs.is_none() {
            steps.push("nothing to grant on this desktop: capture needs no permission".into());
        }
        Ok(json!({ "granted": needs.is_none(), "steps": steps, "action_required": needs }))
    }

    #[cfg(target_os = "linux")]
    fn portal_grant(&self, steps: &mut Vec<String>) -> Result<(), AgentError> {
        if snaptern_capture::wayland_restore_token().is_none() {
            let display = snaptern_capture::displays()
                .map_err(capture_error)?
                .into_iter()
                .find(|d| d.primary)
                .ok_or_else(|| AgentError::failed("no display"))?;
            let out =
                std::env::temp_dir().join(format!("snaptern-grant-{}.mp4", std::process::id()));
            let recorder = Recorder::start(RecordConfig {
                target: RecordTarget::Display(display.id),
                fps: 10,
                microphone: false,
                system_audio: false,
                show_cursor: false,
                cursor: None,
                output: out.clone(),
                click_highlights: false,
                no_dialogs: false,
            })
            .map_err(capture_error)?;
            std::thread::sleep(std::time::Duration::from_millis(500));
            let _ = recorder.stop();
            let _ = std::fs::remove_file(&out);
            if snaptern_capture::wayland_restore_token().is_none() {
                return Err(AgentError::permission(
                    "the desktop did not remember the screen sharing answer",
                ));
            }
            self.host.tokens_changed();
        }
        steps.push("screen recording allowed (remembered by the desktop portal)".into());
        if screen_needs_grant() {
            let _ = snaptern_capture::capture_all_displays();
        }
        if screen_needs_grant() {
            return Err(AgentError::permission("screenshots were not allowed"));
        }
        steps.push("screenshots allowed".into());
        Ok(())
    }

    fn revoke(&self) -> Value {
        self.stop_all();
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut steps: Vec<String> = Vec::new();
        #[cfg(target_os = "linux")]
        {
            if snaptern_capture::gnome_shell::install_dir().is_some_and(|d| d.exists())
                && snaptern_capture::gnome_shell::disable()
            {
                steps.push("GNOME Shell helper switched off".to_string());
            }
            if snaptern_capture::wayland_restore_token().is_some()
                || snaptern_capture::wayland_window_restore_token().is_some()
            {
                snaptern_capture::set_wayland_restore_token(None);
                snaptern_capture::set_wayland_window_restore_token(None);
                self.host.tokens_changed();
                steps.push("remembered screen sharing forgotten".to_string());
            }
        }
        json!({ "revoked": true, "steps": steps })
    }

    // ----- screenshots --------------------------------------------------------------------

    fn screenshot(&self, client: &str, args: &ScreenshotArgs) -> Result<Value, AgentError> {
        let started = Instant::now();
        let policy = self.policy();
        let out = output(args.out.as_deref(), "screenshot", "png")?;
        let audit = |resolved: Option<&TargetInfo>, path: Option<&Path>, error: Option<&str>| {
            if policy.audit_log {
                policy::audit(&AuditEntry {
                    time: policy::now_rfc3339(),
                    client,
                    op: "screenshot",
                    target: &args.target,
                    resolved,
                    path,
                    error,
                });
            }
        };
        let (resolved, windows) = match prepare(&args.target, &policy) {
            Ok(r) => r,
            Err(e) => {
                audit(None, None, Some(e.code.as_str()));
                return Err(e);
            }
        };
        let info = resolved.info();
        let result = capture(&resolved, args.shadow, &windows).and_then(|mut image| {
            let mut warnings = Vec::new();
            let mut redacted = 0;
            if policy.redact_passwords {
                match super::redact::redact_passwords(&mut image) {
                    Ok(n) => redacted = n,
                    Err(e) => warnings.push(format!("password fields were not checked: {e}")),
                }
            }
            crate::image_ops::save_image(&image, &out, None)
                .map_err(|e| AgentError::failed(format!("saving {}: {e:#}", out.display())))?;
            Ok((image.width(), image.height(), redacted, warnings))
        });
        match result {
            Ok((width, height, redacted, warnings)) => {
                audit(Some(&info), Some(&out), None);
                Ok(json!({
                    "path": out,
                    "width": width,
                    "height": height,
                    "target": info,
                    "redacted_passwords": redacted,
                    "elapsed_ms": started.elapsed().as_millis() as u64,
                    "warnings": warnings,
                }))
            }
            Err(e) => {
                audit(Some(&info), None, Some(e.code.as_str()));
                Err(e)
            }
        }
    }

    // ----- recordings ---------------------------------------------------------------------

    fn record_start(&self, client: &str, args: &RecordStartArgs) -> Result<Value, AgentError> {
        let policy = self.policy();
        let audit = |resolved: Option<&TargetInfo>, path: Option<&Path>, error: Option<&str>| {
            if policy.audit_log {
                policy::audit(&AuditEntry {
                    time: policy::now_rfc3339(),
                    client,
                    op: "record_start",
                    target: &args.target,
                    resolved,
                    path,
                    error,
                });
            }
        };
        let max_secs = args.max_secs.unwrap_or(DEFAULT_RECORDING_SECS);
        if !(max_secs.is_finite() && max_secs > 0.0 && max_secs <= MAX_RECORDING_SECS) {
            return Err(AgentError::invalid(format!(
                "max_secs must be between 0 and {MAX_RECORDING_SECS}"
            )));
        }
        let fps = args.fps.unwrap_or(30);
        if !(1..=120).contains(&fps) {
            return Err(AgentError::invalid("fps must be between 1 and 120"));
        }
        if let Some((id, _)) = self.lock().active.iter().next() {
            let e = AgentError::new(
                ErrorCode::Busy,
                format!("the agent recording {id} is still running"),
            )
            .hint(format!("stop it first: snaptern record stop --id {id}"));
            audit(None, None, Some(e.code.as_str()));
            return Err(e);
        }
        let out = output(args.out.as_deref(), "recording", "mp4")?;
        let (resolved, _) = match prepare(&args.target, &policy) {
            Ok(r) => r,
            Err(e) => {
                audit(None, None, Some(e.code.as_str()));
                return Err(e);
            }
        };
        let info = resolved.info();
        let target = match &resolved {
            Resolved::Display(d) => RecordTarget::Display(d.id),
            Resolved::Window(w) => RecordTarget::Window(w.id),
            Resolved::Rect {
                display,
                x,
                y,
                width,
                height,
            } => RecordTarget::Region {
                display: display.id,
                x: *x,
                y: *y,
                width: *width,
                height: *height,
            },
        };
        let config = RecordConfig {
            target,
            fps,
            microphone: false,
            system_audio: false,
            show_cursor: true,
            cursor: Some(RecordCursor::Baked),
            output: out.clone(),
            click_highlights: args.show_clicks,
            no_dialogs: true,
        };
        let recorder = match Recorder::start(config) {
            Ok(r) => r,
            Err(e) => {
                let e = capture_error(e);
                audit(Some(&info), None, Some(e.code.as_str()));
                return Err(e);
            }
        };
        let warnings: Vec<String> = recorder.warnings().to_vec();
        let id = {
            let mut s = self.lock();
            s.next += 1;
            format!("rec-{}", s.next)
        };
        let rec = RecordingInfo {
            id: id.clone(),
            path: out.clone(),
            client: client.to_string(),
            target: info.clone(),
            max_secs,
            show_clicks: args.show_clicks,
        };
        self.lock().active.insert(
            id.clone(),
            Active {
                recorder,
                info: rec.clone(),
                started: Instant::now(),
                passwords: policy
                    .redact_passwords
                    .then(|| PasswordWatch::start(resolved.clone()))
                    .flatten(),
            },
        );
        audit(Some(&info), Some(&out), None);
        self.host.recording_started(&rec);
        self.watch(id.clone(), Duration::from_secs_f64(max_secs));
        Ok(json!({
            "id": id,
            "path": out,
            "target": info,
            "max_secs": max_secs,
            "warnings": warnings,
        }))
    }

    /// Stops the recording at its limit, or when the user ends the screen cast.
    fn watch(&self, id: String, max: Duration) {
        let me = self.me.clone();
        let _ = std::thread::Builder::new()
            .name("agent-recording".into())
            .spawn(move || {
                let deadline = Instant::now() + max;
                loop {
                    std::thread::sleep(Duration::from_millis(100));
                    let Some(me) = me.upgrade() else { return };
                    let reason = {
                        let s = me.lock();
                        let Some(a) = s.active.get(&id) else { return };
                        if a.recorder.source_ended() {
                            Some("source_ended")
                        } else if a.recorder.elapsed() >= max || Instant::now() >= deadline + max {
                            Some("limit")
                        } else {
                            None
                        }
                    };
                    if let Some(reason) = reason {
                        me.finish(&id, reason);
                        return;
                    }
                }
            });
    }

    /// Stops `id` and keeps its result for `record stop`.
    fn finish(&self, id: &str, reason: &'static str) {
        let Some(active) = self.lock().active.remove(id) else {
            return;
        };
        let result = stop(active, reason);
        self.host.recording_finished(id);
        self.lock().finished.insert(id.to_string(), result);
    }

    fn record_stop(&self, client: &str, id: Option<&str>) -> Result<Value, AgentError> {
        let (active, finished) = {
            let mut s = self.lock();
            let id = match id {
                Some(id) => id.to_string(),
                None => {
                    let ids: Vec<&String> = s.active.keys().chain(s.finished.keys()).collect();
                    match ids.as_slice() {
                        [one] => one.to_string(),
                        [] => {
                            return Err(AgentError::new(
                                ErrorCode::TargetNotFound,
                                "no agent recording is running",
                            ));
                        }
                        _ => {
                            return Err(AgentError::invalid("several recordings exist; pass --id"));
                        }
                    }
                }
            };
            (
                s.active.remove(&id),
                s.finished.remove(&id).map(|r| (id, r)),
            )
        };
        let result = match (active, finished) {
            (Some(active), _) => {
                let id = active.info.id.clone();
                let r = stop(active, "agent");
                self.host.recording_finished(&id);
                r
            }
            (None, Some((_, r))) => r,
            (None, None) => {
                return Err(AgentError::new(
                    ErrorCode::TargetNotFound,
                    format!("no recording with id {}", id.unwrap_or_default()),
                ));
            }
        };
        let policy = self.policy();
        if policy.audit_log {
            policy::audit(&AuditEntry {
                time: policy::now_rfc3339(),
                client,
                op: "record_stop",
                target: id.unwrap_or(""),
                resolved: None,
                path: result.as_ref().ok().map(|r| r.path.as_path()),
                error: result.as_ref().err().map(|e| e.code.as_str()),
            });
        }
        result.map(|r| serde_json::to_value(r).unwrap_or_default())
    }

    fn record_status(&self, id: Option<&str>) -> Value {
        let s = self.lock();
        let running: Vec<Value> = s
            .active
            .values()
            .filter(|a| id.is_none_or(|id| a.info.id == id))
            .map(|a| {
                json!({
                    "id": a.info.id,
                    "state": "recording",
                    "path": a.info.path,
                    "target": a.info.target,
                    "client": a.info.client,
                    "elapsed": a.recorder.elapsed().as_secs_f64(),
                    "wall_elapsed": a.started.elapsed().as_secs_f64(),
                    "max_secs": a.info.max_secs,
                    "show_clicks": a.info.show_clicks,
                })
            })
            .collect();
        let finished: Vec<Value> = s
            .finished
            .iter()
            .filter(|(k, _)| id.is_none_or(|id| *k == id))
            .map(|(k, r)| match r {
                Ok(r) => json!({"id": k, "state": "stopped", "path": r.path,
                                "duration": r.duration, "stopped_by": r.stopped_by}),
                Err(e) => json!({"id": k, "state": "failed", "error": e}),
            })
            .collect();
        json!({ "recordings": running.into_iter().chain(finished).collect::<Vec<_>>() })
    }
}

fn stop(active: Active, reason: &'static str) -> Result<StopResult, AgentError> {
    let mut warnings: Vec<String> = active.recorder.warnings().to_vec();
    let id = active.info.id.clone();
    let passwords = active.passwords.map(PasswordWatch::finish);
    let path = active
        .recorder
        .stop()
        .map_err(|e| AgentError::failed(format!("finishing the recording: {e}")))?;
    // On Wayland the recorder draws the click rings live; elsewhere they come from the
    // cursor track.
    let clicks = active.info.show_clicks && !snaptern_capture::is_wayland();
    let mut redacted_passwords = 0;
    if clicks
        || passwords
            .as_ref()
            .is_some_and(|p| p.iter().any(|s| !s.boxes.is_empty()))
    {
        match snaptern_media::probe(&path) {
            Ok(i) => {
                let blur = password_overlays(
                    passwords.as_deref().unwrap_or_default(),
                    (i.width, i.height),
                    i.duration,
                );
                let rings: Vec<(f64, f32, f32)> = if clicks {
                    snaptern_core::cursor::CursorTrack::load(
                        &snaptern_core::cursor::cursor_track_path(&path),
                    )
                    .map(|t| {
                        t.clicks_in(i.width, i.height)
                            .into_iter()
                            .map(|c| (c.t, c.x, c.y))
                            .collect()
                    })
                    .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let done = super::finish::finish(&path, (i.width, i.height), i.fps, &rings, &blur)
                    .or_else(|e| {
                        log::info!(
                            "finishing the recording in one pass failed ({e:#}); composing it"
                        );
                        finish_video(&path, clicks, &blur)
                    });
                match done {
                    Ok(()) => redacted_passwords = blur.len(),
                    Err(e) => warnings.push(format!("the video could not be finished: {e:#}")),
                }
            }
            Err(e) => warnings.push(format!("the video could not be finished: {e}")),
        }
    }
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let (duration, width, height) = match snaptern_media::probe(&path) {
        Ok(i) => (i.duration, i.width, i.height),
        Err(e) => {
            warnings.push(format!("could not read the video back: {e}"));
            (0.0, 0, 0)
        }
    };
    Ok(StopResult {
        id,
        path,
        duration,
        size,
        width,
        height,
        stopped_by: reason,
        redacted_passwords,
        warnings,
    })
}

/// Rewrites the recording at `path` with amber rings where the cursor track saw clicks
/// and/or the password-field blurs.
fn finish_video(path: &Path, clicks: bool, blur: &[super::finish::Blur]) -> anyhow::Result<()> {
    let tmp = path.with_extension("finishing.mp4");
    let overlays: Vec<Value> = blur
        .iter()
        .map(|(start, end, rect)| json!({"start": start, "end": end, "type": "blur", "rect": rect}))
        .collect();
    let mut spec = json!({"input": path, "output": tmp, "overlays": overlays});
    if clicks {
        spec["cursor"] = json!({"mode": "recorded", "click": "ring", "click_color": "#FFB800FF"});
    }
    let params: crate::video_ops::EditParams = serde_json::from_value(spec)?;
    let result = crate::video_ops::edit(&params);
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// The absolute output path: `out` (must be absolute) or a new file in the agent folder.
fn output(out: Option<&Path>, stem: &str, ext: &str) -> Result<PathBuf, AgentError> {
    if let Some(p) = out
        && !p.is_absolute()
    {
        return Err(AgentError::invalid(format!(
            "the output path must be absolute: {}",
            p.display()
        )));
    }
    crate::output_path(out, stem, ext)
        .map_err(|e| AgentError::failed(format!("creating the output folder: {e}")))
}

fn windows_listed() -> bool {
    if !snaptern_capture::is_wayland() {
        return snaptern_capture::has_permission();
    }
    #[cfg(target_os = "linux")]
    {
        snaptern_capture::gnome_shell::available()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Parses, resolves and checks a target; also returns the windows (for screen policies).
fn prepare(
    text: &str,
    policy: &Policy,
) -> Result<(Resolved, Vec<snaptern_capture::WindowInfo>), AgentError> {
    let parsed = target::parse(text)?;
    // Without the permission macOS lists no windows and screen captures show only the
    // wallpaper.
    #[cfg(target_os = "macos")]
    if !snaptern_capture::has_permission() {
        return Err(AgentError::permission(
            "macOS doesn't allow Snaptern to record the screen yet",
        ));
    }
    let displays = snaptern_capture::displays().map_err(capture_error)?;
    let windows = snaptern_capture::windows().unwrap_or_default();
    let resolved = target::resolve(&parsed, &displays, &windows, windows_listed())?;
    policy.check(&resolved, &windows)?;
    Ok((resolved, windows))
}

/// Whether a screen capture would show a desktop dialog (Wayland portal without a grant).
fn screen_needs_grant() -> bool {
    #[cfg(target_os = "linux")]
    {
        snaptern_capture::is_wayland()
            && !snaptern_capture::gnome_shell::available()
            && snaptern_capture::screenshot_permission(snaptern_agents::FLATPAK_ID) == Some(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        !snaptern_capture::has_permission()
    }
}

fn capture(
    target: &Resolved,
    shadow: bool,
    _windows: &[snaptern_capture::WindowInfo],
) -> Result<image::RgbaImage, AgentError> {
    match target {
        Resolved::Window(w) => {
            snaptern_capture::capture_window(w.id, shadow).map_err(capture_error)
        }
        Resolved::Display(d) => {
            if screen_needs_grant() {
                return Err(AgentError::permission(
                    "screenshots need the user's permission",
                ));
            }
            Ok(snaptern_capture::capture_display(d.id)
                .map_err(capture_error)?
                .image)
        }
        Resolved::Rect {
            display,
            x,
            y,
            width,
            height,
        } => {
            if screen_needs_grant() {
                return Err(AgentError::permission(
                    "screenshots need the user's permission",
                ));
            }
            let shot = snaptern_capture::capture_display(display.id).map_err(capture_error)?;
            let k = shot.image.width() as f32 / display.width.max(1) as f32;
            let px = |v: f32| (v * k).round().max(0.0) as u32;
            let (cx, cy) = (px(*x as f32), px(*y as f32));
            let cw = px(*width as f32).min(shot.image.width().saturating_sub(cx));
            let ch = px(*height as f32).min(shot.image.height().saturating_sub(cy));
            if cw == 0 || ch == 0 {
                return Err(AgentError::new(
                    ErrorCode::TargetNotFound,
                    "the rect is outside the screen",
                ));
            }
            Ok(image::imageops::crop_imm(&shot.image, cx, cy, cw, ch).to_image())
        }
    }
}

fn ping() -> Value {
    #[cfg(target_os = "linux")]
    let shell = format!("{:?}", snaptern_capture::gnome_shell::status());
    #[cfg(not(target_os = "linux"))]
    let shell = "n/a".to_string();
    json!({
        "app": "snaptern",
        "version": env!("CARGO_PKG_VERSION"),
        "protocol": super::PROTOCOL_VERSION,
        "pid": std::process::id(),
        "wayland": snaptern_capture::is_wayland(),
        "windows_listed": windows_listed(),
        "gnome_shell_helper": shell,
    })
}

fn list_targets(policy: &Policy) -> Result<Value, AgentError> {
    let displays = snaptern_capture::displays().map_err(capture_error)?;
    let windows = snaptern_capture::windows().unwrap_or_default();
    let listed = windows_listed();
    let screens: Vec<Value> = displays
        .iter()
        .map(|d| {
            json!({
                "target": format!("screen:{}", d.id),
                "id": d.id,
                "name": d.name,
                "bounds": [d.x, d.y, d.width, d.height],
                "scale": d.scale_factor,
                "primary": d.primary,
            })
        })
        .collect();
    let wins: Vec<Value> = windows
        .iter()
        .map(|w| {
            let allowed = policy.check(&Resolved::Window(w.clone()), &[]).is_ok();
            json!({
                "target": format!("window-id:{}", w.id),
                "id": w.id,
                "title": w.title,
                "app": w.app_name,
                "bounds": [w.x, w.y, w.width, w.height],
                "allowed": allowed,
            })
        })
        .collect();
    let mut out = json!({ "screens": screens, "windows": wins, "windows_listed": listed });
    if !listed {
        out["hint"] = json!(format!(
            "windows can't be listed on this desktop yet; {}",
            super::GRANT_HINT
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_requests_without_capturing() {
        let svc = Service::new(Arc::new(NoUi));
        let bad = |op: Op| svc.handle(Request::new(op)).into_result().unwrap_err();
        let e = bad(Op::Screenshot(ScreenshotArgs {
            target: "tab:1".into(),
            ..Default::default()
        }));
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        let e = bad(Op::Screenshot(ScreenshotArgs {
            target: "screen".into(),
            out: Some("relative.png".into()),
            ..Default::default()
        }));
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        let e = bad(Op::RecordStart(RecordStartArgs {
            target: "screen".into(),
            max_secs: Some(-1.0),
            ..Default::default()
        }));
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        let e = bad(Op::RecordStop { id: None });
        assert_eq!(e.code, ErrorCode::TargetNotFound);
        let status = svc
            .handle(Request::new(Op::RecordStatus { id: None }))
            .into_result()
            .unwrap();
        assert_eq!(status["recordings"], json!([]));
        let pong = svc.handle(Request::new(Op::Ping)).into_result().unwrap();
        assert_eq!(pong["protocol"], 1);
    }

    #[test]
    fn password_fields_are_blurred_while_they_were_seen() {
        let field = snaptern_core::Rect::new(100.0, 50.0, 200.0, 30.0);
        let sample = |t: f64, boxes: Vec<snaptern_core::Rect>| PasswordSample {
            t,
            size: (1000, 500),
            boxes,
        };
        let samples = [
            sample(0.0, vec![]),
            sample(1.5, vec![field]),
            sample(3.0, vec![field]),
            sample(4.5, vec![]),
        ];
        let o = password_overlays(&samples, (500, 250), 6.0);
        assert_eq!(o.len(), 1);
        assert_eq!(o[0], (0.0, 4.5, [48.0, 23.0, 104.0, 19.0]));
        let last = password_overlays(&[sample(0.5, vec![field])], (1000, 500), 2.0);
        assert_eq!((last[0].0, last[0].1), (0.0, 2.0));
    }
}
