//! Renders a [`Document`] (base image + annotations + backdrop) to pixels.
//! CONTRACT (owned by the render agent — keep these signatures stable):
//!
//! * [`export`] flattens a document at full resolution (crop, rotation, backdrop applied).
//! * [`CanvasRenderer`] renders the editor view at a given zoom, caching the scaled base.
//! * [`render_overlay`] renders only annotations visible at time `t` on a transparent
//!   canvas (used to burn markups into video).
//! * [`text_size`] measures text for hit-testing and text-box layout.
//!
//! Returned images contain straight-alpha sRGB pixels.

mod backdrop;
mod effects;
mod pixels;
mod text;
mod vector;

use std::sync::{Arc, Weak};

use image::{RgbaImage, imageops};
use snaptern_core::{Annotation, AnnotationId, Document, Point, Rect, Rotation, Shape, Size};

use effects::Stage;
use pixels::{Bounds, Mapping, Patch};
use vector::Painter;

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
pub struct CanvasRenderer {
    base: Option<CachedBase>,
    painter: Painter,
}

#[derive(Debug)]
struct CachedBase {
    source: Weak<RgbaImage>,
    offset: Point,
    canvas: Size,
    viewport: Viewport,
    pixels: RgbaImage,
    opaque: bool,
}

impl CanvasRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Draws the document into a `viewport.width × viewport.height` RGBA image.
    /// `selected` gets selection handles drawn on top. `skip` (the annotation being
    /// edited inline, e.g. text) is omitted, including its selection adornments.
    /// The editor view uses the original canvas coordinates regardless of export settings.
    pub fn render(
        &mut self,
        doc: &Document,
        viewport: Viewport,
        selected: Option<AnnotationId>,
        skip: Option<AnnotationId>,
    ) -> RgbaImage {
        let Some(map) = Mapping::new(viewport) else {
            let mut out = RgbaImage::new(viewport.width, viewport.height);
            pixels::checkerboard(&mut out);
            return out;
        };
        let scene = Scene::editor(doc, skip);
        let selected = selected
            .filter(|id| Some(*id) != skip)
            .and_then(|id| doc.get(id))
            .filter(|a| a.is_visible_at(None));
        let source = Arc::downgrade(&doc.base);
        render_tiles(viewport.width, viewport.height, |tile| {
            let tile_map = map.shifted(tile.x, tile.y);
            let (mut target, opaque) =
                if tile.width() == viewport.width && tile.height() == viewport.height {
                    let base = self
                        .base
                        .get_or_insert_with(|| CachedBase::new(doc, viewport, map));
                    if !base.source.ptr_eq(&source)
                        || base.offset != doc.state.base_offset
                        || base.canvas != doc.state.canvas
                        || base.viewport != viewport
                    {
                        *base = CachedBase::new(doc, viewport, map);
                    }
                    (base.pixels.clone(), base.opaque)
                } else {
                    self.base = None;
                    let mut target = RgbaImage::new(tile.width(), tile.height());
                    let opaque = scene.base(&mut target, tile_map);
                    (target, opaque)
                };
            scene.draw(
                &mut self.painter,
                &mut target,
                tile_map,
                scene.annotations.len(),
            );
            if !opaque {
                pixels::checkerboard(&mut target);
            }
            if let Some(annotation) = selected {
                self.painter.begin(&target, Mapping::IDENTITY, None);
                self.painter.selection(annotation, tile_map);
                self.painter.finish(&mut target);
            }
            target
        })
    }

    /// Drop the scaled base cache. Base replacement, viewport and canvas geometry
    /// changes are detected automatically.
    pub fn invalidate(&mut self) {
        self.base = None;
    }
}

impl CachedBase {
    fn new(doc: &Document, viewport: Viewport, map: Mapping) -> Self {
        let mut pixels = RgbaImage::new(viewport.width, viewport.height);
        let opaque = Scene::editor(doc, None).base(&mut pixels, map);
        Self {
            source: Arc::downgrade(&doc.base),
            offset: doc.state.base_offset,
            canvas: doc.state.canvas,
            viewport,
            pixels,
            opaque,
        }
    }
}

