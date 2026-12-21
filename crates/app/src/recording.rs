//! Screen recording session and its floating HUD (timer, pause, stop, discard).
//! Owner: capture-ux agent.

use crate::RecordingHud;
use crate::app::App;
use crate::window_flags::{Flags, with_flags};
use slint::ComponentHandle;
use snaptern_capture::{DisplayInfo, PreparedRecording, RecordConfig, RecordTarget, Recorder};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Approximate HUD window size (logical px) used for placement before it is shown.
const HUD_SIZE: (f32, f32) = (262.0, 72.0);
/// Finishing a recording that takes longer than this shows a toast.
const SLOW_FINISH: Duration = Duration::from_millis(800);

struct Active {
    recorder: Recorder,
    /// The webcam, when "Record camera" is on.
    camera: Option<snaptern_capture::CameraRecorder>,
    /// Keyboard shortcuts, when "Record keyboard shortcuts" is on.
    keys: Option<snaptern_capture::KeyRecorder>,
    hud: RecordingHud,
    timer: slint::Timer,
    warnings_shown: usize,
}

impl Active {
    fn show_new_warnings(&mut self) {
        self.recorder.refresh_audio_warnings();
        let warnings = self.recorder.warnings();
        let new = &warnings[self.warnings_shown..];
        if !new.is_empty() {
            crate::toast::show_error(&format!("Recording: {}", new.join(". ")));
            self.warnings_shown = warnings.len();
        }
    }
}

thread_local! {
    static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
    /// The webcam, opened as soon as a recording with it is requested (record mode in the
    /// overlay) so it is live when the screen starts.
    static WARM_CAMERA: RefCell<Option<snaptern_capture::CameraRecorder>> =
        const { RefCell::new(None) };
    /// A recording waiting for its camera's first frame before the screen starts.
    static PENDING: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
    /// A stopped recording whose files are being finished on a worker thread.
    static FINISHING: RefCell<Option<Finishing>> = const { RefCell::new(None) };
    /// The worker finishing the last stopped recording, joined on quit.
    static FINISH_WORKER: RefCell<Option<std::thread::JoinHandle<()>>> =
        const { RefCell::new(None) };
}

/// Waits for a recording still being finished, so quitting never cuts its file short.
pub fn wait_finishing() {
    if let Some(worker) = FINISH_WORKER.with(|w| w.borrow_mut().take()) {
        let _ = worker.join();
    }
}

struct Finishing {
    /// Shows a toast when finishing takes a while.
    _slow: slint::Timer,
    done: Box<dyn FnOnce(Result<PathBuf, String>)>,
}

/// Whether a recording runs, waits for its camera or is still being finished.
pub fn is_active() -> bool {
    ACTIVE.with(|a| a.borrow().is_some())
        || PENDING.with(|p| p.borrow().is_some())
        || FINISHING.with(|f| f.borrow().is_some())
}

/// Opens the webcam ahead of a recording when "Record camera" is on (it takes a moment to
/// start). [`release_camera`] closes it again.
pub fn warm_camera(app: &Rc<App>) {
    if !app.settings.borrow().record_camera
        || ACTIVE.with(|a| a.borrow().is_some())
        || WARM_CAMERA.with(|c| c.borrow().is_some())
        || !snaptern_capture::camera_supported()
    {
        return;
    }
    match snaptern_capture::CameraRecorder::open() {
        Ok(c) => WARM_CAMERA.with(|w| *w.borrow_mut() = Some(c)),
        Err(e) => log::warn!("camera: {e}"),
    }
}

/// Closes the webcam opened by [`warm_camera`].
pub fn release_camera() {
    drop(WARM_CAMERA.with(|c| c.borrow_mut().take()));
}

/// Closes the warm webcam unless a recording is still on its way (overlay, countdown);
/// deferred, so a flow that closes the overlay and then starts the countdown keeps it.
pub fn release_unused_camera() {
    slint::Timer::single_shot(Duration::ZERO, || {
        if !crate::overlay::is_open() && !crate::countdown::is_running() && !is_active() {
            release_camera();
        }
    });
}

