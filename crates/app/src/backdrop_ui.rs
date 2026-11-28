//! Mapping between `snaptern_core::Backdrop` and the shared `BackdropPanel`
//! (`ui/backdrop-panel.slint`), used by the image editor and the video inspector.
// Phase 0 stub: remove once the editor (WP6) and video inspector (WP7) call into it.
#![allow(dead_code)]

use crate::{BackdropModel, BackdropTile};
use snaptern_core::{Backdrop, Background, Color};

/// Aspect ratios offered by the panel, index-aligned with its ComboBox (0 = Auto/None).
pub const ASPECTS: [Option<f32>; 8] = [
    None,
    Some(16.0 / 9.0),
    Some(9.0 / 16.0),
    Some(1.0),
    Some(4.0 / 3.0),
    Some(3.0 / 4.0),
    Some(4.0 / 5.0),
    Some(3.0 / 2.0),
];

/// Thumbnails for the panel's tabs.
#[derive(Default)]
pub struct Tiles {
    pub wallpapers: Vec<BackdropTile>,
    pub gradients: Vec<BackdropTile>,
}

/// Panel values for `backdrop`. With `short_side` (video), padding is shown as a percentage
/// of the shorter side of the (cropped) source; without it, in pixels.
pub fn model(backdrop: &Backdrop, short_side: Option<f32>) -> BackdropModel {
    let _ = (backdrop, short_side);
    todo!("WP6: backdrop_ui::model")
}

/// Wallpaper and gradient tiles (rendered once by `background_thumbnail` at 2x and cached),
/// with `selected` marked.
pub fn tiles(selected: &Background) -> Tiles {
    let _ = selected;
    todo!("WP6: backdrop_ui::tiles")
}

/// Applies one `BackdropPanel::edit(key, value)` (keys as documented in the panel); returns
/// whether `backdrop` changed. `short_side` as in [`model`].
pub fn apply(backdrop: &mut Backdrop, key: &str, value: f32, short_side: Option<f32>) -> bool {
    let _ = (backdrop, key, value, short_side);
    todo!("WP6: backdrop_ui::apply")
}

/// `BackdropPanel::pick(tab, index)` for the Wallpaper (0) and Gradient (1) tabs; the Image tab
/// is handled by the caller, which owns the image store. Returns whether `backdrop` changed.
pub fn pick(backdrop: &mut Backdrop, tab: i32, index: usize) -> bool {
    let _ = (backdrop, tab, index);
    todo!("WP6: backdrop_ui::pick")
}

/// `BackdropPanel::pick-color`: a solid background of `color`.
pub fn pick_color(backdrop: &mut Backdrop, color: Color) -> bool {
    let _ = (backdrop, color);
    todo!("WP6: backdrop_ui::pick_color")
}

/// `BackdropPanel::shuffle`: a new seed for a `Background::Mesh`; no-op for other kinds.
pub fn shuffle(backdrop: &mut Backdrop) -> bool {
    let _ = backdrop;
    todo!("WP6: backdrop_ui::shuffle")
}
