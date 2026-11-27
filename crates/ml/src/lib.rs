//! Offline ML features. Models load lazily on first use and are freed when idle.
//! CONTRACT (owned by the ml agent — keep these signatures stable):

use image::RgbaImage;
use snaptern_core::Rect;
use std::path::PathBuf;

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

/// Directories searched for model files, in order.
pub fn model_dirs() -> Vec<PathBuf> {
    vec![snaptern_core::settings::data_dir().join("models")]
}

/// Whether OCR models are installed.
pub fn ocr_available() -> bool {
    false
}

/// Whether a background-removal model is installed.
pub fn background_removal_available() -> bool {
    false
}

/// Recognize text lines in reading order.
pub fn recognize_text(image: &RgbaImage) -> Result<Vec<TextLine>, MlError> {
    let _ = image;
    Err(MlError::ModelMissing("ocr".into()))
}

/// Joins OCR lines into plain text (`join_lines` removes line breaks inside paragraphs).
pub fn lines_to_text(lines: &[TextLine], join_lines: bool) -> String {
    let sep = if join_lines { " " } else { "\n" };
    lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join(sep)
}

/// Decode all QR codes in the image.
pub fn decode_qr(image: &RgbaImage) -> Vec<QrCode> {
    let _ = image;
    Vec::new()
}

/// Find emails, phone numbers, card numbers… in OCR output, with pixel boxes.
pub fn find_sensitive(lines: &[TextLine]) -> Vec<SensitiveMatch> {
    let _ = lines;
    Vec::new()
}

/// Returns the image with the background made transparent.
pub fn remove_background(image: &RgbaImage) -> Result<RgbaImage, MlError> {
    let _ = image;
    Err(MlError::ModelMissing("background".into()))
}

/// Release loaded models now (also happens automatically after a few idle minutes).
pub fn release_models() {}
