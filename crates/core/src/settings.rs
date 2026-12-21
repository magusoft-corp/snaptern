use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ImageFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
    Avif,
    Heic,
    Jxl,
}

impl ImageFormat {
    /// Every format Snaptern saves, in the order format pickers list them.
    pub const ALL: [ImageFormat; 6] = [
        ImageFormat::Png,
        ImageFormat::Jpeg,
        ImageFormat::Webp,
        ImageFormat::Avif,
        ImageFormat::Heic,
        ImageFormat::Jxl,
    ];

    pub fn extension(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Webp => "webp",
            ImageFormat::Avif => "avif",
            ImageFormat::Heic => "heic",
            ImageFormat::Jxl => "jxl",
        }
    }

    /// File extensions of the format, the preferred one first.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            ImageFormat::Png => &["png"],
            ImageFormat::Jpeg => &["jpg", "jpeg"],
            ImageFormat::Webp => &["webp"],
            ImageFormat::Avif => &["avif"],
            ImageFormat::Heic => &["heic", "heif", "hif"],
            ImageFormat::Jxl => &["jxl"],
        }
    }

    /// The format a file extension names (case-insensitive, with or without the dot).
    pub fn from_extension(ext: &str) -> Option<ImageFormat> {
        let ext = ext.trim_start_matches('.');
        Self::ALL
            .into_iter()
            .find(|f| f.extensions().iter().any(|e| e.eq_ignore_ascii_case(ext)))
    }

    /// The format a path's extension names.
    pub fn from_path(path: &Path) -> Option<ImageFormat> {
        Self::from_extension(path.extension()?.to_str()?)
    }

    /// Name shown in format pickers.
    pub fn label(self) -> &'static str {
        match self {
            ImageFormat::Png => "PNG",
            ImageFormat::Jpeg => "JPEG",
            ImageFormat::Webp => "WebP",
            ImageFormat::Avif => "AVIF",
            ImageFormat::Heic => "HEIC",
            ImageFormat::Jxl => "JPEG XL",
        }
    }

    /// One line about file size and where the files open, shown under format pickers.
    pub fn hint(self) -> &'static str {
        match self {
            ImageFormat::Png => "Exact pixels. Opens everywhere, but files are the largest.",
            ImageFormat::Jpeg => "Opens everywhere. Blurs sharp text and drops transparency.",
            ImageFormat::Webp => {
                "Exact pixels, much smaller than PNG. Opens in browsers and most apps."
            }
            ImageFormat::Avif => {
                "Smallest files. Opens in current browsers, macOS 13, iOS 16 and Windows 11."
            }
            ImageFormat::Heic => "Apple's photo format. Opens on Mac and iPhone. No transparency.",
            ImageFormat::Jxl => {
                "Exact pixels at quality 100. Opens in Safari, macOS 14 and iOS 17; few other apps yet."
            }
        }
    }

    /// Whether the format has a quality setting (the others are always lossless).
    pub fn has_quality(self) -> bool {
        matches!(
            self,
            ImageFormat::Jpeg | ImageFormat::Avif | ImageFormat::Heic | ImageFormat::Jxl
        )
    }

    /// Whether transparent pixels survive (JPEG and HEIC are flattened onto white).
    pub fn keeps_transparency(self) -> bool {
        !matches!(self, ImageFormat::Jpeg | ImageFormat::Heic)
    }

    /// Quality a new installation uses (100 is lossless where the format has that mode).
    /// AVIF and HEIC follow libavif's and libheif's scales, where 50 is their default.
    pub fn default_quality(self) -> u8 {
        match self {
            ImageFormat::Jpeg => 90,
            ImageFormat::Avif | ImageFormat::Heic => 50,
            ImageFormat::Png | ImageFormat::Webp | ImageFormat::Jxl => 100,
        }
    }
}

