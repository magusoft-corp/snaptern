use crate::{MlError, detection::normalized, runtime};
use image::{
    GrayImage, RgbaImage,
    imageops::{self, FilterType},
};
use ort::value::Tensor;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundPreference {
    /// Prefer BiRefNet-lite when installed, otherwise U²-Netp.
    #[default]
    Quality,
    /// Use only the 320-pixel U²-Netp model.
    Fast,
}

pub fn remove_background(image: &RgbaImage) -> Result<RgbaImage, MlError> {
    remove_background_with(image, BackgroundPreference::Quality)
}

/// The subject of `image` as a soft matte (255 = subject) at the model's resolution, for
/// blurring or replacing what is behind it (`snaptern_render::put_behind`).
pub fn subject_matte(image: &RgbaImage) -> Result<GrayImage, MlError> {
    subject_matte_with(image, BackgroundPreference::Quality)
}

pub fn subject_matte_with(
    image: &RgbaImage,
    preference: BackgroundPreference,
) -> Result<GrayImage, MlError> {
    if image.is_empty() {
        return Err(MlError::Other("empty image".into()));
    }
    let quality = (preference == BackgroundPreference::Quality)
        .then(|| runtime::model("birefnet-lite.onnx").ok())
        .flatten();
    let (path, side, logits) = match quality {
        Some(path) => (path, 1024, true),
        None => (runtime::model("u2netp.onnx")?, 320, false),
    };
    let mask = mask(image, &path, side, logits)?;
    // A subpixel Gaussian softens the model boundary before bilinear upsampling.
    Ok(imageops::blur(&mask, 0.45))
}

pub fn remove_background_with(
    image: &RgbaImage,
    preference: BackgroundPreference,
) -> Result<RgbaImage, MlError> {
    if image.is_empty() {
        return Ok(image.clone());
    }
    let soft = subject_matte_with(image, preference)?;
    let alpha = imageops::resize(&soft, image.width(), image.height(), FilterType::Triangle);
    let mut result = image.clone();
    for (p, &a) in result.pixels_mut().zip(alpha.as_raw()) {
        p[3] = ((u16::from(p[3]) * u16::from(a) + 127) / 255) as u8;
    }
    Ok(result)
}

/// The model's `side × side` foreground mask of `image`; `logits` = BiRefNet output.
fn mask(
    image: &RgbaImage,
    path: &std::path::Path,
    side: u32,
    logits: bool,
) -> Result<GrayImage, MlError> {
    let resized = imageops::resize(image, side, side, FilterType::Triangle);
    // rembg scales U²-Netp RGB by the image peak before ImageNet normalization.
    let divisor = if logits {
        255.
    } else {
        f32::from(
            resized
                .pixels()
                .flat_map(|p| &p.0[..3])
                .max()
                .copied()
                .unwrap_or(1)
                .max(1),
        )
    };
    let data = normalized(&resized, divisor, false);
    runtime::with_models(|models| {
        let session = models.session(path)?;
        let input = Tensor::from_array(([1, 3, side as usize, side as usize], data))?;
        let outputs = session.run(ort::inputs![input])?;
        let (shape, values) = outputs[0].try_extract_tensor::<f32>()?;
        if shape[..] != [1, 1, i64::from(side), i64::from(side)] {
            return Err(MlError::Other(format!("unexpected mask shape {shape:?}")));
        }
        let (lo, hi) = if logits {
            (0., 1.)
        } else {
            values
                .iter()
                .copied()
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), x| {
                    (a.min(x), b.max(x))
                })
        };
        let bytes = values
            .iter()
            .map(|&v| {
                let p = if logits {
                    1. / (1. + (-v).exp())
                } else if hi - lo > 1e-6 {
                    (v - lo) / (hi - lo)
                } else {
                    v
                };
                (p.clamp(0., 1.) * 255.).round() as u8
            })
            .collect();
        Ok(GrayImage::from_raw(side, side, bytes).unwrap())
    })
}
