//! Settings window. Owner: home-settings-video agent.
use crate::app::App;
use slint::ComponentHandle;
use snaptern_core::settings::Theme as AppTheme;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

pub fn open(app: &Rc<App>) {
    let _ = app;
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
        list.borrow_mut().push(Box::new(move |mode| match weak.upgrade() {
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
        if !reveal_native(&path) {
            if let Some(parent) = path.parent() {
                let _ = open::that_detached(parent);
            }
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
    let mac = cfg!(target_os = "macos");
    accelerator
        .split('+')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            let label = match part.to_ascii_lowercase().as_str() {
                "cmdorctrl" | "commandorcontrol" | "cmdorcontrol" | "commandorctrl" => {
                    if mac { "⌘" } else { "Ctrl" }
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
                    if mac { "⌃" } else { "Ctrl" }
                }
                "alt" | "option" => {
                    if mac { "⌥" } else { "Alt" }
                }
                "shift" => {
                    if mac { "⇧" } else { "Shift" }
                }
                "space" => "Space",
                "enter" | "return" => "↩",
                "backspace" => "⌫",
                "delete" => "⌦",
                "tab" => "⇥",
                "up" | "arrowup" => "↑",
                "down" | "arrowdown" => "↓",
                "left" | "arrowleft" => "←",
                "right" | "arrowright" => "→",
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
    let _ = app;
    let w = crate::SettingsWindow::new().unwrap();
    shot("settings", w.window(), 900, 600);
}
