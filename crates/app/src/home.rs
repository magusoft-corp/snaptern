//! Home / launcher window. Owner: home-settings-video agent.
use crate::app::App;
use crate::cli::CaptureMode;
use crate::settings_window::{format_shortcut, reveal_in_folder, reveal_label, track_appearance};
use crate::{HomeRecent, HomeWindow};
use image::RgbaImage;
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

const DELAYS: [u32; 4] = [0, 3, 5, 10];
/// Thumbnails are stored at 2× the largest card size.
const THUMB_MAX: (u32, u32) = (384, 232);

struct Home {
    window: HomeWindow,
    recents: Rc<VecModel<HomeRecent>>,
    toast_timer: slint::Timer,
    clip_timer: slint::Timer,
    /// Refreshes "12 min ago" labels while the window stays open.
    time_timer: slint::Timer,
}

thread_local! {
    static HOME: RefCell<Option<Rc<Home>>> = const { RefCell::new(None) };
}

/// Bumped on every refresh so that older thumbnail workers stop early.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Shows the launcher; a second call brings the existing window to the front.
pub fn open(app: &Rc<App>) {
    let home = HOME.with(|h| h.borrow().clone()).unwrap_or_else(|| {
        let home = create(app);
        HOME.with(|h| *h.borrow_mut() = Some(home.clone()));
        home
    });
    home.window
        .set_shortcuts(ModelRc::from(shortcut_hints(app).as_slice()));
    refresh_recents(app, &home);
    home.window
        .set_has_last_area(app.settings.borrow().last_area.is_some());
    let _ = home.window.show();
    home.window.window().with_winit_window(|w| {
        w.set_minimized(false);
        w.focus_window();
    });
    #[cfg(target_os = "linux")]
    crate::wl_clipboard::attach(home.window.window());
    // A window of ours is in front: the desktop may now ask to confirm the shortcuts.
    crate::hotkeys::bind_now();
    watch_clipboard(&home);
    watch_times(&home);
}

/// Updates the relative times of the recent cards every minute while Home is visible.
fn watch_times(home: &Rc<Home>) {
    let weak = Rc::downgrade(home);
    home.time_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(60),
        move || {
            let Some(home) = weak.upgrade() else { return };
            if !home.window.window().is_visible() {
                home.time_timer.stop();
                return;
            }
            let now = SystemTime::now();
            for i in 0..home.recents.row_count() {
                let Some(mut row) = home.recents.row_data(i) else {
                    continue;
                };
                let time = modified_label(Path::new(row.path.as_str()), now);
                if row.time != time.as_str() {
                    row.time = time.into();
                    home.recents.set_row_data(i, row);
                }
            }
        },
    );
}

thread_local! {
    /// The clipboard image last shown on Home (opened by Edit / Ctrl+V without re-reading).
    static CLIP: RefCell<Option<image::RgbaImage>> = const { RefCell::new(None) };
    /// A clipboard read is running; another one is not started meanwhile.
    static CLIP_READING: Cell<bool> = const { Cell::new(false) };
    /// Hash of the image in `CLIP`, to skip re-thumbnailing an unchanged clipboard.
    static CLIP_HASH: Cell<Option<u64>> = const { Cell::new(None) };
}

/// Polling interval (in 500 ms ticks) where no clipboard change counter is available.
const CLIP_POLL_TICKS: u32 = 6;

/// Shows a card for an image on the clipboard while Home is open. The clipboard is read
/// off the UI thread, and only again when it changed (every platform reports changes:
/// NSPasteboard changeCount, GetClipboardSequenceNumber, Wayland offers, X11 XFixes) or,
/// without such a counter, when Home gains focus and every 3 s while it has focus.
fn watch_clipboard(home: &Rc<Home>) {
    check_clipboard(home);
    let weak = Rc::downgrade(home);
    let last = Cell::new(crate::clipboard::change_count());
    let ticks = Cell::new(0u32);
    home.clip_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(500),
        move || {
            let Some(home) = weak.upgrade() else { return };
            if !home.window.window().is_visible() {
                home.clip_timer.stop();
                return;
            }
            ticks.set(ticks.get() + 1);
            // The native window exists only after the first frame.
            #[cfg(target_os = "linux")]
            if snaptern_capture::is_wayland()
                && crate::clipboard::change_count().is_none()
                && ticks.get() < 20
            {
                crate::wl_clipboard::attach(home.window.window());
                if crate::clipboard::change_count().is_some() {
                    check_clipboard(&home);
                }
            }
            let count = crate::clipboard::change_count();
            let changed = match count {
                Some(_) => count != last.get(),
                None => ticks.get().is_multiple_of(CLIP_POLL_TICKS) && has_focus(&home),
            };
            if changed {
                last.set(count);
                check_clipboard(&home);
            }
        },
    );
}