/// Starts recording `target` with the recording settings and shows the HUD. With "Record
/// camera" on, the screen starts once the webcam delivers frames, so the camera covers the
/// whole recording.
pub fn start(app: &Rc<App>, prepared: Prepared) {
    if is_active() || cancelled_by_source(&prepared) {
        return;
    }
    let warm = WARM_CAMERA.with(|c| c.borrow_mut().take());
    if !app.settings.borrow().record_camera {
        drop(warm);
        begin(app, prepared, None);
        return;
    }
    let camera = match warm {
        Some(c) => Ok(c),
        None => snaptern_capture::CameraRecorder::open(),
    };
    let mut camera = match camera {
        Ok(c) => c,
        Err(e) => {
            crate::toast::show_error(&format!("The camera isn't recorded: {e}"));
            begin(app, prepared, None);
            return;
        }
    };
    match camera.is_ready() {
        Ok(true) => begin(app, prepared, Some(camera)),
        Ok(false) => wait_for_camera(app, prepared, camera),
        Err(e) => {
            crate::toast::show_error(&format!("The camera isn't recorded: {e}"));
            begin(app, prepared, None);
        }
    }
}

/// Shows why `prepared` can't start when its source ended (sharing stopped) before it did.
fn cancelled_by_source(prepared: &Prepared) -> bool {
    if !prepared.recording.source_ended() {
        return false;
    }
    crate::toast::show_error("Recording cancelled: screen sharing ended");
    release_unused_camera();
    true
}

/// A recording whose capture source is open (on Wayland: the portal or compositor session)
/// but not started yet.
pub struct Prepared {
    target: RecordTarget,
    output: std::path::PathBuf,
    recording: PreparedRecording,
}

/// Opens the capture source of `target` (this is where the Wayland portal asks what to
/// share), so the countdown that follows runs right before the first frame. Errors are shown.
pub fn prepare(app: &Rc<App>, target: RecordTarget) -> Option<Prepared> {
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
        crate::toast::show_error(&format!(
            "Can't create the recordings folder {}: {e}",
            crate::settings_window::display_path(dir)
        ));
        return None;
    }
    let config = RecordConfig {
        target: target.clone(),
        fps: settings.record_fps.clamp(1, 120),
        microphone: settings.record_microphone,
        system_audio: settings.record_system_audio,
        show_cursor: true,
        cursor: Some(settings.record_cursor),
        output: output.clone(),
        click_highlights: false,
        no_dialogs: false,
    };
    match Recorder::prepare(config) {
        Ok(recording) => {
            save_restore_token(app);
            Some(Prepared {
                target,
                output,
                recording,
            })
        }
        Err(e) => {
            crate::capture_flow::handle_error(app, e);
            None
        }
    }
}

/// Keeps the portal's restore token (new after its dialog) so the next recording skips it.
fn save_restore_token(app: &Rc<App>) {
    let monitor = snaptern_capture::wayland_restore_token();
    let window = snaptern_capture::wayland_window_restore_token();
    {
        let settings = app.settings.borrow();
        if monitor == settings.wayland_restore_token
            && window == settings.wayland_window_restore_token
        {
            return;
        }
    }
    {
        let mut settings = app.settings.borrow_mut();
        settings.wayland_restore_token = monitor;
        settings.wayland_window_restore_token = window;
    }
    app.save_settings();
}

thread_local! {
    /// Watches a prepared recording during its countdown.
    static WATCH: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

/// Counts down `delay` seconds (none when 0), then starts `prepared`. Cancelling the
/// countdown, or the source ending meanwhile, drops `prepared`.
pub fn start_after(app: &Rc<App>, prepared: Prepared, delay: u32, hint: Option<String>) {
    if delay == 0 {
        start(app, prepared);
        return;
    }
    let slot = Rc::new(RefCell::new(Some(prepared)));
    let watched = slot.clone();
    let then = {
        let app = app.clone();
        move || {
            stop_watch();
            if let Some(prepared) = slot.borrow_mut().take() {
                start(&app, prepared);
            }
        }
    };
    crate::countdown::run_with_hint(delay, hint, then);
    // `None` when the countdown couldn't show and `then` already ran.
    let Some(countdown) = crate::countdown::current() else {
        return;
    };
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(250),
        move || {
            if crate::countdown::current() != Some(countdown) {
                // Finished (`then` takes it), or cancelled or replaced (dropping the watch
                // drops it).
                return stop_watch();
            }
            let ended = watched.borrow().as_ref().is_some_and(cancelled_by_source);
            if ended {
                watched.borrow_mut().take();
                crate::countdown::cancel_if(countdown);
                stop_watch();
            }
        },
    );
    WATCH.with(|w| *w.borrow_mut() = Some(timer));
}

