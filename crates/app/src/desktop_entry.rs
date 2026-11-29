//! Linux: makes sure `com.magusoft.snaptern.desktop` exists so the app has one stable
//! identity for xdg-desktop-portal (global shortcuts, screenshots) and notifications,
//! however it was started (AppImage, tarball, autostart, terminal). Packages that install
//! the entry system-wide are left alone; otherwise a hidden (NoDisplay) entry pointing at
//! this executable is written to `~/.local/share/applications`.

use std::path::{Path, PathBuf};

pub const APP_ID: &str = "com.magusoft.snaptern";
const ICON: &[u8] = include_bytes!("../../../assets/icons/snaptern-256.png");

fn data_dirs() -> Vec<PathBuf> {
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::env::split_paths(&dirs).collect()
}

fn user_data_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
}

/// The command that starts this copy of Snaptern (the AppImage itself, not its mount).
fn exec_path() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
}

fn quote(path: &Path) -> String {
    let s = path.display().to_string();
    if s.chars()
        .any(|c| c.is_whitespace() || "\"'\\$`".contains(c))
    {
        format!(
            "\"{}\"",
            s.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('$', "\\$")
                .replace('`', "\\`")
        )
    } else {
        s
    }
}

pub fn entry_text(exec: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Snaptern\n\
         Comment=Capture and edit screenshots and screen recordings\n\
         Exec={} %F\n\
         Icon={APP_ID}\n\
         Terminal=false\n\
         NoDisplay=true\n\
         MimeType=image/png;image/jpeg;image/webp;image/bmp;image/gif;image/tiff;image/avif;image/heic;image/heif;image/jxl;\n\
         Categories=Graphics;2DGraphics;RasterGraphics;\n\
         X-Snaptern-Generated=true\n",
        quote(exec)
    )
}

/// [`ensure`], except in development builds (they'd point the entry at `target/`), where
/// `SNAPTERN_WRITE_DESKTOP_ENTRY=1` opts in. Returns whether the entry is available.
pub fn ensure_allowed() -> bool {
    if cfg!(debug_assertions) && std::env::var_os("SNAPTERN_WRITE_DESKTOP_ENTRY").is_none() {
        return data_dirs().into_iter().chain(user_data_dir()).any(|d| {
            d.join("applications")
                .join(format!("{APP_ID}.desktop"))
                .is_file()
        });
    }
    ensure()
}

/// Writes the entry (and icon) when no installed one exists. Returns whether an entry for
/// [`APP_ID`] is available afterwards. Cheap: one stat per data dir when already done.
pub fn ensure() -> bool {
    let name = format!("{APP_ID}.desktop");
    let Some(user) = user_data_dir() else {
        return false;
    };
    let user_entry = user.join("applications").join(&name);
    let system = data_dirs()
        .into_iter()
        .any(|d| d.join("applications").join(&name).is_file());
    let ours = std::fs::read_to_string(&user_entry).ok();
    let generated = ours
        .as_deref()
        .is_some_and(|t| t.contains("X-Snaptern-Generated=true"));
    if system || (ours.is_some() && !generated) {
        return true;
    }
    let Some(exec) = exec_path() else {
        return ours.is_some();
    };
    let text = entry_text(&exec);
    if ours.as_deref() == Some(text.as_str()) {
        return true;
    }
    let icon = user
        .join("icons/hicolor/256x256/apps")
        .join(format!("{APP_ID}.png"));
    let written = std::fs::create_dir_all(user_entry.parent().unwrap_or(&user))
        .and_then(|()| std::fs::write(&user_entry, &text))
        .and_then(|()| std::fs::create_dir_all(icon.parent().unwrap_or(&user)))
        .and_then(|()| {
            if icon.is_file() {
                Ok(())
            } else {
                std::fs::write(&icon, ICON)
            }
        });
    match written {
        Ok(()) => {
            log::info!("wrote {}", user_entry.display());
            // Let desktop caches notice the new entry (best effort).
            let _ = std::process::Command::new("update-desktop-database")
                .arg(user.join("applications"))
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            true
        }
        Err(e) => {
            log::warn!("writing {}: {e}", user_entry.display());
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_quotes_paths_with_spaces() {
        let t = entry_text(Path::new("/home/a b/Snaptern.AppImage"));
        assert!(t.contains("Exec=\"/home/a b/Snaptern.AppImage\" %F\n"));
        assert!(entry_text(Path::new("/opt/snaptern")).contains("Exec=/opt/snaptern %F\n"));
        assert!(t.contains("Icon=com.magusoft.snaptern\n"));
    }
}