fn has_focus(home: &Home) -> bool {
    home.window
        .window()
        .with_winit_window(|w| w.has_focus())
        .unwrap_or(true)
}

/// Reads the clipboard on a worker thread and updates the Home card. An image that is
/// already shown is not thumbnailed or redrawn again.
fn check_clipboard(home: &Home) {
    if CLIP_READING.with(|r| r.replace(true)) {
        return;
    }
    let weak = home.window.as_weak();
    let shown = CLIP_HASH
        .with(|h| h.get())
        .filter(|_| home.window.get_has_clip());
    std::thread::spawn(move || {
        enum Found {
            Nothing,
            Same,
            New(RgbaImage, RgbaImage, u64),
        }
        let found = match crate::clipboard::paste() {
            Some(crate::clipboard::Pasted::Image(img)) => {
                let hash = image_hash(&img);
                if crate::clipboard::is_own_image(hash) {
                    // Snaptern's own capture is already first in Recent.
                    Found::Nothing
                } else if shown == Some(hash) {
                    Found::Same
                } else {
                    let thumb = clip_thumbnail(&img);
                    Found::New(img, thumb, hash)
                }
            }
            _ => Found::Nothing,
        };
        let _ = slint::invoke_from_event_loop(move || {
            CLIP_READING.with(|r| r.set(false));
            let Some(w) = weak.upgrade() else { return };
            match found {
                Found::Same => {}
                Found::Nothing => {
                    w.set_has_clip(false);
                    CLIP.with(|c| *c.borrow_mut() = None);
                    CLIP_HASH.with(|h| h.set(None));
                }
                Found::New(img, thumb, hash) => {
                    w.set_clip_image(crate::imaging::to_slint(&thumb));
                    w.set_clip_detail(clip_detail(img.width(), img.height()).into());
                    log::info!(
                        "clipboard image {}x{} shown on Home",
                        img.width(),
                        img.height()
                    );
                    w.set_has_clip(true);
                    CLIP.with(|c| *c.borrow_mut() = Some(img));
                    CLIP_HASH.with(|h| h.set(Some(hash)));
                }
            }
        });
    });
}

fn image_hash(img: &RgbaImage) -> u64 {
    crate::clipboard::image_hash(img)
}

fn clip_thumbnail(img: &RgbaImage) -> RgbaImage {
    image::imageops::thumbnail(
        img,
        (img.width() * 160 / img.height().max(1)).clamp(1, 320),
        160.min(img.height()).max(1),
    )
}

fn clip_detail(width: u32, height: u32) -> String {
    format!(
        "{width} × {height} px · press {} or Edit to annotate it",
        if cfg!(target_os = "macos") {
            "⌘V"
        } else {
            "Ctrl+V"
        }
    )
}

/// The image shown on the Home clipboard card, taken (so it opens once).
pub fn take_clipboard_image() -> Option<image::RgbaImage> {
    CLIP.with(|c| c.borrow_mut().take())
}

/// Shows or hides the new-release banner on the launcher (if open).
pub fn refresh_update() {
    if let Some(home) = HOME.with(|h| h.borrow().clone()) {
        set_update(&home.window);
    }
}

/// Shows or hides the AI agents suggestion on the launcher (if open).
pub fn refresh_agents() {
    if let Some(home) = HOME.with(|h| h.borrow().clone()) {
        home.window
            .set_agents_suggestion(crate::agents::suggestion().into());
    }
}

fn set_update(window: &HomeWindow) {
    window.set_update(crate::update::view(true));
}

/// Reloads the recent list if the launcher is open (call after `App::add_recent`).
pub fn refresh(app: &Rc<App>) {
    if let Some(home) = HOME.with(|h| h.borrow().clone()) {
        refresh_recents(app, &home);
    }
}