/// Dropping the timer from inside its own callback is not allowed.
fn stop_watch() {
    slint::Timer::single_shot(Duration::ZERO, || {
        drop(WATCH.with(|w| w.borrow_mut().take()))
    });
}

/// Polls `camera` until it delivers frames, then starts the screen (without the camera when
/// it fails or takes too long).
fn wait_for_camera(app: &Rc<App>, prepared: Prepared, camera: snaptern_capture::CameraRecorder) {
    crate::toast::show_info("Starting the camera…");
    let deadline = Instant::now() + snaptern_capture::CAMERA_START_TIMEOUT;
    let waiting = RefCell::new(Some((app.clone(), prepared, camera)));
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(20),
        move || {
            let ready = {
                let mut w = waiting.borrow_mut();
                let Some((_, _, camera)) = w.as_mut() else {
                    return;
                };
                match camera.is_ready() {
                    Ok(true) => Some(Ok(())),
                    Ok(false) if Instant::now() > deadline => {
                        Some(Err("the camera didn't start in time".to_string()))
                    }
                    Ok(false) => None,
                    Err(e) => Some(Err(e.to_string())),
                }
            };
            let Some(ready) = ready else { return };
            let Some((app, prepared, camera)) = waiting.borrow_mut().take() else {
                return;
            };
            // Dropping the timer from inside its own callback is not allowed.
            slint::Timer::single_shot(Duration::ZERO, move || {
                if PENDING.with(|p| p.borrow_mut().take()).is_none() {
                    return; // cancelled meanwhile
                }
                let camera = match ready {
                    Ok(()) => Some(camera),
                    Err(e) => {
                        crate::toast::show_error(&format!("The camera isn't recorded: {e}"));
                        None
                    }
                };
                begin(&app, prepared, camera);
            });
        },
    );
    PENDING.with(|p| *p.borrow_mut() = Some(timer));
}

/// Cancels a recording that still waits for its camera; returns whether there was one.
fn cancel_pending() -> bool {
    let Some(timer) = PENDING.with(|p| p.borrow_mut().take()) else {
        return false;
    };
    slint::Timer::single_shot(Duration::ZERO, move || drop(timer));
    true
}

