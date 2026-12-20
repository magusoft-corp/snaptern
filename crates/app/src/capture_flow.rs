//! Capture flows: delay, area/screen/window/scroll, after-capture actions, saving.
//! Owner: capture-ux agent.
//!
//! CONTRACT used by other windows: `start`, `save_image`, `after_capture`,
//! `start_recording`.

use crate::app::App;
use crate::cli::{CaptureMode, Command};
use crate::overlay::Mode;
use snaptern_capture::{CaptureError, DisplayInfo, RecordTarget};
use snaptern_core::settings::{AfterCapture, ImageFormat, Settings};
use snaptern_core::{Rect, template};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// Starts a capture in `mode` after `delay` seconds; `None` uses the default delay from
/// Settings, `Some(0)` captures right away.
pub fn start(app: &Rc<App>, mode: CaptureMode, delay: Option<u32>) {
    if crate::overlay::is_open() || crate::countdown::is_running() {
        return;
    }
    remember_request(Command::Capture(mode, Some(0)));
    let delay = effective_delay(mode, delay, app.settings.borrow().delay_seconds);
    if delay == 0 {
        begin(app, mode);
    } else {
        let app = app.clone();
        crate::countdown::run(delay, move || begin(&app, mode));
    }
}

/// Seconds to count down before capturing in `mode`.
fn effective_delay(mode: CaptureMode, requested: Option<u32>, default: u32) -> u32 {
    match mode {
        // The color picker and OCR are interactive; a countdown makes no sense there.
        CaptureMode::ColorPicker | CaptureMode::Ocr => 0,
        _ => requested.unwrap_or(default).min(crate::cli::MAX_DELAY),
    }
}

fn begin(app: &Rc<App>, mode: CaptureMode) {
    match mode {
        CaptureMode::Area => crate::overlay::open(app, Mode::Area),
        CaptureMode::Window => crate::overlay::open(app, Mode::Window),
        CaptureMode::Ocr => crate::overlay::open(app, Mode::Ocr),
        CaptureMode::ColorPicker => crate::overlay::open(app, Mode::Color),
        // Wayland only offers one portal screenshot at a time (slow, may flash the
        // screen), and our HUD can't be placed outside the captured area there.
        CaptureMode::Scrolling if snaptern_capture::is_wayland() => crate::toast::show_info(
            "Scrolling capture isn't available on Wayland yet — capture an area instead",
        ),
        CaptureMode::Scrolling => crate::overlay::open(app, Mode::Scroll),
        CaptureMode::Screen => capture_screen(app),
        CaptureMode::RepeatArea => repeat_area(app),
    }
}

/// Opens the clipboard's image in the editor as if it had just been captured (copied
/// image files open in the viewer instead). Returns whether something was opened.
pub fn open_clipboard(app: &Rc<App>) -> bool {
    match crate::clipboard::paste() {
        Some(crate::clipboard::Pasted::Image(img)) => {
            log::info!(
                "pasted a {}x{} image from the clipboard",
                img.width(),
                img.height()
            );
            crate::editor::open_image(app, img, 1.0);
            true
        }
        Some(crate::clipboard::Pasted::Files(files)) => {
            app.open_paths(&files);
            true
        }
        None => {
            crate::toast::show_error("There's no image on the clipboard");
            false
        }
    }
}

/// Where to draw the pointer into a capture ("Include the mouse pointer"), if enabled.
fn pointer_for_capture(app: &App) -> Option<(u32, snaptern_core::Point)> {
    if !app.settings.borrow().show_cursor {
        return None;
    }
    crate::pointer::locate(&snaptern_capture::displays().ok()?)
}

/// Full-screen capture of the display under the cursor.
fn capture_screen(app: &Rc<App>) {
    let pointer = pointer_for_capture(app);
    let id = display_under_cursor().map(|d| d.id);
    let result = match id {
        Some(id) => snaptern_capture::capture_display(id),
        None => snaptern_capture::capture_all_displays().and_then(|mut all| {
            all.drain(..)
                .find(|c| c.info.primary)
                .ok_or_else(|| CaptureError::Other("no display".into()))
        }),
    };
    match result {
        Ok(mut c) => {
            let scale = c.image.width() as f32 / c.info.width.max(1) as f32;
            if let Some((display, p)) = pointer
                && display == c.info.id
            {
                let tip = snaptern_core::Point::new(p.x * scale, p.y * scale);
                crate::pointer::draw(&mut c.image, tip, scale);
            }
            after_capture(app, c.image, scale);
        }
        Err(e) => handle_error(app, e),
    }
}

