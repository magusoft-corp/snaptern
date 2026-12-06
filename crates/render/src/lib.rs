//! Renders a [`Document`] (base image + annotations + backdrop) to pixels.
//! CONTRACT (owned by the render agent — keep these signatures stable):
//!
//! * [`export`] flattens a document at full resolution (crop, rotation, backdrop applied).
//! * [`CanvasRenderer`] renders the editor view at a given zoom, caching the scaled base.
//!   [`CanvasRenderer::render`] returns an owned image; [`CanvasRenderer::frame`]
//!   returns the same pixels borrowed from the cache (no 8 MB copy per 1080p frame).
//! * [`render_overlay`] renders only annotations visible at time `t` on a transparent
//!   canvas (used to burn markups into video).
//! * [`text_size`] measures text for hit-testing and text-box layout.
//! * [`warm_up`] loads fonts on the calling thread ahead of the first text frame.
//! * [`render_background`], [`background_thumbnail`], [`backdrop_layer`] and
//!   [`wallpaper_names`] draw every `Background` kind and the backdrop layer (WP2);
//!   [`content_mask`] is the coverage of the content inside the card, as [`frame_content`]
//!   applies it.
//! * [`Compositor`] composes styled video frames from [`ComposeSpec`] + [`FrameState`];
//!   [`apply_markups`] burns markups into a source frame; [`cursor_sprite`] draws the
//!   vector cursors (WP3).
//! * [`draw_captions`] draws one- or two-line captions at the bottom and step notes as a
//!   banner at the top of a composed frame; [`draw_keystroke_at`] places the shortcut label
//!   above them.
//! * [`draw_camera`] / [`draw_camera_look`] draw the webcam bubble (blurred or removed
//!   background from a person matte; `snaptern_core::framing` finds the view);
//!   [`put_behind`] blurs or replaces the background of a still image from its matte.
//!
//! Returned images contain straight-alpha sRGB pixels.
//!
//! # Editor usage
//!
//! Keep one [`CanvasRenderer`] per editor window and call `render`/`frame` on every
//! change with the current [`Document`]. There is nothing to invalidate by hand:
//!
//! * The renderer remembers the visible annotations of the previous frame. When only
//!   some of them changed (a drag, a handle move, a style tweak, typing, undo of a
//!   single edit), it recomposes just the region they covered before and after,
//!   grown by any blur, pixelate or magnifier above them that samples those pixels.
//!   Dragging one annotation in a 1080p view with ~20 others takes about 1–3 ms.
//! * Selection handles and `skip` changes are diffed the same way.
//! * Panning by whole device pixels at the same scale keeps the pixels still in view
//!   and composes only the newly exposed edges.
//! * Any other `viewport` change (zoom, window resize), the canvas size, the base image
//!   or `base_offset` recomposes the whole view (tens of ms at 1080p). Adding or
//!   replacing an embedded image (`doc.images`) also recomposes everything.
//!
//! For a live drag, mutate the annotation in the document and call `frame` again;
//! no special drag API is needed. [`CanvasRenderer::invalidate`] only frees memory.

mod backdrop;
mod background;
mod camera;
mod compose;
mod cursor;
mod editor;
mod effects;
mod keystroke;
mod pixels;
mod text;
mod vector;

use image::{RgbaImage, imageops};
use snaptern_core::{Annotation, AnnotationId, Document, Point, Rect, Rotation, Shape};

pub use background::{
    Images, backdrop_layer, background_thumbnail, content_mask, edge_color, frame_content,
    render_background, wallpaper_names,
};
pub use camera::{
    Behind, CameraLook, camera_rect, camera_scene, draw_camera, draw_camera_look, put_behind,
};
pub use compose::{ComposeSpec, Compositor, FrameState, apply_markups};
pub use cursor::{CursorSprite, cursor_sprite};
pub use keystroke::{
    display_label, draw_caption, draw_captions, draw_keystroke, draw_keystroke_at,
    draw_text_overlays,
};

use editor::EditorCache;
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
    cache: Option<EditorCache>,
    /// Frame for viewports the cache cannot hold (degenerate or larger than one tile).
    uncached: Option<RgbaImage>,
    painter: Painter,
}

