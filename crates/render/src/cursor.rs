//! Original vector cursor shapes (white outline, dark fill, soft shadow), rasterised on demand
//! and cached per (shape, size). No Apple or Microsoft artwork.

use image::RgbaImage;

/// A rasterised cursor and the position of its hot spot inside the image.
#[derive(Debug, Clone)]
pub struct CursorSprite {
    pub image: RgbaImage,
    /// Hot spot in image pixels (the tip for the arrow, the centre for the crosshair).
    pub hotspot: (f32, f32),
}

/// Cursor `shape` (a `snaptern_core::cursor::shape` id; unknown ids draw the arrow) rendered
/// `height` pixels tall, shadow included in the image. Cached; repeated calls are cheap.
pub fn cursor_sprite(shape: u8, height: f32) -> CursorSprite {
    let _ = (shape, height);
    todo!("WP3: cursor_sprite")
}
