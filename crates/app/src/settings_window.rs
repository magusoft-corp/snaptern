//! Settings window. Owner: home-settings-video agent.
use crate::app::App;
use crate::shortcut_conflicts::Conflict;
use crate::window_flags::{Flags, with_flags};
use crate::{FileNameSegment, LicenseRow, OcrLanguage, SearchResult, SettingsWindow, ShortcutRow};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use snaptern_core::cursor::RecordCursor;
use snaptern_core::settings::{
    AfterCapture, Hotkeys, ImageFormat, Settings, Theme as AppTheme, data_dir,
};
use snaptern_core::template::{self, TemplateContext};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

const REPOSITORY_URL: &str = "https://github.com/magusoft-corp/snaptern";
const DELAYS: [u32; 4] = [0, 3, 5, 10];

/// (settings id, title, model file stem) of the OCR language packs.
const OCR_LANGUAGES: [(&str, &str, &str, &str); 4] = [
    (
        "en",
        "English",
        "Small and fast model for English",
        "english",
    ),
    (
        "latin",
        "Latin / European",
        "Western and Central European languages",
        "latin",
    ),
    (
        "zh",
        "Chinese & Japanese",
        "Simplified and Traditional Chinese, Japanese",
        "chinese",
    ),
    ("ko", "Korean", "Hangul", "korean"),
];

const SHORTCUT_TITLES: [&str; 7] = [
    "Capture area",
    "Capture full screen",
    "Capture window",
    "Capture last area again",
    "Record screen",
    "Copy text from screen",
    "Pick a color",
];

/// Row labels on the Shortcuts page, where the group title already says "Capture".
const SHORTCUT_LABELS: [&str; 7] = [
    "Area",
    "Full screen",
    "Window",
    "Last area again",
    "Record screen",
    "Copy text from screen",
    "Pick a color",
];

/// Sidebar pages, in the order of `sections` in settings.slint.
const PAGES: [&str; 9] = [
    "General",
    "Capture",
    "Recording",
    "Saving",
    "Shortcuts",
    "Text & Models",
    "AI Agents",
    "Sharing",
    "Voice",
];

/// What the sidebar search finds: (label, page, row key, other words people search for).
/// The key matches a row's `key` in settings.slint, which highlights that row.
const SEARCH_INDEX: &[(&str, usize, &str, &str)] = &[
    (
        "Default action",
        0,
        "after-capture",
        "after capture notification editor pin",
    ),
    ("Copy automatically", 0, "auto-copy", "clipboard"),
    ("Save automatically", 0, "auto-save", "disk"),
    ("Appearance", 0, "appearance", "dark light theme mode"),
    ("Open at login", 0, "launch-at-login", "startup start login"),
    (
        "Check for updates automatically",
        0,
        "check-updates",
        "update version",
    ),
    (
        "Download updates automatically",
        0,
        "download-updates",
        "update",
    ),
    ("Default delay", 1, "delay", "timer seconds"),
    ("Include the mouse pointer", 1, "show-cursor", "cursor"),
    ("Window shadow", 1, "window-shadow", ""),
    (
        "Adjust the area before capturing",
        1,
        "confirm-area",
        "confirm region",
    ),
    ("Remember the last area", 1, "remember-area", "region"),
    ("Show sizes in", 1, "pixel-mode", "points pixels retina"),
    (
        "Close the editor after copying",
        1,
        "close-editor-after-copy",
        "",
    ),
    ("Default backdrop", 1, "default-backdrop", "background"),
    ("Frame rate", 2, "record-fps", "fps video"),
    ("Mouse pointer in recordings", 2, "record-cursor", "cursor"),
    ("Show mouse clicks", 2, "record-show-clicks", "highlight"),
    ("Record camera", 2, "record-camera", "webcam"),
    (
        "Record keyboard shortcuts",
        2,
        "record-keystrokes",
        "keystrokes keys",
    ),
    ("Default look", 2, "default-look", "style video"),
    ("Microphone", 2, "record-microphone", "audio voice"),
    ("System audio", 2, "record-system-audio", "sound"),
    ("Screenshots folder", 3, "save-dir", "directory location"),
    (
        "Recordings folder",
        3,
        "video-dir",
        "directory location video",
    ),
    ("File name", 3, "", "template date time counter"),
    ("Image format", 3, "image-format", "png jpeg webp avif jxl"),
    ("Image quality", 3, "format-quality", "compression"),
    ("Restore default shortcuts", 4, "", "keyboard reset"),
    ("Join lines when copying text", 5, "ocr-join-lines", "ocr"),
    ("Background removal", 5, "background-model", "model"),
    ("Models folder", 5, "models-dir", "ocr"),
    ("Set up AI agents", 6, "", "mcp claude codex cursor"),
    (
        "Visible to nearby devices",
        7,
        "receive-mode",
        "airdrop quick share receive",
    ),
    ("Device name", 7, "share-device-name", ""),
    ("Save received files to", 7, "receive-dir", "folder"),
    ("Open received images and videos", 7, "open-received", ""),
    ("Receive with a QR code", 7, "receive-qr", "phone"),
    ("AirDrop", 7, "airdrop", ""),
    (
        "ElevenLabs API key",
        8,
        "voice-key",
        "voice elevenlabs token narration replace keychain",
    ),
];

/// The macOS titlebar is transparent so the sidebar runs under the traffic lights.
const WINDOW_FLAGS: Flags = Flags {
    inactive: false,
    hidden_from_capture: false,
    tool_window: false,
    transparent_titlebar: true,
    draws_own_shadow: false,
};

const LICENSES: [(&str, &str); 21] = [
    ("Slint", "GPL-3.0"),
    ("FFmpeg", "LGPL-2.1 / GPL"),
    ("ONNX Runtime", "MIT"),
    ("PaddleOCR PP-OCRv5 models", "Apache-2.0"),
    ("U²-Net", "Apache-2.0"),
    ("Inter typeface", "OFL-1.1"),
    ("Lucide icons", "ISC"),
    ("vello_cpu, kurbo, parley", "Apache-2.0 / MIT"),
    ("image", "MIT / Apache-2.0"),
    ("ort", "MIT / Apache-2.0"),
    ("winit", "Apache-2.0"),
    ("rqrr", "MIT / Apache-2.0, ISC"),
    ("arboard, global-hotkey, tray-icon", "MIT / Apache-2.0"),
    ("rfd, open, auto-launch, zip", "MIT"),
    ("chrono, serde", "MIT / Apache-2.0"),
    ("interprocess", "0BSD / Apache-2.0"),
    (
        "NearDrop, rquickshare (Quick Share protocol)",
        "Unlicense, GPL-3.0",
    ),
    ("mdns-sd, if-addrs, aes", "MIT / Apache-2.0"),
    ("libjxl, jpegxl-rs (macOS)", "BSD-3-Clause, GPL-3.0"),
    ("toml_edit", "MIT / Apache-2.0"),
    (
        "ureq, rustls, ring, webpki-roots",
        "MIT / Apache-2.0, ISC, CDLA-Permissive-2.0",
    ),
];

struct SettingsUi {
    window: SettingsWindow,
    shortcuts: Rc<VecModel<ShortcutRow>>,
    /// Who else uses each shortcut (Settings › Shortcuts order).
    conflicts: RefCell<Vec<Option<Conflict>>>,
    languages: Rc<VecModel<OcrLanguage>>,
    /// Index of the shortcut being recorded.
    recording: Cell<Option<usize>>,
    modifiers: Cell<Mods>,
    save_timer: slint::Timer,
}

thread_local! {
    static SETTINGS: RefCell<Option<Rc<SettingsUi>>> = const { RefCell::new(None) };
}

/// Shows the settings window; a second call brings the existing window to the front.
pub fn open(app: &Rc<App>) {
    let ui = SETTINGS.with(|s| s.borrow().clone()).unwrap_or_else(|| {
        let ui = new_window(app, true);
        connect(app, &ui);
        SETTINGS.with(|s| *s.borrow_mut() = Some(ui.clone()));
        ui
    });
    let _ = with_flags(WINDOW_FLAGS, || ui.window.show());
    ui.window.window().with_winit_window(|w| {
        w.set_minimized(false);
        w.focus_window();
    });
    refresh_shortcut_status();
    crate::hotkeys::bind_now();
    crate::shortcut_conflicts::check(app);
    crate::agents::refresh_settings(&ui.window);
    crate::voice_key::refresh_settings(&ui.window);
}

/// Shows the settings window on `page` (an index into `PAGES`).
pub fn open_page(app: &Rc<App>, page: usize) {
    open(app);
    if let Some(ui) = SETTINGS.with(|s| s.borrow().clone()) {
        ui.window.set_section(page.min(PAGES.len() - 1) as i32);
    }
}

/// The Voice page (the ElevenLabs key).
pub const VOICE_PAGE: usize = 8;

/// Shows the result of an update check under the version in Settings › General (if open).
pub fn set_update_status(text: &str) {
    if let Some(ui) = SETTINGS.with(|s| s.borrow().clone()) {
        ui.window.set_update_status(text.into());
        ui.window.set_update(crate::update::view(false));
    }
}

/// Shows the offer, download progress or install state in Settings › General (if open).
pub fn refresh_update() {
    if let Some(ui) = SETTINGS.with(|s| s.borrow().clone()) {
        ui.window.set_update(crate::update::view(false));
    }
}