fn shortcut_hints(app: &Rc<App>) -> Vec<SharedString> {
    let settings = app.settings.borrow();
    let keys = &settings.hotkeys;
    // The last tile also hints at pasting a clipboard image into the editor.
    let open = if cfg!(target_os = "macos") {
        "⌘O · ⌘V"
    } else {
        "Ctrl+O · Ctrl+V"
    };
    let scroll = if snaptern_capture::is_wayland() {
        "Not on Wayland"
    } else {
        "Long pages"
    };
    // Same order as the tiles in home.slint.
    [
        format_shortcut(&keys.capture_area),
        format_shortcut(&keys.capture_window),
        format_shortcut(&keys.capture_screen),
        scroll.to_string(),
        format_shortcut(&keys.record_screen),
        format_shortcut(&keys.ocr_area),
        format_shortcut(&keys.color_picker),
        open.to_string(),
    ]
    .into_iter()
    .map(SharedString::from)
    .collect()
}

fn new_window(app: &Rc<App>) -> Rc<Home> {
    let window = HomeWindow::new().expect("home window");
    crate::chrome::install(&window);
    track_appearance(app, &window);
    let recents = Rc::new(VecModel::<HomeRecent>::default());
    window.set_recents(ModelRc::from(recents.clone()));
    window.set_shortcuts(ModelRc::from(shortcut_hints(app).as_slice()));
    window.set_scroll_available(!snaptern_capture::is_wayland());
    window.set_reveal_label(reveal_label().into());
    // The same setting as Settings › Capture › Delay: one delay for every capture.
    let delay_index = {
        let delay = app.settings.borrow().delay_seconds;
        DELAYS.iter().position(|d| *d >= delay).unwrap_or(3) as i32
    };
    window.set_delay_index(delay_index);
    set_update(&window);
    window.set_agents_suggestion(crate::agents::suggestion().into());
    Rc::new(Home {
        window,
        recents,
        toast_timer: slint::Timer::default(),
        clip_timer: slint::Timer::default(),
        time_timer: slint::Timer::default(),
    })
}