/// What happens right after a screenshot is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AfterCapture {
    /// Copy to the clipboard and show a notification; clicking it opens the editor.
    #[default]
    Notify,
    OpenEditor,
    QuickMarkup,
    CopyOnly,
    SaveOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub capture_area: String,
    pub capture_screen: String,
    pub capture_window: String,
    pub repeat_area: String,
    pub record_screen: String,
    pub ocr_area: String,
    pub color_picker: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            capture_area: "Alt+Shift+4".into(),
            capture_screen: "Alt+Shift+3".into(),
            capture_window: "Alt+Shift+6".into(),
            repeat_area: "Alt+Shift+7".into(),
            record_screen: "Alt+Shift+5".into(),
            ocr_area: "Alt+Shift+2".into(),
            color_picker: "Alt+Shift+C".into(),
        }
    }
}

impl Hotkeys {
    /// Defaults of settings version 1 (before the switch to Alt+Shift).
    fn v1_defaults() -> Self {
        Self {
            capture_area: "CmdOrCtrl+Shift+4".into(),
            capture_screen: "CmdOrCtrl+Shift+3".into(),
            capture_window: "CmdOrCtrl+Shift+6".into(),
            repeat_area: "CmdOrCtrl+Shift+7".into(),
            record_screen: "CmdOrCtrl+Shift+5".into(),
            ocr_area: "CmdOrCtrl+Shift+2".into(),
            color_picker: "CmdOrCtrl+Shift+C".into(),
        }
    }

    fn fields_mut(&mut self) -> [&mut String; 7] {
        [
            &mut self.capture_area,
            &mut self.capture_screen,
            &mut self.capture_window,
            &mut self.repeat_area,
            &mut self.record_screen,
            &mut self.ocr_area,
            &mut self.color_picker,
        ]
    }
}

/// Automatic check for new releases on GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateCheck {
    /// Check at startup and once a day while running.
    pub enabled: bool,
    /// Unix time (seconds) of the last successful check.
    pub last_check: Option<u64>,
    /// Newest released version seen at the last check, and its release page.
    pub latest_version: Option<String>,
    pub latest_url: Option<String>,
    /// The user chose "Skip this version" for this release.
    pub skipped_version: Option<String>,
    /// A notification was already shown for this release.
    pub notified_version: Option<String>,
    /// Download a new release in the background so it is ready to install.
    pub auto_download: bool,
    /// The first lines of the newest release's notes (plain text).
    pub latest_notes: Option<String>,
}

impl Default for UpdateCheck {
    fn default() -> Self {
        Self {
            enabled: true,
            last_check: None,
            latest_version: None,
            latest_url: None,
            skipped_version: None,
            notified_version: None,
            auto_download: true,
            latest_notes: None,
        }
    }
}

