//! Conversions between `image` buffers and Slint images.

use image::RgbaImage;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

pub fn to_slint(img: &RgbaImage) -> Image {
    let buffer =
        SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(img.as_raw(), img.width(), img.height());
    Image::from_rgba8(buffer)
}

/// Opens any supported image (PNG, JPEG, WebP, AVIF, HEIC/HEIF, JPEG XL, BMP, GIF, TIFF).
pub fn load(path: &std::path::Path) -> anyhow::Result<RgbaImage> {
    Ok(snaptern_media::image_codec::open_image(path)?)
}