fn create(app: &Rc<App>) -> Rc<Home> {
    let home = new_window(app);
    let window = &home.window;
    window.on_update_action(|id| crate::update::action(&id));
    window.on_agents_setup({
        let app = app.clone();
        move || crate::agents::accept_suggestion(&app)
    });
    window.on_agents_dismiss({
        let app = app.clone();
        move || crate::agents::dismiss_suggestion(&app)
    });

    window.on_capture({
        let app = app.clone();
        let weak = window.as_weak();
        move |id| {
            let Some(window) = weak.upgrade() else { return };
            let delay = DELAYS[(window.get_delay_index().clamp(0, 3)) as usize];
            let mode = match id.as_str() {
                "open" => return pick_file(&app),
                "paste" => {
                    if let Some(img) = take_clipboard_image() {
                        log::info!("editing the clipboard image shown on Home");
                        window.set_has_clip(false);
                        crate::editor::open_image(&app, img, 1.0);
                        let _ = window.hide();
                        release_later();
                    } else if crate::capture_flow::open_clipboard(&app) {
                        let _ = window.hide();
                        release_later();
                    }
                    return;
                }
                "record" => None,
                "area" => Some(CaptureMode::Area),
                "window" => Some(CaptureMode::Window),
                "screen" => Some(CaptureMode::Screen),
                "scroll" => Some(CaptureMode::Scrolling),
                "repeat" => Some(CaptureMode::RepeatArea),
                "ocr" => Some(CaptureMode::Ocr),
                "color" => Some(CaptureMode::ColorPicker),
                _ => return,
            };
            // Get the launcher off screen before the screen is frozen, and free it: the
            // app may now sit in the tray for hours.
            {
                let mut s = app.settings.borrow_mut();
                if s.delay_seconds != delay {
                    s.delay_seconds = delay;
                    drop(s);
                    app.save_settings();
                }
            }
            let _ = window.hide();
            release_later();
            let app = app.clone();
            slint::Timer::single_shot(Duration::from_millis(180), move || match mode {
                Some(mode) => crate::capture_flow::start(&app, mode, Some(delay)),
                None => crate::capture_flow::start_recording(&app, Some(delay)),
            });
        }
    });

    window.on_open_settings({
        let app = app.clone();
        move || crate::settings_window::open(&app)
    });

    window.on_open_recent({
        let app = app.clone();
        move |path| {
            let path = PathBuf::from(path.as_str());
            if !path.exists() {
                remove_recent(&app, &path);
                toast("The file no longer exists");
            } else if crate::notice::is_unsaved_capture(&path) {
                // Edit it as a fresh capture: saving goes to the screenshots folder.
                match crate::imaging::load(&path) {
                    Ok(img) => crate::editor::open_image(&app, img, 1.0),
                    Err(e) => {
                        log::warn!("opening {} failed: {e}", path.display());
                        toast("Couldn't open the capture");
                    }
                }
            } else {
                app.open_path(&path);
            }
        }
    });

    window.on_copy_recent(|path| copy_recent(PathBuf::from(path.as_str())));
    window.on_reveal_recent(|path| reveal_in_folder(Path::new(path.as_str())));
    window.on_share_recent({
        let app = app.clone();
        move |path| crate::nearby::share_files(&app, vec![PathBuf::from(path.as_str())])
    });
    window.on_save_recent({
        let app = app.clone();
        move |path| match crate::notice::save_cached(&app, Path::new(path.as_str())) {
            Ok(saved) => toast(&format!(
                "Saved {}",
                saved.file_name().unwrap_or_default().to_string_lossy()
            )),
            Err(e) => crate::toast::show_error(&crate::capture_flow::save_failed(&app, &e)),
        }
    });
    window.on_remove_recent({
        let app = app.clone();
        move |path| remove_recent(&app, Path::new(path.as_str()))
    });
    window.on_quit({
        let app = app.clone();
        move || app.quit()
    });

    window.on_reopen_last({
        let app = app.clone();
        move || {
            if !crate::editor::reopen_last(&app) {
                toast("The last screenshot is no longer available");
            }
        }
    });

    window.on_close_requested({
        let weak = window.as_weak();
        let app = app.clone();
        move || {
            if let Some(window) = weak.upgrade() {
                let _ = window.hide();
            }
            explain_background(&app);
            release_later();
        }
    });
    window.window().on_close_requested({
        let app = app.clone();
        move || {
            explain_background(&app);
            release_later();
            slint::CloseRequestResponse::HideWindow
        }
    });

    // Files dropped from the file manager open in the matching editor.
    window.window().on_winit_window_event({
        let app = app.clone();
        let weak = window.as_weak();
        move |_, event| {
            match event {
                winit::event::WindowEvent::Focused(false) => log::debug!("home window unfocused"),
                winit::event::WindowEvent::KeyboardInput { event, .. } => {
                    log::debug!("home key {:?}", event.logical_key);
                }
                winit::event::WindowEvent::Focused(true) => {
                    log::debug!("home window focused");
                    // In front: now the desktop may ask to confirm the shortcuts.
                    crate::hotkeys::bind_now();
                    // Without a change counter (X11), something may have been copied
                    // while Home was in the background.
                    if crate::clipboard::change_count().is_none()
                        && let Some(home) = HOME.with(|h| h.borrow().clone())
                    {
                        check_clipboard(&home);
                    }
                }
                winit::event::WindowEvent::HoveredFile(_) => {
                    if let Some(window) = weak.upgrade() {
                        window.set_drop_hover(true);
                    }
                }
                winit::event::WindowEvent::HoveredFileCancelled => {
                    if let Some(window) = weak.upgrade() {
                        window.set_drop_hover(false);
                    }
                }
                winit::event::WindowEvent::DroppedFile(path) => {
                    if let Some(window) = weak.upgrade() {
                        window.set_drop_hover(false);
                    }
                    app.open_path(path);
                }
                _ => {}
            }
            EventResult::Propagate
        }
    });

    home
}

/// Without a tray icon (GNOME without the AppIndicator extension) closing Home leaves no
/// visible trace of Snaptern: say once where it went and how to quit.
fn explain_background(app: &Rc<App>) {
    if crate::tray::is_available() || app.settings.borrow().background_hint_shown {
        return;
    }
    app.settings.borrow_mut().background_hint_shown = true;
    app.save_settings();
    crate::toast::show_info(&format!(
        "Snaptern keeps running for its shortcuts. Open it again from the app menu, or quit with {}+Q.",
        if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        }
    ));
}