/// Current settings schema version; older files are migrated in [`Settings::load_from`].
pub const SETTINGS_VERSION: u32 = 3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Schema version of the file this was loaded from (missing = 1).
    #[serde(default = "version_1")]
    pub version: u32,
    /// The first-run welcome (permissions, launch at login) has been shown.
    #[serde(default)]
    pub onboarded: bool,
    pub theme: Theme,
    /// Folder for screenshots.
    pub save_dir: PathBuf,
    /// Folder for screen recordings and exported videos.
    pub video_dir: PathBuf,
    pub filename_template: String,
    pub image_format: ImageFormat,
    pub jpeg_quality: u8,
    /// Quality (1–100) of AVIF files.
    pub avif_quality: u8,
    /// Quality (1–100) of HEIC files.
    pub heic_quality: u8,
    /// Quality (1–100) of JPEG XL files; 100 is lossless.
    pub jxl_quality: u8,
    pub auto_copy: bool,
    pub auto_save: bool,
    pub after_capture: AfterCapture,
    /// The editor's Copy button also closes the editor window.
    pub close_editor_after_copy: bool,
    pub show_cursor: bool,
    pub window_shadow: bool,
    pub delay_seconds: u32,
    pub remember_last_area: bool,
    /// Area captures wait for Return, a double-click or Capture instead of taking the
    /// screenshot when the mouse is released (as GNOME and Spectacle do).
    pub confirm_area: bool,
    pub last_area: Option<[i32; 4]>,
    pub hotkeys: Hotkeys,
    pub record_fps: u32,
    pub record_microphone: bool,
    pub record_system_audio: bool,
    pub record_show_clicks: bool,
    /// Record the webcam next to screen recordings (shown as a bubble in the editor).
    pub record_camera: bool,
    /// Record keyboard shortcuts (never plain typing) for the on-screen keystroke overlay.
    pub record_keystrokes: bool,
    /// Cursor handling for screen recordings (`show_cursor` stays for screenshots).
    /// Files written before the field existed load as `Editable`: recordings never
    /// followed `show_cursor` (they always showed the pointer), so it carries no choice.
    pub record_cursor: crate::cursor::RecordCursor,
    /// "Show mouse pointer" switch of development builds; folded into `record_cursor` on load.
    #[serde(rename = "record_show_cursor", skip_serializing)]
    pub legacy_record_show_cursor: Option<bool>,
    pub ocr_join_lines: bool,
    pub ocr_languages: Vec<String>,
    pub use_physical_pixels: bool,
    /// Show the grid in the image and video editors and snap shapes to it.
    pub show_grid: bool,
    pub launch_at_login: bool,
    pub counter: u32,
    /// Screen-cast restore token of the Wayland portal for monitors, so it can skip its picker.
    pub wayland_restore_token: Option<String>,
    /// The same for window sources.
    pub wayland_window_restore_token: Option<String>,
    pub default_stroke_width: f32,
    pub default_color: String,
    pub updates: UpdateCheck,
    /// Closing Home without a tray icon explained once how to get back and quit.
    pub background_hint_shown: bool,
    /// Backdrop new captures open with ("Use for New Screenshots"); `None` = none.
    pub capture_backdrop: Option<crate::Backdrop>,
    /// Look new recordings open with ("Use for New Recordings"); `None` = plain.
    pub video_style: Option<VideoStylePreset>,
    /// AI agents Snaptern was registered with from the app, and agents already suggested.
    pub agents: AgentPrefs,
    /// Nearby sharing (Quick Share, AirDrop).
    pub sharing: crate::sharing::SharingSettings,
    /// Video editor captions and music.
    pub video_prefs: VideoPrefs,
}

/// Remembered choices of the video editor's captions and music.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoPrefs {
    /// Find & replace pairs applied to every new transcript (names the speech model
    /// misspells), most recent first.
    pub glossary: Vec<(String, String)>,
    /// The free-music search (Openverse) was allowed to go online.
    pub online_music: bool,
}

/// Settings › AI Agents: bookkeeping (agent ids as in `snaptern-agents`) and what agents
/// may capture through the running app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentPrefs {
    /// Registered from Snaptern: their path is kept current when the app moves.
    pub registered: Vec<String>,
    /// Offered once (welcome or Home banner); never suggested again.
    pub suggested: Vec<String>,
    /// Agents may take screenshots and record through the running app.
    pub capture: bool,
    /// Only these targets may be captured when not empty (rules as in `deny`).
    pub allow: Vec<String>,
    /// Never captured: `app:NAME` (app name or id contains NAME), `window:REGEX` (title
    /// matches) or plain text (title or app contains it), case-insensitive.
    pub deny: Vec<String>,
    /// Blur masked password fields (••••) in agents' screenshots.
    pub redact_passwords: bool,
    /// Append every agent capture to `<data_dir>/agent-audit.jsonl`.
    pub audit_log: bool,
}

/// Password managers and banking sites agents may not capture unless the user edits the list.
pub const DEFAULT_AGENT_DENY: &[&str] = &[
    "app:1password",
    "app:bitwarden",
    "app:keepass",
    "app:lastpass",
    "app:dashlane",
    "app:enpass",
    "app:proton pass",
    "app:nordpass",
    "app:keeper",
    "app:seahorse",
    "app:passwords and keys",
    "app:keychain access",
    "app:org.gnome.World.Secrets",
    "window:\\b(online|internet|net) ?banking\\b",
    "window:\\bbank login\\b",
];

impl Default for AgentPrefs {
    fn default() -> Self {
        Self {
            registered: Vec::new(),
            suggested: Vec::new(),
            capture: true,
            allow: Vec::new(),
            deny: DEFAULT_AGENT_DENY.iter().map(|s| s.to_string()).collect(),
            redact_passwords: true,
            audit_log: true,
        }
    }
}

