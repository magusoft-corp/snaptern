//! Offline ML features. Models load lazily on first use and are freed when idle.
//! CONTRACT (owned by the ml agent — keep these signatures stable):
//!
//! * [`PersonStage::look`] gives the webcam bubble its person matte and auto-centred view
//!   per frame; [`PersonMatter`] is the stateful video matte underneath it.
//!
//! Speech (16 kHz mono f32 from `read`, which fills the buffer and returns how many samples
//! it wrote, 0 at the end; one streaming pass holding at most ~30 s of audio; `progress`
//! gets 0–1 and returning false stops early with what was done so far):
//! - `SPEECH_SAMPLE_RATE: u32`, `SpeechEngine { Parakeet, Whisper }` with `label()`, and
//!   `speech_engine() -> Option<SpeechEngine>` (Parakeet, else Whisper, else none installed).
//! - `ModelFile { name, url, sha256, size }`, `PARAKEET_DIR`, `PARAKEET_FILES`,
//!   `PARAKEET_CREDIT` (CC BY 4.0 attribution) and `parakeet_install_dir()` (where the app
//!   downloads the model).
//! - `Transcript { words, speech, engine, language }`: words in absolute seconds with their
//!   punctuation, voice-detection regions in seconds, the engine used and an ISO 639-1 guess.
//! - `detect_speech(read, total_seconds, progress) -> Vec<(f64, f64)>`: voice detection
//!   only, no model needed.
//! - `transcribe_speech(read, total_seconds, progress) -> Result<Transcript, MlError>`:
//!   voice detection, then the speech transcribed with the best installed engine
//!   (`MlError::ModelMissing` when there is none).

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
mod captions;
mod detection;
mod layout;
mod ocr;
mod parakeet;
mod person;
mod runtime;
mod sensitive;
mod speech;

pub use background::{
    BackgroundPreference, remove_background, remove_background_with, subject_matte,
    subject_matte_with,
};
pub use captions::{
    CaptionSegment, SAMPLE_RATE as CAPTION_SAMPLE_RATE, captions_available, transcribe,
    transcribe_stream,
};
pub use layout::lines_to_text;
pub use ocr::{OcrOptions, recognize_text_with};
pub use person::{PersonLook, PersonMatter, PersonStage, person_matting_available};
pub use runtime::{model_dirs, release_models, runtime_path};
pub use sensitive::find_sensitive;
pub use speech::{
    ModelFile, PARAKEET_CREDIT, PARAKEET_DIR, PARAKEET_FILES, SPEECH_SAMPLE_RATE, SpeechEngine,
    Transcript, detect_speech, parakeet_install_dir, speech_engine, transcribe_speech,
};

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
            let corners = grid.bounds.map(|p| (p.x as f32, p.y as f32));
            Some(QrCode {
                text,
                bbox: pixel_bounds(corners, image.dimensions()),
            })
        })
        .collect()
}

impl<R> From<ort::Error<R>> for MlError {
    fn from(value: ort::Error<R>) -> Self {
        Self::Other(value.to_string())
    }
}

fn pixel_bounds(points: [(f32, f32); 4], size: (u32, u32)) -> Rect {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0f32, 0f32);
    for (px, py) in points {
        let (x, y) = (px.clamp(0., w), py.clamp(0., h));
        left = left.min(x);
        right = right.max(x);
        top = top.min(y);
        bottom = bottom.max(y);
    }
    Rect::new(left, top, right - left, bottom - top)
}
