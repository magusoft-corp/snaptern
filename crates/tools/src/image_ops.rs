//! Image operations (image agent). CONTRACT: signatures and serde shapes are stable.

use crate::spec::{BackdropSpec, ImageSpec};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// ----- capture -------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DisplayEntry {
    pub id: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
    pub primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WindowEntry {
    pub id: u32,
    pub title: String,
    pub app_name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Connected displays.
pub fn list_displays() -> anyhow::Result<Vec<DisplayEntry>> {
    todo!()
}

/// Top-level windows (empty on Wayland).
pub fn list_windows() -> anyhow::Result<Vec<WindowEntry>> {
    todo!()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ScreenshotParams {
    /// "screen" (primary or `display`), "all" (every display side by side), "window"
    /// (`window` id; not on Wayland) or "region" (`region`, logical desktop pixels).
    pub target: String,
    #[serde(default)]
    pub display: Option<u32>,
    #[serde(default)]
    pub window: Option<u32>,
    #[serde(default)]
    pub region: Option<[i32; 4]>,
    /// Seconds to wait first.
    #[serde(default)]
    pub delay: Option<f32>,
    /// Window shadow for window captures (default true).
    #[serde(default)]
    pub shadow: Option<bool>,
    /// Applied to the capture before saving.
    #[serde(default)]
    pub spec: Option<ImageSpec>,
    /// .png, .jpg or .webp; default a PNG in the output folder.
    #[serde(default)]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ImageResult {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    /// Notes for the caller (e.g. unresolved text targets that were skipped).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

pub fn screenshot(params: &ScreenshotParams) -> anyhow::Result<ImageResult> {
    let _ = params;
    todo!()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct WebpageParams {
    pub url: String,
    /// Viewport width in CSS px (default 1440).
    #[serde(default)]
    pub width: Option<u32>,
    /// Viewport height (default 900).
    #[serde(default)]
    pub height: Option<u32>,
    /// Capture the whole scrollable page.
    #[serde(default)]
    pub full_page: bool,
    /// Device scale factor (default 2 for crisp marketing images).
    #[serde(default)]
    pub scale: Option<f32>,
    /// Extra wait after load, in seconds.
    #[serde(default)]
    pub wait: Option<f32>,
    #[serde(default)]
    pub spec: Option<ImageSpec>,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

/// Screenshot of a web page with a local headless Chrome/Chromium/Edge.
pub fn capture_webpage(params: &WebpageParams) -> anyhow::Result<ImageResult> {
    let _ = params;
    todo!()
}

// ----- editing -------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AnnotateParams {
    pub input: PathBuf,
    pub spec: ImageSpec,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

/// Applies annotations, crop, backdrop and scale; resolves text targets with OCR.
pub fn annotate(params: &AnnotateParams) -> anyhow::Result<ImageResult> {
    let _ = params;
    todo!()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BeautifyParams {
    pub input: PathBuf,
    #[serde(default)]
    pub backdrop: BackdropSpec,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

/// Puts the image on a gradient backdrop with padding, rounded corners and shadow.
pub fn beautify(params: &BeautifyParams) -> anyhow::Result<ImageResult> {
    let _ = params;
    todo!()
}

/// Names of the built-in backdrop gradients.
pub fn backdrop_presets() -> Vec<String> {
    todo!()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ComposeParams {
    pub inputs: Vec<PathBuf>,
    /// "row", "column" or "grid" (default "row").
    #[serde(default)]
    pub layout: Option<String>,
    /// Gap between images in px (default 32).
    #[serde(default)]
    pub gap: Option<f32>,
    #[serde(default)]
    pub backdrop: Option<BackdropSpec>,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

/// Several images on one canvas (before/after, feature grids).
pub fn compose(params: &ComposeParams) -> anyhow::Result<ImageResult> {
    let _ = params;
    todo!()
}

// ----- analysis ------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TextBox {
    pub text: String,
    /// `[x, y, width, height]` in image pixels.
    pub rect: [f32; 4],
    pub confidence: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct OcrParams {
    pub input: PathBuf,
    /// Only lines containing this text (case-insensitive).
    #[serde(default)]
    pub find: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct OcrResult {
    pub text: String,
    pub lines: Vec<TextBox>,
}

pub fn ocr(params: &OcrParams) -> anyhow::Result<OcrResult> {
    let _ = params;
    todo!()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RedactParams {
    pub input: PathBuf,
    /// Any of "email", "phone", "card", "iban", "ip", "url" (default: all but url).
    #[serde(default)]
    pub kinds: Option<Vec<String>>,
    /// Extra texts to hide (case-insensitive).
    #[serde(default)]
    pub texts: Vec<String>,
    /// "blur", "pixelate" or "redact" (solid box, default).
    #[serde(default)]
    pub style: Option<String>,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RedactResult {
    #[serde(flatten)]
    pub image: ImageResult,
    pub hidden: Vec<TextBox>,
}

/// Finds and hides sensitive text (emails, phone and card numbers…).
pub fn redact(params: &RedactParams) -> anyhow::Result<RedactResult> {
    let _ = params;
    todo!()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RemoveBackgroundParams {
    pub input: PathBuf,
    /// "fast" (U²-Netp) or "quality" (BiRefNet when installed).
    #[serde(default)]
    pub quality: Option<String>,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

pub fn remove_background(params: &RemoveBackgroundParams) -> anyhow::Result<ImageResult> {
    let _ = params;
    todo!()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct QrResult {
    pub text: String,
    pub rect: [f32; 4],
}

pub fn decode_qr(input: &std::path::Path) -> anyhow::Result<Vec<QrResult>> {
    let _ = input;
    todo!()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ContrastResult {
    pub ratio: f32,
    pub wcag_aa: bool,
    pub wcag_aaa: bool,
    pub apca_lc: f32,
}

/// WCAG and APCA contrast of two `#RRGGBB` colors.
pub fn contrast(foreground: &str, background: &str) -> anyhow::Result<ContrastResult> {
    let _ = (foreground, background);
    todo!()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ConvertParams {
    pub input: PathBuf,
    /// .png, .jpg, .webp or .snaptern (editable project); the extension picks the format.
    pub output: PathBuf,
    #[serde(default)]
    pub quality: Option<u8>,
    /// Longest side in px.
    #[serde(default)]
    pub max_size: Option<u32>,
}

/// Converts images and renders `.snaptern` projects to images (and back).
pub fn convert(params: &ConvertParams) -> anyhow::Result<ImageResult> {
    let _ = params;
    todo!()
}