/// Frees the window (and its thumbnails) once the current event has been handled, unless
/// it was shown again in the meantime.
fn release_later() {
    slint::Timer::single_shot(Duration::ZERO, || {
        let hidden = HOME.with(|h| {
            h.borrow()
                .as_ref()
                .is_some_and(|home| !home.window.window().is_visible())
        });
        if hidden {
            GENERATION.fetch_add(1, Ordering::Relaxed);
            HOME.with(|h| h.borrow_mut().take());
            CLIP.with(|c| c.borrow_mut().take());
            CLIP_HASH.with(|h| h.set(None));
        }
    });
}

pub(crate) fn pick_file(app: &Rc<App>) {
    let app = app.clone();
    let mut extensions = snaptern_media::image_codec::OPEN_EXTENSIONS.to_vec();
    extensions.extend(["snaptern", "mp4", "mov", "webm", "mkv", "m4v"]);
    let dialog = rfd::AsyncFileDialog::new()
        .set_title("Open")
        .add_filter("Images, projects and videos", &extensions)
        .add_filter("All files", &["*"])
        .set_directory(app.settings.borrow().save_dir.clone());
    let _ = slint::spawn_local(async move {
        if let Some(file) = dialog.pick_file().await {
            app.open_path(file.path());
        }
    });
}

fn is_video(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(ext.as_str(), "mp4" | "mov" | "webm" | "mkv" | "m4v")
}

fn modified_time(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn modified_label(path: &Path, now: SystemTime) -> String {
    modified_time(path)
        .map(|m| relative_time(m, now))
        .unwrap_or_default()
}

fn row_for(
    path: &Path,
    now: SystemTime,
    settings: &snaptern_core::settings::Settings,
) -> HomeRecent {
    let unsaved = crate::notice::is_unsaved_capture(path);
    let name = if unsaved {
        // The cache file is named by a timestamp; show the name saving will give it.
        let taken = modified_time(path)
            .map(chrono::DateTime::<chrono::Local>::from)
            .unwrap_or_else(chrono::Local::now);
        crate::capture_flow::save_path(
            settings,
            "Screenshot",
            settings.image_format.extension(),
            (0, 0),
            taken,
        )
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Screenshot".into())
    } else {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    HomeRecent {
        path: path.to_string_lossy().as_ref().into(),
        name: name.into(),
        time: modified_label(path, now).into(),
        thumb: slint::Image::default(),
        loaded: false,
        video: is_video(path),
        unsaved,
    }
}

/// Saved recent files and unsaved captures of the last day, newest first.
fn merge_recents(saved: Vec<PathBuf>, unsaved: Vec<PathBuf>) -> Vec<PathBuf> {
    if unsaved.is_empty() {
        return saved;
    }
    let mut all: Vec<(Option<SystemTime>, PathBuf)> = unsaved
        .into_iter()
        .chain(saved)
        .map(|p| (modified_time(&p), p))
        .collect();
    // Stable: equal or unknown times keep the saved list's order.
    all.sort_by_key(|a| std::cmp::Reverse(a.0));
    all.into_iter().map(|(_, p)| p).take(36).collect()
}

fn refresh_recents(app: &Rc<App>, home: &Rc<Home>) {
    let paths = merge_recents(
        app.recent.borrow().clone(),
        crate::notice::unsaved_captures(),
    );
    let now = SystemTime::now();
    let settings = app.settings.borrow().clone();
    // Keep thumbnails that are already on screen to avoid flicker.
    let old: Vec<HomeRecent> = home.recents.iter().collect();
    let rows: Vec<HomeRecent> = paths
        .iter()
        .map(|path| {
            let mut row = row_for(path, now, &settings);
            if let Some(prev) = old.iter().find(|o| o.path == row.path && o.loaded) {
                row.thumb = prev.thumb.clone();
                row.loaded = true;
            }
            row
        })
        .collect();
    home.recents.set_vec(rows);
    home.window
        .set_has_last(crate::editor::last_project_path().exists());
    load_thumbnails(paths);
}

fn load_thumbnails(paths: Vec<PathBuf>) {
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    if paths.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let dir = thumbs_dir();
        let mut keep = Vec::with_capacity(paths.len());
        for path in &paths {
            if GENERATION.load(Ordering::Relaxed) != generation {
                return;
            }
            let cache = dir.join(cache_name(path));
            keep.push(cache.clone());
            let Some(thumb) = cached_thumbnail(path, &cache) else {
                continue;
            };
            let key: SharedString = path.to_string_lossy().as_ref().into();
            let _ = slint::invoke_from_event_loop(move || {
                if GENERATION.load(Ordering::Relaxed) != generation {
                    return;
                }
                let Some(home) = HOME.with(|h| h.borrow().clone()) else {
                    return;
                };
                if let Some(i) = home.recents.iter().position(|r| r.path == key) {
                    let mut row = home.recents.row_data(i).unwrap();
                    row.thumb = crate::imaging::to_slint(&thumb);
                    row.loaded = true;
                    home.recents.set_row_data(i, row);
                }
            });
        }
        prune_thumbnails(&dir, &keep);
    });
}