/// Updates the Wayland global-shortcut status line in Settings (if open).
pub fn refresh_shortcut_status() {
    if let Some(ui) = SETTINGS.with(|s| s.borrow().clone()) {
        show_status(&ui);
    }
}

fn show_status(ui: &SettingsUi) {
    let Some((state, text)) = crate::hotkeys::wayland_status() else {
        return;
    };
    let conflicts = ui.conflicts.borrow();
    let taken: Vec<(usize, &Conflict)> = conflicts
        .iter()
        .enumerate()
        .filter_map(|(i, c)| Some((i, c.as_ref()?)))
        .collect();
    let text = match taken.as_slice() {
        _ if state != crate::hotkeys::WaylandState::Active => text.to_string(),
        [] => text.to_string(),
        [(i, c)] => format!(
            "{} is used by {}, so Snaptern won't receive it. The other shortcuts work in every app.",
            SHORTCUT_TITLES[*i], c.owner
        ),
        _ => format!(
            "{} shortcuts are used elsewhere on your desktop, so Snaptern won't receive them. The others work in every app.",
            taken.len()
        ),
    };
    ui.window.set_wayland_state(state as i32);
    ui.window.set_wayland_status(text.into());
    ui.window.set_shortcut_conflict(!taken.is_empty());
}

/// Shows who else uses each shortcut (from [`crate::shortcut_conflicts::check`]).
pub fn show_conflicts(conflicts: &[Option<Conflict>]) {
    if let Some(ui) = SETTINGS.with(|s| s.borrow().clone()) {
        set_conflicts(&ui, conflicts.to_vec());
    }
}

fn set_conflicts(ui: &SettingsUi, conflicts: Vec<Option<Conflict>>) {
    *ui.conflicts.borrow_mut() = conflicts;
    let conflicts = ui.conflicts.borrow();
    for i in 0..ui.shortcuts.row_count() {
        if let Some(mut row) = ui.shortcuts.row_data(i) {
            let conflict = conflicts.get(i).and_then(Option::as_ref);
            row.warning = conflict.map(Conflict::message).unwrap_or_default().into();
            row.can_free = conflict.is_some_and(|c| c.fix.is_some());
            ui.shortcuts.set_row_data(i, row);
        }
    }
    drop(conflicts);
    show_status(ui);
}

fn is_gnome() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .contains("gnome")
}

/// Opens the desktop's keyboard-shortcut settings (GNOME, KDE, or the generic settings).
fn open_system_shortcuts() {
    let candidates: &[&[&str]] = &[
        &["gnome-control-center", "keyboard"],
        &["systemsettings", "kcm_keys"],
        &["systemsettings5", "kcm_keys"],
        &["xfce4-keyboard-settings"],
    ];
    for cmd in candidates {
        if std::process::Command::new(cmd[0])
            .args(&cmd[1..])
            .spawn()
            .is_ok()
        {
            return;
        }
    }
    crate::toast::show_error("Couldn't open the system keyboard settings");
}

/// "Alt+Shift+4" → GNOME's "<Alt><Shift>4".
fn gnome_binding(accelerator: &str) -> Option<String> {
    let mut out = String::new();
    let parts: Vec<&str> = accelerator.split('+').map(str::trim).collect();
    let (key, mods) = parts.split_last()?;
    for m in mods {
        out.push_str(match m.to_ascii_lowercase().as_str() {
            "cmdorctrl" | "commandorcontrol" | "ctrl" | "control" => "<Control>",
            "alt" | "option" => "<Alt>",
            "shift" => "<Shift>",
            "super" | "meta" | "cmd" | "command" | "win" => "<Super>",
            _ => return None,
        });
    }
    let key = match key.to_ascii_lowercase().as_str() {
        "printscreen" => "Print".to_string(),
        k if k.len() == 1 => k.to_string(),
        k if k.starts_with("digit") => k.trim_start_matches("digit").to_string(),
        k if k.starts_with("key") && k.len() == 4 => k[3..].to_string(),
        _ => key.to_string(),
    };
    out.push_str(&key);
    Some(out)
}

