//! Offline ML features. Models load lazily on first use and are freed when idle.
//! CONTRACT (owned by the ml agent — keep these signatures stable):

use image::RgbaImage;
use snaptern_core::Rect;

#[derive(Debug, thiserror::Error)]
pub enum MlError {
    #[error("model not found: {0}")]
    ModelMissing(String),
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextLine {
    pub text: String,
    /// Bounding box in image pixels.
    pub bbox: Rect,
    pub confidence: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QrCode {
    pub text: String,
    pub bbox: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensitiveKind {
    Email,
    Phone,
    CardNumber,
    Iban,
    IpAddress,
    Url,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SensitiveMatch {
    pub kind: SensitiveKind,
    pub text: String,
    pub bbox: Rect,
}

mod background;
mod detection;
mod layout;
mod ocr;
mod runtime;
mod sensitive;

pub use background::{BackgroundPreference, remove_background, remove_background_with};
pub use layout::lines_to_text;
pub use ocr::{OcrOptions, recognize_text_with};
pub use runtime::{model_dirs, release_models, runtime_path};
pub use sensitive::find_sensitive;

/// Whether the detector and a default recognizer are installed.
pub fn ocr_available() -> bool {
    runtime::model("det.onnx").is_ok()
        && ["latin", "english"]
            .iter()
            .any(|name| runtime::recognizer(name).is_some())
}

pub fn background_removal_available() -> bool {
    ["birefnet-lite.onnx", "u2netp.onnx"]
        .iter()
        .any(|name| runtime::model(name).is_ok())
}

pub fn recognize_text(image: &RgbaImage) -> Result<Vec<TextLine>, MlError> {
    recognize_text_with(image, &OcrOptions::default())
}

/// Decode QR symbols, returning the axis-aligned extent of their four corners.
pub fn decode_qr(image: &RgbaImage) -> Vec<QrCode> {
    if image.width() < 21 || image.height() < 21 {
        return Vec::new();
    }
    let mut prepared = rqrr::PreparedImage::prepare(image::imageops::grayscale(image));
    prepared
        .detect_grids()
        .into_iter()
        .filter_map(|grid| {
            let (_, text) = grid.decode().ok()?;
            let xs = grid
                .bounds
                .map(|p| p.x.clamp(0, image.width() as i32) as f32);
            let ys = grid
                .bounds
                .map(|p| p.y.clamp(0, image.height() as i32) as f32);
            let (x, y) = (
                xs.into_iter().fold(f32::INFINITY, f32::min),
                ys.into_iter().fold(f32::INFINITY, f32::min),
            );
            Some(QrCode {
                text,
                bbox: Rect::new(
                    x,
                    y,
                    xs.into_iter().fold(x, f32::max) - x,
                    ys.into_iter().fold(y, f32::max) - y,
                ),
            })
        })
        .collect()
}

impl<R> From<ort::Error<R>> for MlError {
    fn from(value: ort::Error<R>) -> Self {
        Self::Other(value.to_string())
    }
}