/// Captures `settings.last_area` again without showing the overlay.
fn repeat_area(app: &Rc<App>) {
    let Some([x, y, w, h]) = app.settings.borrow().last_area else {
        crate::overlay::open(app, Mode::Area);
        return;
    };
    let pointer = pointer_for_capture(app);
    let captures = match snaptern_capture::capture_all_displays() {
        Ok(c) => c,
        Err(e) => return handle_error(app, e),
    };
    let area = Rect::new(x as f32, y as f32, w as f32, h as f32);
    let found = captures.into_iter().find_map(|c| {
        let i = &c.info;
        let screen = Rect::new(i.x as f32, i.y as f32, i.width as f32, i.height as f32);
        let local = area.intersect(&screen)?.translate(-screen.x, -screen.y);
        let scale = c.image.width() as f32 / i.width.max(1) as f32;
        let (px, py, pw, ph) =
            crate::selection::to_physical(local, scale, c.image.width(), c.image.height())?;
        let mut img = image::imageops::crop_imm(&c.image, px, py, pw, ph).to_image();
        if let Some((display, p)) = pointer
            && display == i.id
        {
            let tip = snaptern_core::Point::new(p.x * scale - px as f32, p.y * scale - py as f32);
            crate::pointer::draw(&mut img, tip, scale);
        }
        Some((img, scale))
    });
    match found {
        Some((img, scale)) => after_capture(app, img, scale),
        None => crate::overlay::open(app, Mode::Area),
    }
}

/// How long the compositor gets to remove the overlay before a window capture. macOS
/// captures the window's own layer, which the overlay can't cover, so it needs no wait.
const OVERLAY_GONE_DELAY: Duration = if cfg!(target_os = "macos") {
    Duration::ZERO
} else {
    Duration::from_millis(150)
};

/// Window capture after the overlay was hidden: waits for the compositor to remove the
/// overlay, then asks the OS for the window's own pixels (with shadow if enabled).
pub fn capture_window_after_overlay(
    app: &Rc<App>,
    id: u32,
    fallback: Option<image::RgbaImage>,
    scale: f32,
) {
    let app = app.clone();
    slint::Timer::single_shot(OVERLAY_GONE_DELAY, move || {
        let shadow = app.settings.borrow().window_shadow;
        match snaptern_capture::capture_window(id, shadow) {
            Ok(img) => after_capture(&app, img, scale),
            Err(CaptureError::PermissionDenied) => {
                handle_error(&app, CaptureError::PermissionDenied)
            }
            Err(e) => {
                log::warn!("window capture failed ({e}); using the frozen screen");
                match fallback {
                    Some(img) => after_capture(&app, img, scale),
                    None => crate::toast::show_error("Couldn't capture that window"),
                }
            }
        }
    });
}

/// Applies the after-capture settings (auto copy, auto save, open editor / quick markup).
pub fn after_capture(app: &Rc<App>, image: image::RgbaImage, scale_factor: f32) {
    let (auto_copy, auto_save, action) = {
        let s = app.settings.borrow();
        (s.auto_copy, s.auto_save, s.after_capture)
    };
    let copy = auto_copy || action == AfterCapture::CopyOnly;
    let save = auto_save || action == AfterCapture::SaveOnly;
    #[cfg(windows)]
    let image = std::sync::Arc::new(image);
    let copied = copy
        && match crate::clipboard::copy_capture(&image) {
            Ok(()) => true,
            Err(e) => {
                crate::toast::show_error(&format!("Couldn't copy the screenshot: {e}"));
                false
            }
        };
    let saved = if save {
        match save_image(app, &image) {
            Ok(p) => Some(p),
            Err(e) => {
                crate::toast::show_error(&save_failed(app, &e));
                return;
            }
        }
    } else {
        None
    };
    match action {
        AfterCapture::Notify => {
            crate::notice::capture_taken(app, image, scale_factor, copied, saved)
        }
        // Quick markup happens inside the overlay; captures that never showed the
        // overlay (screen, window, repeat) open the editor instead.
        AfterCapture::OpenEditor | AfterCapture::QuickMarkup => {
            if saved.is_none() {
                crate::notice::keep_unsaved(app, &image);
            }
            #[cfg(windows)]
            let image = std::sync::Arc::unwrap_or_clone(image);
            crate::editor::open_capture(app, image, scale_factor, saved)
        }
        AfterCapture::CopyOnly | AfterCapture::SaveOnly => {
            if saved.is_none() {
                crate::notice::keep_unsaved(app, &image);
            }
            // A failed copy already showed its error.
            if let Some(text) = confirmation(copied, saved.as_deref()) {
                crate::toast::show(&text);
            }
        }
    }
}