/// GNOME fallback when the desktop doesn't offer global shortcuts to apps: adds each
/// Snaptern shortcut as a custom keyboard shortcut running `snaptern <command>`.
fn add_gnome_custom_shortcuts(app: &Rc<App>) -> anyhow::Result<usize> {
    let exe = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
        .ok_or_else(|| anyhow::anyhow!("unknown executable"))?;
    let hk = app.settings.borrow().hotkeys.clone();
    let rows = [
        ("area", &hk.capture_area, "Snaptern: capture an area"),
        ("screen", &hk.capture_screen, "Snaptern: capture the screen"),
        ("window", &hk.capture_window, "Snaptern: capture a window"),
        ("repeat", &hk.repeat_area, "Snaptern: capture the last area"),
        ("record", &hk.record_screen, "Snaptern: record the screen"),
        ("ocr", &hk.ocr_area, "Snaptern: copy text"),
        ("color", &hk.color_picker, "Snaptern: pick a color"),
    ];
    const SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
    const BASE: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings";
    let gsettings = |args: &[&str]| -> anyhow::Result<String> {
        let out = std::process::Command::new("gsettings")
            .args(args)
            .output()?;
        anyhow::ensure!(
            out.status.success(),
            "gsettings {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let current = gsettings(&["get", SCHEMA, "custom-keybindings"])?;
    let mut paths: Vec<String> = current
        .trim_start_matches("@as")
        .trim()
        .trim_matches(|c| c == '[' || c == ']')
        .split(',')
        .map(|p| p.trim().trim_matches('\'').to_string())
        .filter(|p| !p.is_empty())
        .collect();
    let mut added = 0;
    for (command, accel, name) in rows {
        let Some(binding) = gnome_binding(accel) else {
            continue;
        };
        let path = format!("{BASE}/snaptern-{command}/");
        let target = format!("{SCHEMA}.custom-keybinding:{path}");
        let line = format!("{} {command}", shell_quote(&exe.display().to_string()));
        gsettings(&["set", &target, "name", name])?;
        gsettings(&["set", &target, "command", &line])?;
        gsettings(&["set", &target, "binding", &binding])?;
        if !paths.contains(&path) {
            paths.push(path);
        }
        added += 1;
    }
    let list = format!(
        "[{}]",
        paths
            .iter()
            .map(|p| format!("'{p}'"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    gsettings(&["set", SCHEMA, "custom-keybindings", &list])?;
    Ok(added)
}

fn shell_quote(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn new_window(app: &Rc<App>, live: bool) -> Rc<SettingsUi> {
    let window = with_flags(WINDOW_FLAGS, SettingsWindow::new).expect("settings window");
    crate::chrome::install(&window);
    track_appearance(app, &window);
    let w = &window;
    w.on_folder_name(|path| folder_name(&path).into());
    w.on_search({
        let weak = w.as_weak();
        move |text| {
            if let Some(w) = weak.upgrade() {
                let found = search(&text, &w.get_shortcuts(), &w.get_ocr_languages());
                w.set_search_results(ModelRc::from(found.as_slice()));
            }
        }
    });
    let ui = Rc::new(SettingsUi {
        window,
        shortcuts: Rc::new(VecModel::default()),
        conflicts: RefCell::new(Vec::new()),
        languages: Rc::new(VecModel::default()),
        recording: Cell::new(None),
        modifiers: Cell::new(Mods::default()),
        save_timer: slint::Timer::default(),
    });
    populate(app, &ui, live);
    crate::nearby::populate_settings(app, &ui.window);
    ui
}

/// Runs `f` with the Settings window if it is open (lets other modules refresh their pane).
pub fn with_window(f: impl FnOnce(&SettingsWindow)) {
    if let Some(ui) = SETTINGS.with(|s| s.borrow().clone()) {
        f(&ui.window);
    }
}

/// Copies the settings into the window. `live` also asks the OS for the login-item state.
fn populate(app: &Rc<App>, ui: &SettingsUi, live: bool) {
    let w = &ui.window;
    let s = app.settings.borrow();

    w.set_appearance(match s.theme {
        AppTheme::System => 0,
        AppTheme::Light => 1,
        AppTheme::Dark => 2,
    });
    let at_login = if live {
        auto_launch()
            .and_then(|a| a.is_enabled().ok())
            .unwrap_or(s.launch_at_login)
    } else {
        s.launch_at_login
    };
    w.set_launch_at_login(at_login);
    w.set_check_updates(s.updates.enabled);
    w.set_download_updates(s.updates.auto_download);
    w.set_update_status(crate::update::status_text(s.updates.last_check).into());
    if live {
        w.set_update(crate::update::view(false));
    }
    w.set_after_capture(match s.after_capture {
        AfterCapture::Notify => 0,
        AfterCapture::OpenEditor => 1,
        AfterCapture::QuickMarkup => 2,
        AfterCapture::CopyOnly => 3,
        AfterCapture::SaveOnly => 4,
    });
    w.set_auto_copy(s.auto_copy);
    w.set_auto_save(s.auto_save);
    w.set_close_editor_after_copy(s.close_editor_after_copy);
    w.set_save_dir(display_path(&s.save_dir).into());
    w.set_video_dir(display_path(&s.video_dir).into());
    w.set_reveal_label(reveal_label().into());
    w.set_filename_template(s.filename_template.as_str().into());
    show_file_name(w, &s);
    // Date, time and counter have their own Insert buttons.
    let tokens: Vec<SharedString> = template::TOKENS
        .iter()
        .filter(|t| !matches!(**t, "{date}" | "{time}" | "{counter}"))
        .map(|t| (*t).into())
        .collect();
    w.set_template_tokens(ModelRc::from(tokens.as_slice()));
    let labels: Vec<SharedString> = ImageFormat::ALL.iter().map(|f| f.label().into()).collect();
    w.set_image_formats(ModelRc::from(labels.as_slice()));
    show_image_format(w, &s);

    w.set_delay_index(
        DELAYS
            .iter()
            .position(|d| *d >= s.delay_seconds)
            .unwrap_or(3) as i32,
    );
    w.set_show_cursor(s.show_cursor);
    w.set_cursor_supported(!snaptern_capture::is_wayland());
    w.set_macos(cfg!(target_os = "macos"));
    w.set_window_shadow(s.window_shadow);
    w.set_remember_area(s.remember_last_area);
    w.set_confirm_area(s.confirm_area);
    w.set_pixel_mode(i32::from(s.use_physical_pixels));

    ui.shortcuts.set_vec(shortcut_rows(&s.hotkeys));
    w.set_shortcuts(ModelRc::from(ui.shortcuts.clone()));
    w.set_wayland(snaptern_capture::is_wayland());
    w.set_gnome(is_gnome());
    if let Some((state, text)) = crate::hotkeys::wayland_status() {
        w.set_wayland_state(state as i32);
        w.set_wayland_status(text.into());
    }
    let commands: Vec<SharedString> = [
        "snaptern area",
        "snaptern screen",
        "snaptern window",
        "snaptern repeat",
        "snaptern record",
        "snaptern ocr",
        "snaptern color",
    ]
    .iter()
    .map(|c| (*c).into())
    .collect();
    w.set_wayland_commands(ModelRc::from(commands.as_slice()));

    w.set_record_fps_index(i32::from(s.record_fps >= 60));
    w.set_record_microphone(s.record_microphone);
    let system_audio = system_audio_support();
    w.set_system_audio_supported(system_audio.is_ok());
    w.set_system_audio_note(system_audio.err().unwrap_or_default().into());
    w.set_record_system_audio(s.record_system_audio && system_audio.is_ok());
    w.set_record_show_clicks(s.record_show_clicks);
    w.set_record_camera(s.record_camera);
    w.set_capture_backdrop_set(s.capture_backdrop.is_some());
    w.set_video_style_set(s.video_style.is_some());
    w.set_record_keystrokes(s.record_keystrokes);
    w.set_keystrokes_supported(snaptern_capture::keystrokes_supported());
    w.set_camera_supported(snaptern_capture::camera_supported());
    w.set_record_cursor_index(record_cursor_index(s.record_cursor));
    w.set_clicks_supported(snaptern_capture::cursor_tracking_supported());

    ui.languages.set_vec(language_rows(&s.ocr_languages));
    w.set_ocr_languages(ModelRc::from(ui.languages.clone()));
    w.set_ocr_join_lines(s.ocr_join_lines);
    w.set_models_dir(display_path(&models_dir()).into());
    w.set_ocr_ready(snaptern_ml::ocr_available());
    w.set_background_model_installed(snaptern_ml::background_removal_available());
    w.set_background_model_name(background_model_name().into());

    w.set_version(env!("CARGO_PKG_VERSION").into());
    let licenses: Vec<LicenseRow> = LICENSES
        .iter()
        .map(|(name, license)| LicenseRow {
            name: (*name).into(),
            license: (*license).into(),
        })
        .collect();
    w.set_licenses(ModelRc::from(licenses.as_slice()));
}

fn connect(app: &Rc<App>, ui: &Rc<SettingsUi>) {
    let w = &ui.window;
    crate::agents::connect_settings(app, w);
    crate::nearby::connect_settings(app, w);
    crate::voice_key::connect_settings(w);

    w.on_set_bool({
        let app = app.clone();
        let weak = Rc::downgrade(ui);
        move |key, value| {
            let Some(ui) = weak.upgrade() else { return };
            {
                let mut s = app.settings.borrow_mut();
                match key.as_str() {
                    "launch-at-login" => s.launch_at_login = value,
                    "check-updates" => s.updates.enabled = value,
                    "download-updates" => s.updates.auto_download = value,
                    "auto-copy" => s.auto_copy = value,
                    "auto-save" => s.auto_save = value,
                    "close-editor-after-copy" => s.close_editor_after_copy = value,
                    "show-cursor" => s.show_cursor = value,
                    "window-shadow" => s.window_shadow = value,
                    "remember-area" => s.remember_last_area = value,
                    "confirm-area" => s.confirm_area = value,
                    "record-microphone" => s.record_microphone = value,
                    "record-system-audio" => s.record_system_audio = value,
                    "record-show-clicks" => s.record_show_clicks = value,
                    "record-camera" => s.record_camera = value,
                    "record-keystrokes" => s.record_keystrokes = value,
                    "ocr-join-lines" => s.ocr_join_lines = value,
                    "open-received" => s.sharing.open_received = value,
                    "agent-capture" => s.agents.capture = value,
                    "agent-redact-passwords" => s.agents.redact_passwords = value,
                    "agent-audit-log" => s.agents.audit_log = value,
                    other => log::warn!("unknown setting {other}"),
                }
            }
            if key == "check-updates" {
                crate::update::set_enabled(value);
            }
            if key == "download-updates" {
                crate::update::set_auto_download(value);
            }
            if key == "launch-at-login" && !set_launch_at_login(value) {
                // The OS refused: show the real state again.
                app.settings.borrow_mut().launch_at_login = !value;
                ui.window.set_launch_at_login(!value);
            }
            app.save_settings();
        }
    });

    w.on_set_int({
        let app = app.clone();
        let weak = Rc::downgrade(ui);
        move |key, value| {
            let Some(ui) = weak.upgrade() else { return };
            let mut later = false;
            {
                let mut s = app.settings.borrow_mut();
                match key.as_str() {
                    "appearance" => {
                        s.theme = match value {
                            1 => AppTheme::Light,
                            2 => AppTheme::Dark,
                            _ => AppTheme::System,
                        }
                    }
                    "after-capture" => {
                        s.after_capture = match value {
                            1 => AfterCapture::OpenEditor,
                            2 => AfterCapture::QuickMarkup,
                            3 => AfterCapture::CopyOnly,
                            4 => AfterCapture::SaveOnly,
                            _ => AfterCapture::Notify,
                        }
                    }
                    "image-format" => {
                        s.image_format = usize::try_from(value)
                            .ok()
                            .and_then(|i| ImageFormat::ALL.get(i).copied())
                            .unwrap_or_default();
                    }
                    "format-quality" => {
                        let format = s.image_format;
                        s.set_quality_for(format, value.clamp(1, 100) as u8);
                        later = true;
                    }
                    "delay-index" => s.delay_seconds = DELAYS[value.clamp(0, 3) as usize],
                    "pixel-mode" => s.use_physical_pixels = value == 1,
                    "record-fps-index" => s.record_fps = if value == 1 { 60 } else { 30 },
                    "record-cursor-index" => s.record_cursor = record_cursor_from_index(value),
                    "receive-mode" => {
                        s.sharing.receive = match value {
                            1 => snaptern_core::sharing::ReceiveMode::TenMinutes,
                            2 => snaptern_core::sharing::ReceiveMode::Always,
                            _ => snaptern_core::sharing::ReceiveMode::Off,
                        }
                    }
                    other => log::warn!("unknown setting {other}"),
                }
            }
            match key.as_str() {
                "appearance" => apply_appearance(app.settings.borrow().theme),
                "image-format" => {
                    let s = app.settings.borrow();
                    show_file_name(&ui.window, &s);
                    show_image_format(&ui.window, &s);
                }
                "receive-mode" => crate::nearby::settings_changed(&app, "receive-mode"),
                _ => {}
            }
            if later {
                save_soon(&app, &ui);
            } else {
                app.save_settings();
            }
        }
    });

    w.on_set_text({
        let app = app.clone();
        let weak = Rc::downgrade(ui);
        move |key, value| {
            let Some(ui) = weak.upgrade() else { return };
            if key == "filename-template" {
                app.settings.borrow_mut().filename_template = value.to_string();
                show_file_name(&ui.window, &app.settings.borrow());
                save_soon(&app, &ui);
            } else if key == "share-device-name" {
                app.settings.borrow_mut().sharing.device_name = value.trim().to_string();
                save_soon(&app, &ui);
                crate::nearby::settings_changed(&app, "share-device-name");
            }
        }
    });

    w.on_insert_token({
        let app = app.clone();
        let weak = Rc::downgrade(ui);
        move |token, cursor| {
            let Some(ui) = weak.upgrade() else {
                return cursor;
            };
            let current = ui.window.get_filename_template().to_string();
            let (text, caret) = insert_at(&current, cursor.max(0) as usize, &token);
            ui.window.set_filename_template(text.as_str().into());
            app.settings.borrow_mut().filename_template = text;
            show_file_name(&ui.window, &app.settings.borrow());
            save_soon(&app, &ui);
            caret as i32
        }
    });

    w.on_choose_save_dir({
        let app = app.clone();
        let weak = Rc::downgrade(ui);
        move |kind| {
            let app = app.clone();
            let weak = weak.clone();
            let videos = kind == 1;
            let current = {
                let s = app.settings.borrow();
                if videos {
                    s.video_dir.clone()
                } else {
                    s.save_dir.clone()
                }
            };
            let dialog = rfd::AsyncFileDialog::new()
                .set_title(if videos {
                    "Choose the recordings folder"
                } else {
                    "Choose the screenshots folder"
                })
                .set_directory(existing_ancestor(&current));
            let _ = slint::spawn_local(async move {
                let Some(folder) = dialog.pick_folder().await else {
                    return;
                };
                let path = folder.path().to_path_buf();
                {
                    let mut s = app.settings.borrow_mut();
                    if videos {
                        s.video_dir = path.clone();
                    } else {
                        s.save_dir = path.clone();
                    }
                }
                app.save_settings();
                if let Some(ui) = weak.upgrade() {
                    let shown = display_path(&path).into();
                    if videos {
                        ui.window.set_video_dir(shown);
                    } else {
                        ui.window.set_save_dir(shown);
                    }
                }
            });
        }
    });

    w.on_reveal_save_dir({
        let app = app.clone();
        move |kind| {
            let dir = {
                let s = app.settings.borrow();
                if kind == 1 {
                    s.video_dir.clone()
                } else {
                    s.save_dir.clone()
                }
            };
            let _ = std::fs::create_dir_all(&dir);
            reveal_in_folder(&dir);
        }
    });

    w.on_clear_default_look({
        let app = app.clone();
        let weak = w.as_weak();
        move |kind| {
            {
                let mut s = app.settings.borrow_mut();
                if kind == 0 {
                    s.capture_backdrop = None;
                } else {
                    s.video_style = None;
                }
            }
            app.save_settings();
            if let Some(w) = weak.upgrade() {
                w.set_capture_backdrop_set(app.settings.borrow().capture_backdrop.is_some());
                w.set_video_style_set(app.settings.borrow().video_style.is_some());
            }
        }
    });
    w.on_record_shortcut({
        let weak = Rc::downgrade(ui);
        move |index| {
            let Some(ui) = weak.upgrade() else { return };
            let index = index.max(0) as usize;
            // Clicking the field that is recording cancels it.
            let next = (ui.recording.get() != Some(index)).then_some(index);
            set_recording(&ui, next);
            ui.window.set_shortcut_error_index(-1);
        }
    });

    w.on_free_shortcut({
        let app = app.clone();
        let weak = Rc::downgrade(ui);
        move |index| {
            let Some(ui) = weak.upgrade() else { return };
            let conflict = ui
                .conflicts
                .borrow()
                .get(index.max(0) as usize)
                .cloned()
                .flatten();
            let Some((owner, Some(fix))) = conflict.map(|c| (c.owner, c.fix)) else {
                return;
            };
            let accels = crate::hotkeys::accelerators(&app.settings.borrow().hotkeys);
            match crate::shortcut_conflicts::free(&fix, &accels) {
                // Checking again binds the freed shortcut right away.
                Ok(()) => {
                    crate::shortcut_conflicts::check(&app);
                    crate::toast::show(&format!("Removed the shortcut from {owner}"));
                }
                Err(e) => crate::toast::show_error(&format!("Couldn't free the shortcut: {e}")),
            }
        }
    });
    w.on_wayland_setup(|| {
        crate::hotkeys::set_up();
        refresh_shortcut_status();
    });
    w.on_open_system_shortcuts(open_system_shortcuts);
    w.on_add_custom_shortcuts({
        let app = app.clone();
        move || match add_gnome_custom_shortcuts(&app) {
            Ok(n) => {
                crate::toast::show(&format!("Added {n} shortcuts to GNOME's keyboard settings"))
            }
            Err(e) => crate::toast::show_error(&format!("Couldn't add the shortcuts: {e}")),
        }
    });

    w.on_restore_default_shortcuts({
        let app = app.clone();
        let weak = Rc::downgrade(ui);
        move || {
            let Some(ui) = weak.upgrade() else { return };
            app.settings.borrow_mut().hotkeys = Hotkeys::default();
            app.save_settings();
            crate::hotkeys::reload(&app);
            set_recording(&ui, None);
            ui.window.set_shortcut_error_index(-1);
            ui.shortcuts
                .set_vec(shortcut_rows(&app.settings.borrow().hotkeys));
            crate::shortcut_conflicts::check(&app);
        }
    });

    w.on_toggle_language({
        let app = app.clone();
        let weak = Rc::downgrade(ui);
        move |id, enabled| {
            let Some(ui) = weak.upgrade() else { return };
            {
                let rows = language_rows(&app.settings.borrow().ocr_languages);
                let installed = |l: &str| rows.iter().any(|r| r.id == l && r.installed);
                let mut s = app.settings.borrow_mut();
                s.ocr_languages =
                    toggled_languages(&s.ocr_languages, id.as_str(), enabled, installed);
            }
            app.save_settings();
            ui.languages
                .set_vec(language_rows(&app.settings.borrow().ocr_languages));
        }
    });

    w.on_open_models_dir(|| {
        let dir = models_dir();
        let _ = std::fs::create_dir_all(&dir);
        let _ = open::that_detached(dir);
    });

    w.on_check_updates_now(|| crate::update::check(true));
    w.on_update_action(|id| crate::update::action(&id));

    w.on_open_link(|id| match id.as_str() {
        "licenses" => open_license_texts(),
        "elevenlabs-keys" => open_url("https://elevenlabs.io/app/settings/api-keys"),
        "elevenlabs-terms" => open_url("https://elevenlabs.io/privacy-policy"),
        _ => open_url(REPOSITORY_URL),
    });

    w.on_start_window_drag({
        let weak = w.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                w.window().with_winit_window(|w| {
                    let _ = w.drag_window();
                });
            }
        }
    });

    w.on_quit({
        let app = app.clone();
        move || {
            close(&app);
            app.quit();
        }
    });

    w.on_close_requested({
        let app = app.clone();
        let weak = w.as_weak();
        move || {
            if let Some(window) = weak.upgrade() {
                let _ = window.hide();
            }
            close(&app);
        }
    });
    w.window().on_close_requested({
        let app = app.clone();
        move || {
            close(&app);
            slint::CloseRequestResponse::HideWindow
        }
    });

    // Shortcuts are recorded from physical keys, so they don't depend on the keyboard
    // layout or on what Shift does to a key.
    w.window().on_winit_window_event({
        let app = app.clone();
        let weak = Rc::downgrade(ui);
        move |_, event| {
            use winit::event::{ElementState, WindowEvent};
            let Some(ui) = weak.upgrade() else {
                return EventResult::Propagate;
            };
            match event {
                WindowEvent::ModifiersChanged(modifiers) => {
                    let state = modifiers.state();
                    let mods = Mods {
                        ctrl: state.control_key(),
                        alt: state.alt_key(),
                        shift: state.shift_key(),
                        logo: state.super_key(),
                    };
                    ui.modifiers.set(mods);
                    if ui.recording.get().is_some() {
                        let held = held_keys(mods, cfg!(target_os = "macos"));
                        ui.window.set_held_keys(ModelRc::from(held.as_slice()));
                    }
                }
                WindowEvent::Focused(false) => set_recording(&ui, None),
                WindowEvent::KeyboardInput { event: key, .. } if ui.recording.get().is_some() => {
                    if key.state == ElementState::Pressed
                        && !key.repeat
                        && let winit::keyboard::PhysicalKey::Code(code) = key.physical_key
                    {
                        key_recorded(&app, &ui, &format!("{code:?}"));
                    }
                    return EventResult::PreventDefault;
                }
                _ => {}
            }
            EventResult::Propagate
        }
    });
}

fn close(app: &Rc<App>) {
    // A row still recording gives the shortcuts back.
    crate::hotkeys::intercept(None);
    // Flush a pending debounced save, then free the window after this event.
    app.save_settings();
    slint::Timer::single_shot(Duration::ZERO, || {
        let hidden = SETTINGS.with(|s| {
            s.borrow()
                .as_ref()
                .is_some_and(|ui| !ui.window.window().is_visible())
        });
        if hidden {
            SETTINGS.with(|s| s.borrow_mut().take());
        }
    });
}

/// Saves shortly after the last change (for sliders and text typed key by key).
fn save_soon(app: &Rc<App>, ui: &SettingsUi) {
    let app = app.clone();
    ui.save_timer.start(
        slint::TimerMode::SingleShot,
        Duration::from_millis(250),
        move || app.save_settings(),
    );
}

fn set_recording(ui: &SettingsUi, index: Option<usize>) {
    ui.recording.set(index);
    ui.window
        .set_recording_index(index.map_or(-1, |i| i as i32));
    ui.window.set_held_keys(ModelRc::default());
    crate::hotkeys::intercept(
        index.map(|_| Rc::new(own_shortcut_pressed) as crate::hotkeys::Interceptor),
    );
}

/// Action ids of the shortcut rows, in `SHORTCUT_TITLES` order.
const SHORTCUT_ACTIONS: [&str; 7] = [
    "capture-area",
    "capture-screen",
    "capture-window",
    "repeat-area",
    "record-screen",
    "ocr-area",
    "color-picker",
];

/// One of Snaptern's own shortcuts was pressed while a row records: say which row has it
/// (pressing a row's own shortcut just keeps it).
fn own_shortcut_pressed(action: &str) {
    let Some(ui) = SETTINGS.with(|s| s.borrow().clone()) else {
        return;
    };
    let Some(index) = ui.recording.get() else {
        return;
    };
    match SHORTCUT_ACTIONS.iter().position(|a| *a == action) {
        Some(other) if other == index => set_recording(&ui, None),
        Some(other) => {
            ui.window.set_shortcut_error(
                format!("Already used by “{}”.", SHORTCUT_TITLES[other]).into(),
            );
            ui.window.set_shortcut_error_index(index as i32);
        }
        None => {}
    }
}

fn key_recorded(app: &Rc<App>, ui: &SettingsUi, code: &str) {
    let Some(index) = ui.recording.get() else {
        return;
    };
    let mods = ui.modifiers.get();
    if is_modifier_code(code) {
        return;
    }
    if !mods.any() {
        match code {
            "Escape" => return set_recording(ui, None),
            "Backspace" | "Delete" => return store_shortcut(app, ui, index, String::new()),
            _ => {}
        }
    }
    let result = accelerator(mods, code, cfg!(target_os = "macos")).and_then(|accelerator| {
        let hotkeys = app.settings.borrow().hotkeys.clone();
        match (0..SHORTCUT_TITLES.len())
            .find(|i| *i != index && hotkey(&hotkeys, *i).eq_ignore_ascii_case(&accelerator))
        {
            Some(other) => Err(format!("Already used by “{}”.", SHORTCUT_TITLES[other])),
            None => match crate::shortcut_conflicts::find(std::slice::from_ref(&accelerator))
                .pop()
                .flatten()
            {
                Some(c) => Err(format!(
                    "Used by {}, so Snaptern wouldn't receive it.",
                    c.owner
                )),
                None => Ok(accelerator),
            },
        }
    });
    match result {
        Ok(accelerator) => store_shortcut(app, ui, index, accelerator),
        Err(message) => {
            ui.window.set_shortcut_error(message.into());
            ui.window.set_shortcut_error_index(index as i32);
        }
    }
}

fn store_shortcut(app: &Rc<App>, ui: &SettingsUi, index: usize, accelerator: String) {
    if index >= SHORTCUT_TITLES.len() {
        return;
    }
    *hotkey_mut(&mut app.settings.borrow_mut().hotkeys, index) = accelerator;
    app.save_settings();
    crate::hotkeys::reload(app);
    set_recording(ui, None);
    ui.window.set_shortcut_error_index(-1);
    ui.shortcuts
        .set_vec(shortcut_rows(&app.settings.borrow().hotkeys));
    crate::shortcut_conflicts::check(app);
}

fn hotkey(h: &Hotkeys, index: usize) -> &str {
    match index {
        0 => &h.capture_area,
        1 => &h.capture_screen,
        2 => &h.capture_window,
        3 => &h.repeat_area,
        4 => &h.record_screen,
        5 => &h.ocr_area,
        _ => &h.color_picker,
    }
}

fn hotkey_mut(h: &mut Hotkeys, index: usize) -> &mut String {
    match index {
        0 => &mut h.capture_area,
        1 => &mut h.capture_screen,
        2 => &mut h.capture_window,
        3 => &mut h.repeat_area,
        4 => &mut h.record_screen,
        5 => &mut h.ocr_area,
        _ => &mut h.color_picker,
    }
}

fn shortcut_rows(hotkeys: &Hotkeys) -> Vec<ShortcutRow> {
    SHORTCUT_LABELS
        .iter()
        .enumerate()
        .map(|(i, title)| {
            let keys: Vec<SharedString> = shortcut_keys(hotkey(hotkeys, i))
                .into_iter()
                .map(SharedString::from)
                .collect();
            ShortcutRow {
                id: i.to_string().into(),
                title: (*title).into(),
                keys: ModelRc::from(keys.as_slice()),
                warning: SharedString::default(),
                can_free: false,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Mods {
    ctrl: bool,
    alt: bool,
    shift: bool,
    /// ⌘ on macOS, the Windows / Super key elsewhere.
    logo: bool,
}

impl Mods {
    fn any(self) -> bool {
        self.ctrl || self.alt || self.shift || self.logo
    }
}

fn is_modifier_code(code: &str) -> bool {
    matches!(
        code,
        "ControlLeft"
            | "ControlRight"
            | "ShiftLeft"
            | "ShiftRight"
            | "AltLeft"
            | "AltRight"
            | "SuperLeft"
            | "SuperRight"
            | "Meta"
            | "Hyper"
            | "Fn"
            | "FnLock"
            | "CapsLock"
            | "NumLock"
            | "ScrollLock"
    )
}

/// Builds an accelerator such as `CmdOrCtrl+Shift+4` from the held modifiers and a W3C
/// key code name (`Digit4`, `KeyC`, `F5`, `ArrowUp`…). Global shortcuts need Ctrl, Alt or
/// the logo key so they can't swallow ordinary typing; function keys work on their own.
fn accelerator(mods: Mods, code: &str, mac: bool) -> Result<String, String> {
    let standalone = code == "PrintScreen"
        || code
            .strip_prefix('F')
            .is_some_and(|n| n.parse::<u8>().is_ok());
    if !(mods.ctrl || mods.alt || mods.logo || standalone) {
        return Err(if mac {
            "Include ⌘, ⌃ or ⌥ in the shortcut.".into()
        } else {
            "Include Ctrl, Alt or Super in the shortcut.".into()
        });
    }
    let key = code
        .strip_prefix("Key")
        .or_else(|| code.strip_prefix("Digit"))
        .filter(|rest| rest.len() == 1)
        .unwrap_or(code);
    let (primary, secondary) = if mac {
        (mods.logo, mods.ctrl)
    } else {
        (mods.ctrl, mods.logo)
    };
    // Ctrl+W, ⌘C…: every app uses these; a global shortcut would take them away.
    if primary && !secondary && !mods.alt && !mods.shift && key.chars().count() == 1 {
        let name = if mac { "⌘" } else { "Ctrl+" };
        return Err(format!(
            "{name}{} is used by other apps. Add {} to it.",
            key.to_uppercase(),
            if mac { "⇧ or ⌥" } else { "Shift or Alt" }
        ));
    }
    let mut parts = modifier_names(mods, mac);
    parts.push(key);
    Ok(parts.join("+"))
}

/// Accelerator names of the held modifiers, in the order accelerators list them.
fn modifier_names(mods: Mods, mac: bool) -> Vec<&'static str> {
    let (primary, secondary) = if mac {
        (mods.logo, mods.ctrl)
    } else {
        (mods.ctrl, mods.logo)
    };
    [
        (primary, "CmdOrCtrl"),
        (mac && secondary, "Ctrl"),
        (mods.alt, "Alt"),
        (mods.shift, "Shift"),
        (!mac && secondary, "Super"),
    ]
    .into_iter()
    .filter_map(|(held, name)| held.then_some(name))
    .collect()
}

/// Inserts `token` at byte offset `cursor` (clamped to a character boundary); returns the
/// new text and the caret position after the token.
fn insert_at(text: &str, cursor: usize, token: &str) -> (String, usize) {
    let mut at = cursor.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let mut out = String::with_capacity(text.len() + token.len());
    out.push_str(&text[..at]);
    out.push_str(token);
    out.push_str(&text[at..]);
    (out, at + token.len())
}

/// The default image format, its one-line hint and its quality.
fn show_image_format(w: &SettingsWindow, s: &Settings) {
    let format = s.image_format;
    let index = ImageFormat::ALL
        .iter()
        .position(|f| *f == format)
        .unwrap_or(0);
    w.set_image_format(index as i32);
    let hint =
        if crate::image_save::is_quick(format) || snaptern_media::image_codec::can_encode(format) {
            format.hint().to_string()
        } else {
            format!(
                "This installation can't save {} files: its FFmpeg lacks the encoder.",
                format.label()
            )
        };
    w.set_image_format_hint(hint.into());
    w.set_format_has_quality(format.has_quality());
    w.set_format_lossless_at_max(format == ImageFormat::Jxl);
    w.set_format_quality(f32::from(s.quality_for(format)));
}

/// The next screenshot and recording file names, split so the UI can tint the token parts.
fn show_file_name(w: &SettingsWindow, s: &Settings) {
    let now = chrono::Local::now();
    let context = |kind| TemplateContext {
        now,
        counter: s.counter + 1,
        kind,
        width: 1920,
        height: 1080,
    };
    let screenshot = name_segments(
        &s.filename_template,
        &context("Screenshot"),
        s.image_format.extension(),
    );
    let recording = name_segments(&s.filename_template, &context("Recording"), "mp4");
    let preview: String = screenshot.iter().map(|(text, _)| text.as_str()).collect();
    w.set_filename_preview(preview.into());
    let model = |parts: Vec<(String, bool)>| {
        let rows: Vec<FileNameSegment> = parts
            .into_iter()
            .map(|(text, token)| FileNameSegment {
                text: text.into(),
                token,
            })
            .collect();
        ModelRc::from(rows.as_slice())
    };
    w.set_screenshot_name_segments(model(screenshot));
    w.set_recording_name_segments(model(recording));
}

/// The rendered file name as (text, is a token) parts, ending with the extension.
fn name_segments(template_text: &str, ctx: &TemplateContext, ext: &str) -> Vec<(String, bool)> {
    let mut parts: Vec<(String, bool)> = Vec::new();
    let mut rest = template_text;
    while !rest.is_empty() {
        if let Some(token) = template::TOKENS.iter().find(|t| rest.starts_with(**t)) {
            parts.push((template::render(token, ctx), true));
            rest = &rest[token.len()..];
        } else {
            let c = rest.chars().next().unwrap_or_default();
            match parts.last_mut() {
                Some((text, false)) => text.push(c),
                _ => parts.push((c.to_string(), false)),
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    let name = template::render(template_text, ctx);
    // Sanitizing can trim or replace characters across parts; then show the name unsplit.
    if parts
        .iter()
        .map(|(text, _)| text.as_str())
        .collect::<String>()
        != name
    {
        parts = vec![(name, false)];
    }
    parts.push((format!(".{ext}"), false));
    parts
}

/// The folder's own name for the folder pop-up, "Home" for the home folder itself.
fn folder_name(path: &str) -> String {
    if path == "~" {
        return "Home".into();
    }
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
        .to_string()
}

/// Settings whose label or keywords contain `text`, ignoring case. Shortcut and OCR
/// language rows come from the window's own lists.
fn search(
    text: &str,
    shortcuts: &ModelRc<ShortcutRow>,
    languages: &ModelRc<OcrLanguage>,
) -> Vec<SearchResult> {
    let query = text.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let result = |label: &str, page: usize, key: String| SearchResult {
        label: label.into(),
        page: page as i32,
        page_title: PAGES[page].into(),
        key: key.into(),
    };
    let matches = |words: &[&str]| words.iter().any(|w| w.to_lowercase().contains(&query));
    let mut found: Vec<SearchResult> = SEARCH_INDEX
        .iter()
        .filter(|(label, _, _, keywords)| matches(&[label, keywords]))
        .map(|(label, page, key, _)| result(label, *page, (*key).to_string()))
        .collect();
    found.extend(
        shortcuts
            .iter()
            .filter(|row| matches(&[&row.title, "shortcut keyboard"]))
            .map(|row| result(&row.title, 4, format!("shortcut-{}", row.id))),
    );
    found.extend(
        languages
            .iter()
            .filter(|lang| matches(&[&lang.title, "text recognition ocr language"]))
            .map(|lang| result(&lang.title, 5, format!("ocr-{}", lang.id))),
    );
    found
}

/// Keycaps for the modifiers held while a shortcut field records, in accelerator order.
fn held_keys(mods: Mods, mac: bool) -> Vec<SharedString> {
    key_labels(&modifier_names(mods, mac).join("+"), mac)
        .into_iter()
        .map(SharedString::from)
        .collect()
}

/// Path for display: the home folder is shortened to `~`.
pub(crate) fn display_path(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".into()
        } else {
            format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display())
        };
    }
    path.display().to_string()
}

pub(crate) fn existing_ancestor(path: &Path) -> PathBuf {
    path.ancestors()
        .find(|p| p.is_dir())
        .unwrap_or(Path::new("."))
        .to_path_buf()
}

fn models_dir() -> PathBuf {
    data_dir().join("models")
}

fn model_installed(file: &str) -> bool {
    snaptern_ml::model_dirs()
        .iter()
        .any(|dir| dir.join(file).is_file())
}

/// Languages enabled after switching `id` on or off. At least one language stays on, and
/// at least one installed language stays on when any is installed, so OCR keeps working.
fn toggled_languages(
    current: &[String],
    id: &str,
    on: bool,
    installed: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut next: Vec<String> = current.iter().filter(|l| *l != id).cloned().collect();
    if on {
        next.push(id.to_string());
    }
    let works = |list: &[String]| list.iter().any(|l| installed(l));
    let any_installed = works(current) || installed(id);
    if next.is_empty() || (any_installed && !works(&next)) {
        return current.to_vec();
    }
    next
}

fn language_rows(enabled: &[String]) -> Vec<OcrLanguage> {
    let detector = model_installed("det.onnx");
    OCR_LANGUAGES
        .iter()
        .map(|(id, title, detail, model)| OcrLanguage {
            id: (*id).into(),
            title: (*title).into(),
            detail: (*detail).into(),
            enabled: enabled.iter().any(|l| l == id),
            installed: detector
                && model_installed(&format!("{model}.onnx"))
                && model_installed(&format!("{model}.txt")),
        })
        .collect()
}

fn background_model_name() -> &'static str {
    if model_installed("birefnet-lite.onnx") {
        "BiRefNet Lite, high quality"
    } else if model_installed("u2netp.onnx") {
        "U²-Netp, small and fast"
    } else {
        "Add u2netp.onnx or birefnet-lite.onnx to the models folder."
    }
}

/// Whether the recorder can capture what the computer plays, or why not.
pub(crate) fn system_audio_support() -> Result<(), &'static str> {
    if snaptern_capture::system_audio_supported() {
        Ok(())
    } else {
        Err("System audio recording is unavailable on this platform.")
    }
}

fn auto_launch() -> Option<auto_launch::AutoLaunch> {
    // Inside an AppImage the executable path is a temporary mount; use the image itself.
    let exe = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())?;
    auto_launch::AutoLaunchBuilder::new()
        .set_app_name("Snaptern")
        .set_app_path(exe.to_str()?)
        .set_args(&["--background"])
        // Per user (HKCU Run key), even when running as an administrator.
        .set_windows_enable_mode(auto_launch::WindowsEnableMode::CurrentUser)
        .build()
        .ok()
}

/// Registers or removes the login item; `false` when the OS refused. Development builds
/// never register themselves.
pub(crate) fn set_launch_at_login(enabled: bool) -> bool {
    if cfg!(debug_assertions) {
        log::info!("debug build: not changing the login item (launch at login = {enabled})");
        return true;
    }
    let Some(auto) = auto_launch() else {
        return false;
    };
    let result = if enabled {
        auto.enable()
    } else {
        auto.disable()
    };
    match &result {
        Ok(()) => log::info!(
            "login item {}",
            if enabled { "registered" } else { "removed" }
        ),
        Err(e) => log::warn!("changing the login item failed: {e}"),
    }
    result.is_ok() || auto.is_enabled().is_ok_and(|on| on == enabled)
}

fn open_url(url: &str) {
    if let Err(e) = open::that_detached(url) {
        log::warn!("opening {url} failed: {e}");
    }
}

/// Opens the bundled license texts, or the repository when running from a source build.
fn open_license_texts() {
    let bundled = std::env::current_exe().ok().and_then(|exe| {
        let dir = exe.parent()?.to_path_buf();
        [
            dir.join("THIRD_PARTY_LICENSES"),
            dir.join("../Resources/THIRD_PARTY_LICENSES"),
            dir.join("../share/doc/snaptern/THIRD_PARTY_LICENSES"),
            dir.join("../lib/snaptern/THIRD_PARTY_LICENSES"),
        ]
        .into_iter()
        .find(|p| p.is_file())
    });
    match bundled {
        Some(file) => {
            // The bundled file has no extension; a .txt copy opens in any text viewer.
            let copy = std::env::temp_dir().join("Snaptern third-party licenses.txt");
            let target = if std::fs::copy(&file, &copy).is_ok() {
                copy
            } else {
                file
            };
            let _ = open::that_detached(target);
        }
        None => open_url(REPOSITORY_URL),
    }
}

// ---------------------------------------------------------------------------------------
// Helpers shared by every window (appearance, platform integration, shortcut labels).
// ---------------------------------------------------------------------------------------

type AppearanceSetter = Box<dyn Fn(i32) -> bool>;

thread_local! {
    static APPEARANCE: RefCell<Vec<AppearanceSetter>> = const { RefCell::new(Vec::new()) };
}

fn appearance_mode(theme: AppTheme) -> i32 {
    match theme {
        AppTheme::System => 0,
        AppTheme::Light => 1,
        AppTheme::Dark => 2,
    }
}

/// Call once for every new window: applies the appearance from settings and the platform
/// font, and keeps the window in sync when the appearance changes in Settings.
pub fn track_appearance<T>(app: &Rc<App>, window: &T)
where
    T: ComponentHandle + 'static,
    for<'a> crate::Theme<'a>: slint::Global<'a, T>,
{
    let theme = window.global::<crate::Theme>();
    if cfg!(target_os = "macos") {
        // Empty family = system font (San Francisco).
        theme.set_font_family("".into());
    }
    let mode = appearance_mode(app.settings.borrow().theme);
    if mode != 0 {
        theme.invoke_set_appearance(mode);
    }
    let weak = window.as_weak();
    APPEARANCE.with(|list| {
        list.borrow_mut()
            .push(Box::new(move |mode| match weak.upgrade() {
                Some(window) => {
                    window.global::<crate::Theme>().invoke_set_appearance(mode);
                    true
                }
                None => false,
            }));
    });
}

/// Re-applies the appearance to every tracked window that is still alive.
pub fn apply_appearance(theme: AppTheme) {
    let mode = appearance_mode(theme);
    APPEARANCE.with(|list| list.borrow_mut().retain(|set| set(mode)));
}

/// Label of the "reveal" action in the platform's file manager.
pub fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Show in Finder"
    } else if cfg!(windows) {
        "Show in Explorer"
    } else {
        "Show in Files"
    }
}

/// Opens the file manager with `path` selected (or its folder when selection isn't supported).
pub fn reveal_in_folder(path: &Path) {
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        if path.is_dir() {
            let _ = open::that_detached(&path);
            return;
        }
        if !reveal_native(&path)
            && let Some(parent) = path.parent()
        {
            let _ = open::that_detached(parent);
        }
    });
}

