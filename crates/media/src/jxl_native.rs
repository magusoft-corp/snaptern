//! JPEG XL through a statically linked libjxl (feature `libjxl`, enabled for macOS, whose
//! bundled FFmpeg is built without libjxl). Also several times faster than going through
//! FFmpeg, since nothing is spawned or piped.

use crate::MediaError;
use image::RgbaImage;
use jpegxl_rs::encode::{EncoderFrame, EncoderSpeed};
use jpegxl_rs::{ThreadsRunner, decode::PixelFormat, decoder_builder, encoder_builder};

fn err(e: impl std::fmt::Display) -> MediaError {
    MediaError::Image(format!("JPEG XL: {e}"))
}

pub(crate) fn encode(img: &RgbaImage, distance: f32, opaque: bool) -> Result<Vec<u8>, MediaError> {
    let runner = ThreadsRunner::default();
    let lossless = distance <= 0.0;
    let mut enc = encoder_builder()
        .has_alpha(!opaque)
        .lossless(lossless)
        .uses_original_profile(lossless)
        .quality(distance.max(0.0))
        .speed(EncoderSpeed::Squirrel)
        .parallel_runner(&runner)
        .build()
        .map_err(err)?;
    let (w, h) = img.dimensions();
    if opaque {
        let rgb: Vec<u8> = img
            .as_raw()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        enc.encode_frame(&EncoderFrame::new(&rgb).num_channels(3), w, h)
    } else {
        enc.encode_frame(&EncoderFrame::new(img.as_raw()).num_channels(4), w, h)
    }
    .map_err(err)
}

pub(crate) fn decode(data: &[u8]) -> Result<RgbaImage, MediaError> {
    let runner = ThreadsRunner::default();
    let dec = decoder_builder()
        .pixel_format(PixelFormat {
            num_channels: 4,
            ..PixelFormat::default()
        })
        .parallel_runner(&runner)
        .build()
        .map_err(err)?;
    let (meta, pixels) = dec.decode_with::<u8>(data).map_err(err)?;
    RgbaImage::from_raw(meta.width, meta.height, pixels)
        .ok_or_else(|| err("unexpected pixel buffer size"))
}