impl CanvasRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Draws the document into a `viewport.width × viewport.height` RGBA image.
    /// `selected` gets selection handles drawn on top. `skip` (the annotation being
    /// edited inline, e.g. text) is omitted, including its selection adornments.
    /// The editor view uses the original canvas coordinates regardless of export settings.
    ///
    /// Repeated calls with the same viewport only recompose what changed; see
    /// [`CanvasRenderer::frame`] to also skip the copy of the returned image.
    pub fn render(
        &mut self,
        doc: &Document,
        viewport: Viewport,
        selected: Option<AnnotationId>,
        skip: Option<AnnotationId>,
    ) -> RgbaImage {
        self.frame(doc, viewport, selected, skip).clone()
    }

    /// Same pixels as [`CanvasRenderer::render`], borrowed from the renderer's cache.
    ///
    /// The frame stays valid until the next call. While the viewport, base image and
    /// canvas size stay the same, the cost is proportional to the area that changed.
    pub fn frame(
        &mut self,
        doc: &Document,
        viewport: Viewport,
        selected: Option<AnnotationId>,
        skip: Option<AnnotationId>,
    ) -> &RgbaImage {
        let scene = Scene::editor(doc, skip);
        let selected = selected
            .filter(|id| Some(*id) != skip)
            .and_then(|id| doc.get(id))
            .filter(|a| a.is_visible_at(None));
        let map = Mapping::new(viewport).filter(|_| {
            (1..=TILE_SIDE).contains(&viewport.width) && (1..=TILE_SIDE).contains(&viewport.height)
        });
        let Some(map) = map else {
            self.cache = None;
            return self.uncached.insert(render_uncached(
                &mut self.painter,
                &scene,
                viewport,
                selected,
            ));
        };
        self.uncached = None;
        let reused = self.cache.as_mut().is_some_and(|cache| {
            cache.matches(doc, viewport)
                || cache.scroll(doc, viewport, map, &scene, &mut self.painter)
        });
        if !reused {
            // Release the old buffers before allocating new ones.
            self.cache = None;
            self.cache = Some(EditorCache::new(
                doc,
                viewport,
                map,
                &scene,
                &mut self.painter,
            ));
        }
        let cache = self.cache.as_mut().expect("cache was just filled");
        cache.frame(doc, &scene, &mut self.painter, selected)
    }

    /// Drop the scaled base and editor composition caches. Base replacement, viewport and canvas geometry
    /// changes are detected automatically.
    pub fn invalidate(&mut self) {
        self.cache = None;
        self.uncached = None;
    }
}

fn render_uncached(
    painter: &mut Painter,
    scene: &Scene<'_>,
    viewport: Viewport,
    selected: Option<&Annotation>,
) -> RgbaImage {
    let Some(map) = Mapping::new(viewport) else {
        let mut out = RgbaImage::new(viewport.width, viewport.height);
        pixels::checkerboard(&mut out);
        return out;
    };
    render_tiles(viewport.width, viewport.height, |tile| {
        let tile_map = map.shifted(tile.x, tile.y);
        let mut target = RgbaImage::new(tile.width(), tile.height());
        let opaque = scene.base(&mut target, tile_map);
        scene.draw(painter, &mut target, tile_map, scene.annotations.len());
        if !opaque {
            pixels::checkerboard(&mut target);
        }
        if let Some(annotation) = selected {
            painter.begin(&target, Mapping::IDENTITY, None);
            painter.selection(annotation, tile_map);
            painter.finish(&mut target);
        }
        target
    })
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
            pixels::premultiply_image(&mut flat);
        }
        flat = backdrop::apply(flat, &doc.state.backdrop, &doc.images);
        pixels::straighten(&mut flat);
    } else if has_annotations
        || doc.state.base_offset != Point::default()
        || doc.base.dimensions() != (size.width, size.height)
    {
        pixels::straighten(&mut flat);
    }
    flat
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
    render_overlay_with(&mut Painter::default(), annotations, width, height, t)
}

