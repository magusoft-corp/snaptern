//! Snaptern operations for automation, shared by the `snaptern-cli` command line and the
//! `snaptern-mcp` Model Context Protocol server (agents creating screenshots, annotated
//! marketing graphics and videos).
//!
//! CONTRACT (lead-owned; implementers may add fields/functions, not rename or remove):
//!
//! * Every operation is a plain function taking a `…Params` struct (serde + JSON Schema
//!   via `schemars`, so the MCP server can publish it as a tool input schema unchanged)
//!   and returning a `…Result` struct (serde) or an error.
//! * Inputs and outputs are files. Output paths are optional: when omitted, a file is
//!   created in [`default_output_dir`] with a descriptive unique name and returned.
//! * Coordinates are image pixels of the input (origin top-left). Instead of
//!   coordinates, annotations can target text found by OCR ([`spec::Target::Text`]), so
//!   an agent can say "circle the Pricing button" without measuring pixels.
//! * Nothing here opens a window. Screen capture/recording need a graphical session.
//!
//! Modules:
//! * [`spec`] — the JSON annotation/backdrop/overlay specification (owned by the image agent).
//! * [`image_ops`] — screenshots, annotate, beautify, compose, OCR, redact, background
//!   removal, QR, web page capture, color contrast (image agent).
//! * [`video_ops`] — record, probe, trim/cut, annotate with timed overlays, export
//!   MP4/WebM/GIF, frames (video agent).
//! * [`voice_ops`] — the account's ElevenLabs voices and the narration in another voice
//!   (the only operations that go online; they upload nothing without `confirm_upload`).
//! * `bin/cli.rs`, `bin/mcp.rs` — thin front ends (CLI/MCP agent).

pub mod agent;
pub mod cli;
pub mod export;
pub mod image_ops;
pub mod spec;
pub mod video_ops;
pub mod voice_ops;

use std::path::{Path, PathBuf};

/// Where outputs go when no path is given: `$SNAPTERN_OUTPUT_DIR`, else
/// `<pictures>/Snaptern Agent` (created on demand).
pub fn default_output_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("SNAPTERN_OUTPUT_DIR") {
        return PathBuf::from(dir);
    }
    snaptern_core::settings::default_save_dir()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir)
        .join("Snaptern Agent")
}

/// `output` if given, else a new unique path `<default_output_dir>/<stem>-<timestamp>.<ext>`.
/// Creates the parent directory.
pub fn output_path(output: Option<&Path>, stem: &str, ext: &str) -> anyhow::Result<PathBuf> {
    let path = match output {
        Some(p) => p.to_path_buf(),
        None => {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            default_output_dir().join(format!("{stem}-{stamp}.{ext}"))
        }
    };
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)?;
    }
    Ok(path)
}

/// Small preview of an image file for MCP image content (PNG, longest side ≤ `max`).
pub fn preview_png(path: &Path, max: u32) -> anyhow::Result<Vec<u8>> {
    let img = snaptern_media::image_codec::open_image(path)?;
    let (w, h) = img.dimensions();
    let scale = (max as f32 / w.max(h).max(1) as f32).min(1.0);
    let thumb = image::imageops::thumbnail(
        &img,
        ((w as f32 * scale) as u32).max(1),
        ((h as f32 * scale) as u32).max(1),
    );
    let mut out = std::io::Cursor::new(Vec::new());
    thumb.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

pub mod mcp;