fn thumbs_dir() -> PathBuf {
    snaptern_core::settings::data_dir().join("thumbs")
}

/// Stable cache file name from the path, size and modification time (FNV-1a).
fn cache_name(path: &Path) -> String {
    let meta = std::fs::metadata(path).ok();
    let modified = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let len = meta.map(|m| m.len()).unwrap_or(0);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    feed(path.to_string_lossy().as_bytes());
    feed(&modified.to_le_bytes());
    feed(&len.to_le_bytes());
    // Bumped when thumbnails change (v2: EXIF orientation applied).
    feed(b"v2");
    format!("{hash:016x}.png")
}

fn cached_thumbnail(path: &Path, cache: &Path) -> Option<RgbaImage> {
    if let Ok(img) = image::open(cache) {
        return Some(img.into_rgba8());
    }
    let thumb = make_thumbnail(&load_preview(path, THUMB_MAX.0 * 2).ok()?);
    if let Some(dir) = cache.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = thumb.save(cache);
    Some(thumb)
}

/// Removes cached thumbnails of files that left the recent list.
fn prune_thumbnails(dir: &Path, keep: &[PathBuf]) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !keep.contains(&path) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Full image of a recent file: an image, a flattened `.snaptern` project or the first
/// frame of a video (at most `video_width` wide).
fn load_preview(path: &Path, video_width: u32) -> anyhow::Result<RgbaImage> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "snaptern" {
        let doc = snaptern_core::project::load_project(path)?;
        Ok(snaptern_render::export(&doc))
    } else if is_video(path) {
        Ok(snaptern_media::extract_frame(path, 0.0, video_width)?)
    } else {
        crate::imaging::load(path)
    }
}

/// Small preview with rounded corners. Very tall or very wide images (scrolling captures,
/// thin strips) are cropped to a reasonable shape first; nothing is scaled up.
fn make_thumbnail(img: &RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let crop_h = h.min(((w as f32) * 1.3) as u32).max(1);
    let crop_w = w.min(crop_h * 4).max(1);
    let view = image::imageops::crop_imm(img, (w - crop_w) / 2, 0, crop_w, crop_h);
    let scale = (THUMB_MAX.0 as f32 / crop_w as f32)
        .min(THUMB_MAX.1 as f32 / crop_h as f32)
        .min(1.0);
    let mut out = if scale < 1.0 {
        image::imageops::thumbnail(
            &*view,
            ((crop_w as f32 * scale).round() as u32).max(1),
            ((crop_h as f32 * scale).round() as u32).max(1),
        )
    } else {
        view.to_image()
    };
    let radius = 7.0f32.min(out.width().min(out.height()) as f32 / 4.0);
    round_corners(&mut out, radius);
    out
}