/// "Copied and saved", "Saved x.png", "Copied to clipboard"; `None` when nothing was done.
fn confirmation(copied: bool, saved: Option<&Path>) -> Option<String> {
    let name = saved
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned());
    match (copied, name) {
        (true, Some(_)) => Some("Copied and saved".into()),
        (false, Some(n)) => Some(format!("Saved {n}")),
        (true, None) => Some("Copied to clipboard".into()),
        (false, None) => None,
    }
}

/// A saving error in plain words, naming the screenshots folder for the usual causes.
pub fn save_failed(app: &App, error: &anyhow::Error) -> String {
    let dir = crate::settings_window::display_path(&app.settings.borrow().save_dir);
    let kind = error
        .chain()
        .find_map(|e| e.downcast_ref::<std::io::Error>())
        .map(std::io::Error::kind);
    save_failed_text(kind, &dir, error)
}

fn save_failed_text(
    kind: Option<std::io::ErrorKind>,
    dir: &str,
    error: &dyn std::fmt::Display,
) -> String {
    use std::io::ErrorKind;
    let fix = "Choose another folder in Settings › General.";
    match kind {
        Some(ErrorKind::PermissionDenied) => {
            format!("Snaptern isn't allowed to save in {dir}. {fix}")
        }
        Some(ErrorKind::ReadOnlyFilesystem) => format!("{dir} is read-only. {fix}"),
        Some(ErrorKind::StorageFull | ErrorKind::QuotaExceeded) => {
            format!("There's no space left to save in {dir}.")
        }
        Some(ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            format!("Snaptern can't find the folder {dir}. {fix}")
        }
        _ => format!("Saving failed: {error}"),
    }
}

/// HUD "Copy" action: copy (and auto-save when enabled), then confirm.
pub fn copy_and_confirm(app: &Rc<App>, image: &image::RgbaImage) {
    if let Err(e) = crate::clipboard::copy_image(image) {
        crate::toast::show_error(&format!("Copy failed: {e}"));
        return;
    }
    let auto_save = app.settings.borrow().auto_save;
    let saved = if auto_save {
        match save_image(app, image) {
            Ok(p) => Some(p),
            Err(e) => {
                crate::toast::show_error(&format!(
                    "Copied, but {}",
                    lower_first(&save_failed(app, &e))
                ));
                return;
            }
        }
    } else {
        None
    };
    if let Some(text) = confirmation(true, saved.as_deref()) {
        crate::toast::show(&text);
    }
}

fn lower_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if !s.starts_with("Snaptern") => c.to_lowercase().chain(chars).collect(),
        _ => s.to_string(),
    }
}

/// HUD "Save" action.
pub fn save_and_confirm(app: &Rc<App>, image: &image::RgbaImage) {
    match save_image(app, image) {
        Ok(p) => crate::toast::show(&format!(
            "Saved {}",
            p.file_name().unwrap_or_default().to_string_lossy()
        )),
        Err(e) => crate::toast::show_error(&save_failed(app, &e)),
    }
}

/// OCR on a background thread; the text goes to the clipboard.
pub fn recognize_and_copy(app: &Rc<App>, image: image::RgbaImage) {
    let join = app.settings.borrow().ocr_join_lines;
    std::thread::spawn(move || {
        let result = snaptern_ml::recognize_text(&image)
            .map(|lines| (snaptern_ml::lines_to_text(&lines, join), lines.len()));
        let _ = slint::invoke_from_event_loop(move || match result {
            Ok((text, _)) if text.trim().is_empty() => crate::toast::show_info("No text found"),
            Ok((text, n)) => match crate::clipboard::copy_text(&text) {
                Ok(()) => crate::toast::show(&format!(
                    "Copied {n} line{} of text",
                    if n == 1 { "" } else { "s" }
                )),
                Err(e) => crate::toast::show_error(&format!("Copy failed: {e}")),
            },
            Err(snaptern_ml::MlError::ModelMissing(_)) => crate::toast::show_error(
                "Text recognition models aren't installed — see Settings › Text Recognition & AI",
            ),
            Err(e) => crate::toast::show_error(&format!("Text recognition failed: {e}")),
        });
    });
}