#[cfg(target_os = "macos")]
fn reveal_native(path: &Path) -> bool {
    std::process::Command::new("open")
        .arg("-R")
        .arg(path)
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(windows)]
fn reveal_native(path: &Path) -> bool {
    // explorer.exe returns a non-zero exit code even on success.
    std::process::Command::new("explorer")
        .arg(format!("/select,{}", path.display()))
        .spawn()
        .is_ok()
}

#[cfg(not(any(target_os = "macos", windows)))]
fn reveal_native(path: &Path) -> bool {
    // The freedesktop FileManager1 interface selects the file in Nautilus, Dolphin, Nemo…
    std::process::Command::new("dbus-send")
        .args([
            "--session",
            "--print-reply",
            "--dest=org.freedesktop.FileManager1",
            "--type=method_call",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
        ])
        .arg(format!("array:string:{}", file_uri(path)))
        .arg("string:")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                uri.push(b as char)
            }
            _ => uri.push_str(&format!("%{b:02X}")),
        }
    }
    uri
}

/// Splits an accelerator such as `CmdOrCtrl+Shift+4` into key-cap labels for this platform
/// (`⌘ ⇧ 4` on macOS, `Ctrl Shift 4` elsewhere).
pub fn shortcut_keys(accelerator: &str) -> Vec<String> {
    key_labels(accelerator, cfg!(target_os = "macos"))
}

