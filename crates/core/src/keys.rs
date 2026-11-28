//! Keyboard shortcuts pressed during a recording (`<stem>.keys.json`), shown as an on-screen
//! overlay by the video editor. For privacy only shortcut chords and a few special keys are
//! kept, never ordinary typing (see [`chord_label`]).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Modifier keys held during a key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Super / Windows / Command.
    pub meta: bool,
}

/// One shortcut shown at `t` (seconds on the recording timeline, pauses excluded).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyStroke {
    pub t: f64,
    /// Display text, e.g. "Ctrl+Shift+K" or "⌘K" style is chosen when drawing.
    pub keys: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct KeyTrack {
    pub version: u32,
    pub strokes: Vec<KeyStroke>,
}

impl KeyTrack {
    pub fn load(path: &Path) -> std::io::Result<KeyTrack> {
        let data = std::fs::read(path)?;
        serde_json::from_slice(&data).map_err(std::io::Error::other)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let data = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        std::fs::write(path, data)
    }
}

/// `<stem>.keys.json` next to a recording.
pub fn keys_path(output: &Path) -> PathBuf {
    output.with_extension("keys.json")
}

/// Keys shown even without a modifier: they don't reveal what was typed.
const SPECIAL: &[&str] = &[
    "Enter",
    "Esc",
    "Tab",
    "Backspace",
    "Delete",
    "Space",
    "Up",
    "Down",
    "Left",
    "Right",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
];

/// Label of `key` (a key name like "K", "Enter", "F5") pressed with `mods`, or `None` when it
/// is ordinary typing: letters, digits and symbols with no modifier or only Shift.
pub fn chord_label(mods: Modifiers, key: &str) -> Option<String> {
    let special = SPECIAL.contains(&key);
    let command = mods.ctrl || mods.alt || mods.meta;
    if !command && !special {
        return None;
    }
    // Space alone is typing too; with a modifier it's a shortcut.
    if key == "Space" && !command {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    if mods.ctrl {
        parts.push("Ctrl");
    }
    if mods.alt {
        parts.push("Alt");
    }
    if mods.shift {
        parts.push("Shift");
    }
    if mods.meta {
        parts.push(if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Super"
        });
    }
    parts.push(key);
    Some(parts.join("+"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(ctrl: bool, alt: bool, shift: bool, meta: bool) -> Modifiers {
        Modifiers {
            ctrl,
            alt,
            shift,
            meta,
        }
    }

    #[test]
    fn typing_is_never_recorded() {
        let none = Modifiers::default();
        assert_eq!(chord_label(none, "A"), None);
        assert_eq!(chord_label(m(false, false, true, false), "A"), None);
        assert_eq!(chord_label(none, "7"), None);
        assert_eq!(chord_label(none, "Space"), None);
    }

    #[test]
    fn shortcuts_and_special_keys_are() {
        assert_eq!(
            chord_label(m(true, false, true, false), "K").as_deref(),
            Some("Ctrl+Shift+K")
        );
        assert_eq!(
            chord_label(Modifiers::default(), "Enter").as_deref(),
            Some("Enter")
        );
        assert_eq!(
            chord_label(m(false, false, true, false), "Tab").as_deref(),
            Some("Shift+Tab")
        );
        assert!(chord_label(m(false, true, false, false), "F4").is_some());
    }

    #[test]
    fn track_round_trips() {
        let dir = std::env::temp_dir().join(format!("snaptern-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = keys_path(&dir.join("rec.mp4"));
        let t = KeyTrack {
            version: 1,
            strokes: vec![KeyStroke {
                t: 1.5,
                keys: "Ctrl+S".into(),
            }],
        };
        t.save(&path).unwrap();
        assert_eq!(KeyTrack::load(&path).unwrap(), t);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
