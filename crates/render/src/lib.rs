//! Renders a [`Document`] (base image + annotations + backdrop) to pixels.
//! CONTRACT (owned by the render agent — keep these signatures stable):
//!
//! * [`export`] flattens a document at full resolution (crop, rotation, backdrop applied).
//! * [`CanvasRenderer`] renders the editor view at a given zoom, caching the scaled base.
//! * [`render_overlay`] renders only annotations visible at time `t` on a transparent
//!   canvas (used to burn markups into video).
//! * [`text_size`] measures text for hit-testing and text-box layout.

use image::RgbaImage;
use snaptern_core::{Annotation, AnnotationId, Document, Rect};

/// What part of the canvas to draw and at what zoom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// Canvas-space rect that is visible.
    pub source: Rect,
    /// Output pixel size.
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Default)]
pub struct CanvasRenderer {}

impl CanvasRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Draws the document into a `viewport.width × viewport.height` RGBA image.
    /// `selected` gets selection handles drawn on top. `skip` (the annotation being
    /// edited inline, e.g. text) is not drawn.
    pub fn render(
        &mut self,
        doc: &Document,
        viewport: Viewport,
        selected: Option<AnnotationId>,
        skip: Option<AnnotationId>,
    ) -> RgbaImage {
        let _ = (doc, selected, skip);
        RgbaImage::new(viewport.width, viewport.height)
    }

    /// Drop caches (call when the base image changes).
    pub fn invalidate(&mut self) {}
}

/// Full-resolution flattened output for copy/save/export.
pub fn export(doc: &Document) -> RgbaImage {
    (*doc.base).clone()
}

/// Annotations visible at `t` on a transparent `width × height` canvas.
pub fn render_overlay(
    annotations: &[Annotation],
    width: u32,
    height: u32,
    t: Option<f64>,
) -> RgbaImage {
    let _ = (annotations, t);
    RgbaImage::new(width, height)
}

/// Measured size (width, height) of `text` at `font_size` px.
pub fn text_size(text: &str, font_size: f32, bold: bool) -> (f32, f32) {
    let _ = bold;
    let lines = text.lines().count().max(1) as f32;
    let longest = text.lines().map(|l| l.chars().count()).max().unwrap_or(0) as f32;
    (longest * font_size * 0.6, lines * font_size * 1.25)
}