/// Full-resolution flattened output for copy/save/export.
pub fn export(doc: &Document) -> RgbaImage {
    let size = doc.state.canvas;
    let scene = Scene::editor(doc, None);
    let has_annotations = scene
        .annotations
        .iter()
        .any(|annotation| annotation.is_visible_at(None));
    // Preserve straight RGBA bytes for the common unmodified screenshot path.
    let mut flat = if !has_annotations
        && doc.state.base_offset == Point::default()
        && doc.base.dimensions() == (size.width, size.height)
    {
        (*doc.base).clone()
    } else {
        render_tiles(size.width, size.height, |tile| {
            let map = Mapping::IDENTITY.shifted(tile.x, tile.y);
            let mut target = RgbaImage::new(tile.width(), tile.height());
            scene.base(&mut target, map);
            scene.draw(
                &mut Painter::default(),
                &mut target,
                map,
                scene.annotations.len(),
            );
            target
        })
    };
    if let Some((x, y, w, h)) = doc.visible_rect().to_pixels(size)
        && (x != 0 || y != 0 || (w, h) != flat.dimensions())
    {
        flat = imageops::crop_imm(&flat, x, y, w, h).to_image();
    }
    flat = match doc.state.rotation {
        Rotation::None => flat,
        Rotation::Cw90 => imageops::rotate90(&flat),
        Rotation::Cw180 => imageops::rotate180(&flat),
        Rotation::Cw270 => imageops::rotate270(&flat),
    };
    if doc.state.backdrop.enabled && !flat.is_empty() {
        // Internally, the backdrop composites a premultiplied foreground.
        if !has_annotations
            && doc.state.base_offset == Point::default()
            && doc.base.dimensions() == (size.width, size.height)
        {
            premultiply(&mut flat);
        }
        flat = backdrop::apply(flat, &doc.state.backdrop);
        pixels::straighten(&mut flat);
    } else if has_annotations
        || doc.state.base_offset != Point::default()
        || doc.base.dimensions() != (size.width, size.height)
    {
        pixels::straighten(&mut flat);
    }
    flat
}

fn premultiply(image: &mut RgbaImage) {
    for [r, g, b, a] in image.as_mut().as_chunks_mut::<4>().0 {
        for channel in [r, g, b] {
            *channel = pixels::mul_alpha(*channel, *a);
        }
    }
}

/// Annotations visible at `t` on a transparent `width × height` canvas.
///
/// This API receives no video pixels or embedded image assets. Blur, pixelate,
/// spotlight and magnifier appear as translucent frosted placeholders, and image
/// annotations require a document to resolve their image IDs.
pub fn render_overlay(
    annotations: &[Annotation],
    width: u32,
    height: u32,
    t: Option<f64>,
) -> RgbaImage {
    let canvas = Rect::new(0.0, 0.0, width as f32, height as f32);
    let scene = Scene {
        doc: None,
        canvas,
        annotations,
        time: t,
        skip: None,
    };
    let mut painter = Painter::default();
    render_tiles(width, height, |tile| {
        let mut target = RgbaImage::new(tile.width(), tile.height());
        scene.draw(
            &mut painter,
            &mut target,
            Mapping::IDENTITY.shifted(tile.x, tile.y),
            annotations.len(),
        );
        pixels::straighten(&mut target);
        target
    })
}

/// Measured layout size (width, height) of `text` at `font_size` px.
///
/// The text origin is the top-left of the unpadded layout box. Alignment
/// positions lines within that box, and pills extend beyond it.
pub fn text_size(text: &str, font_size: f32, bold: bool) -> (f32, f32) {
    text::size(text, font_size, bold)
}

struct Scene<'a> {
    doc: Option<&'a Document>,
    canvas: Rect,
    annotations: &'a [Annotation],
    time: Option<f64>,
    skip: Option<AnnotationId>,
}

impl<'a> Scene<'a> {
    fn editor(doc: &'a Document, skip: Option<AnnotationId>) -> Self {
        Self {
            doc: Some(doc),
            canvas: doc.canvas_rect(),
            annotations: &doc.state.annotations,
            time: None,
            skip,
        }
    }