/// Fades out the corners (anti-aliased), so thumbnails look rounded with every renderer.
pub(crate) fn round_corners(img: &mut RgbaImage, radius: f32) {
    let (w, h) = img.dimensions();
    let r = radius.ceil() as u32;
    if radius <= 0.5 || w < 2 * r || h < 2 * r {
        return;
    }
    for y in 0..r {
        for x in 0..r {
            let dx = radius - (x as f32 + 0.5);
            let dy = radius - (y as f32 + 0.5);
            let coverage = (radius - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
            if coverage >= 1.0 {
                continue;
            }
            for (px, py) in [
                (x, y),
                (w - 1 - x, y),
                (x, h - 1 - y),
                (w - 1 - x, h - 1 - y),
            ] {
                let p = img.get_pixel_mut(px, py);
                p.0[3] = (f32::from(p.0[3]) * coverage) as u8;
            }
        }
    }
}

/// "Just now", "12 min ago", "Today, 14:05", "Yesterday, 09:12", "21 Nov", "21 Nov 2025".
fn relative_time(modified: SystemTime, now: SystemTime) -> String {
    use chrono::{DateTime, Datelike, Local};
    let age = now.duration_since(modified).unwrap_or_default().as_secs();
    if age < 60 {
        return "Just now".into();
    }
    if age < 3600 {
        return format!("{} min ago", age / 60);
    }
    let then: DateTime<Local> = modified.into();
    let today: DateTime<Local> = now.into();
    let days = (today.date_naive() - then.date_naive()).num_days();
    match days {
        0 => format!("Today, {}", then.format("%H:%M")),
        1 => format!("Yesterday, {}", then.format("%H:%M")),
        _ if then.year() == today.year() => then.format("%-d %b").to_string(),
        _ => then.format("%-d %b %Y").to_string(),
    }
}

fn toast(text: &str) {
    let Some(home) = HOME.with(|h| h.borrow().clone()) else {
        return;
    };
    home.window.set_toast_text(text.into());
    home.window.set_toast_shown(true);
    let weak = home.window.as_weak();
    home.toast_timer.start(
        slint::TimerMode::SingleShot,
        Duration::from_millis(1800),
        move || {
            if let Some(window) = weak.upgrade() {
                window.set_toast_shown(false);
            }
        },
    );
}

fn copy_recent(path: PathBuf) {
    if is_video(&path) {
        match crate::clipboard::copy_text(&path.to_string_lossy()) {
            Ok(()) => toast("Path copied"),
            Err(e) => {
                log::warn!("copying path failed: {e}");
                toast("Couldn't copy");
            }
        }
        return;
    }
    // Decode off the UI thread; the clipboard itself is used on the UI thread.
    std::thread::spawn(move || {
        let image = load_preview(&path, u32::MAX);
        let _ = slint::invoke_from_event_loop(move || {
            match image.and_then(|img| crate::clipboard::copy_image(&img)) {
                Ok(()) => toast("Copied to clipboard"),
                Err(e) => {
                    log::warn!("copying {} failed: {e}", path.display());
                    toast("Couldn't copy");
                }
            }
        });
    });
}

fn remove_recent(app: &Rc<App>, path: &Path) {
    if crate::notice::is_unsaved_capture(path) {
        crate::notice::forget_capture(path);
    }
    app.remove_recent(path);
    let _ = std::fs::remove_file(thumbs_dir().join(cache_name(path)));
    if let Some(home) = HOME.with(|h| h.borrow().clone()) {
        let key = path.to_string_lossy();
        if let Some(i) = home.recents.iter().position(|r| r.path == key.as_ref()) {
            home.recents.remove(i);
        }
    }
}

/// Demo states for `--screenshots` (see shots.rs).
pub fn shots(app: &std::rc::Rc<crate::app::App>, shot: crate::shots::Shot) {
    let home = new_window(app);
    // (name, time, size, is video, wallpaper channel order)
    type Demo = (&'static str, &'static str, (u32, u32), bool, [usize; 3]);
    // The first card and the recording are unsaved captures from the cache.
    let demo: [Demo; 6] = [
        (
            "Screenshot 09.41.12",
            "Just now",
            (1440, 900),
            false,
            [0, 1, 2],
        ),
        (
            "Onboarding flow.snaptern",
            "12 min ago",
            (1200, 900),
            false,
            [1, 2, 0],
        ),
        (
            "Recording 2026-11-27 at 09.12.40.mp4",
            "Today, 09:12",
            (1280, 720),
            true,
            [2, 0, 1],
        ),
        (
            "Pricing page (scrolling).png",
            "Yesterday, 17:30",
            (900, 1400),
            false,
            [0, 2, 1],
        ),
        (
            "Bug report – toolbar.png",
            "24 Nov",
            (1100, 520),
            false,
            [2, 1, 0],
        ),
        (
            "Snaptern 2026-11-21 at 14.05.09.png",
            "21 Nov",
            (1440, 900),
            false,
            [1, 0, 2],
        ),
    ];
    let rows: Vec<HomeRecent> = demo
        .iter()
        .enumerate()
        .map(|(i, (name, time, (w, h), video, channels))| {
            let mut img = crate::shots::demo_image(*w, *h);
            for p in img.pixels_mut() {
                // Vary the wallpaper hue between demo files; grays stay untouched.
                p.0 = [p.0[channels[0]], p.0[channels[1]], p.0[channels[2]], 255];
            }
            HomeRecent {
                path: (*name).into(),
                name: (*name).into(),
                time: (*time).into(),
                thumb: crate::imaging::to_slint(&make_thumbnail(&img)),
                loaded: true,
                video: *video,
                unsaved: i == 0 || *video,
            }
        })
        .collect();
    home.recents.set_vec(rows);
    home.window.set_has_last(true);
    home.window.set_update(Default::default());
    home.window.set_has_last_area(true);
    shot("home", home.window.window(), 720, 520);
    for (name, state) in crate::update::demo_states(true) {
        home.window.set_update(state);
        shot(&format!("home-{name}"), home.window.window(), 720, 520);
    }
    home.window.set_update(Default::default());
    home.window
        .set_agents_suggestion("Use Snaptern from Claude Code and Codex".into());
    shot("home-agents", home.window.window(), 720, 520);
    home.window.set_agents_suggestion("".into());
    let clip = crate::shots::demo_image(1440, 900);
    home.window
        .set_clip_image(crate::imaging::to_slint(&clip_thumbnail(&clip)));
    home.window
        .set_clip_detail(clip_detail(clip.width(), clip.height()).into());
    home.window.set_has_clip(true);
    shot("home-clipboard", home.window.window(), 720, 520);
    home.window.set_has_clip(false);
    home.recents.set_vec(Vec::new());
    home.window.set_has_last(false);
    shot("home-empty", home.window.window(), 720, 520);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_times() {
        let now = SystemTime::now();
        let ago = |secs: u64| relative_time(now - Duration::from_secs(secs), now);
        assert_eq!(ago(5), "Just now");
        assert_eq!(ago(12 * 60), "12 min ago");
        assert!(ago(400 * 24 * 3600).len() >= 10);
    }

    #[test]
    fn unsaved_captures_merge_into_recents_by_time() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, age: u64| {
            let p = dir.path().join(name);
            std::fs::write(&p, b"x").unwrap();
            std::fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(SystemTime::now() - Duration::from_secs(age))
                .unwrap();
            p
        };
        let saved_new = file("a.png", 10);
        let saved_old = file("b.png", 500);
        let unsaved = file("c.png", 100);
        assert_eq!(
            merge_recents(
                vec![saved_new.clone(), saved_old.clone()],
                vec![unsaved.clone()]
            ),
            vec![saved_new.clone(), unsaved, saved_old.clone()]
        );
        assert_eq!(
            merge_recents(vec![saved_new.clone(), saved_old.clone()], Vec::new()),
            vec![saved_new, saved_old]
        );
    }

    #[test]
    fn thumbnails_fit_and_keep_small_images() {
        let big = make_thumbnail(&RgbaImage::new(3000, 2000));
        assert!(big.width() <= THUMB_MAX.0 && big.height() <= THUMB_MAX.1);
        let tall = make_thumbnail(&RgbaImage::new(800, 9000));
        assert!(tall.height() <= THUMB_MAX.1 && tall.width() > 100);
        let small = make_thumbnail(&RgbaImage::new(120, 40));
        assert_eq!(small.dimensions(), (120, 40));
    }

    #[test]
    fn rounded_corners_are_transparent() {
        let mut img = RgbaImage::from_pixel(64, 64, image::Rgba([10, 20, 30, 255]));
        round_corners(&mut img, 8.0);
        assert_eq!(img.get_pixel(0, 0).0[3], 0);
        assert_eq!(img.get_pixel(63, 63).0[3], 0);
        assert_eq!(img.get_pixel(32, 32).0[3], 255);
        assert_eq!(img.get_pixel(32, 0).0[3], 255);
    }
}