/// The reusable look of a recording: backdrop, cursor and motion settings.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoStylePreset {
    pub backdrop: crate::Backdrop,
    pub cursor: crate::video::CursorStyle,
    pub motion: crate::video::MotionStyle,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            onboarded: false,
            theme: Theme::System,
            save_dir: default_save_dir(),
            video_dir: default_video_dir(),
            filename_template: crate::template::DEFAULT_TEMPLATE.into(),
            image_format: ImageFormat::Png,
            jpeg_quality: 90,
            avif_quality: ImageFormat::Avif.default_quality(),
            heic_quality: ImageFormat::Heic.default_quality(),
            jxl_quality: ImageFormat::Jxl.default_quality(),
            auto_copy: true,
            auto_save: false,
            after_capture: AfterCapture::Notify,
            close_editor_after_copy: false,
            show_cursor: false,
            window_shadow: true,
            delay_seconds: 0,
            remember_last_area: true,
            confirm_area: true,
            last_area: None,
            hotkeys: Hotkeys::default(),
            record_fps: 30,
            record_microphone: false,
            record_system_audio: false,
            record_show_clicks: true,
            record_camera: false,
            record_keystrokes: false,
            record_cursor: crate::cursor::RecordCursor::default(),
            legacy_record_show_cursor: None,
            ocr_join_lines: false,
            ocr_languages: vec!["en".into(), "latin".into()],
            use_physical_pixels: false,
            show_grid: false,
            launch_at_login: true,
            counter: 0,
            wayland_restore_token: None,
            wayland_window_restore_token: None,
            default_stroke_width: 8.0,
            default_color: "#FF3B30".into(),
            updates: UpdateCheck::default(),
            background_hint_shown: false,
            capture_backdrop: None,
            video_style: None,
            agents: AgentPrefs::default(),
            sharing: crate::sharing::SharingSettings::default(),
            video_prefs: VideoPrefs::default(),
        }
    }
}

fn version_1() -> u32 {
    1
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// The OS's usual screenshot folder: `~/Pictures/Screenshots` on Linux (GNOME, KDE…) and
/// Windows (Snipping Tool), the Desktop on macOS.
pub fn default_save_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        return dirs::desktop_dir().unwrap_or_else(home);
    }
    dirs::picture_dir()
        .unwrap_or_else(|| home().join("Pictures"))
        .join("Screenshots")
}

/// The OS's usual screen-recording folder: `~/Videos/Screencasts` on Linux (GNOME),
/// `Videos\Screen Recordings` on Windows (Snipping Tool), the Desktop on macOS.
pub fn default_video_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        return dirs::desktop_dir().unwrap_or_else(home);
    }
    let videos = dirs::video_dir().unwrap_or_else(|| home().join("Videos"));
    if cfg!(windows) {
        videos.join("Screen Recordings")
    } else {
        videos.join("Screencasts")
    }
}

/// Screenshot folder default of settings version 1.
fn v1_save_dir() -> PathBuf {
    dirs::picture_dir()
        .or_else(dirs::desktop_dir)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Snaptern")
}

/// Per-user config directory, e.g. `~/.config/snaptern`.
pub fn config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("SNAPTERN_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("snaptern")
}

/// Per-user cache directory, e.g. `~/.cache/snaptern` (pending captures, thumbnails).
pub fn cache_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("SNAPTERN_CACHE_DIR") {
        return PathBuf::from(dir);
    }
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("snaptern")
}

/// Per-user data directory holding user-added models and recent files.
pub fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("SNAPTERN_DATA_DIR") {
        return PathBuf::from(dir);
    }
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("snaptern")
}

impl Settings {
    /// Quality used when saving in `format` (100 for formats without a setting).
    pub fn quality_for(&self, format: ImageFormat) -> u8 {
        match format {
            ImageFormat::Jpeg => self.jpeg_quality,
            ImageFormat::Avif => self.avif_quality,
            ImageFormat::Heic => self.heic_quality,
            ImageFormat::Jxl => self.jxl_quality,
            ImageFormat::Png | ImageFormat::Webp => 100,
        }
        .clamp(1, 100)
    }