fn key_labels(accelerator: &str, mac: bool) -> Vec<String> {
    accelerator
        .split('+')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            let label = match part.to_ascii_lowercase().as_str() {
                "cmdorctrl" | "commandorcontrol" | "cmdorcontrol" | "commandorctrl" => {
                    if mac {
                        "⌘"
                    } else {
                        "Ctrl"
                    }
                }
                "cmd" | "command" | "super" | "meta" => {
                    if mac {
                        "⌘"
                    } else if cfg!(windows) {
                        "Win"
                    } else {
                        "Super"
                    }
                }
                "ctrl" | "control" => {
                    if mac {
                        "⌃"
                    } else {
                        "Ctrl"
                    }
                }
                "alt" | "option" => {
                    if mac {
                        "⌥"
                    } else {
                        "Alt"
                    }
                }
                "shift" => {
                    if mac {
                        "⇧"
                    } else {
                        "Shift"
                    }
                }
                "enter" | "return" | "numpadenter" => "↩",
                "backspace" => "⌫",
                "delete" => "⌦",
                "tab" => "⇥",
                "escape" | "esc" => "Esc",
                "up" | "arrowup" => "↑",
                "down" | "arrowdown" => "↓",
                "left" | "arrowleft" => "←",
                "right" | "arrowright" => "→",
                "pageup" => "Page Up",
                "pagedown" => "Page Down",
                "printscreen" => "PrtSc",
                "minus" => "-",
                "equal" => "=",
                "comma" => ",",
                "period" => ".",
                "slash" => "/",
                "backslash" => "\\",
                "semicolon" => ";",
                "quote" => "'",
                "backquote" => "`",
                "bracketleft" => "[",
                "bracketright" => "]",
                _ => return part.to_string(),
            };
            label.to_string()
        })
        .collect()
}

