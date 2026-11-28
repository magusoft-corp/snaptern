//! The current desktop wallpaper as a backdrop picture (NSWorkspace on macOS,
//! `SPI_GETDESKWALLPAPER` on Windows, GNOME and KDE settings on Linux).
// Phase 0 stub: remove once the backdrop panel (WP6) uses it.
#![allow(dead_code)]

use std::path::PathBuf;

/// Path of the current desktop wallpaper image, or `None` when it can't be determined
/// (solid colour, slideshow without a current file, unsupported desktop). Never blocks
/// longer than a quick settings read.
pub fn current() -> Option<PathBuf> {
    todo!("WP6: desktop_wallpaper::current")
}