    fn base(&self, target: &mut RgbaImage, map: Mapping) -> bool {
        let Some(doc) = self.doc else { return false };
        let offset = doc.state.base_offset;
        let base = Rect::new(
            offset.x,
            offset.y,
            doc.base.width() as f32,
            doc.base.height() as f32,
        );
        pixels::place_image(
            target,
            &doc.base,
            map.rect(base),
            map.rect(self.canvas),
            1.0,
            true,
        )
    }

    fn draw(&self, painter: &mut Painter, target: &mut RgbaImage, map: Mapping, end: usize) {
        let canvas = map.rect(self.canvas);
        let output = Rect::new(0.0, 0.0, target.width() as f32, target.height() as f32);
        let Some(clip) = canvas.intersect(&output) else {
            return;
        };
        let mut stage = Stage {
            painter,
            target,
            canvas,
            map,
            clip,
        };
        stage.painter.begin(stage.target, map, Some(clip));
        for (index, annotation) in self.annotations[..end].iter().enumerate() {
            if !annotation.is_visible_at(self.time)
                || Some(annotation.id) == self.skip
                || annotation.style.opacity <= 0.0
                || !annotation.style.opacity.is_finite()
            {
                continue;
            }
            match &annotation.shape {
                Shape::Image { image_id, rect } => {
                    if let Some(image) = self.doc.and_then(|doc| doc.images.get(image_id)) {
                        stage.painter.finish(stage.target);
                        stage.image(image, *rect, &annotation.style);
                    } else {
                        continue;
                    }
                }
                Shape::Highlighter { points } => {
                    stage.painter.finish(stage.target);
                    stage.highlighter(points, &annotation.style);
                }
                shape if effects::samples_beneath(shape) => {
                    if self.doc.is_none() {
                        effects::frosted(stage.painter, shape, annotation.style.opacity);
                        continue;
                    }
                    stage.painter.finish(stage.target);
                    effects::apply(&mut stage, annotation, |target, bounds| {
                        self.sample(target, map, bounds, index)
                    });
                }
                _ => {
                    stage.painter.annotation(annotation);
                    continue;
                }
            }
            stage.painter.begin(stage.target, map, Some(clip));
        }
        stage.painter.finish(stage.target);
    }

    fn sample(&self, target: &RgbaImage, map: Mapping, bounds: Bounds, end: usize) -> Patch {
        if bounds.intersect(Bounds::image(target)) == Some(bounds) {
            return Patch::copy(target, bounds);
        }
        // Reuse the same origin and scale on the offscreen region. The prefix
        // excludes the sampling annotation itself, even when effects overlap.
        let image = render_tiles(bounds.width(), bounds.height(), |tile| {
            let map = map.shifted(bounds.x + tile.x, bounds.y + tile.y);
            let mut image = RgbaImage::new(tile.width(), tile.height());
            self.base(&mut image, map);
            self.draw(&mut Painter::default(), &mut image, map, end);
            image
        });
        Patch { bounds, image }
    }
}

/// Vello uses 16-bit device dimensions. The common path draws directly into a
/// single image. Larger outputs retain the same pixel grid across tile edges.
fn render_tiles(width: u32, height: u32, mut draw: impl FnMut(Bounds) -> RgbaImage) -> RgbaImage {
    const SIDE: u32 = 16_384;
    if width == 0 || height == 0 {
        return RgbaImage::new(width, height);
    }
    if width <= SIDE && height <= SIDE {
        return draw(Bounds {
            x: 0,
            y: 0,
            right: width as i32,
            bottom: height as i32,
        });
    }
    let mut output = RgbaImage::new(width, height);
    for y in (0..height).step_by(SIDE as usize) {
        for x in (0..width).step_by(SIDE as usize) {
            let tile = Bounds {
                x: x as i32,
                y: y as i32,
                right: x.saturating_add(SIDE).min(width) as i32,
                bottom: y.saturating_add(SIDE).min(height) as i32,
            };
            imageops::replace(&mut output, &draw(tile), i64::from(x), i64::from(y));
        }
    }
    output
}