    /// Stores the quality for `format`; formats without a setting ignore it.
    pub fn set_quality_for(&mut self, format: ImageFormat, quality: u8) {
        let q = quality.clamp(1, 100);
        match format {
            ImageFormat::Jpeg => self.jpeg_quality = q,
            ImageFormat::Avif => self.avif_quality = q,
            ImageFormat::Heic => self.heic_quality = q,
            ImageFormat::Jxl => self.jxl_quality = q,
            ImageFormat::Png | ImageFormat::Webp => {}
        }
    }

    pub fn path() -> PathBuf {
        config_dir().join("settings.json")
    }

    /// Loads settings; missing or unreadable files fall back to defaults.
    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Self {
        let mut settings: Self = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        settings.migrate();
        settings
    }

    /// Moves values that were still the old defaults to the current defaults; values the
    /// user changed are kept.
    pub fn migrate(&mut self) {
        let from = self.version;
        if let Some(show) = self.legacy_record_show_cursor.take()
            && !show
        {
            self.record_cursor = crate::cursor::RecordCursor::Hidden;
        }
        if self.version < 2 {
            let defaults = Self::default();
            let mut old = Hotkeys::v1_defaults();
            let mut new = Hotkeys::default();
            for ((cur, old), new) in self
                .hotkeys
                .fields_mut()
                .into_iter()
                .zip(old.fields_mut())
                .zip(new.fields_mut())
            {
                if cur == old {
                    *cur = std::mem::take(new);
                }
            }
            if self.save_dir == v1_save_dir() {
                self.save_dir = defaults.save_dir;
            }
            if self.after_capture == AfterCapture::OpenEditor {
                self.after_capture = AfterCapture::Notify;
            }
            self.launch_at_login = true;
            self.auto_copy = true;
        }
        if from < 3 && self.default_stroke_width == 4.0 {
            self.default_stroke_width = 8.0;
        }
        self.version = SETTINGS_VERSION;
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?,
        )?;
        std::fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_formats_by_extension_and_quality() {
        for f in ImageFormat::ALL {
            assert_eq!(ImageFormat::from_extension(f.extension()), Some(f));
            assert!(!f.hint().is_empty() && !f.label().is_empty());
        }
        assert_eq!(ImageFormat::from_extension("JPEG"), Some(ImageFormat::Jpeg));
        assert_eq!(
            ImageFormat::from_extension(".heif"),
            Some(ImageFormat::Heic)
        );
        assert_eq!(
            ImageFormat::from_path(Path::new("a/b.JXL")),
            Some(ImageFormat::Jxl)
        );
        assert_eq!(ImageFormat::from_extension("bmp"), None);
        let mut s = Settings::default();
        assert_eq!(s.quality_for(ImageFormat::Jxl), 100);
        assert_eq!(s.quality_for(ImageFormat::Png), 100);
        s.set_quality_for(ImageFormat::Avif, 0);
        assert_eq!(s.quality_for(ImageFormat::Avif), 1);
        s.set_quality_for(ImageFormat::Png, 5);
        assert_eq!(s.quality_for(ImageFormat::Png), 100);
        assert_eq!(serde_json::to_string(&ImageFormat::Jxl).unwrap(), "\"Jxl\"");
    }

