//! Backdrop backgrounds (solid, gradient, mesh, procedural wallpapers, pictures), background
//! blur and the backdrop layer (background, shadow, inset, border) shared by image export,
//! the editor preview and the video compositor.

use image::RgbaImage;
use snaptern_core::{Backdrop, Background, ImageId, Rect};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Pictures that `Background::Image` refers to, keyed like `Document::images`.
pub type Images = BTreeMap<ImageId, Arc<RgbaImage>>;

/// Stable lowercase names of the built-in procedural wallpapers, in display order
/// (part of the tools contract, like the gradient preset names). The first is the default
/// that unknown `Background::Wallpaper` names fall back to.
pub fn wallpaper_names() -> &'static [&'static str] {
    &[]
}

/// Renders `bg` at `width × height`, blurred with Gaussian sigma `blur` (canvas px, 0 = off;
/// cost independent of sigma), dithered by ±0.5 LSB so gradients don't band after H.264.
/// Deterministic for the same inputs. A missing image or unknown wallpaper falls back to the
/// default preset; never panics on user data.
pub fn render_background(
    bg: &Background,
    blur: f32,
    width: u32,
    height: u32,
    images: &Images,
) -> RgbaImage {
    let _ = (bg, blur, width, height, images);
    todo!("WP2: render_background")
}

/// Small preview tile of `bg` for the backdrop picker (fast: < 2 ms at 96×60).
pub fn background_thumbnail(
    bg: &Background,
    width: u32,
    height: u32,
    images: &Images,
) -> RgbaImage {
    let _ = (bg, width, height, images);
    todo!("WP2: background_thumbnail")
}

/// Background, shadow, inset fill and border for a canvas of `width × height` with the card at
/// `frame` (usually `Backdrop::layout(..).frame`, scaled to the canvas); the content area
/// (`frame` shrunk by `inset`) is left for the caller to draw the image into through the
/// rounded mask. Used by `export`, the editor preview and the video compositor, so preview
/// equals export.
pub fn backdrop_layer(
    backdrop: &Backdrop,
    width: u32,
    height: u32,
    frame: Rect,
    images: &Images,
) -> RgbaImage {
    let _ = (backdrop, width, height, frame, images);
    todo!("WP2: backdrop_layer")
}
