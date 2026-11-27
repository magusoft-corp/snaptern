//! Conversions between `image` buffers and Slint images.

use image::RgbaImage;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

pub fn to_slint(img: &RgbaImage) -> Image {
    let buffer =
        SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(img.as_raw(), img.width(), img.height());
    Image::from_rgba8(buffer)
}

/// Downscaled copy whose longest side is at most `max_side` (for thumbnails).
pub fn thumbnail(img: &RgbaImage, max_side: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let scale = (max_side as f32 / w.max(h) as f32).min(1.0);
    if scale >= 1.0 {
        return img.clone();
    }
    image::imageops::thumbnail(
        img,
        ((w as f32 * scale).round() as u32).max(1),
        ((h as f32 * scale).round() as u32).max(1),
    )
}

pub fn load(path: &std::path::Path) -> anyhow::Result<RgbaImage> {
    Ok(image::open(path)?.into_rgba8())
}