/// Starts the screen recording (and ties the live `camera` to it).
fn begin(app: &Rc<App>, prepared: Prepared, mut camera: Option<snaptern_capture::CameraRecorder>) {
    // E.g. sharing stopped while the camera was starting.
    if cancelled_by_source(&prepared) {
        return;
    }
    let settings = app.settings.borrow().clone();
    let Prepared {
        target,
        output: screen_output,
        recording,
    } = prepared;
    let recorder = match recording.start() {
        Ok(r) => r,
        Err(e) => {
            crate::capture_flow::handle_error(app, e);
            return;
        }
    };
    if let Some(c) = camera.as_mut() {
        let screen_started = Instant::now()
            .checked_sub(recorder.elapsed())
            .unwrap_or_else(Instant::now);
        c.attach(&screen_output, screen_started);
    }
    let keys = if settings.record_keystrokes {
        snaptern_capture::KeyRecorder::start(&screen_output)
    } else {
        None
    };
    // E.g. a Wayland compositor without cursor metadata (the cursor goes into the video).
    if !recorder.warnings().is_empty() {
        crate::toast::show(&format!("Recording: {}", recorder.warnings().join(". ")));
    }
    app.settings.borrow_mut().counter = settings.counter + 1;
    app.save_settings();

    let Ok(hud) = with_flags(Flags::HUD, RecordingHud::new) else {
        return;
    };
    let mic_warning = recorder
        .warnings()
        .iter()
        .any(|w| w.starts_with("microphone audio"));
    hud.set_mic(settings.record_microphone && !mic_warning);
    let spot = hud_spot(&target);
    {
        let app = app.clone();
        hud.on_stop(move || {
            let app = app.clone();
            slint::Timer::single_shot(Duration::ZERO, move || stop(&app));
        });
    }
    hud.on_discard(|| slint::Timer::single_shot(Duration::ZERO, discard));
    hud.on_toggle_pause(toggle_pause);
    // Without a spot outside the recording, the HUD stays hidden; the tray and the record
    // shortcut stop it (the countdown said so).
    if let Some((x, y)) = spot {
        hud.window().set_position(slint::LogicalPosition::new(x, y));
        if let Err(e) = with_flags(Flags::HUD, || hud.show()) {
            log::warn!("recording HUD: {e}");
        }
    }

    let blink = Rc::new(Cell::new(true));
    let app = app.clone();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(500),
        move || {
            let ended = ACTIVE.with(|a| {
                let mut a = a.borrow_mut();
                let a = a.as_mut()?;
                blink.set(!blink.get());
                let elapsed = format_elapsed(a.recorder.elapsed());
                a.hud.set_blink(blink.get());
                a.hud.set_paused(a.recorder.is_paused());
                a.hud.set_elapsed(elapsed.as_str().into());
                crate::tray::set_paused(a.recorder.is_paused());
                a.show_new_warnings();
                Some(a.recorder.source_ended())
            });
            if ended == Some(true) {
                let app = app.clone();
                slint::Timer::single_shot(Duration::ZERO, move || {
                    if ACTIVE.with(|a| a.borrow().is_some()) {
                        crate::toast::show_info("Recording stopped: screen sharing ended");
                        stop(&app);
                    }
                });
            }
        },
    );
    let warnings_shown = recorder.warnings().len();
    ACTIVE.with(|a| {
        *a.borrow_mut() = Some(Active {
            recorder,
            camera,
            keys,
            hud,
            timer,
            warnings_shown,
        })
    });
    crate::tray::set_recording(true);
}

/// A rectangle in logical desktop coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Area {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Area {
    fn of(d: &DisplayInfo) -> Area {
        Area {
            x: d.x as f32,
            y: d.y as f32,
            w: d.width as f32,
            h: d.height as f32,
        }
    }

    fn contains_center_of(&self, o: &Area) -> bool {
        let (cx, cy) = (o.x + o.w / 2.0, o.y + o.h / 2.0);
        cx >= self.x && cx < self.x + self.w && cy >= self.y && cy < self.y + self.h
    }

    fn overlaps(&self, o: &Area) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
}

/// Screen recordings include our own windows unless the OS can exclude them.
fn hud_excluded_from_capture() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows"))
}

/// Where the HUD goes for `target`, or `None` when it would end up in the recording.
fn hud_spot(target: &RecordTarget) -> Option<(f32, f32)> {
    // Wayland compositors place windows themselves: the HUD could land anywhere.
    if snaptern_capture::is_wayland() {
        return None;
    }
    let displays: Vec<Area> = snaptern_capture::displays()
        .unwrap_or_default()
        .iter()
        .map(Area::of)
        .collect();
    let area = match target {
        RecordTarget::Region {
            x,
            y,
            width,
            height,
            ..
        } => Area {
            x: *x as f32,
            y: *y as f32,
            w: *width as f32,
            h: *height as f32,
        },
        RecordTarget::Display(id) => snaptern_capture::displays()
            .unwrap_or_default()
            .iter()
            .find(|d| d.id == *id)
            .map(Area::of)?,
        RecordTarget::Window(id) => snaptern_capture::windows()
            .unwrap_or_default()
            .iter()
            .find(|w| w.id == *id)
            .map(|w| Area {
                x: w.x as f32,
                y: w.y as f32,
                w: w.width as f32,
                h: w.height as f32,
            })
            .or_else(|| crate::capture_flow::primary_display().map(|d| Area::of(&d)))?,
    };
    place(&displays, area, HUD_SIZE, hud_excluded_from_capture())
}