/// One-line shortcut hint: `⌘⇧4` on macOS, `Ctrl+Shift+4` elsewhere.
pub fn format_shortcut(accelerator: &str) -> String {
    let keys = shortcut_keys(accelerator);
    if cfg!(target_os = "macos") {
        keys.concat()
    } else {
        keys.join("+")
    }
}

/// Demo states for `--screenshots` (see shots.rs).
pub fn shots(app: &std::rc::Rc<crate::app::App>, shot: crate::shots::Shot) {
    let ui = new_window(app, false);
    let w = &ui.window;
    // Show a typical install: the lite model bundle and a readable save folder.
    w.set_save_dir("~/Pictures/Screenshots".into());
    w.set_video_dir("~/Videos/Screencasts".into());
    w.set_models_dir("~/.local/share/snaptern/models".into());
    w.set_wayland(false);
    w.set_share_device_placeholder("Studio Laptop".into());
    let mut languages = language_rows(&app.settings.borrow().ocr_languages);
    for (i, language) in languages.iter_mut().enumerate() {
        language.installed = i < 2;
    }
    ui.languages.set_vec(languages);
    w.set_background_model_installed(true);
    w.set_background_model_name("U²-Netp, small and fast".into());
    w.set_check_updates(true);
    w.set_download_updates(true);
    w.set_update_status("Snaptern is up to date".into());
    w.set_update(Default::default());
    crate::agents::demo_settings(w);
    crate::voice_key::demo_settings(w);

    const W: u32 = 720;
    const H: u32 = 540;
    let names = [
        "settings-general",
        "settings-capture",
        "settings-recording",
        "settings-saving",
        "settings-shortcuts",
        "settings-text",
        "settings-agents",
        "settings-sharing",
        "settings-voice",
    ];
    for (section, name) in names.iter().enumerate() {
        w.set_section(section as i32);
        shot(name, w.window(), W, H);
    }
    w.set_section(6);
    w.set_agents_manual_open(true);
    shot("settings-agents-full", w.window(), W, 900);
    w.set_agents_manual_open(false);
    w.set_section(8);
    crate::voice_key::demo_no_key(w);
    shot("settings-voice-no-key", w.window(), W, H);
    crate::voice_key::demo_settings(w);

    w.set_section(0);
    w.set_about_open(true);
    shot("settings-about", w.window(), W, H);
    w.set_about_open(false);
    w.set_licenses_open(true);
    shot("settings-licenses", w.window(), W, H);
    w.set_licenses_open(false);

    w.set_search_text("mouse".into());
    w.invoke_search("mouse".into());
    shot("settings-search", w.window(), W, H);
    w.set_search_text("".into());
    w.invoke_search("".into());

    for (name, state) in crate::update::demo_states(false) {
        w.set_update(state);
        shot(&format!("settings-general-{name}"), w.window(), W, H);
    }
    w.set_update(Default::default());

    // Saving: the template being edited, then the formats with a quality slider.
    w.set_section(3);
    w.set_editing_name(true);
    shot("settings-saving-editing", w.window(), W, 760);
    w.set_editing_name(false);
    {
        let mut s = app.settings.borrow().clone();
        for (format, name) in [
            (ImageFormat::Avif, "settings-general-avif"),
            (ImageFormat::Jxl, "settings-general-jxl"),
        ] {
            s.image_format = format;
            show_image_format(w, &s);
            show_file_name(w, &s);
            shot(name, w.window(), W, 760);
        }
        show_image_format(w, &app.settings.borrow());
        show_file_name(w, &app.settings.borrow());
    }

    // Shortcuts: recording with modifiers held, the Wayland states and a conflict.
    let mac = cfg!(target_os = "macos");
    let demo_mods = Mods {
        logo: mac,
        ctrl: !mac,
        shift: true,
        ..Mods::default()
    };
    w.set_section(4);
    set_recording(&ui, Some(1));
    w.set_held_keys(ModelRc::from(held_keys(demo_mods, mac).as_slice()));
    shot("settings-shortcuts-recording", w.window(), W, H);
    set_recording(&ui, None);
    w.set_wayland(true);
    w.set_wayland_commands_open(true);
    w.set_wayland_state(crate::hotkeys::WaylandState::Active as i32);
    w.set_wayland_status(crate::hotkeys::ACTIVE_TEXT.into());
    shot("settings-shortcuts-wayland-active", w.window(), W, H);
    w.set_gnome(true);
    w.set_wayland_state(crate::hotkeys::WaylandState::NeedsApproval as i32);
    w.set_wayland_status(crate::hotkeys::NEEDS_APPROVAL_TEXT.into());
    shot("settings-shortcuts-wayland", w.window(), W, 820);
    w.set_wayland_state(crate::hotkeys::WaylandState::Unavailable as i32);
    w.set_wayland_status(crate::hotkeys::UNAVAILABLE_TEXT.into());
    shot("settings-shortcuts-wayland-custom", w.window(), W, 820);
    w.set_wayland_commands_open(false);
    // GNOME's own screenshot shortcut takes Capture area.
    let mut conflicts = vec![None; SHORTCUT_TITLES.len()];
    conflicts[0] = Some(Conflict::demo("GNOME (Take a screenshot interactively)"));
    w.set_wayland_state(crate::hotkeys::WaylandState::Active as i32);
    set_conflicts(&ui, conflicts);
    w.set_wayland_status(
        "Capture area is used by GNOME (Take a screenshot interactively), so Snaptern won't receive it. The other shortcuts work in every app.".into(),
    );
    w.set_shortcut_conflict(true);
    shot("settings-shortcuts-conflict", w.window(), W, 640);
    w.set_shortcut_conflict(false);
    set_conflicts(&ui, vec![None; SHORTCUT_TITLES.len()]);
    w.set_gnome(false);
    w.set_wayland(false);

    w.global::<crate::Theme>().invoke_set_appearance(2);
    w.set_section(0);
    shot("settings-general-dark", w.window(), W, H);
    w.set_section(3);
    w.set_editing_name(true);
    shot("settings-saving-dark", w.window(), W, 760);
    w.set_editing_name(false);
    w.set_section(4);
    set_recording(&ui, Some(1));
    w.set_held_keys(ModelRc::from(held_keys(demo_mods, mac).as_slice()));
    shot("settings-shortcuts-dark", w.window(), W, H);
    set_recording(&ui, None);
    w.set_section(0);
    w.set_about_open(true);
    shot("settings-about-dark", w.window(), W, H);
}