thread_local! {
    /// The capture or recording the user asked for last: retried once access is granted.
    static LAST_REQUEST: std::cell::RefCell<Option<Command>> = const { std::cell::RefCell::new(None) };
}

fn remember_request(command: Command) {
    LAST_REQUEST.with(|r| *r.borrow_mut() = Some(command));
}

/// Explains capture errors: a permission explainer for denied access, a toast otherwise.
pub fn handle_error(app: &Rc<App>, error: CaptureError) {
    log::warn!("capture failed: {error}");
    match error {
        CaptureError::PermissionDenied => {
            let retry = LAST_REQUEST.with(|r| r.borrow().clone());
            crate::permission::show(app, retry)
        }
        CaptureError::Unsupported(what) => {
            crate::toast::show_error(&format!("Not supported here: {what}"))
        }
        CaptureError::Other(msg) => crate::toast::show_error(&format!("Capture failed: {msg}")),
    }
}

// ---------------------------------------------------------------- saving

/// Saves an image to the configured folder using the filename template, format and
/// counter from settings; adds it to recents. Returns the written path.
pub fn save_image(app: &Rc<App>, image: &image::RgbaImage) -> anyhow::Result<PathBuf> {
    save_image_taken(app, image, chrono::Local::now())
}

/// Like [`save_image`], naming the file after the moment the capture was `taken`.
pub fn save_image_taken(
    app: &Rc<App>,
    image: &image::RgbaImage,
    taken: chrono::DateTime<chrono::Local>,
) -> anyhow::Result<PathBuf> {
    let settings = app.settings.borrow().clone();
    let path = save_path(
        &settings,
        "Screenshot",
        settings.image_format.extension(),
        image.dimensions(),
        taken,
    );
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let format = settings.image_format;
    let quality = settings.quality_for(format);
    if crate::image_save::is_quick(format) {
        encode(image, format, quality, &path)?;
        app.add_recent(path.clone());
    } else {
        // AVIF, HEIC and JPEG XL take up to a second: the file appears shortly after,
        // and a failure is reported then.
        let weak = Rc::downgrade(app);
        let written = path.clone();
        crate::image_save::write_soon(image.clone(), format, quality, path.clone(), move |r| {
            let Some(app) = weak.upgrade() else {
                return;
            };
            match r {
                Ok(()) => app.add_recent(written),
                Err(e) => crate::toast::show_error(&save_failed(&app, &e)),
            }
        });
    }
    app.settings.borrow_mut().counter = settings.counter + 1;
    app.save_settings();
    Ok(path)
}

/// Output path for a new capture: template rendered with the next counter value, made
/// unique by appending " (2)", " (3)"… when the file exists.
pub fn save_path(
    settings: &Settings,
    kind: &str,
    ext: &str,
    (width, height): (u32, u32),
    now: chrono::DateTime<chrono::Local>,
) -> PathBuf {
    let name = template::render(
        &settings.filename_template,
        &template::TemplateContext {
            now,
            counter: settings.counter + 1,
            kind,
            width,
            height,
        },
    );
    let dir = if kind == "Recording" {
        &settings.video_dir
    } else {
        &settings.save_dir
    };
    unique_path(dir, &name, ext)
}

fn unique_path(dir: &Path, name: &str, ext: &str) -> PathBuf {
    let free = |p: &PathBuf| !p.exists() && !crate::image_save::is_pending(p);
    let first = dir.join(format!("{name}.{ext}"));
    if free(&first) {
        return first;
    }
    (2..)
        .map(|i| dir.join(format!("{name} ({i}).{ext}")))
        .find(free)
        .unwrap_or(first)
}

/// Encodes `image` into `path` in `format` on this thread (`quality` 1–100 for JPEG, AVIF,
/// HEIC and JPEG XL). Never leaves a half-written file.
pub fn encode(
    image: &image::RgbaImage,
    format: ImageFormat,
    quality: u8,
    path: &Path,
) -> anyhow::Result<()> {
    Ok(snaptern_media::image_codec::write_image(
        image, format, quality, path,
    )?)
}