    #[test]
    fn roundtrip_and_partial_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        let s = Settings {
            delay_seconds: 3,
            ..Settings::default()
        };
        s.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path), s);
        std::fs::write(&path, r#"{"delay_seconds": 5}"#).unwrap();
        let partial = Settings::load_from(&path);
        assert_eq!(partial.delay_seconds, 5);
        assert!(partial.auto_copy);
        assert!(partial.updates.enabled);
        std::fs::write(&path, r#"{"updates": {"skipped_version": "1.2.0"}}"#).unwrap();
        let updates = Settings::load_from(&path).updates;
        assert!(updates.enabled);
        assert!(
            updates.auto_download,
            "settings from 0.5 download updates by default"
        );
        assert_eq!(updates.skipped_version.as_deref(), Some("1.2.0"));
        assert_eq!(
            Settings::load_from(&dir.path().join("missing.json")),
            Settings::default()
        );
    }

    #[test]
    fn migrates_v1_defaults_but_keeps_custom_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        let v1 = serde_json::json!({
            "save_dir": v1_save_dir(),
            "after_capture": "OpenEditor",
            "launch_at_login": false,
            "hotkeys": { "capture_area": "CmdOrCtrl+Shift+4", "capture_screen": "Ctrl+Alt+S" }
        });
        std::fs::write(&path, v1.to_string()).unwrap();
        let s = Settings::load_from(&path);
        assert_eq!(s.version, SETTINGS_VERSION);
        assert_eq!(s.hotkeys.capture_area, "Alt+Shift+4");
        assert_eq!(s.hotkeys.capture_screen, "Ctrl+Alt+S");
        assert_eq!(s.save_dir, default_save_dir());
        assert_eq!(s.video_dir, default_video_dir());
        assert_eq!(s.after_capture, AfterCapture::Notify);
        assert!(s.launch_at_login);
        assert!(!s.onboarded);
    }

    #[test]
    fn record_show_cursor_folds_into_record_cursor() {
        use crate::cursor::RecordCursor;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        std::fs::write(&path, r#"{"version":2,"record_show_cursor":false}"#).unwrap();
        let s = Settings::load_from(&path);
        assert_eq!(s.record_cursor, RecordCursor::Hidden);
        assert_eq!(s.legacy_record_show_cursor, None);
        s.save_to(&path).unwrap();
        assert!(
            !std::fs::read_to_string(&path)
                .unwrap()
                .contains("record_show_cursor")
        );
        std::fs::write(&path, r#"{"version":2,"record_show_cursor":true}"#).unwrap();
        assert_eq!(
            Settings::load_from(&path).record_cursor,
            RecordCursor::Editable
        );
    }

    #[test]
    fn old_default_stroke_width_moves_to_eight() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        std::fs::write(&path, r#"{"version":2,"default_stroke_width":4.0}"#).unwrap();
        assert_eq!(Settings::load_from(&path).default_stroke_width, 8.0);
        std::fs::write(&path, r#"{"version":2,"default_stroke_width":3.0}"#).unwrap();
        assert_eq!(Settings::load_from(&path).default_stroke_width, 3.0);
        std::fs::write(&path, r#"{"version":3,"default_stroke_width":4.0}"#).unwrap();
        assert_eq!(Settings::load_from(&path).default_stroke_width, 4.0);
    }

    #[test]
    fn record_cursor_defaults_to_editable_and_round_trips() {
        use crate::cursor::RecordCursor;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        std::fs::write(&path, r#"{"version": 2, "show_cursor": false}"#).unwrap();
        assert_eq!(
            Settings::load_from(&path).record_cursor,
            RecordCursor::Editable
        );
        let s = Settings {
            record_cursor: RecordCursor::Baked,
            ..Settings::default()
        };
        s.save_to(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(r#""record_cursor": "baked""#), "{text}");
        assert_eq!(
            Settings::load_from(&path).record_cursor,
            RecordCursor::Baked
        );
    }

    #[test]
    fn style_presets_round_trip_and_default_to_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        std::fs::write(&path, r#"{"version": 2}"#).unwrap();
        let s = Settings::load_from(&path);
        assert!(s.capture_backdrop.is_none() && s.video_style.is_none());
        let backdrop = crate::Backdrop {
            enabled: true,
            padding: 40.0,
            ..Default::default()
        };
        let s = Settings {
            capture_backdrop: Some(backdrop.clone()),
            video_style: Some(VideoStylePreset {
                backdrop,
                ..Default::default()
            }),
            ..Settings::default()
        };
        s.save_to(&path).unwrap();
        let back = Settings::load_from(&path);
        assert_eq!(back.capture_backdrop, s.capture_backdrop);
        assert_eq!(back.video_style, s.video_style);
    }

    #[test]
    fn linux_defaults_follow_gnome() {
        if cfg!(target_os = "linux") {
            assert!(default_save_dir().ends_with("Screenshots"));
            assert!(default_video_dir().ends_with("Screencasts"));
        }
    }
}
