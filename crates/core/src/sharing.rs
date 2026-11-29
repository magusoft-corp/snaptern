//! Settings for nearby sharing (Quick Share send/receive, AirDrop hand-off).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Whether other devices on the network can send files to this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ReceiveMode {
    #[default]
    Off,
    /// Visible to everyone on the network for 10 minutes, then off again.
    TenMinutes,
    /// Visible whenever Snaptern runs.
    Always,
}

/// How long [`ReceiveMode::TenMinutes`] stays on.
pub const TEMPORARY_RECEIVE_SECS: u64 = 600;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SharingSettings {
    /// Name other devices see; empty = this computer's name.
    pub device_name: String,
    pub receive: ReceiveMode,
    /// Folder for received files; `None` = Downloads.
    pub save_dir: Option<PathBuf>,
    /// Open received images and videos in Snaptern's editors.
    pub open_received: bool,
}

impl Default for SharingSettings {
    fn default() -> Self {
        Self {
            device_name: String::new(),
            receive: ReceiveMode::Off,
            save_dir: None,
            open_received: true,
        }
    }
}

impl SharingSettings {
    /// Where received files go.
    pub fn receive_dir(&self) -> PathBuf {
        self.save_dir.clone().unwrap_or_else(default_receive_dir)
    }
}

/// The user's Downloads folder.
pub fn default_receive_dir() -> PathBuf {
    dirs::download_dir().unwrap_or_else(|| {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Downloads")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_defaults() {
        let s: SharingSettings = serde_json::from_str(r#"{"receive":"Always"}"#).unwrap();
        assert_eq!(s.receive, ReceiveMode::Always);
        assert!(s.open_received);
        assert!(s.device_name.is_empty());
        assert_eq!(s.receive_dir(), default_receive_dir());
    }
}
