//! Conversions between `image` buffers and Slint images.

use image::RgbaImage;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

pub fn to_slint(img: &RgbaImage) -> Image {
    let buffer =
        SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(img.as_raw(), img.width(), img.height());
    Image::from_rgba8(buffer)
}

/// Two pixel buffers that take turns being shown, for a canvas redrawn on every pointer move.
///
/// Writing into the one that is no longer on screen is a single copy; a fresh Slint buffer
/// is built pixel by pixel, which costs ~10 ms per frame at Retina size in debug builds.
#[derive(Default)]
pub struct FrameBuffers {
    shown: Option<SharedPixelBuffer<Rgba8Pixel>>,
    spare: Option<SharedPixelBuffer<Rgba8Pixel>>,
}

impl FrameBuffers {
    pub fn image(&mut self, img: &RgbaImage) -> Image {
        let buf = match self.spare.take() {
            Some(mut buf) if buf.width() == img.width() && buf.height() == img.height() => {
                buf.make_mut_bytes().copy_from_slice(img.as_raw());
                buf
            }
            _ => SharedPixelBuffer::clone_from_slice(img.as_raw(), img.width(), img.height()),
        };
        let image = Image::from_rgba8(buf.clone());
        self.spare = self.shown.replace(buf);
        image
    }
}

/// Opens any supported image (PNG, JPEG, WebP, AVIF, HEIC/HEIF, JPEG XL, BMP, GIF, TIFF).
pub fn load(path: &std::path::Path) -> anyhow::Result<RgbaImage> {
    Ok(snaptern_media::image_codec::open_image(path)?)
}
