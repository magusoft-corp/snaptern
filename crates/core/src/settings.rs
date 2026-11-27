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
}

impl ImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Webp => "webp",
        }
    }
}

/// What happens right after a screenshot is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AfterCapture {
    #[default]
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
            capture_area: "CmdOrCtrl+Shift+4".into(),
            capture_screen: "CmdOrCtrl+Shift+3".into(),
            capture_window: "CmdOrCtrl+Shift+6".into(),
            repeat_area: "CmdOrCtrl+Shift+7".into(),
            record_screen: "CmdOrCtrl+Shift+5".into(),
            ocr_area: "CmdOrCtrl+Shift+2".into(),
            color_picker: "CmdOrCtrl+Shift+C".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub save_dir: PathBuf,
    pub filename_template: String,
    pub image_format: ImageFormat,
    pub jpeg_quality: u8,
    pub auto_copy: bool,
    pub auto_save: bool,
    pub after_capture: AfterCapture,
    pub show_cursor: bool,
    pub window_shadow: bool,
    pub delay_seconds: u32,
    pub remember_last_area: bool,
    pub last_area: Option<[i32; 4]>,
    pub hotkeys: Hotkeys,
    pub record_fps: u32,
    pub record_microphone: bool,
    pub record_system_audio: bool,
    pub record_show_clicks: bool,
    pub ocr_join_lines: bool,
    pub ocr_languages: Vec<String>,
    pub use_physical_pixels: bool,
    pub launch_at_login: bool,
    pub counter: u32,
    pub default_stroke_width: f32,
    pub default_color: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            save_dir: default_save_dir(),
            filename_template: crate::template::DEFAULT_TEMPLATE.into(),
            image_format: ImageFormat::Png,
            jpeg_quality: 90,
            auto_copy: true,
            auto_save: false,
            after_capture: AfterCapture::OpenEditor,
            show_cursor: false,
            window_shadow: true,
            delay_seconds: 0,
            remember_last_area: true,
            last_area: None,
            hotkeys: Hotkeys::default(),
            record_fps: 30,
            record_microphone: false,
            record_system_audio: false,
            record_show_clicks: true,
            ocr_join_lines: false,
            ocr_languages: vec!["en".into(), "latin".into()],
            use_physical_pixels: false,
            launch_at_login: false,
            counter: 0,
            default_stroke_width: 4.0,
            default_color: "#FF3B30".into(),
        }
    }
}

pub fn default_save_dir() -> PathBuf {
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
    pub fn path() -> PathBuf {
        config_dir().join("settings.json")
    }

    /// Loads settings; missing or unreadable files fall back to defaults.
    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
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
        assert_eq!(
            Settings::load_from(&dir.path().join("missing.json")),
            Settings::default()
        );
    }
}