/// Just below or above the recorded `area` on its display; else, when the HUD is excluded from
/// capture, top center of that display; else top center of a display that isn't recorded.
fn place(displays: &[Area], area: Area, size: (f32, f32), excluded: bool) -> Option<(f32, f32)> {
    let (w, h) = size;
    let display = displays
        .iter()
        .find(|d| d.contains_center_of(&area))
        .or(displays.first())
        .copied()?;
    let margin = 8.0;
    let cx = (area.x + (area.w - w) / 2.0)
        .min(display.x + display.w - w - margin)
        .max(display.x + margin);
    let below = area.y + area.h + 6.0;
    if below + h <= display.y + display.h - margin {
        return Some((cx, below));
    }
    let above = area.y - h - 6.0;
    if above >= display.y + margin {
        return Some((cx, above));
    }
    let top_center = |d: &Area| (d.x + (d.w - w) / 2.0, d.y + 36.0);
    if excluded {
        return Some(top_center(&display));
    }
    displays.iter().find(|d| !d.overlaps(&area)).map(top_center)
}

/// Shown in the countdown when the HUD will stay hidden: how to stop without it.
pub fn hidden_hud_hint(app: &Rc<App>, target: &RecordTarget) -> Option<String> {
    if hud_spot(target).is_some() {
        return None;
    }
    let shortcut = app.settings.borrow().hotkeys.record_screen.replace(
        "CmdOrCtrl",
        if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        },
    );
    Some(if shortcut.is_empty() {
        "The recording controls stay hidden so they aren't recorded. Stop from the tray icon."
            .into()
    } else {
        format!(
            "The recording controls stay hidden so they aren't recorded. \
             Press {shortcut} or use the tray icon to stop."
        )
    })
}

pub fn format_elapsed(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

pub(crate) fn toggle_pause() {
    ACTIVE.with(|a| {
        if let Some(a) = a.borrow_mut().as_mut() {
            if a.recorder.is_paused() {
                // The camera first, so it is live again when the screen resumes.
                if let Some(c) = a.camera.as_mut() {
                    c.resume();
                    if let Err(e) = c.wait_ready(Duration::from_secs(3)) {
                        log::warn!("camera: {e}");
                    }
                }
                a.recorder.resume();
                if let Some(k) = a.keys.as_ref() {
                    k.resume();
                }
            } else {
                a.recorder.pause();
                if let Some(c) = a.camera.as_mut() {
                    c.pause();
                }
                if let Some(k) = a.keys.as_ref() {
                    k.pause();
                }
            }
            a.hud.set_paused(a.recorder.is_paused());
            crate::tray::set_paused(a.recorder.is_paused());
        }
    });
}

/// Ends the recording session: the HUD and the tray right away, then on a worker thread
/// (the encoder may take a while to drain) the screen capture, the camera (if any, after the
/// screen so it covers it to the last frame) and the files. `done` runs on the UI thread with
/// the finished recording; `slow` is shown meanwhile when that takes a while.
fn finish(slow: &'static str, done: impl FnOnce(Result<PathBuf, String>) + 'static) {
    if cancel_pending() {
        return;
    }
    let Some(active) = ACTIVE.with(|a| a.borrow_mut().take()) else {
        return;
    };
    let Active {
        recorder,
        camera,
        keys,
        hud,
        timer,
        warnings_shown,
    } = active;
    timer.stop();
    let _ = hud.hide();
    crate::tray::set_recording(false);
    let slow_timer = slint::Timer::default();
    slow_timer.start(slint::TimerMode::SingleShot, SLOW_FINISH, move || {
        crate::toast::show_info(slow)
    });
    FINISHING.with(|f| {
        *f.borrow_mut() = Some(Finishing {
            _slow: slow_timer,
            done: Box::new(done),
        })
    });
    let work = move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            finish_recording(recorder, camera, keys, warnings_shown)
        }));
        let (result, warnings) =
            outcome.unwrap_or_else(|_| (Err("finishing the recording failed".into()), Vec::new()));
        let _ = slint::invoke_from_event_loop(move || finished(result, warnings));
    };
    match std::thread::Builder::new()
        .name("record-finish".into())
        .spawn(work)
    {
        Ok(handle) => FINISH_WORKER.with(|w| *w.borrow_mut() = Some(handle)),
        Err(e) => finished(Err(e.to_string()), Vec::new()),
    }
}

type Finished = (Result<PathBuf, String>, Vec<String>);

