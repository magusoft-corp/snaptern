//! The current desktop wallpaper as a backdrop picture (NSWorkspace on macOS,
//! `SPI_GETDESKWALLPAPER` on Windows, GNOME and KDE settings on Linux).

use std::path::PathBuf;

/// Path of the current desktop wallpaper image, or `None` when it can't be determined
/// (solid colour, slideshow without a current file, unsupported desktop). Never blocks
/// longer than a quick settings read.
pub fn current() -> Option<PathBuf> {
    platform().filter(|p| p.is_file())
}

#[cfg(target_os = "macos")]
fn platform() -> Option<PathBuf> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSScreen, NSWorkspace};
    let mtm = MainThreadMarker::new()?;
    #[allow(unused_unsafe)]
    let url = unsafe {
        let screen = NSScreen::mainScreen(mtm)?;
        NSWorkspace::sharedWorkspace().desktopImageURLForScreen(&screen)?
    };
    #[allow(unused_unsafe)]
    let path = unsafe { url.path() }?;
    Some(PathBuf::from(path.to_string()))
}

#[cfg(windows)]
fn platform() -> Option<PathBuf> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETDESKWALLPAPER, SystemParametersInfoW,
    };
    let mut buffer = [0u16; 1024];
    // SAFETY: the buffer outlives the call and its length is passed in characters.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buffer.len() as u32,
            buffer.as_mut_ptr().cast(),
            0,
        )
    };
    if ok == 0 {
        return None;
    }
    let len = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    (len > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..len])))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform() -> Option<PathBuf> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase();
    if desktop.contains("kde") {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?
            .join("plasma-org.kde.plasma.desktop-appletsrc");
        if let Some(path) = std::fs::read_to_string(config)
            .ok()
            .and_then(|text| kde_wallpaper(&text))
        {
            return Some(path);
        }
    }
    gsettings_wallpaper()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn gsettings(schema: &str, key: &str) -> Option<String> {
    let output = std::process::Command::new("gsettings")
        .args(["get", schema, key])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn gsettings_wallpaper() -> Option<PathBuf> {
    let dark = gsettings("org.gnome.desktop.interface", "color-scheme")
        .is_some_and(|v| v.contains("dark"));
    let keys: &[(&str, &str)] = if dark {
        &[
            ("org.gnome.desktop.background", "picture-uri-dark"),
            ("org.gnome.desktop.background", "picture-uri"),
        ]
    } else {
        &[("org.gnome.desktop.background", "picture-uri")]
    };
    keys.iter()
        .chain(&[
            ("org.cinnamon.desktop.background", "picture-uri"),
            ("org.mate.background", "picture-filename"),
        ])
        .filter_map(|(schema, key)| gsettings(schema, key))
        .filter_map(|value| uri_path(value.trim_matches(['\'', '"'])))
        .find(|p| p.is_file())
}

/// `file:///a%20b.jpg` or a plain absolute path → path.
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
fn uri_path(value: &str) -> Option<PathBuf> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let raw = match value.strip_prefix("file://") {
        Some(rest) => rest,
        None if value.starts_with('/') => value,
        None => return None,
    };
    Some(PathBuf::from(percent_decode(raw)))
}

#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&text[i + 1..i + 3], 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// First `Image=` of an `org.kde.image` wallpaper section in Plasma's applet config.
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
fn kde_wallpaper(config: &str) -> Option<PathBuf> {
    let mut in_image = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            in_image = line.contains("[Wallpaper][org.kde.image][General]");
            continue;
        }
        if in_image
            && let Some(value) = line.strip_prefix("Image=")
            && let Some(path) = uri_path(value)
        {
            return Some(path);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_uris() {
        assert_eq!(
            uri_path("file:///home/me/My%20Pictures/sky.jpg"),
            Some(PathBuf::from("/home/me/My Pictures/sky.jpg"))
        );
        assert_eq!(
            uri_path("/usr/share/a.png"),
            Some(PathBuf::from("/usr/share/a.png"))
        );
        assert_eq!(uri_path(""), None);
        assert_eq!(uri_path("none"), None);
    }

    #[test]
    fn parses_plasma_config() {
        let config = "[Containments][1][General]\nImage=file:///wrong.png\n\
            [Containments][1][Wallpaper][org.kde.image][General]\n\
            Image=file:///usr/share/wallpapers/Next/contents/images/1920x1080.png\n";
        assert_eq!(
            kde_wallpaper(config),
            Some(PathBuf::from(
                "/usr/share/wallpapers/Next/contents/images/1920x1080.png"
            ))
        );
        assert_eq!(kde_wallpaper("[Other]\nImage=/x.png\n"), None);
    }
}