/// [`render_overlay`] with a painter kept by the caller, so glyphs and buffers are reused
/// between calls (text rasterising dominates a fresh painter's cost).
pub(crate) fn render_overlay_with(
    painter: &mut Painter,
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
    render_tiles(width, height, |tile| {
        let mut target = RgbaImage::new(tile.width(), tile.height());
        scene.draw(
            painter,
            &mut target,
            Mapping::IDENTITY.shifted(tile.x, tile.y),
            annotations.len(),
        );
        pixels::straighten(&mut target);
        target
    })
}

/// Loads fonts and shaping state for the calling thread, which otherwise happens
/// on the first frame that contains text. Call it on the render thread while
/// idle (e.g. right after startup) to keep the first editor frame fast.
pub fn warm_up() {
    text::warm_up();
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
        stage.painter.begin(stage.target, map, Some(canvas));
        for (index, annotation) in self.annotations[..end].iter().enumerate() {
            if !annotation.is_visible_at(self.time)
                || Some(annotation.id) == self.skip
                || annotation.style.opacity <= 0.0
                || !annotation.style.opacity.is_finite()
            {
                continue;
            }
            // Cull in device coordinates so partial redraws skip distant outlines and text.
            let bounds = vector::affected_bounds(annotation, self.canvas);
            if map.rect(bounds).inflate(2.0).intersect(&clip).is_none() {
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
                _ if annotation.style.shadow => {
                    stage.painter.finish(stage.target);
                    stage.shadowed(annotation);
                }
                _ => {
                    stage.painter.annotation(annotation);
                    continue;
                }
            }
            stage.painter.begin(stage.target, map, Some(canvas));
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

/// [`render_tiles`] split into full-width bands drawn on `threads` threads.
/// Bands start on multiples of 64 rows, so the pixel grid matches the single-tile render.
fn render_bands(
    width: u32,
    height: u32,
    threads: usize,
    draw: impl Fn(Bounds) -> RgbaImage + Sync,
) -> RgbaImage {
    if threads <= 1 || width > TILE_SIDE {
        return render_tiles(width, height, draw);
    }
    let band = height
        .div_ceil(threads as u32)
        .next_multiple_of(64)
        .min(TILE_SIDE);
    let bands: Vec<Bounds> = (0..height)
        .step_by(band as usize)
        .map(|y| Bounds {
            x: 0,
            y: y as i32,
            right: width as i32,
            bottom: y.saturating_add(band).min(height) as i32,
        })
        .collect();
    let parts: Vec<RgbaImage> = std::thread::scope(|scope| {
        let draw = &draw;
        let handles: Vec<_> = bands
            .iter()
            .map(|&b| scope.spawn(move || draw(b)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("band render panicked"))
            .collect()
    });
    let mut raw = Vec::with_capacity(width as usize * height as usize * 4);
    for part in parts {
        raw.extend_from_slice(part.as_raw());
    }
    RgbaImage::from_raw(width, height, raw).expect("bands cover the image")
}

/// Vello uses 16-bit device dimensions. The common path draws directly into a
/// single image. Larger outputs retain the same pixel grid across tile edges.
const TILE_SIDE: u32 = 16_384;

fn render_tiles(width: u32, height: u32, mut draw: impl FnMut(Bounds) -> RgbaImage) -> RgbaImage {
    const SIDE: u32 = TILE_SIDE;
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
    let whole = Bounds::image(&output);
    render_region(&mut output, whole, draw);
    output
}

/// Draws `region` of `output` in tiles and leaves the pixels outside it alone.
fn render_region(
    output: &mut RgbaImage,
    region: Bounds,
    mut draw: impl FnMut(Bounds) -> RgbaImage,
) {
    const SIDE: i32 = TILE_SIDE as i32;
    for y in (region.y..region.bottom).step_by(SIDE as usize) {
        for x in (region.x..region.right).step_by(SIDE as usize) {
            let tile = Bounds {
                x,
                y,
                right: x.saturating_add(SIDE).min(region.right),
                bottom: y.saturating_add(SIDE).min(region.bottom),
            };
            imageops::replace(output, &draw(tile), i64::from(x), i64::from(y));
        }
    }
}