fn record_cursor_index(c: RecordCursor) -> i32 {
    match c {
        RecordCursor::Editable => 0,
        RecordCursor::Baked => 1,
        RecordCursor::Hidden => 2,
    }
}

fn record_cursor_from_index(i: i32) -> RecordCursor {
    match i {
        1 => RecordCursor::Baked,
        2 => RecordCursor::Hidden,
        _ => RecordCursor::Editable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installed_ocr_language_always_stays_on() {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let installed = |l: &str| l == "en" || l == "latin";
        // Uninstalled languages can't be the only ones left on.
        assert_eq!(
            toggled_languages(&v(&["en", "ru"]), "en", false, installed),
            v(&["en", "ru"])
        );
        assert_eq!(
            toggled_languages(&v(&["en", "ru"]), "ru", false, installed),
            v(&["en"])
        );
        assert_eq!(
            toggled_languages(&v(&["en"]), "latin", true, installed),
            v(&["en", "latin"])
        );
        assert_eq!(
            toggled_languages(&v(&["en", "latin"]), "en", false, installed),
            v(&["latin"])
        );
        // The last language stays on.
        assert_eq!(
            toggled_languages(&v(&["en"]), "en", false, installed),
            v(&["en"])
        );
        // Without any model, any non-empty choice goes.
        assert_eq!(
            toggled_languages(&v(&["en"]), "ru", true, |_| false),
            v(&["en", "ru"])
        );
    }

    #[test]
    fn record_cursor_index_round_trips() {
        for c in [
            RecordCursor::Editable,
            RecordCursor::Baked,
            RecordCursor::Hidden,
        ] {
            assert_eq!(record_cursor_from_index(record_cursor_index(c)), c);
        }
    }

    const CTRL_SHIFT: Mods = Mods {
        ctrl: true,
        alt: false,
        shift: true,
        logo: false,
    };

    #[test]
    fn gnome_bindings() {
        assert_eq!(
            gnome_binding("Alt+Shift+4").as_deref(),
            Some("<Alt><Shift>4")
        );
        assert_eq!(
            gnome_binding("CmdOrCtrl+Shift+C").as_deref(),
            Some("<Control><Shift>c")
        );
        assert_eq!(gnome_binding("PrintScreen").as_deref(), Some("Print"));
        assert_eq!(
            shell_quote("/home/a b/S.AppImage"),
            "'/home/a b/S.AppImage'"
        );
    }

    #[test]
    fn accelerators_from_physical_keys() {
        assert_eq!(
            accelerator(CTRL_SHIFT, "Digit4", false).unwrap(),
            "CmdOrCtrl+Shift+4"
        );
        assert_eq!(
            accelerator(CTRL_SHIFT, "KeyC", false).unwrap(),
            "CmdOrCtrl+Shift+C"
        );
        let cmd = Mods {
            logo: true,
            ..Mods::default()
        };
        assert_eq!(
            accelerator(cmd, "ArrowUp", true).unwrap(),
            "CmdOrCtrl+ArrowUp"
        );
        assert_eq!(accelerator(cmd, "KeyR", false).unwrap(), "Super+R");
        assert_eq!(
            accelerator(CTRL_SHIFT, "KeyC", true).unwrap(),
            "Ctrl+Shift+C"
        );
        assert_eq!(accelerator(Mods::default(), "F9", false).unwrap(), "F9");
        assert_eq!(
            accelerator(Mods::default(), "PrintScreen", false).unwrap(),
            "PrintScreen"
        );
    }

    #[test]
    fn plain_keys_are_rejected() {
        assert!(accelerator(Mods::default(), "KeyA", false).is_err());
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        assert!(accelerator(shift, "Digit4", true).is_err());
        assert!(accelerator(Mods::default(), "Fn", false).is_err());
        // Plain Ctrl/⌘ + a letter belongs to every app (Ctrl+W, ⌘C).
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        assert!(accelerator(ctrl, "KeyW", false).is_err());
        let cmd = Mods {
            logo: true,
            ..Mods::default()
        };
        assert!(accelerator(cmd, "KeyC", true).is_err());
        assert!(accelerator(ctrl, "F5", false).is_ok());
    }

    #[test]
    fn key_labels_per_platform() {
        assert_eq!(key_labels("CmdOrCtrl+Shift+4", true), ["⌘", "⇧", "4"]);
        assert_eq!(
            key_labels("CmdOrCtrl+Shift+4", false),
            ["Ctrl", "Shift", "4"]
        );
        assert_eq!(key_labels("Ctrl+Alt+ArrowUp", true), ["⌃", "⌥", "↑"]);
        assert!(key_labels("", false).is_empty());
    }

    #[test]
    fn tokens_are_inserted_at_the_caret() {
        assert_eq!(insert_at("ab", 1, "{date}"), ("a{date}b".into(), 7));
        assert_eq!(insert_at("ab", 99, "{x}"), ("ab{x}".into(), 5));
        // Never splits a multi-byte character.
        assert_eq!(insert_at("é", 1, "-"), ("-é".into(), 1));
    }

    fn template_context(kind: &str) -> TemplateContext<'_> {
        use chrono::TimeZone;
        TemplateContext {
            now: chrono::Local.with_ymd_and_hms(2026, 3, 4, 5, 6, 7).unwrap(),
            counter: 12,
            kind,
            width: 1920,
            height: 1080,
        }
    }

    #[test]
    fn file_name_examples_tint_only_the_tokens() {
        let parts = name_segments("Shot {date} {kind}", &template_context("Recording"), "mp4");
        assert_eq!(
            parts,
            [
                ("Shot ".to_string(), false),
                ("2026-03-04".to_string(), true),
                (" ".to_string(), false),
                ("Recording".to_string(), true),
                (".mp4".to_string(), false),
            ]
        );
        let joined: String = parts.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(
            joined,
            format!(
                "{}.mp4",
                template::render("Shot {date} {kind}", &template_context("Recording"))
            )
        );
    }

    #[test]
    fn file_name_example_matches_the_saved_name_after_sanitizing() {
        let ctx = template_context("Screenshot");
        let parts = name_segments("  a/b {date}  ", &ctx, "png");
        let joined: String = parts.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(
            joined,
            format!("{}.png", template::render("  a/b {date}  ", &ctx))
        );
    }

    #[test]
    fn folder_popup_shows_the_last_path_component() {
        assert_eq!(folder_name("~"), "Home");
        assert_eq!(folder_name("~/Pictures/Screenshots"), "Screenshots");
        assert_eq!(folder_name("/Users/a/Movies/"), "Movies");
        assert_eq!(folder_name("C:\\Users\\a\\Videos"), "Videos");
        assert_eq!(folder_name("/"), "/");
    }

    #[test]
    fn search_finds_settings_shortcuts_and_languages() {
        let shortcuts = ModelRc::new(VecModel::from(vec![ShortcutRow {
            id: "color".into(),
            title: "Pick a color".into(),
            ..Default::default()
        }]));
        let languages = ModelRc::new(VecModel::from(vec![OcrLanguage {
            id: "korean".into(),
            title: "Korean".into(),
            ..Default::default()
        }]));
        let found = |text| search(text, &shortcuts, &languages);
        assert!(found("   ").is_empty());
        let pointer = found("MOUSE");
        assert!(
            pointer
                .iter()
                .any(|r| r.page == 1 && r.page_title == "Capture")
        );
        assert!(
            pointer
                .iter()
                .any(|r| r.page == 2 && r.page_title == "Recording")
        );
        let color = found("color");
        assert!(
            color
                .iter()
                .any(|r| r.key == "shortcut-color" && r.page == 4)
        );
        let korean = found("kor");
        assert_eq!(korean.len(), 1);
        assert_eq!(korean[0].key, "ocr-korean");
        assert_eq!(korean[0].page, 5);
        assert!(found("zzzz").is_empty());
    }

    #[test]
    fn search_results_lead_to_rows_that_exist() {
        let ui = include_str!("../ui/settings.slint");
        for (label, page, key, _) in SEARCH_INDEX {
            assert!(*page < PAGES.len(), "{label} has no page");
            // An empty key opens the page without highlighting a row.
            if !key.is_empty() {
                assert!(
                    ui.contains(&format!("key: \"{key}\";")),
                    "{label} points at a missing row {key}"
                );
            }
        }
    }

    #[test]
    fn held_modifiers_show_as_keycaps_in_accelerator_order() {
        let all = Mods {
            ctrl: true,
            alt: true,
            shift: true,
            logo: true,
        };
        assert_eq!(held_keys(all, true), ["⌘", "⌃", "⌥", "⇧"]);
        let logo = if cfg!(windows) { "Win" } else { "Super" };
        assert_eq!(held_keys(all, false), ["Ctrl", "Alt", "Shift", logo]);
        assert_eq!(held_keys(CTRL_SHIFT, false), ["Ctrl", "Shift"]);
        assert!(held_keys(Mods::default(), true).is_empty());
    }

    #[test]
    fn defaults_have_no_conflicts_and_parse_as_shortcuts() {
        let hotkeys = Hotkeys::default();
        for i in 0..SHORTCUT_TITLES.len() {
            assert!(!shortcut_keys(hotkey(&hotkeys, i)).is_empty());
            for j in 0..i {
                assert_ne!(hotkey(&hotkeys, i), hotkey(&hotkeys, j));
            }
        }
    }
}