fn finish_recording(
    mut recorder: Recorder,
    camera: Option<snaptern_capture::CameraRecorder>,
    keys: Option<snaptern_capture::KeyRecorder>,
    warnings_shown: usize,
) -> Finished {
    {
        recorder.end_capture();
        recorder.refresh_audio_warnings();
        let warnings = recorder
            .warnings()
            .get(warnings_shown..)
            .unwrap_or_default()
            .to_vec();
        if let Some(camera) = camera
            && let Err(e) = camera.stop()
        {
            log::warn!("camera: {e}");
        }
        if let Some(keys) = keys
            && let Err(e) = keys.stop()
        {
            log::warn!("keyboard shortcuts: {e}");
        }
        let result = recorder.stop().map_err(|e| e.to_string());
        (result, warnings)
    }
}

fn finished(result: Result<PathBuf, String>, warnings: Vec<String>) {
    let Some(finishing) = FINISHING.with(|f| f.borrow_mut().take()) else {
        return;
    };
    if !warnings.is_empty() {
        crate::toast::show_error(&format!("Recording: {}", warnings.join(". ")));
    }
    (finishing.done)(result);
}

/// Stops the recording and opens it in the video editor.
pub fn stop(app: &Rc<App>) {
    let app = app.clone();
    finish("Saving recording…", move |result| match result {
        Ok(path) => {
            app.add_recent(path.clone());
            crate::video::open(&app, &path);
        }
        Err(e) => crate::toast::show_error(&format!("Recording failed: {e}")),
    });
}

/// Stops the recording and deletes the file.
pub fn discard() {
    finish("Discarding recording…", |result| match result {
        Ok(path) => {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(snaptern_core::video::camera_path(&path));
            let _ = std::fs::remove_file(path.with_extension("camera.json"));
            let _ = std::fs::remove_file(snaptern_core::keys::keys_path(&path));
            crate::toast::show_info("Recording discarded");
        }
        Err(e) => log::warn!("discarding recording: {e}"),
    });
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
        w.set_mic(true);
        shot("recording-hud", w.window(), 320, 80);
        w.set_paused(true);
        shot("recording-hud-paused", w.window(), 320, 80);
        w.set_paused(false);
        w.set_confirm_discard(true);
        shot("recording-hud-discard", w.window(), 320, 80);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: f32, y: f32, w: f32, h: f32) -> Area {
        Area { x, y, w, h }
    }

    #[test]
    fn hud_goes_below_or_above_a_region() {
        let screen = [area(0.0, 0.0, 1920.0, 1080.0)];
        let size = (262.0, 72.0);
        let below = place(&screen, area(100.0, 100.0, 400.0, 300.0), size, false).unwrap();
        assert_eq!(below, (169.0, 406.0));
        let above = place(&screen, area(100.0, 700.0, 400.0, 370.0), size, false).unwrap();
        assert_eq!(above.1, 700.0 - 72.0 - 6.0);
    }

    #[test]
    fn full_screen_hud_moves_to_another_display_or_hides() {
        let left = area(0.0, 0.0, 1920.0, 1080.0);
        let right = area(1920.0, 0.0, 1280.0, 1024.0);
        let size = (262.0, 72.0);
        // Excluded from capture (macOS, Windows): top center of the recorded display.
        assert_eq!(place(&[left], left, size, true), Some((829.0, 36.0)));
        // Linux: the other display, or nowhere.
        assert_eq!(
            place(&[left, right], left, size, false),
            Some((2429.0, 36.0))
        );
        assert_eq!(place(&[left], left, size, false), None);
    }

    #[test]
    fn a_window_uses_its_own_display() {
        let left = area(0.0, 0.0, 1920.0, 1080.0);
        let right = area(1920.0, 0.0, 1280.0, 1024.0);
        let window = area(2000.0, 50.0, 800.0, 600.0);
        let (x, y) = place(&[left, right], window, (262.0, 72.0), true).unwrap();
        assert!(x >= 1920.0 && y > 650.0, "{x} {y}");
    }

    #[test]
    fn elapsed_format() {
        assert_eq!(format_elapsed(Duration::from_secs(0)), "00:00");
        assert_eq!(format_elapsed(Duration::from_secs(87)), "01:27");
        assert_eq!(format_elapsed(Duration::from_secs(3725)), "1:02:05");
    }
}