// -------------------------------------------------------------- recording

/// Countdown before a recording when none was chosen.
const RECORD_COUNTDOWN: u32 = 3;

thread_local! {
    /// Countdown chosen for the recording whose target is being picked in the overlay.
    static RECORD_DELAY: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Starts the record flow: pick an area, window or screen in the overlay, then count down
/// `delay` seconds (`None` = 3 s, `Some(0)` = start right away). When a recording is
/// already running, this stops it (same hotkey / tray item toggles).
pub fn start_recording(app: &Rc<App>, delay: Option<u32>) {
    if crate::recording::is_active() {
        crate::recording::stop(app);
        return;
    }
    if crate::overlay::is_open() || crate::countdown::is_running() {
        return;
    }
    RECORD_DELAY.with(|d| d.set(delay));
    remember_request(Command::Record(delay));
    crate::overlay::open(app, Mode::Record);
}

/// Countdown (as chosen in `start_recording`), then recording of `target`. On Wayland the
/// screen-cast session opens before the countdown (the portal may ask what to share); elsewhere
/// after it, so a window's geometry is read when the recording starts.
pub fn record(app: &Rc<App>, target: RecordTarget) {
    let hint = crate::recording::hidden_hud_hint(app, &target);
    let delay = record_countdown(RECORD_DELAY.with(|d| d.take()));
    if snaptern_capture::is_wayland() {
        let Some(prepared) = crate::recording::prepare(app, target) else {
            crate::recording::release_unused_camera();
            return;
        };
        crate::recording::start_after(app, prepared, delay, hint);
        return;
    }
    let app = app.clone();
    let go = move || match crate::recording::prepare(&app, target) {
        Some(prepared) => crate::recording::start(&app, prepared),
        None => crate::recording::release_unused_camera(),
    };
    if delay == 0 {
        go();
    } else {
        crate::countdown::run_with_hint(delay, hint, go);
    }
}

fn record_countdown(requested: Option<u32>) -> u32 {
    requested
        .unwrap_or(RECORD_COUNTDOWN)
        .min(crate::cli::MAX_DELAY)
}

// -------------------------------------------------------- scrolling capture

/// Scrolling capture of `rect` (logical, local to `display`): grabs the area every
/// ~120 ms while the user scrolls, then stitches the frames.
pub fn start_scrolling(app: &Rc<App>, display: DisplayInfo, rect: Rect, scale: f32) {
    crate::scrolling::start(app, display, rect, scale);
}

// ------------------------------------------------------------- displays

pub fn primary_display() -> Option<DisplayInfo> {
    let displays = snaptern_capture::displays().ok()?;
    displays
        .iter()
        .find(|d| d.primary)
        .or(displays.first())
        .cloned()
}

/// Display under the mouse cursor; the primary display when the cursor position is
/// unknown (Wayland doesn't expose it).
pub fn display_under_cursor() -> Option<DisplayInfo> {
    let displays = snaptern_capture::displays().ok()?;
    let cursor = if snaptern_capture::is_wayland() {
        None
    } else {
        match mouse_position::mouse_position::Mouse::get_mouse_position() {
            mouse_position::mouse_position::Mouse::Position { x, y } => Some((x, y)),
            mouse_position::mouse_position::Mouse::Error => None,
        }
    };
    let under = cursor.and_then(|(x, y)| {
        displays.iter().find(|d| {
            // The cursor position is physical on some platforms; accept either.
            let inside = |s: f32| {
                let (dx, dy) = (d.x as f32 * s, d.y as f32 * s);
                let (dw, dh) = (d.width as f32 * s, d.height as f32 * s);
                (x as f32) >= dx && (x as f32) < dx + dw && (y as f32) >= dy && (y as f32) < dy + dh
            };
            inside(1.0) || inside(d.scale_factor)
        })
    });
    under
        .or_else(|| displays.iter().find(|d| d.primary))
        .or(displays.first())
        .cloned()
}

/// Demo states for `--screenshots` of the capture HUDs (called from overlay::shots).
pub fn shots(app: &Rc<App>, shot: crate::shots::Shot) {
    crate::countdown::shots(shot);
    crate::toast::shots(shot);
    crate::scrolling::shots(shot);
    crate::permission::shots(shot);
    crate::notice::shots(app, shot);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn save_path_uses_template_counter_and_is_unique() {
        let dir = tempfile_dir();
        let settings = Settings {
            save_dir: dir.clone(),
            filename_template: "{kind} {counter} {width}x{height}".into(),
            counter: 4,
            ..Settings::default()
        };
        let now = chrono::Local
            .with_ymd_and_hms(2026, 11, 27, 9, 5, 3)
            .unwrap();
        let p = save_path(&settings, "Screenshot", "png", (640, 480), now);
        assert_eq!(p, dir.join("Screenshot 005 640x480.png"));
        std::fs::write(&p, b"x").unwrap();
        let p2 = save_path(&settings, "Screenshot", "png", (640, 480), now);
        assert_eq!(p2, dir.join("Screenshot 005 640x480 (2).png"));
        let videos = dir.join("videos");
        let settings = Settings {
            video_dir: videos.clone(),
            ..settings
        };
        let r = save_path(&settings, "Recording", "mp4", (640, 480), now);
        assert_eq!(r, videos.join("Recording 005 640x480.mp4"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn encodes_every_format() {
        let dir = tempfile_dir();
        let img = image::RgbaImage::from_pixel(8, 6, image::Rgba([10, 20, 30, 255]));
        for format in ImageFormat::ALL
            .into_iter()
            .filter(|f| snaptern_media::image_codec::can_encode(*f))
        {
            let path = dir.join(format!("x.{}", format.extension()));
            encode(&img, format, 80, &path).unwrap();
            let back = crate::imaging::load(&path).unwrap();
            assert_eq!((back.width(), back.height()), (8, 6));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delay_none_uses_settings_and_zero_means_now() {
        assert_eq!(effective_delay(CaptureMode::Area, None, 5), 5);
        assert_eq!(effective_delay(CaptureMode::Area, Some(0), 5), 0);
        assert_eq!(effective_delay(CaptureMode::Screen, Some(3), 5), 3);
        assert_eq!(effective_delay(CaptureMode::Window, Some(60), 0), 10);
        assert_eq!(effective_delay(CaptureMode::Ocr, Some(5), 5), 0);
        assert_eq!(effective_delay(CaptureMode::ColorPicker, None, 5), 0);
        assert_eq!(record_countdown(None), 3);
        assert_eq!(record_countdown(Some(0)), 0);
        assert_eq!(record_countdown(Some(5)), 5);
    }

    #[test]
    fn confirmation_texts() {
        assert_eq!(
            confirmation(true, None).as_deref(),
            Some("Copied to clipboard")
        );
        assert_eq!(
            confirmation(false, Some(Path::new("/a/b.png"))).as_deref(),
            Some("Saved b.png")
        );
        assert_eq!(
            confirmation(true, Some(Path::new("/a/b.png"))).as_deref(),
            Some("Copied and saved")
        );
        assert_eq!(confirmation(false, None), None);
    }

    #[test]
    fn saving_errors_in_plain_words() {
        use std::io::ErrorKind;
        let text = |k| save_failed_text(Some(k), "~/Pictures", &"os error");
        assert!(
            text(ErrorKind::PermissionDenied)
                .starts_with("Snaptern isn't allowed to save in ~/Pictures")
        );
        assert!(text(ErrorKind::StorageFull).contains("no space left"));
        assert!(text(ErrorKind::NotFound).contains("can't find the folder ~/Pictures"));
        assert_eq!(text(ErrorKind::Other), "Saving failed: os error");
        let err = anyhow::Error::from(std::io::Error::from(ErrorKind::PermissionDenied));
        let kind = err
            .chain()
            .find_map(|e| e.downcast_ref::<std::io::Error>())
            .map(std::io::Error::kind);
        assert_eq!(kind, Some(ErrorKind::PermissionDenied));
        assert_eq!(lower_first("There's x"), "there's x");
        assert_eq!(lower_first("Snaptern isn't"), "Snaptern isn't");
    }

    fn tempfile_dir() -> PathBuf {
        // A counter, not the clock: macOS clocks are coarse enough for two parallel tests
        // to get the same name, and one would delete the other's folder.
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!(
            "snaptern-capture-flow-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}
