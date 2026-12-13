//! Video frame compositor: crop, backdrop, zoom camera, styled cursor, click effects and
//! accumulation motion blur. One `Compositor` serves the editor preview and export.
//!
//! Geometry: the backdrop layout is computed for the cropped source and scaled uniformly
//! into the output ("canvas"). The camera maps an output pixel `o` to the canvas point
//! `q = (o + 0.5) / z + origin`; the background stays static while the card (shadow, inset,
//! content, border) is resampled through that transform. Rows are processed in chunks on a
//! small persistent worker pool; every buffer is allocated up front or on the first frame.

use std::fmt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::background::Images;
use crate::effects;
use crate::pixels::{self, Bounds, Mapping, Patch, straighten};
use crate::vector::{self, Painter};
use image::RgbaImage;
use snaptern_core::motion::{Camera, CursorState};
use snaptern_core::video::{ClickEffect, CursorStyle, MotionStyle, ZoomScope};
use snaptern_core::{Annotation, Backdrop, Color, CornerStyle, Document, Rect, Shape};

/// Everything that stays constant for a whole export or preview session.
#[derive(Debug, Clone)]
pub struct ComposeSpec {
    /// Decoded source frame size.
    pub source: (u32, u32),
    /// Visible part of the source in source pixels.
    pub crop: Option<Rect>,
    /// Lengths in source pixels; scaled uniformly with the output.
    pub backdrop: Backdrop,
    /// Output canvas size (even numbers for H.264).
    pub output: (u32, u32),
    pub images: Images,
    /// Size, click effect and colour of the styled cursor.
    pub cursor: CursorStyle,
}

/// Per-frame inputs, from `CameraTrack::at` / `CursorPath::at` at this and the previous
/// output frame (the previous values drive motion blur).
#[derive(Debug, Clone, Copy)]
pub struct FrameState {
    pub camera: Camera,
    pub prev_camera: Option<Camera>,
    /// `None` = draw no cursor (mode Recorded or Hidden, or no track).
    pub cursor: Option<CursorState>,
    pub prev_cursor: Option<CursorState>,
    pub blur: MotionStyle,
    /// Preview quality: bilinear resampling, no motion blur.
    pub fast: bool,
}

/// Natural cursor height in source pixels at `CursorStyle::size == 1`.
const CURSOR_UNITS: f32 = 24.0;
/// Most sub-frames a blurred camera move accumulates.
const MAX_SUBFRAMES: usize = 8;
/// Most sub-positions of a blurred cursor.
const MAX_CURSOR_SAMPLES: usize = 40;
/// Rows per unit of work handed to a thread.
const CHUNK_ROWS: usize = 24;
/// Worker threads including the caller.
const MAX_THREADS: usize = 6;

/// Caches the background-plus-shadow, corner mask and cursor sprites for one [`ComposeSpec`].
pub struct Compositor {
    spec: ComposeSpec,
    out: RgbaImage,
    geo: Geometry,
    layers: Option<Layers>,
    pool: pool::Pool,
    scratch: Vec<Mutex<Scratch>>,
    taps: Vec<Taps>,
    epoch: u64,
    sprites: Vec<Sprite>,
    cursor: CursorLayer,
    /// Copies opaque rows of pixel-for-pixel frames instead of filtering them. The result
    /// is the same; tests turn it off to compare against the filter.
    copy_unit_rows: bool,
}

impl fmt::Debug for Compositor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Compositor")
            .field("spec", &self.spec)
            .field("threads", &self.pool.threads())
            .finish_non_exhaustive()
    }
}

impl Compositor {
    /// Prepares caches for `spec` (the expensive part; done once per session).
    pub fn new(spec: ComposeSpec) -> Self {
        let geo = Geometry::new(&spec);
        let threads = if geo.h < 64 {
            1
        } else {
            std::thread::available_parallelism()
                .map_or(1, usize::from)
                .min(MAX_THREADS)
        };
        let scratch = (0..threads)
            .map(|_| {
                Mutex::new(Scratch {
                    row: vec![0; geo.w * 4],
                    sum: vec![0; geo.w * 4 * CHUNK_ROWS],
                    lines: Lines {
                        data: vec![0.0; geo.w * 4 * 4],
                        acc: vec![0.0; geo.w * 4],
                        // A busy Windows worker can miss every resampled row
                        // during warm-up. Reserve a source span for each worker
                        // before scheduling chunks (at most four taps per column).
                        #[cfg(windows)]
                        source: Vec::with_capacity((spec.source.0 as usize).min(geo.w * 4) * 4),
                        #[cfg(not(windows))]
                        source: Vec::new(),
                        keys: [(u64::MAX, 0); 4],
                    },
                })
            })
            .collect();
        Self {
            out: RgbaImage::new(spec.output.0, spec.output.1),
            taps: vec![Taps::default(); geo.w * MAX_SUBFRAMES],
            epoch: 0,
            geo,
            layers: None,
            pool: pool::Pool::new(threads),
            scratch,
            sprites: Vec::new(),
            cursor: CursorLayer::default(),
            copy_unit_rows: true,
            spec,
        }
    }

    pub fn output_size(&self) -> (u32, u32) {
        self.spec.output
    }

    /// Where the cropped source lands in the output for `camera`, as a fraction of the output
    /// size (it extends past 0–1 while zoomed). The inverse of what [`Self::frame_into`]
    /// draws, for hit testing and editing overlays.
    pub fn content_in_output(&self, camera: Camera, scope: ZoomScope) -> Rect {
        let geo = &self.geo;
        let r = geo.view(camera, scope).1.rect_out(geo.content.rect);
        let (w, h) = (geo.w.max(1) as f32, geo.h.max(1) as f32);
        Rect::new(r.x / w, r.y / h, r.width / w, r.height / h)
    }

    /// Composes one frame into `out` (`output_size` RGBA, straight alpha): with
    /// `ZoomScope::Frame` the camera zooms the whole card (content, corners, inset, shadow)
    /// over the static background; with `ZoomScope::Video` the card stays at rest and only
    /// the video inside it is zoomed. The cursor is drawn in camera space; motion blur
    /// accumulates K sub-frames when the camera moved more than one pixel. With scale 1, no backdrop and no cursor the output equals
    /// the source exactly. No allocation per frame after warm-up.
    pub fn frame_into(&mut self, source: &RgbaImage, state: &FrameState, out: &mut [u8]) {
        let geo = &self.geo;
        assert_eq!(
            out.len(),
            geo.w * geo.h * 4,
            "output buffer must be output_size RGBA"
        );
        if geo.w == 0 || geo.h == 0 {
            return;
        }
        if source.width() == 0 || source.height() == 0 {
            out.fill(0);
            return;
        }
        if self.layers.is_none() {
            self.layers = Some(Layers::new(&self.spec, geo, source));
        }
        let src = Source::new(source, &self.spec, geo);

        let scope = state.blur.scope;
        let (card, current) = geo.view(state.camera, scope);
        let previous = state.prev_camera.map(|camera| geo.view(camera, scope).1);
        let mut samples = [current; MAX_SUBFRAMES];
        let count = match previous {
            Some(previous) if !state.fast => {
                geo.subframes(previous, current, &state.blur, &mut samples)
            }
            _ => 1,
        };
        let samples = &samples[..count];
        let cards_buf;
        let cards = if scope == ZoomScope::Video {
            cards_buf = [card; MAX_SUBFRAMES];
            &cards_buf[..count]
        } else {
            samples
        };

        let still = cards.iter().all(Xform::is_identity);
        let identity = count == 1 && current.is_identity();
        let base = if still && geo.enabled {
            Base::Composite
        } else if identity && src.is_plain_copy(geo) {
            Base::Copy
        } else {
            Base::Background
        };
        let filter = if count > 1 || state.fast {
            Filter::Bilinear
        } else {
            let footprint = src.kx / current.z;
            if footprint < 0.999 {
                Filter::CatmullRom
            } else if footprint > 1.5 {
                Filter::Super
            } else {
                Filter::Bilinear
            }
        };
        let separable = matches!(filter, Filter::Bilinear | Filter::CatmullRom);
        if separable {
            let (lo, hi) = (src.x0 as i32, src.x1 as i32 - 1);
            for (xf, taps) in samples.iter().zip(self.taps.chunks_mut(geo.w)) {
                for (x, taps) in taps.iter_mut().enumerate() {
                    let sx = src.sx(xf, x as f32);
                    *taps = if filter == Filter::CatmullRom {
                        Taps::new(sx, lo, hi)
                    } else {
                        Taps::bilinear(sx, src.x0, src.x1, lo, hi)
                    };
                }
            }
        }
        // Every column reads one source pixel when the content is shown at its own size on
        // whole pixels, as in a styled export at rest.
        let unit = self.copy_unit_rows
            && filter == Filter::Bilinear
            && count == 1
            && self.taps[..geo.w].iter().all(|taps| taps.w[2] == 0.0);
        self.epoch += 1;

        let cursor_state = state
            .cursor
            .filter(|c| c.opacity > 0.0 || c.click.is_some());
        self.cursor.active = false;
        if let Some(cursor) = cursor_state {
            let prev_cursor = state.prev_cursor.zip(previous).filter(|_| !state.fast);
            let clip = match scope {
                ZoomScope::Video => geo.content.rect,
                ZoomScope::Frame => Rect::new(0.0, 0.0, geo.w as f32, geo.h as f32),
            };
            prepare_cursor(
                &mut self.cursor,
                &mut self.sprites,
                &self.spec,
                geo,
                &cursor,
                current,
                prev_cursor,
                &state.blur,
                clip,
            );
        }

        let job = Job {
            geo,
            layers: self.layers.as_ref().expect("layers were just built"),
            src: &src,
            subframes: cards,
            samples,
            base,
            filter,
            taps: &self.taps,
            separable,
            unit,
            epoch: self.epoch,
            cursor: &self.cursor,
            scratch: &self.scratch,
            out: OutPtr(out.as_mut_ptr()),
            next: AtomicUsize::new(0),
        };
        self.pool.run(&|worker| job.work(worker));
    }

    /// Same as [`Compositor::frame_into`], into an internal buffer.
    pub fn frame(&mut self, source: &RgbaImage, state: &FrameState) -> &RgbaImage {
        let mut out = std::mem::take(&mut self.out);
        self.frame_into(source, state, &mut out);
        self.out = out;
        &self.out
    }
}

/// Draws the markups visible at source time `t` onto the decoded source frame in place,
/// including blur, pixelate and spotlight (they sample `source`), so they zoom with the content.
///
/// Without such an effect only the area the markups cover is touched: the rest of the
/// frame is neither copied nor converted.
pub fn apply_markups(source: &mut RgbaImage, markups: &[Annotation], t: f64) {
    if source.is_empty() || !markups.iter().any(|a| a.is_visible_at(Some(t))) {
        MARKUP_LAYER.take();
        return;
    }
    let drawn = || {
        markups.iter().filter(|a| {
            a.is_visible_at(Some(t)) && a.style.opacity > 0.0 && a.style.opacity.is_finite()
        })
    };
    if drawn().any(|a| effects::samples_beneath(&a.shape)) {
        return apply_markups_whole(source, markups, t);
    }
    let frame = Bounds::image(source);
    let canvas = Rect::new(0.0, 0.0, source.width() as f32, source.height() as f32);
    let Some(damage) = drawn()
        .map(|a| vector::affected_bounds(a, canvas))
        .reduce(|a, b| a.union(&b))
        .and_then(|area| Bounds::of(area.inflate(2.0)).intersect(frame))
    else {
        return;
    };
    // The patch is larger than the damage so shadows and antialiasing at its edge see the
    // same neighbourhood as a whole-frame draw (the editor repaints the same way).
    let area = damage
        .inflate(MARKUP_HALO, MARKUP_HALO)
        .intersect(frame)
        .unwrap_or(frame);
    let scene = crate::Scene {
        doc: None,
        canvas,
        annotations: markups,
        time: Some(t),
        skip: None,
    };
    let map = Mapping::IDENTITY.shifted(area.x, area.y);
    // The highlighter multiplies with what is beneath it; everything else is source-over,
    // so drawing it on transparent pixels once and blending that layer gives the same frame.
    if drawn().all(|a| !matches!(a.shape, Shape::Highlighter { .. })) {
        MARKUP_LAYER.with_borrow_mut(|layer| {
            let size = source.dimensions();
            let current = layer.as_ref().is_some_and(|l| {
                l.size == size && l.bounds == damage && l.drawn.iter().eq(drawn())
            });
            if !current {
                let mut patch = RgbaImage::new(area.width(), area.height());
                with_painter(|painter| scene.draw(painter, &mut patch, map, markups.len()));
                let local = Bounds {
                    x: damage.x - area.x,
                    y: damage.y - area.y,
                    right: damage.right - area.x,
                    bottom: damage.bottom - area.y,
                };
                let image = Patch::copy(&patch, local).image;
                *layer = Some(MarkupLayer {
                    drawn: drawn().cloned().collect(),
                    size,
                    bounds: damage,
                    runs: pixels::visible_runs(&image),
                    image,
                });
            }
            if let Some(l) = layer {
                pixels::blend_layer(source, &l.image, &l.runs, l.bounds);
            }
        });
        return;
    }
    MARKUP_LAYER.take();
    let mut patch = Patch::copy(source, area).image;
    pixels::premultiply_image(&mut patch);
    with_painter(|painter| scene.draw(painter, &mut patch, map, markups.len()));
    straighten(&mut patch);
    pixels::blit(source, &patch, area, damage);
}

/// Source-over markups drawn on transparent pixels (premultiplied), cropped to the area
/// they change, and what they were drawn from. Video markups mostly stay the same from one
/// frame to the next, so playback and export draw them once per change instead of per frame.
struct MarkupLayer {
    drawn: Vec<Annotation>,
    size: (u32, u32),
    bounds: Bounds,
    image: RgbaImage,
    runs: Vec<(u32, u32, u32)>,
}

thread_local! {
    static MARKUP_LAYER: std::cell::RefCell<Option<MarkupLayer>> =
        const { std::cell::RefCell::new(None) };
}

/// Device pixels around the damaged area that a markup patch also renders.
const MARKUP_HALO: i32 = 24;

/// Whole-frame markup pass for effects that sample the frame beneath them.
fn apply_markups_whole(source: &mut RgbaImage, markups: &[Annotation], t: f64) {
    let doc = Document::new(source.clone());
    let scene = crate::Scene {
        doc: Some(&doc),
        canvas: doc.canvas_rect(),
        annotations: markups,
        time: Some(t),
        skip: None,
    };
    pixels::premultiply_image(source);
    with_painter(|painter| scene.draw(painter, source, Mapping::IDENTITY, markups.len()));
    straighten(source);
}

/// Runs `draw` with this thread's markup painter, which keeps the shadows of one frame
/// for the next.
fn with_painter(draw: impl FnOnce(&mut Painter)) {
    thread_local! {
        static PAINTER: std::cell::RefCell<Painter> = std::cell::RefCell::default();
    }
    PAINTER.with_borrow_mut(|painter| {
        painter.casts.get_or_insert_default().advance();
        draw(painter);
    });
}

// ---------------------------------------------------------------------------------------------
// Geometry

#[derive(Debug, Clone, Copy, PartialEq)]
struct Xform {
    z: f32,
    ox: f32,
    oy: f32,
}

impl Xform {
    const IDENTITY: Xform = Xform {
        z: 1.0,
        ox: 0.0,
        oy: 0.0,
    };

    fn is_identity(&self) -> bool {
        (self.z - 1.0).abs() < 1e-6 && self.ox.abs() < 1e-4 && self.oy.abs() < 1e-4
    }

    /// Output-space rectangle covered by canvas rect `r`.
    fn rect_out(&self, r: Rect) -> Rect {
        Rect::new(
            (r.x - self.ox) * self.z,
            (r.y - self.oy) * self.z,
            r.width * self.z,
            r.height * self.z,
        )
    }

    fn point_out(&self, x: f32, y: f32) -> (f32, f32) {
        ((x - self.ox) * self.z, (y - self.oy) * self.z)
    }

    /// Output pixel columns `[a, b)` whose centres can touch canvas span `[c0, c1]`.
    fn span(&self, c0: f32, c1: f32, origin: f32, limit: usize) -> (usize, usize) {
        let a = ((c0 - origin) * self.z - 1.0).floor().max(0.0) as usize;
        let b = ((c1 - origin) * self.z + 1.0)
            .ceil()
            .clamp(0.0, limit as f32) as usize;
        (a.min(limit), b.max(a.min(limit)))
    }
}

/// A rounded rectangle prepared for signed-distance coverage.
#[derive(Debug, Clone, Copy)]
struct RRect {
    rect: Rect,
    cx: f32,
    cy: f32,
    hx: f32,
    hy: f32,
    r: f32,
    continuous: bool,
}

impl RRect {
    fn new(rect: Rect, radius: f32, continuous: bool) -> Self {
        let max = rect.width.min(rect.height) * 0.5;
        // Continuous corners spread their curve over a longer edge, like Apple's squircles.
        let r = if continuous {
            (radius * 1.28).min(max)
        } else {
            radius.min(max)
        }
        .max(0.0);
        Self {
            rect,
            cx: rect.x + rect.width * 0.5,
            cy: rect.y + rect.height * 0.5,
            hx: rect.width * 0.5 - r,
            hy: rect.height * 0.5 - r,
            r,
            continuous: continuous && r > 0.0,
        }
    }

    /// Coverage of a pixel centred at canvas `(x, y)` whose footprint is `1 / z` canvas units.
    #[inline]
    fn coverage(&self, x: f32, y: f32, z: f32) -> f32 {
        let dx = (x - self.cx).abs() - self.hx;
        let dy = (y - self.cy).abs() - self.hy;
        let d = if dx > 0.0 && dy > 0.0 {
            if self.continuous {
                let (u, v) = (dx * dx, dy * dy);
                (u * u + v * v).sqrt().sqrt()
            } else {
                dx.hypot(dy)
            }
        } else {
            dx.max(dy)
        } - self.r;
        (0.5 - d * z).clamp(0.0, 1.0)
    }
}

#[derive(Debug)]
struct Geometry {
    w: usize,
    h: usize,
    enabled: bool,
    /// Visible source rectangle in `spec.source` pixels.
    crop: Rect,
    /// Rest-state card and image rectangles in output pixels.
    frame: RRect,
    content: RRect,
    inset: Option<[f32; 4]>,
    border: Option<(RRect, [f32; 4])>,
    /// Canvas area the shadow can touch (empty without a shadow).
    shadow: Rect,
}

impl Geometry {
    fn new(spec: &ComposeSpec) -> Self {
        let (w, h) = (spec.output.0 as usize, spec.output.1 as usize);
        let full = Rect::new(0.0, 0.0, spec.source.0 as f32, spec.source.1 as f32);
        let crop = spec
            .crop
            .and_then(|c| c.intersect(&full))
            .filter(|c| c.width >= 1.0 && c.height >= 1.0)
            .unwrap_or(full);
        let backdrop = &spec.backdrop;
        let (cw, ch, frame, content) = layout(backdrop, crop.width.max(1.0), crop.height.max(1.0));
        let scale = (w as f32 / cw).min(h as f32 / ch);
        let (dx, dy) = ((w as f32 - cw * scale) * 0.5, (h as f32 - ch * scale) * 0.5);
        let map = |r: Rect| {
            Rect::new(
                r.x * scale + dx,
                r.y * scale + dy,
                r.width * scale,
                r.height * scale,
            )
        };
        let (frame, content) = (map(frame), map(content));
        let enabled = backdrop.enabled;
        let continuous = enabled && backdrop.corner_style == CornerStyle::Continuous;
        let radius = if enabled {
            backdrop.corner_radius.max(0.0) * scale
        } else {
            0.0
        };
        let inset = (content.x - frame.x).max(0.0);
        let border = backdrop
            .border
            .filter(|b| enabled && b.width > 0.0 && b.color.a > 0)
            .map(|b| {
                let width = b.width * scale;
                (
                    RRect::new(
                        frame.inflate(-width.min(frame.width * 0.5)),
                        (radius - width).max(0.0),
                        continuous,
                    ),
                    premul(b.color),
                )
            });
        let shadow = shadow_params(backdrop, crop, scale)
            .map(|s| {
                frame
                    .translate(s.dx, s.dy)
                    .inflate(s.sigma * 3.0 + 1.0)
                    .union(&frame)
            })
            .unwrap_or_default();
        Self {
            w,
            h,
            enabled,
            crop,
            frame: RRect::new(frame, radius, continuous),
            content: RRect::new(content, (radius - inset).max(0.0), continuous),
            inset: (enabled && inset > 0.0).then_some([0.0; 4]),
            border,
            shadow,
        }
    }

    /// The card transform and the transform the video is sampled through for `camera`.
    /// `Frame` moves both together; `Video` keeps the card at rest and zooms the video
    /// inside the content rectangle, the visible window kept within the video.
    fn view(&self, camera: Camera, scope: ZoomScope) -> (Xform, Xform) {
        match scope {
            ZoomScope::Frame => {
                let xf = self.xform(camera);
                (xf, xf)
            }
            ZoomScope::Video => (Xform::IDENTITY, self.content_xform(camera)),
        }
    }

    /// Sampling transform that shows `1 / scale` of the content inside the content rectangle.
    fn content_xform(&self, camera: Camera) -> Xform {
        let z = if camera.scale.is_finite() {
            camera.scale.max(1.0)
        } else {
            1.0
        };
        if z == 1.0 {
            return Xform::IDENTITY;
        }
        let (vx, vy) = visible_centre(camera);
        let content = self.content.rect;
        let axis = |c0: f32, size: f32, target: f32| {
            let window = size / z;
            let centre = (c0 + target * size).clamp(c0 + window * 0.5, c0 + size - window * 0.5);
            centre - window * 0.5 - c0 / z
        };
        Xform {
            z,
            ox: axis(content.x, content.width, vx),
            oy: axis(content.y, content.height, vy),
        }
    }

    /// Camera to output transform: the visible source rectangle's centre is brought as close
    /// to the middle as the card allows; while the zoomed window is larger than the card it
    /// stays centred on the card, so padding melts away continuously as the zoom grows.
    fn xform(&self, camera: Camera) -> Xform {
        let z = if camera.scale.is_finite() {
            camera.scale.max(1.0)
        } else {
            1.0
        };
        let (vx, vy) = visible_centre(camera);
        let content = self.content.rect;
        let frame = self.frame.rect;
        let axis = |target: f32, f0: f32, f1: f32, size: f32| {
            let window = size / z;
            let centre = if window <= f1 - f0 {
                target.clamp(f0 + window * 0.5, f1 - window * 0.5)
            } else {
                (f0 + f1) * 0.5
            };
            centre - window * 0.5
        };
        let ox = axis(
            content.x + vx * content.width,
            frame.x,
            frame.right(),
            self.w as f32,
        );
        let oy = axis(
            content.y + vy * content.height,
            frame.y,
            frame.bottom(),
            self.h as f32,
        );
        if z == 1.0 && ox.abs() < 1e-3 && oy.abs() < 1e-3 {
            return Xform::IDENTITY;
        }
        Xform { z, ox, oy }
    }

    /// Fills `out` with the sub-frame cameras of a blurred move and returns their number
    /// (1 = no blur). The shutter is centred on the current frame.
    fn subframes(
        &self,
        previous: Xform,
        current: Xform,
        style: &MotionStyle,
        out: &mut [Xform; MAX_SUBFRAMES],
    ) -> usize {
        let frame = self.frame.rect;
        let corners = [
            (frame.x, frame.y),
            (frame.right(), frame.y),
            (frame.x, frame.bottom()),
            (frame.right(), frame.bottom()),
        ];
        let moved = |(x, y): (f32, f32)| {
            let (ax, ay) = previous.point_out(x, y);
            let (bx, by) = current.point_out(x, y);
            (ax - bx).hypot(ay - by)
        };
        let displacement = corners.into_iter().map(moved).fold(0.0, f32::max);
        if displacement.is_nan() || displacement <= 1.0 {
            return 1;
        }
        let centre = frame.center();
        let pan = moved((centre.x, centre.y)).min(displacement);
        let zoom_share = 1.0 - pan / displacement;
        let amount = style.blur.max(0.0)
            * (zoom_share * style.blur_zoom.max(0.0)
                + (1.0 - zoom_share) * style.blur_pan.max(0.0));
        // Longer smears would show separate sub-frames; cap at 2.5 pixels per sub-frame.
        let max_travel = 2.5 * MAX_SUBFRAMES as f32;
        let shutter = amount.clamp(0.0, 1.0).min(max_travel / displacement);
        let travel = displacement * shutter;
        if travel.is_nan() || travel < 1.0 {
            return 1;
        }
        let count = ((travel * 0.5).ceil() as usize).clamp(2, MAX_SUBFRAMES);
        let (w, h) = (self.w as f32, self.h as f32);
        let centre_of = |x: &Xform| (x.ox + w * 0.5 / x.z, x.oy + h * 0.5 / x.z);
        let (pc, cc) = (centre_of(&previous), centre_of(&current));
        let ratio = current.z / previous.z;
        for (index, slot) in out.iter_mut().take(count).enumerate() {
            let t = 1.0 + shutter * ((index as f32 + 0.5) / count as f32 - 0.5);
            let z = (previous.z * ratio.powf(t)).max(1.0);
            let cx = pc.0 + (cc.0 - pc.0) * t;
            let cy = pc.1 + (cc.1 - pc.1) * t;
            *slot = Xform {
                z,
                ox: cx - w * 0.5 / z,
                oy: cy - h * 0.5 / z,
            };
        }
        count
    }

    /// Output area where anything but the static background can appear under `xf`.
    fn active_out(&self, xf: &Xform, base: Base) -> Rect {
        let card = if base == Base::Composite {
            self.content.rect
        } else if self.shadow.is_empty() {
            self.frame.rect
        } else {
            self.shadow
        };
        xf.rect_out(card).inflate(1.0)
    }
}

/// [`Backdrop::layout`] for a `w × h` crop: canvas size and the card and content rectangles.
fn layout(backdrop: &Backdrop, w: f32, h: f32) -> (f32, f32, Rect, Rect) {
    let l = backdrop.layout(w.round().max(1.0) as u32, h.round().max(1.0) as u32);
    (
        l.canvas.width as f32,
        l.canvas.height as f32,
        l.frame,
        l.content,
    )
}

/// Centre of the source area the camera shows (0–1, kept inside the source).
fn visible_centre(camera: Camera) -> (f32, f32) {
    let c = camera.visible().center();
    (c.x, c.y)
}

struct ShadowParams {
    dx: f32,
    dy: f32,
    sigma: f32,
    opacity: f32,
}

/// Shadow offset, softness and opacity in output pixels, matching `backdrop::apply` for the
/// strength-only form.
fn shadow_params(backdrop: &Backdrop, crop: Rect, scale: f32) -> Option<ShadowParams> {
    if !backdrop.enabled {
        return None;
    }
    let params = match backdrop.shadow_style {
        Some(style) => {
            let (sin, cos) = style.angle.to_radians().sin_cos();
            ShadowParams {
                dx: cos * style.distance * scale,
                dy: sin * style.distance * scale,
                sigma: style.blur.max(0.0) * scale,
                opacity: style.opacity.clamp(0.0, 1.0),
            }
        }
        None => {
            let strength = backdrop.shadow.clamp(0.0, 1.0);
            let sigma = (crop.width.min(crop.height) * 0.04).clamp(5.0, 32.0)
                * (0.7 + strength * 0.55)
                * scale;
            ShadowParams {
                dx: 0.0,
                dy: sigma * 0.67,
                sigma,
                opacity: strength * 0.68,
            }
        }
    };
    (params.opacity > 0.0).then_some(params)
}

// ---------------------------------------------------------------------------------------------
// Cached layers

struct Layers {
    /// Premultiplied static background, output size.
    background: Vec<u8>,
    /// Background with the rest-state shadow over it.
    composite: Vec<u8>,
    /// Shadow alpha over `geo.shadow` (rounded out to whole pixels).
    shadow: Vec<u8>,
    shadow_x: i32,
    shadow_y: i32,
    shadow_w: usize,
    shadow_h: usize,
    /// Inset fill, premultiplied (resolved from the first frame when `inset_color` is None).
    inset: [f32; 4],
    opaque: bool,
}

impl Layers {
    fn new(spec: &ComposeSpec, geo: &Geometry, first: &RgbaImage) -> Self {
        let (w, h) = (geo.w, geo.h);
        let background = render_background_layer(spec, geo);
        let opaque = background.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
        let (shadow_x, shadow_y) = (geo.shadow.x.floor() as i32, geo.shadow.y.floor() as i32);
        let shadow_w = (geo.shadow.right().ceil() as i32 - shadow_x).max(0) as usize;
        let shadow_h = (geo.shadow.bottom().ceil() as i32 - shadow_y).max(0) as usize;
        let shadow = if shadow_w > 0 && shadow_h > 0 {
            render_shadow_alpha(spec, geo, shadow_x, shadow_y, shadow_w, shadow_h)
        } else {
            Vec::new()
        };
        let mut composite = background.clone();
        for y in 0..shadow_h {
            let cy = shadow_y + y as i32;
            if !(0..h as i32).contains(&cy) {
                continue;
            }
            for x in 0..shadow_w {
                let cx = shadow_x + x as i32;
                if !(0..w as i32).contains(&cx) {
                    continue;
                }
                let a = shadow[y * shadow_w + x];
                if a > 0 {
                    let i = (cy as usize * w + cx as usize) * 4;
                    darken(&mut composite[i..i + 4], f32::from(a) / 255.0);
                }
            }
        }
        let inset = spec
            .backdrop
            .inset_color
            .map(premul)
            .unwrap_or_else(|| edge_average(first, spec, geo));
        Self {
            background,
            composite,
            shadow,
            shadow_x,
            shadow_y,
            shadow_w,
            shadow_h,
            inset,
            opaque,
        }
    }

    /// Bilinear shadow alpha (0..1) at canvas point `(x, y)`.
    #[inline]
    fn shadow_at(&self, x: f32, y: f32) -> f32 {
        let u = x - 0.5 - self.shadow_x as f32;
        let v = y - 0.5 - self.shadow_y as f32;
        if u < -1.0 || v < -1.0 || u >= self.shadow_w as f32 || v >= self.shadow_h as f32 {
            return 0.0;
        }
        let (x0, y0) = (u.floor(), v.floor());
        let (fx, fy) = (u - x0, v - y0);
        let (x0, y0) = (x0 as i32, y0 as i32);
        let get = |x: i32, y: i32| {
            if x < 0 || y < 0 || x >= self.shadow_w as i32 || y >= self.shadow_h as i32 {
                0.0
            } else {
                f32::from(self.shadow[y as usize * self.shadow_w + x as usize])
            }
        };
        let top = get(x0, y0) + (get(x0 + 1, y0) - get(x0, y0)) * fx;
        let bottom = get(x0, y0 + 1) + (get(x0 + 1, y0 + 1) - get(x0, y0 + 1)) * fx;
        (top + (bottom - top) * fy) / 255.0
    }
}

/// The backdrop background at output size: the same renderer as image backdrops
/// (wallpapers, meshes, gradients, pictures), blurred in output pixels.
fn render_background_layer(spec: &ComposeSpec, geo: &Geometry) -> Vec<u8> {
    let (w, h) = (geo.w as u32, geo.h as u32);
    if !geo.enabled {
        // Transparent letterbox, so an unstyled frame keeps the source's alpha exactly.
        return RgbaImage::new(w, h).into_raw();
    }
    let scale = geo.frame.rect.width / (geo.crop.width + spec.backdrop.inset.max(0.0) * 2.0);
    let blur = spec.backdrop.background_blur.max(0.0) * scale;
    crate::background::render_background(&spec.backdrop.background, blur, w, h, &spec.images)
        .into_raw()
}

/// The card's shadow alpha (black shadow only) over the given canvas region, drawn like
/// `backdrop_layer`'s shadow.
fn render_shadow_alpha(
    spec: &ComposeSpec,
    geo: &Geometry,
    x: i32,
    y: i32,
    w: usize,
    h: usize,
) -> Vec<u8> {
    let scale = geo.frame.rect.width / (geo.crop.width + spec.backdrop.inset.max(0.0) * 2.0);
    let Some(params) = shadow_params(&spec.backdrop, geo.crop, scale) else {
        return vec![0; w * h];
    };
    let mut alpha = vec![0u8; w * h];
    const SIDE: usize = 8192;
    for ty in (0..h).step_by(SIDE) {
        for tx in (0..w).step_by(SIDE) {
            let (tw, th) = (SIDE.min(w - tx), SIDE.min(h - ty));
            let mut tile = RgbaImage::new(tw as u32, th as u32);
            let mut painter = Painter::default();
            painter.begin(
                &tile,
                Mapping::IDENTITY.shifted(x + tx as i32, y + ty as i32),
                None,
            );
            painter.soft_rect(
                geo.frame.rect.translate(params.dx, params.dy),
                geo.frame.r,
                params.sigma.max(0.5),
                Color::rgba(0, 0, 0, crate::pixels::alpha(params.opacity)),
            );
            painter.finish(&mut tile);
            for (row, chunk) in tile.rows().enumerate() {
                for (col, pixel) in chunk.enumerate() {
                    alpha[(ty + row) * w + tx + col] = pixel.0[3];
                }
            }
        }
    }
    alpha
}

/// Average colour of the visible source's outer pixels, premultiplied.
fn edge_average(source: &RgbaImage, spec: &ComposeSpec, geo: &Geometry) -> [f32; 4] {
    let fx = source.width() as f32 / spec.source.0.max(1) as f32;
    let fy = source.height() as f32 / spec.source.1.max(1) as f32;
    let x0 = (geo.crop.x * fx).floor().max(0.0) as u32;
    let y0 = (geo.crop.y * fy).floor().max(0.0) as u32;
    let x1 = ((geo.crop.right() * fx).ceil() as u32).clamp(x0 + 1, source.width());
    let y1 = ((geo.crop.bottom() * fy).ceil() as u32).clamp(y0 + 1, source.height());
    let mut sum = [0.0f64; 4];
    let mut count = 0.0;
    let mut add = |x: u32, y: u32| {
        let p = source.get_pixel(x, y).0;
        let a = f64::from(p[3]) / 255.0;
        for i in 0..3 {
            sum[i] += f64::from(p[i]) * a;
        }
        sum[3] += f64::from(p[3]);
        count += 1.0;
    };
    for x in x0..x1 {
        add(x, y0);
        add(x, y1 - 1);
    }
    for y in y0..y1 {
        add(x0, y);
        add(x1 - 1, y);
    }
    sum.map(|v| (v / count) as f32)
}

// ---------------------------------------------------------------------------------------------
// Source sampling

struct Source<'a> {
    data: &'a [u8],
    stride: usize,
    /// Visible source in decoded pixels.
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    /// Decoded source pixels per canvas pixel.
    kx: f32,
    ky: f32,
    cx: f32,
    cy: f32,
    width: u32,
    height: u32,
}

impl<'a> Source<'a> {
    fn new(image: &'a RgbaImage, spec: &ComposeSpec, geo: &Geometry) -> Self {
        // Preview frames may be decoded smaller than `spec.source`.
        let fx = image.width() as f32 / spec.source.0.max(1) as f32;
        let fy = image.height() as f32 / spec.source.1.max(1) as f32;
        let crop = geo.crop;
        let x0 = (crop.x * fx).clamp(0.0, image.width() as f32 - 1.0);
        let y0 = (crop.y * fy).clamp(0.0, image.height() as f32 - 1.0);
        let x1 = (crop.right() * fx).clamp(x0 + 1.0, image.width() as f32);
        let y1 = (crop.bottom() * fy).clamp(y0 + 1.0, image.height() as f32);
        let content = geo.content.rect;
        Self {
            data: image.as_raw(),
            stride: image.width() as usize * 4,
            kx: (x1 - x0) / content.width.max(1e-3),
            ky: (y1 - y0) / content.height.max(1e-3),
            cx: content.x,
            cy: content.y,
            x0,
            y0,
            x1,
            y1,
            width: image.width(),
            height: image.height(),
        }
    }

    /// True when the output is the visible source pixel for pixel.
    fn is_plain_copy(&self, geo: &Geometry) -> bool {
        let whole = |v: f32| v.fract() == 0.0;
        whole(self.x0)
            && whole(self.y0)
            && (self.x1 - self.x0) as usize == geo.w
            && (self.y1 - self.y0) as usize == geo.h
            && geo.content.rect == Rect::new(0.0, 0.0, geo.w as f32, geo.h as f32)
            && self.x1 as u32 <= self.width
            && self.y1 as u32 <= self.height
    }

    /// Source x (decoded pixels) shown at the centre of output column `x`.
    #[inline]
    fn sx(&self, xf: &Xform, x: f32) -> f32 {
        self.x0 + ((x + 0.5) / xf.z + xf.ox - self.cx) * self.kx
    }

    #[inline]
    fn sy(&self, xf: &Xform, y: f32) -> f32 {
        self.y0 + ((y + 0.5) / xf.z + xf.oy - self.cy) * self.ky
    }

    #[inline]
    fn fetch(&self, x: usize, y: usize) -> [f32; 4] {
        let i = y * self.stride + x * 4;
        let p: [u8; 4] = self.data[i..i + 4].try_into().expect("four channels");
        // Branchless premultiply; exact for opaque pixels (a == 1).
        let a = f32::from(p[3]) * (1.0 / 255.0);
        [
            f32::from(p[0]) * a,
            f32::from(p[1]) * a,
            f32::from(p[2]) * a,
            f32::from(p[3]),
        ]
    }

    /// Bilinear sample at source point `(x, y)` (pixel centres at +0.5), edge-clamped to the crop.
    #[inline]
    fn bilinear(&self, x: f32, y: f32) -> [f32; 4] {
        let u = (x - 0.5).clamp(self.x0, self.x1 - 1.0);
        let v = (y - 0.5).clamp(self.y0, self.y1 - 1.0);
        let (ix, iy) = (u as usize, v as usize);
        let (fx, fy) = (u - ix as f32, v - iy as f32);
        let ix1 = (ix + 1).min(self.x1 as usize - 1);
        let iy1 = (iy + 1).min(self.y1 as usize - 1);
        let a = self.fetch(ix, iy);
        let b = self.fetch(ix1, iy);
        let c = self.fetch(ix, iy1);
        let d = self.fetch(ix1, iy1);
        let mut out = [0.0; 4];
        for i in 0..4 {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            out[i] = top + (bottom - top) * fy;
        }
        out
    }

    /// Four bilinear taps spread over the pixel footprint, for minification.
    #[inline]
    fn supersample(&self, x: f32, y: f32, fx: f32, fy: f32) -> [f32; 4] {
        let (dx, dy) = (fx * 0.25, fy * 0.25);
        let a = self.bilinear(x - dx, y - dy);
        let b = self.bilinear(x + dx, y - dy);
        let c = self.bilinear(x - dx, y + dy);
        let d = self.bilinear(x + dx, y + dy);
        std::array::from_fn(|i| (a[i] + b[i] + c[i] + d[i]) * 0.25)
    }
}

/// Catmull-Rom taps (indices clamped to `[lo, hi]`) around source coordinate `s`.
#[derive(Debug, Clone, Copy, Default)]
struct Taps {
    i: [i32; 4],
    w: [f32; 4],
}

impl Taps {
    /// Linear taps in slots 1 and 2, the coordinate clamped to the visible source.
    fn bilinear(s: f32, min: f32, max: f32, lo: i32, hi: i32) -> Self {
        let u = (s - 0.5).clamp(min, max - 1.0);
        let base = u.floor();
        let t = u - base;
        let base = (base as i32).clamp(lo, hi);
        Self {
            i: [base, base, (base + 1).min(hi), (base + 1).min(hi)],
            w: [0.0, 1.0 - t, t, 0.0],
        }
    }

    fn new(s: f32, lo: i32, hi: i32) -> Self {
        let u = s - 0.5;
        let base = u.floor();
        let t = u - base;
        let (t2, t3) = (t * t, t * t * t);
        let w = [
            (-t3 + 2.0 * t2 - t) * 0.5,
            (3.0 * t3 - 5.0 * t2 + 2.0) * 0.5,
            (-3.0 * t3 + 4.0 * t2 + t) * 0.5,
            (t3 - t2) * 0.5,
        ];
        let base = base as i32;
        Self {
            i: std::array::from_fn(|k| (base - 1 + k as i32).clamp(lo, hi)),
            w,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Row composition

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Base {
    /// Rest state with a backdrop: cached background + shadow, then the content.
    Composite,
    /// Unstyled identity: the source rows themselves.
    Copy,
    /// Background, then everything resampled through the camera.
    Background,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    Bilinear,
    /// Bilinear at four points of the footprint (strong downscaling).
    Super,
    /// Bicubic for export-quality magnification.
    CatmullRom,
}

struct Scratch {
    row: Vec<u8>,
    sum: Vec<u16>,
    lines: Lines,
}

/// Horizontally filtered source rows (premultiplied, output columns) for separable
/// resampling; consecutive output rows of a chunk reuse them.
struct Lines {
    data: Vec<f32>,
    /// Vertical blend of the current output row.
    acc: Vec<f32>,
    /// The source pixels a line reads, premultiplied, so each is converted once rather
    /// than once per tap.
    source: Vec<f32>,
    /// (frame epoch, source row) held by each slot.
    keys: [(u64, i32); 4],
}

struct OutPtr(*mut u8);
// SAFETY: workers write disjoint rows of a buffer that outlives `Pool::run`.
unsafe impl Sync for OutPtr {}

struct Job<'a> {
    geo: &'a Geometry,
    layers: &'a Layers,
    src: &'a Source<'a>,
    /// Card transform of each sub-frame (shadow, inset, corners, border).
    subframes: &'a [Xform],
    /// Transform the video is sampled through in each sub-frame (equal to `subframes`
    /// for `ZoomScope::Frame`).
    samples: &'a [Xform],
    base: Base,
    filter: Filter,
    taps: &'a [Taps],
    separable: bool,
    /// The horizontal taps of the only sub-frame each read a single source pixel.
    unit: bool,
    epoch: u64,
    cursor: &'a CursorLayer,
    scratch: &'a [Mutex<Scratch>],
    out: OutPtr,
    next: AtomicUsize,
}

impl Job<'_> {
    fn work(&self, worker: usize) {
        let geo = self.geo;
        let row_bytes = geo.w * 4;
        let mut scratch = self.scratch[worker]
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Scratch { row, sum, lines } = &mut *scratch;
        let mut active = self.geo.active_out(&self.subframes[0], self.base);
        for xf in &self.subframes[1..] {
            active = active.union(&self.geo.active_out(xf, self.base));
        }
        let x0 = active.x.floor().clamp(0.0, geo.w as f32) as usize;
        let x1 = (active.right().ceil().clamp(0.0, geo.w as f32) as usize).max(x0);
        let y0 = active.y.floor().clamp(0.0, geo.h as f32) as usize;
        let y1 = active.bottom().ceil().clamp(0.0, geo.h as f32) as usize;
        let chunks = geo.h.div_ceil(CHUNK_ROWS);
        loop {
            let chunk = self.next.fetch_add(1, Ordering::Relaxed);
            if chunk >= chunks {
                break;
            }
            let rows = chunk * CHUNK_ROWS..((chunk + 1) * CHUNK_ROWS).min(geo.h);
            // SAFETY: each chunk is claimed by exactly one worker through `next`, and `out`
            // holds `h` rows of `row_bytes`.
            let dst = unsafe {
                std::slice::from_raw_parts_mut(
                    self.out.0.add(rows.start * row_bytes),
                    rows.len() * row_bytes,
                )
            };
            for (r, y) in rows.clone().enumerate() {
                self.base_row(y, &mut dst[r * row_bytes..(r + 1) * row_bytes]);
            }
            if x0 < x1 && self.base != Base::Copy {
                let active_rows = rows.start.max(y0)..rows.end.min(y1);
                if self.subframes.len() == 1 {
                    for y in active_rows {
                        let r = y - rows.start;
                        let line = &mut dst[r * row_bytes..(r + 1) * row_bytes];
                        self.compose(0, y, x0, x1, line, lines);
                    }
                } else {
                    self.accumulate(rows.start, active_rows, (x0, x1), dst, row, sum, lines);
                }
            }
            for (r, y) in rows.enumerate() {
                let dst = &mut dst[r * row_bytes..(r + 1) * row_bytes];
                let cursor = self.cursor.touches(y);
                if self.base == Base::Copy {
                    // Copied rows are straight alpha already; only a cursor needs blending.
                    if cursor {
                        premultiply_row(dst);
                        self.cursor.composite(y, dst);
                        straighten_row(dst);
                    }
                } else {
                    if cursor {
                        self.cursor.composite(y, dst);
                    }
                    if !self.layers.opaque {
                        straighten_row(dst);
                    }
                }
            }
        }
    }

    fn base_row(&self, y: usize, dst: &mut [u8]) {
        let row_bytes = self.geo.w * 4;
        let rows = y * row_bytes..(y + 1) * row_bytes;
        match self.base {
            Base::Copy => {
                let src = self.src;
                let start = (src.y0 as usize + y) * src.stride + src.x0 as usize * 4;
                dst.copy_from_slice(&src.data[start..start + row_bytes]);
            }
            Base::Composite => {
                // The content interior is overwritten anyway (translucent pixels restore
                // the composite first, see `separable_row`); copy around it.
                let composite = &self.layers.composite[rows];
                let (ia, ib) = self.interior(&Xform::IDENTITY, y as f32 + 0.5, (0, self.geo.w));
                if ib > ia && self.separable {
                    dst[..ia * 4].copy_from_slice(&composite[..ia * 4]);
                    dst[ib * 4..].copy_from_slice(&composite[ib * 4..]);
                } else {
                    dst.copy_from_slice(composite);
                }
            }
            Base::Background => dst.copy_from_slice(&self.layers.background[rows]),
        }
    }

    /// Motion blur for one chunk: every sub-frame is composed over the base and summed, with
    /// sub-frames as the outer loop so each reuses its cached source lines across the chunk.
    #[allow(clippy::too_many_arguments)]
    fn accumulate(
        &self,
        first: usize,
        rows: std::ops::Range<usize>,
        (x0, x1): (usize, usize),
        dst: &mut [u8],
        row: &mut [u8],
        sum: &mut [u16],
        lines: &mut Lines,
    ) {
        let row_bytes = self.geo.w * 4;
        let span = x0 * 4..x1 * 4;
        for y in rows.clone() {
            let r = y - first;
            sum[r * row_bytes..(r + 1) * row_bytes][span.clone()].fill(0);
        }
        for j in 0..self.subframes.len() {
            for y in rows.clone() {
                let r = y - first;
                let base = &dst[r * row_bytes..(r + 1) * row_bytes];
                row[span.clone()].copy_from_slice(&base[span.clone()]);
                self.compose(j, y, x0, x1, row, lines);
                let acc = &mut sum[r * row_bytes..(r + 1) * row_bytes][span.clone()];
                for (acc, &value) in acc.iter_mut().zip(&row[span.clone()]) {
                    *acc += u16::from(value);
                }
            }
        }
        // Division by the sub-frame count as a 16-bit fixed-point multiply.
        let inverse = (65536 + self.subframes.len() as u32 / 2) / self.subframes.len() as u32;
        for y in rows {
            let r = y - first;
            let out = &mut dst[r * row_bytes..(r + 1) * row_bytes][span.clone()];
            let acc = &sum[r * row_bytes..(r + 1) * row_bytes][span.clone()];
            for (out, &acc) in out.iter_mut().zip(acc) {
                *out = ((u32::from(acc) * inverse + 32768) >> 16).min(255) as u8;
            }
        }
    }

    /// Output columns of row `qy` that the content covers completely under `xf`.
    fn interior(&self, xf: &Xform, qy: f32, (a, b): (usize, usize)) -> (usize, usize) {
        let content = &self.geo.content;
        let z = xf.z;
        let inner = content.rect.inflate(-(content.r + 2.0 / z));
        if !(qy > inner.y && qy < inner.bottom()) || inner.width <= 0.0 {
            return (a, a);
        }
        let ia = ((((inner.x - xf.ox) * z - 0.5).floor() + 1.0).max(a as f32) as usize).min(b);
        let ib = ((((inner.right() - xf.ox) * z - 0.5).ceil()).max(ia as f32) as usize).min(b);
        (ia, ib)
    }

    /// Draws the card under sub-frame `j` into columns `[x0, x1)` of `dst`, which already
    /// holds the base.
    fn compose(&self, j: usize, y: usize, x0: usize, x1: usize, dst: &mut [u8], lines: &mut Lines) {
        let geo = self.geo;
        let layers = self.layers;
        let xf = &self.subframes[j];
        let z = xf.z;
        let qy = (y as f32 + 0.5) / z + xf.oy;
        let qx = |x: usize| (x as f32 + 0.5) / z + xf.ox;
        let clip = |(a, b): (usize, usize)| (a.max(x0), b.min(x1));
        let content = &geo.content;
        let content_rows = qy >= content.rect.y - 1.0 && qy <= content.rect.bottom() + 1.0;
        let (ca, cb) = clip(xf.span(content.rect.x, content.rect.right(), xf.ox, geo.w));
        let (ia, ib) = if content_rows {
            self.interior(xf, qy, (ca, cb))
        } else {
            (ca, ca)
        };

        if self.base == Base::Background && layers.shadow_h > 0 {
            let top = layers.shadow_y as f32;
            if qy >= top - 1.0 && qy <= top + layers.shadow_h as f32 + 1.0 {
                let left = layers.shadow_x as f32;
                let (a, b) = clip(xf.span(left, left + layers.shadow_w as f32, xf.ox, geo.w));
                // The fully covered interior hides the shadow (as it does at rest for
                // opaque video), so it is skipped there.
                let skip = ia.clamp(a, b)..ib.clamp(a, b);
                for x in (a..skip.start).chain(skip.end..b) {
                    let alpha = layers.shadow_at(qx(x), qy);
                    if alpha > 0.0 {
                        darken(&mut dst[x * 4..x * 4 + 4], alpha);
                    }
                }
            }
        }

        let frame = &geo.frame;
        let frame_rows = qy >= frame.rect.y - 1.0 && qy <= frame.rect.bottom() + 1.0;
        if let (Some(_), true) = (geo.inset, frame_rows) {
            let (a, b) = clip(xf.span(frame.rect.x, frame.rect.right(), xf.ox, geo.w));
            for x in (a..ia.max(a)).chain(ib.max(a)..b) {
                let coverage = frame.coverage(qx(x), qy, z);
                if coverage > 0.0 {
                    over(&mut dst[x * 4..x * 4 + 4], layers.inset, coverage);
                }
            }
        }

        if content_rows && ca < cb {
            let src = self.src;
            let sample_xf = &self.samples[j];
            let sy = src.sy(sample_xf, y as f32);
            if self.separable {
                self.separable_row(j, y, (ca, cb), (ia, ib), qy, sy, dst, lines);
            } else {
                let (fx, fy) = (src.kx / sample_xf.z, src.ky / sample_xf.z);
                for x in ca..cb {
                    let coverage = if (ia..ib).contains(&x) {
                        1.0
                    } else {
                        content.coverage(qx(x), qy, z)
                    };
                    if coverage <= 0.0 {
                        continue;
                    }
                    let sample = if self.filter == Filter::Super {
                        src.supersample(src.sx(sample_xf, x as f32), sy, fx, fy)
                    } else {
                        src.bilinear(src.sx(sample_xf, x as f32), sy)
                    };
                    let px = &mut dst[x * 4..x * 4 + 4];
                    if coverage >= 1.0 && sample[3] >= 254.5 {
                        px.copy_from_slice(&[
                            (sample[0] + 0.5) as u8,
                            (sample[1] + 0.5) as u8,
                            (sample[2] + 0.5) as u8,
                            255,
                        ]);
                    } else {
                        over(px, sample, coverage);
                    }
                }
            }
        }

        self.border(xf, qy, x0, x1, frame_rows, dst);
    }

    /// Content columns `[a, b)` of one output row from cached horizontally filtered rows.
    #[allow(clippy::too_many_arguments)]
    fn separable_row(
        &self,
        j: usize,
        y: usize,
        (a, b): (usize, usize),
        (ia, ib): (usize, usize),
        qy: f32,
        sy: f32,
        dst: &mut [u8],
        lines: &mut Lines,
    ) {
        let src = self.src;
        let xf = &self.subframes[j];
        let content = &self.geo.content;
        let z = xf.z;
        let (lo, hi) = (src.y0 as i32, src.y1 as i32 - 1);
        let cubic = self.filter == Filter::CatmullRom;
        let taps = if cubic {
            Taps::new(sy, lo, hi)
        } else {
            Taps::bilinear(sy, src.y0, src.y1, lo, hi)
        };
        if self.unit && taps.w[2] == 0.0 && self.unit_row(taps.i[1], (a, b), (ia, ib), qy, dst) {
            return;
        }
        let range = if cubic { 0..4 } else { 1..3 };
        let mut slots = [0usize; 4];
        for k in range.clone() {
            slots[k] = self.line(lines, j, taps.i[k], &taps, range.clone(), (a, b));
        }
        let width = self.geo.w * 4;
        let Lines { data, acc, .. } = lines;
        let span = a * 4..b * 4;
        let line = |k: usize| &data[slots[k] * width..(slots[k] + 1) * width][span.clone()];
        let acc = &mut acc[span.clone()];
        // Flat loops over contiguous floats so the compiler vectorises the vertical pass.
        if cubic {
            let (w0, w1, w2, w3) = (taps.w[0], taps.w[1], taps.w[2], taps.w[3]);
            let (l0, l1, l2, l3) = (line(0), line(1), line(2), line(3));
            for i in 0..acc.len() {
                acc[i] = l0[i] * w0 + l1[i] * w1 + l2[i] * w2 + l3[i] * w3;
            }
        } else {
            let (w1, w2) = (taps.w[1], taps.w[2]);
            let (l1, l2) = (line(1), line(2));
            for i in 0..acc.len() {
                acc[i] = l1[i] * w1 + l2[i] * w2;
            }
        }
        // Fully covered columns are converted in one pass (the saturating cast also clamps
        // Catmull-Rom overshoot); edges and translucent pixels take the coverage path.
        let interior = &acc[(ia - a) * 4..(ib - a) * 4];
        let opaque = interior.as_chunks::<4>().0.iter().all(|v| v[3] >= 254.5);
        let edge = |x: usize, dst: &mut [u8], coverage: f32| {
            let v = &acc[(x - a) * 4..(x - a) * 4 + 4];
            let alpha = v[3].clamp(0.0, 255.0);
            let sample = [
                v[0].clamp(0.0, alpha),
                v[1].clamp(0.0, alpha),
                v[2].clamp(0.0, alpha),
                alpha,
            ];
            over(&mut dst[x * 4..x * 4 + 4], sample, coverage);
        };
        if opaque {
            for (o, v) in dst[ia * 4..ib * 4].iter_mut().zip(interior) {
                *o = (v + 0.5) as u8;
            }
        } else {
            // Translucent source pixels blend over the base instead of replacing it.
            let composite = (self.base == Base::Composite).then(|| {
                let row_bytes = self.geo.w * 4;
                &self.layers.composite[y * row_bytes..(y + 1) * row_bytes]
            });
            for x in ia..ib {
                if let Some(base) = composite {
                    dst[x * 4..x * 4 + 4].copy_from_slice(&base[x * 4..x * 4 + 4]);
                }
                edge(x, dst, 1.0);
            }
        }
        for x in (a..ia).chain(ib..b) {
            let cx = (x as f32 + 0.5) / z + xf.ox;
            let coverage = content.coverage(cx, qy, z);
            if coverage > 0.0 {
                edge(x, dst, coverage);
            }
        }
    }

    /// Content columns `[a, b)` of an output row whose pixels each show one pixel of source
    /// row `row`: an opaque interior is that source row itself, which is also what the
    /// filter computes with all its weight on one tap. Returns false, having drawn nothing,
    /// when the interior is empty, translucent or clamped at the edge of the source.
    fn unit_row(
        &self,
        row: i32,
        (a, b): (usize, usize),
        (ia, ib): (usize, usize),
        qy: f32,
        dst: &mut [u8],
    ) -> bool {
        if ib <= ia {
            return false;
        }
        let src = self.src;
        let xf = &self.subframes[0];
        let taps = &self.taps[..self.geo.w];
        let (first, last) = (taps[ia].i[1] as usize, taps[ib - 1].i[1] as usize);
        if last - first != ib - 1 - ia {
            return false;
        }
        let start = row as usize * src.stride + first * 4;
        let interior = &src.data[start..start + (ib - ia) * 4];
        if !pixels::opaque(interior.as_chunks::<4>().0) {
            return false;
        }
        dst[ia * 4..ib * 4].copy_from_slice(interior);
        for x in (a..ia).chain(ib..b) {
            let cx = (x as f32 + 0.5) / xf.z + xf.ox;
            let coverage = self.geo.content.coverage(cx, qy, xf.z);
            if coverage > 0.0 {
                let v = src.fetch(taps[x].i[1] as usize, row as usize);
                let alpha = v[3].clamp(0.0, 255.0);
                let sample = [
                    v[0].clamp(0.0, alpha),
                    v[1].clamp(0.0, alpha),
                    v[2].clamp(0.0, alpha),
                    alpha,
                ];
                over(&mut dst[x * 4..x * 4 + 4], sample, coverage);
            }
        }
        true
    }

    /// Slot holding source row `row` filtered across columns `[a, b)` for sub-frame `j`,
    /// filling a slot that no tap of the current output row needs when it is missing.
    fn line(
        &self,
        lines: &mut Lines,
        j: usize,
        row: i32,
        needed: &Taps,
        range: std::ops::Range<usize>,
        (a, b): (usize, usize),
    ) -> usize {
        let tag = self.epoch * MAX_SUBFRAMES as u64 + j as u64;
        let key = (tag, row);
        if let Some(slot) = lines.keys.iter().position(|k| *k == key) {
            return slot;
        }
        let slot = (0..4)
            .find(|&s| {
                let (held_tag, held) = lines.keys[s];
                held_tag != tag || !range.clone().any(|k| needed.i[k] == held)
            })
            .unwrap_or(0);
        lines.keys[slot] = key;
        let width = self.geo.w * 4;
        let src = self.src;
        let y = row as usize;
        let out = &mut lines.data[slot * width..(slot + 1) * width];
        let taps = &self.taps[j * self.geo.w..(j + 1) * self.geo.w];
        let cubic = self.filter == Filter::CatmullRom;
        let used = if cubic { 0..4 } else { 1..3 };
        let (first, last) = taps[a..b].iter().fold((i32::MAX, i32::MIN), |(lo, hi), t| {
            (lo.min(t.i[used.start]), hi.max(t.i[used.end - 1]))
        });
        // Converting the source span first pays off unless it is much wider than the taps
        // read (strong downscaling); both give the same values as `Source::fetch`.
        let span = if b > a {
            (last - first + 1) as usize
        } else {
            0
        };
        if span > 0 && span <= (b - a) * used.len() {
            let start = y * src.stride + first as usize * 4;
            let pixels = &src.data[start..start + span * 4];
            let row = &mut lines.source;
            row.clear();
            row.extend(pixels.as_chunks::<4>().0.iter().flat_map(|p| {
                let a = f32::from(p[3]) * (1.0 / 255.0);
                [
                    f32::from(p[0]) * a,
                    f32::from(p[1]) * a,
                    f32::from(p[2]) * a,
                    f32::from(p[3]),
                ]
            }));
            let at = |i: i32| -> [f32; 4] {
                let o = (i - first) as usize * 4;
                row[o..o + 4].try_into().expect("four channels")
            };
            let out = &mut out[a * 4..b * 4];
            for (out, taps) in out.as_chunks_mut::<4>().0.iter_mut().zip(&taps[a..b]) {
                if cubic {
                    let mut acc = [0.0f32; 4];
                    for k in 0..4 {
                        let p = at(taps.i[k]);
                        for c in 0..4 {
                            acc[c] += p[c] * taps.w[k];
                        }
                    }
                    *out = acc;
                } else {
                    let (p, q, t) = (at(taps.i[1]), at(taps.i[2]), taps.w[2]);
                    *out = std::array::from_fn(|c| p[c] + (q[c] - p[c]) * t);
                }
            }
        } else if cubic {
            for (x, taps) in taps.iter().enumerate().take(b).skip(a) {
                let mut acc = [0.0f32; 4];
                for k in 0..4 {
                    let p = src.fetch(taps.i[k] as usize, y);
                    for c in 0..4 {
                        acc[c] += p[c] * taps.w[k];
                    }
                }
                out[x * 4..x * 4 + 4].copy_from_slice(&acc);
            }
        } else {
            for (x, taps) in taps.iter().enumerate().take(b).skip(a) {
                let p = src.fetch(taps.i[1] as usize, y);
                let q = src.fetch(taps.i[2] as usize, y);
                let t = taps.w[2];
                for c in 0..4 {
                    out[x * 4 + c] = p[c] + (q[c] - p[c]) * t;
                }
            }
        }
        slot
    }

    fn border(&self, xf: &Xform, qy: f32, x0: usize, x1: usize, frame_rows: bool, dst: &mut [u8]) {
        let geo = self.geo;
        let frame = &geo.frame;
        let z = xf.z;
        let qx = |x: usize| (x as f32 + 0.5) / z + xf.ox;
        if let (Some((inner, color)), true) = (&geo.border, frame_rows) {
            let (a, b) = xf.span(frame.rect.x, frame.rect.right(), xf.ox, geo.w);
            let (a, b) = (a.max(x0), b.min(x1));
            for x in a..b {
                let cx = qx(x);
                let ring = frame.coverage(cx, qy, z) - inner.coverage(cx, qy, z);
                if ring > 0.0 {
                    over(&mut dst[x * 4..x * 4 + 4], *color, ring);
                }
            }
        }
    }
}

fn premul(color: Color) -> [f32; 4] {
    let a = f32::from(color.a) / 255.0;
    [
        f32::from(color.r) * a,
        f32::from(color.g) * a,
        f32::from(color.b) * a,
        f32::from(color.a),
    ]
}

/// Source-over of premultiplied `src` (0..255) scaled by `coverage` onto premultiplied `dst`.
#[inline]
fn over(dst: &mut [u8], src: [f32; 4], coverage: f32) {
    let alpha = src[3] * coverage;
    if alpha <= 0.0 {
        return;
    }
    let inverse = 1.0 - alpha / 255.0;
    for i in 0..4 {
        dst[i] = (src[i] * coverage + f32::from(dst[i]) * inverse + 0.5) as u8;
    }
}

/// Black at `alpha` over a premultiplied pixel.
#[inline]
fn darken(dst: &mut [u8], alpha: f32) {
    let keep = 1.0 - alpha;
    for c in &mut dst[..3] {
        *c = (f32::from(*c) * keep + 0.5) as u8;
    }
    dst[3] = (f32::from(dst[3]) * keep + 255.0 * alpha + 0.5) as u8;
}

fn premultiply_row(row: &mut [u8]) {
    for px in row.as_chunks_mut::<4>().0 {
        let a = u16::from(px[3]);
        if a != 255 {
            for c in &mut px[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
    }
}

fn straighten_row(row: &mut [u8]) {
    for px in row.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((255 * u32::from(*c) + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Cursor and click effects

/// A cursor rasterised at a power-of-2^(1/8) height and drawn resampled to the exact size,
/// so zoom animations reuse a handful of sprites instead of rasterising every frame.
struct Sprite {
    shape: u8,
    bucket: i32,
    width: usize,
    height: usize,
    /// Premultiplied RGBA.
    data: Vec<u8>,
    hotspot: (f32, f32),
    scale: f32,
}

impl Sprite {
    #[inline]
    fn sample(&self, x: f32, y: f32) -> [f32; 4] {
        let (u, v) = (x - 0.5, y - 0.5);
        if u <= -1.0 || v <= -1.0 || u >= self.width as f32 || v >= self.height as f32 {
            return [0.0; 4];
        }
        let (x0, y0) = (u.floor(), v.floor());
        let (fx, fy) = (u - x0, v - y0);
        let (x0, y0) = (x0 as isize, y0 as isize);
        let get = |x: isize, y: isize| -> [f32; 4] {
            if x < 0 || y < 0 || x >= self.width as isize || y >= self.height as isize {
                [0.0; 4]
            } else {
                let i = (y as usize * self.width + x as usize) * 4;
                std::array::from_fn(|c| f32::from(self.data[i + c]))
            }
        };
        let (a, b, c, d) = (
            get(x0, y0),
            get(x0 + 1, y0),
            get(x0, y0 + 1),
            get(x0 + 1, y0 + 1),
        );
        std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            top + (bottom - top) * fy
        })
    }
}

fn sprite_index(sprites: &mut Vec<Sprite>, shape: u8, height: f32) -> usize {
    let bucket = (height.max(2.0).log2() * 8.0).ceil() as i32;
    if let Some(index) = sprites
        .iter()
        .position(|s| s.shape == shape && s.bucket == bucket)
    {
        return index;
    }
    if sprites.len() >= 48 {
        sprites.remove(0);
    }
    let raster_height = 2f32.powf(bucket as f32 / 8.0);
    let sprite = crate::cursor::cursor_sprite(shape, raster_height);
    let (width, height) = sprite.image.dimensions();
    let mut data = sprite.image.into_raw();
    for px in data.as_chunks_mut::<4>().0 {
        let a = u16::from(px[3]);
        for c in &mut px[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
    }
    sprites.push(Sprite {
        shape,
        bucket,
        width: width as usize,
        height: height as usize,
        data,
        hotspot: sprite.hotspot,
        scale: raster_height,
    });
    sprites.len() - 1
}

/// Premultiplied cursor and click layer over a small output rectangle, prepared once per
/// frame and composited row by row by the workers.
#[derive(Default)]
struct CursorLayer {
    active: bool,
    x0: usize,
    y0: usize,
    w: usize,
    h: usize,
    /// Premultiplied RGBA, 0..255.
    data: Vec<f32>,
}

impl CursorLayer {
    fn touches(&self, y: usize) -> bool {
        self.active && y >= self.y0 && y < self.y0 + self.h
    }

    fn composite(&self, y: usize, dst: &mut [u8]) {
        if !self.touches(y) {
            return;
        }
        let row = &self.data[(y - self.y0) * self.w * 4..(y - self.y0 + 1) * self.w * 4];
        for (i, px) in row.as_chunks::<4>().0.iter().enumerate() {
            if px[3] > 0.05 {
                let x = self.x0 + i;
                over(
                    &mut dst[x * 4..x * 4 + 4],
                    [px[0], px[1], px[2], px[3]],
                    1.0,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare_cursor(
    layer: &mut CursorLayer,
    sprites: &mut Vec<Sprite>,
    spec: &ComposeSpec,
    geo: &Geometry,
    cursor: &CursorState,
    current: Xform,
    previous: Option<(CursorState, Xform)>,
    motion: &MotionStyle,
    clip: Rect,
) {
    let content = geo.content.rect;
    let scale = content.width / geo.crop.width.max(1.0);
    let to_out = |xf: &Xform, c: &CursorState| {
        let qx = content.x + (c.x - geo.crop.x) * scale;
        let qy = content.y + (c.y - geo.crop.y) * scale;
        xf.point_out(qx, qy)
    };
    let natural = CURSOR_UNITS * spec.cursor.size.clamp(0.1, 10.0) * scale * current.z;
    let height = natural * cursor.scale.clamp(0.1, 4.0);
    let tip = to_out(&current, cursor);
    if !(tip.0.is_finite() && tip.1.is_finite() && height.is_finite()) {
        return;
    }

    // Sub-positions along the cursor's screen-space travel, centred on the current tip.
    let mut samples = [tip; MAX_CURSOR_SAMPLES];
    let mut count = 1;
    if let Some((prev, prev_xf)) = previous {
        let from = to_out(&prev_xf, &prev);
        let (dx, dy) = (tip.0 - from.0, tip.1 - from.1);
        let travel = dx.hypot(dy);
        let shutter = (motion.blur * motion.blur_cursor).clamp(0.0, 1.0);
        let teleport = travel > 0.25 * geo.w.max(geo.h) as f32;
        let length = (travel * shutter)
            .min(height * 1.25)
            .min(MAX_CURSOR_SAMPLES as f32);
        if !teleport && length >= 1.0 && travel > 0.0 {
            count = (length.ceil() as usize).clamp(2, MAX_CURSOR_SAMPLES);
            let (ux, uy) = (dx / travel * length, dy / travel * length);
            for (i, slot) in samples.iter_mut().take(count).enumerate() {
                let t = (i as f32 + 0.5) / count as f32 - 0.5;
                *slot = (tip.0 + ux * t, tip.1 + uy * t);
            }
        }
    }
    let samples = &samples[..count];

    let sprite_index = (cursor.opacity > 0.0).then(|| sprite_index(sprites, cursor.shape, height));
    let sprite = sprite_index.map(|i| &sprites[i]);
    let factor = sprite.map_or(1.0, |s| height / s.scale);
    let (sin, cos) = if cursor.tilt.is_finite() {
        cursor.tilt.sin_cos()
    } else {
        (0.0, 1.0)
    };

    // Bounds of everything drawn.
    let mut bounds: Option<Rect> = None;
    let mut add = |r: Rect| bounds = Some(bounds.map_or(r, |b| b.union(&r)));
    if let Some(s) = sprite {
        let reach = ((s.width as f32).hypot(s.height as f32)) * factor;
        for p in samples {
            add(Rect::new(
                p.0 - reach,
                p.1 - reach,
                reach * 2.0,
                reach * 2.0,
            ));
        }
    }
    let click = cursor
        .click
        .filter(|_| spec.cursor.click_effect != ClickEffect::None)
        .filter(|(progress, _)| (0.0..1.0).contains(progress));
    let radius = natural * 1.1;
    if click.is_some() {
        let reach = radius * 1.35 + 4.0;
        add(Rect::new(
            tip.0 - reach,
            tip.1 - reach,
            reach * 2.0,
            reach * 2.0,
        ));
    }
    let Some(bounds) = bounds
        .and_then(|b| b.intersect(&Rect::new(0.0, 0.0, geo.w as f32, geo.h as f32)))
        .and_then(|b| b.intersect(&clip))
    else {
        return;
    };
    layer.x0 = bounds.x.floor() as usize;
    layer.y0 = bounds.y.floor() as usize;
    layer.w = (bounds.right().ceil() as usize).min(geo.w) - layer.x0;
    layer.h = (bounds.bottom().ceil() as usize).min(geo.h) - layer.y0;
    if layer.w == 0 || layer.h == 0 {
        return;
    }
    let len = layer.w * layer.h * 4;
    if layer.data.len() < len {
        layer.data.resize(len, 0.0);
    }
    layer.data[..len].fill(0.0);

    if let Some(s) = sprite {
        let weight = cursor.opacity.clamp(0.0, 1.0) / count as f32;
        let reach = ((s.width as f32).hypot(s.height as f32)) * factor;
        for p in samples {
            let ys = ((p.1 - reach).floor().max(layer.y0 as f32) as usize)
                ..((p.1 + reach).ceil() as usize).min(layer.y0 + layer.h);
            let xs = ((p.0 - reach).floor().max(layer.x0 as f32) as usize)
                ..((p.0 + reach).ceil() as usize).min(layer.x0 + layer.w);
            for y in ys {
                let row = (y - layer.y0) * layer.w;
                let dy = y as f32 + 0.5 - p.1;
                for x in xs.clone() {
                    let dx = x as f32 + 0.5 - p.0;
                    // Inverse tilt about the hot spot, then into sprite pixels.
                    let rx = (dx * cos + dy * sin) / factor + s.hotspot.0;
                    let ry = (-dx * sin + dy * cos) / factor + s.hotspot.1;
                    let value = s.sample(rx, ry);
                    if value[3] > 0.0 {
                        let i = (row + x - layer.x0) * 4;
                        for (dst, v) in layer.data[i..i + 4].iter_mut().zip(value) {
                            *dst += v * weight;
                        }
                    }
                }
            }
        }
    }

    if let Some((progress, _)) = click {
        draw_click(layer, spec, tip, radius, progress);
    }
    layer.active = true;
}

/// Ring: one stroke that grows and fades. Ripple: a soft filled disc with two expanding rings.
/// Both get a faint dark halo so a white effect reads on light content. Drawn under the cursor.
fn draw_click(layer: &mut CursorLayer, spec: &ComposeSpec, tip: (f32, f32), radius: f32, p: f32) {
    let color = premul(spec.cursor.click_color);
    let ease = 1.0 - (1.0 - p).powi(3);
    let fade = 1.0 - p;
    let mut rings: [(f32, f32, f32); 2] = [(0.0, 0.0, 0.0); 2];
    let mut disc = (0.0f32, 0.0f32);
    match spec.cursor.click_effect {
        ClickEffect::Ring => {
            rings[0] = (
                radius * (0.35 + 0.65 * ease),
                (radius * 0.14 * (1.0 - 0.5 * p)).max(1.2),
                fade.powf(1.4),
            );
        }
        ClickEffect::Ripple => {
            disc = (radius * 1.15 * ease, 0.32 * fade * fade);
            rings[0] = (
                radius * 1.15 * ease,
                (radius * 0.07).max(1.0),
                fade.powf(1.2),
            );
            let late = ((p - 0.22) / 0.78).clamp(0.0, 1.0);
            if late > 0.0 {
                let ease2 = 1.0 - (1.0 - late).powi(3);
                rings[1] = (
                    radius * 0.75 * ease2,
                    (radius * 0.06).max(1.0),
                    (1.0 - late).powf(1.5) * 0.8,
                );
            }
        }
        ClickEffect::None => return,
    }
    for y in 0..layer.h {
        let dy = (layer.y0 + y) as f32 + 0.5 - tip.1;
        for x in 0..layer.w {
            let dx = (layer.x0 + x) as f32 + 0.5 - tip.0;
            let d = dx.hypot(dy);
            let mut alpha = 0.0f32;
            let mut halo = 0.0f32;
            if disc.1 > 0.0 {
                alpha += (disc.0 - d + 0.5).clamp(0.0, 1.0) * disc.1;
            }
            for &(r, width, strength) in &rings {
                if strength <= 0.0 {
                    continue;
                }
                let edge = (width * 0.5 - (d - r).abs() + 0.5).clamp(0.0, 1.0);
                let outer = (width * 0.5 + 1.5 - (d - r).abs() + 0.5).clamp(0.0, 1.0);
                alpha = alpha.max(edge * strength);
                halo = halo.max(outer * strength * 0.22);
            }
            if alpha <= 0.0 && halo <= 0.0 {
                continue;
            }
            // Effect = colour at `alpha` over a black halo; placed under what is in the layer.
            let a = alpha * color[3] / 255.0;
            let effect = [
                color[0] * alpha,
                color[1] * alpha,
                color[2] * alpha,
                (a + halo * (1.0 - a)) * 255.0,
            ];
            let i = (y * layer.w + x) * 4;
            let keep = 1.0 - layer.data[i + 3] / 255.0;
            for (dst, e) in layer.data[i..i + 4].iter_mut().zip(effect) {
                *dst += e * keep;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Worker pool

mod pool {
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::sync::{Arc, Condvar, Mutex, MutexGuard};
    use std::thread::JoinHandle;

    type JobFn = dyn Fn(usize) + Sync;

    #[derive(Clone, Copy)]
    struct Job(*const JobFn);
    // SAFETY: the pointer is only dereferenced while `Pool::run` keeps the closure alive.
    unsafe impl Send for Job {}

    #[derive(Default)]
    struct State {
        job: Option<Job>,
        generation: u64,
        pending: usize,
        panicked: bool,
        shutdown: bool,
    }

    #[derive(Default)]
    struct Shared {
        state: Mutex<State>,
        wake: Condvar,
        done: Condvar,
    }

    impl Shared {
        fn lock(&self) -> MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(|p| p.into_inner())
        }
    }

    /// Persistent threads that run one closure per call on every worker index, so a frame
    /// spawns nothing and allocates nothing.
    pub(super) struct Pool {
        shared: Arc<Shared>,
        workers: Vec<JoinHandle<()>>,
    }

    impl Pool {
        pub fn new(threads: usize) -> Self {
            let shared = Arc::new(Shared::default());
            let workers = (1..threads.max(1))
                .filter_map(|index| {
                    let shared = shared.clone();
                    std::thread::Builder::new()
                        .name("snaptern-compose".into())
                        .spawn(move || worker(index, &shared))
                        .ok()
                })
                .collect();
            Self { shared, workers }
        }

        pub fn threads(&self) -> usize {
            self.workers.len() + 1
        }

        /// Runs `f(i)` for every worker index `0..threads()` (0 on the calling thread) and
        /// returns when all have finished.
        pub fn run(&self, f: &(dyn Fn(usize) + Sync)) {
            if self.workers.is_empty() {
                f(0);
                return;
            }
            let ptr: *const (dyn Fn(usize) + Sync + '_) = f;
            // SAFETY: only the lifetime is erased; we wait for every worker below.
            let ptr: *const JobFn = unsafe { std::mem::transmute(ptr) };
            {
                let mut state = self.shared.lock();
                state.job = Some(Job(ptr));
                state.generation += 1;
                state.pending = self.workers.len();
            }
            self.shared.wake.notify_all();
            let own = catch_unwind(AssertUnwindSafe(|| f(0)));
            let mut state = self.shared.lock();
            while state.pending > 0 {
                state = self
                    .shared
                    .done
                    .wait(state)
                    .unwrap_or_else(|p| p.into_inner());
            }
            state.job = None;
            let panicked = std::mem::take(&mut state.panicked);
            drop(state);
            if let Err(payload) = own {
                resume_unwind(payload);
            }
            assert!(!panicked, "a compositor worker panicked");
        }
    }

    impl Drop for Pool {
        fn drop(&mut self) {
            self.shared.lock().shutdown = true;
            self.shared.wake.notify_all();
            for worker in self.workers.drain(..) {
                let _ = worker.join();
            }
        }
    }

    fn worker(index: usize, shared: &Shared) {
        let mut seen = 0;
        loop {
            let job = {
                let mut state = shared.lock();
                while !state.shutdown && state.generation == seen {
                    state = shared.wake.wait(state).unwrap_or_else(|p| p.into_inner());
                }
                if state.shutdown {
                    return;
                }
                seen = state.generation;
                state.job.expect("a job is set while pending")
            };
            // SAFETY: `run` keeps the closure alive until `pending` reaches zero.
            let result = catch_unwind(AssertUnwindSafe(|| unsafe { (*job.0)(index) }));
            let mut state = shared.lock();
            state.panicked |= result.is_err();
            state.pending -= 1;
            if state.pending == 0 {
                shared.done.notify_one();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;
    use snaptern_core::video::CursorStyle;
    use snaptern_core::{Point, Shape, Style, TextAlign, TimeRange};

    use super::*;

    fn noise(w: u32, h: u32, translucent: bool) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let v = (x * 7919 + y * 104_729).wrapping_mul(2_654_435_761);
            let a = if translucent && (x / 9 + y / 5) % 3 == 0 {
                (v >> 24) as u8
            } else {
                255
            };
            Rgba([v as u8, (v >> 8) as u8, (v >> 16) as u8, a])
        })
    }

    fn markup(id: u64, shape: Shape, style: Style) -> Annotation {
        Annotation::new(id, shape, style)
    }

    fn markups() -> Vec<Annotation> {
        let plain = Style {
            shadow: false,
            ..Style::default()
        };
        let wave = |x0: f32, y0: f32| -> Vec<Point> {
            (0..60)
                .map(|i| {
                    let t = i as f32;
                    Point::new(x0 + t * 3.0, y0 + (t * 0.4).sin() * 14.0)
                })
                .collect()
        };
        vec![
            markup(
                1,
                Shape::Rect {
                    rect: Rect::new(60.0, 40.0, 180.0, 90.0),
                    corner_radius: 12.0,
                },
                Style {
                    width: 8.0,
                    ..Style::default()
                },
            ),
            markup(
                2,
                Shape::Arrow {
                    from: Point::new(470.0, 300.0),
                    to: Point::new(330.0, 170.0),
                    control: None,
                    double_headed: false,
                },
                Style {
                    stroke: Color::BLUE,
                    width: 10.0,
                    ..Style::default()
                },
            ),
            // Partly outside the frame, so the patch is clipped on two sides.
            markup(
                3,
                Shape::Ellipse {
                    rect: Rect::new(-40.0, 250.0, 150.0, 120.0),
                },
                Style {
                    fill: Some(Color::rgba(52, 199, 89, 120)),
                    ..Style::default()
                },
            ),
            markup(
                4,
                Shape::Highlighter {
                    points: wave(250.0, 60.0),
                },
                Style {
                    stroke: Color::YELLOW,
                    width: 18.0,
                    ..plain
                },
            ),
            markup(
                5,
                Shape::Freehand {
                    points: wave(330.0, 330.0),
                },
                Style {
                    opacity: 0.6,
                    ..plain
                },
            ),
            markup(
                6,
                Shape::Text {
                    origin: Point::new(120.0, 180.0),
                    text: "Patch".into(),
                    font_size: 28.0,
                    bold: true,
                    align: TextAlign::Left,
                    background: Some(Color::BLACK),
                },
                Style::default(),
            ),
            markup(
                7,
                Shape::Counter {
                    center: Point::new(500.0, 30.0),
                    number: 3,
                    radius: 16.0,
                },
                Style::default(),
            ),
            markup(
                8,
                Shape::Line {
                    from: Point::new(20.0, 20.0),
                    to: Point::new(200.0, 28.0),
                },
                Style {
                    hand_drawn: true,
                    ..plain
                },
            ),
        ]
    }

    /// Markups drawn once on a transparent layer and blended differ from a direct draw only
    /// by rounding: at most 2 of 255 in any channel.
    fn assert_close(actual: &RgbaImage, expected: &RgbaImage, what: &str) {
        let worst = actual
            .as_raw()
            .iter()
            .zip(expected.as_raw())
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        assert!(worst.is_some_and(|w| w <= 2), "{what} differ by {worst:?}");
    }

    #[test]
    fn markup_patches_match_the_whole_frame_pass() {
        let frame = noise(520, 360, false);
        let all = markups();
        let mut timed = all.clone();
        timed[1].time = Some(TimeRange {
            start: 2.0,
            end: 3.0,
        });
        let singles = all.iter().map(|a| vec![a.clone()]);
        let sets = singles.chain([all[..2].to_vec(), all.clone(), timed]);
        for set in sets {
            let ids: Vec<_> = set.iter().map(|a| a.id).collect();
            let mut expected = frame.clone();
            apply_markups_whole(&mut expected, &set, 1.0);
            assert_ne!(expected.as_raw(), frame.as_raw(), "{ids:?} drew nothing");
            let mut actual = frame.clone();
            apply_markups(&mut actual, &set, 1.0);
            assert_close(&actual, &expected, &format!("markups {ids:?}"));
            // The second frame with the same markups reuses the cached layer.
            let mut again = frame.clone();
            apply_markups(&mut again, &set, 1.0);
            assert!(again.as_raw() == actual.as_raw(), "markups {ids:?} cached");
        }
    }

    #[test]
    fn the_cached_markup_layer_follows_changes() {
        let frame = noise(520, 360, false);
        let all = markups();
        let mut moved = all[0].clone();
        moved.shape = match moved.shape {
            Shape::Rect {
                rect,
                corner_radius,
            } => Shape::Rect {
                rect: Rect::new(rect.x + 40.0, rect.y + 10.0, rect.width, rect.height),
                corner_radius,
            },
            other => other,
        };
        let mut recoloured = all[0].clone();
        recoloured.style.stroke = Color::rgba(20, 200, 90, 255);
        let mut timed = all[1].clone();
        timed.time = Some(TimeRange {
            start: 0.0,
            end: 1.0,
        });
        let sets = [
            vec![all[0].clone()],
            vec![moved],
            vec![recoloured],
            vec![all[0].clone(), timed.clone()],
            vec![all[0].clone()],
        ];
        for t in [0.5, 2.0] {
            for set in &sets {
                let mut expected = frame.clone();
                apply_markups_whole(&mut expected, set, t);
                let mut actual = frame.clone();
                apply_markups(&mut actual, set, t);
                assert_close(&actual, &expected, &format!("markups at {t}"));
            }
        }
        // A frame of another size never sees the layer of the last one.
        let small = noise(300, 200, false);
        let mut expected = small.clone();
        apply_markups_whole(&mut expected, &sets[0], 0.5);
        let mut actual = small.clone();
        apply_markups(&mut actual, &sets[0], 0.5);
        assert_close(&actual, &expected, "a smaller frame");
    }

    #[test]
    fn markups_leave_the_rest_of_a_translucent_frame_alone() {
        let frame = noise(520, 360, true);
        let mut drawn = frame.clone();
        apply_markups(&mut drawn, &markups()[..1], 1.0);
        assert_ne!(drawn.get_pixel(64, 80), frame.get_pixel(64, 80));
        for (x, y) in [(0, 0), (400, 200), (519, 359), (30, 300)] {
            assert_eq!(drawn.get_pixel(x, y), frame.get_pixel(x, y), "({x}, {y})");
        }
    }

    #[test]
    fn shadows_kept_from_the_last_frame_match_a_fresh_draw() {
        let fresh = |frame: &RgbaImage, set: &[Annotation]| {
            let mut drawn = frame.clone();
            std::thread::scope(|scope| {
                scope.spawn(|| apply_markups(&mut drawn, set, 1.0));
            });
            drawn
        };
        let all = markups();
        let mut recoloured = all.clone();
        recoloured[0].style.stroke = Color::BLUE;
        let mut thinner = all.clone();
        thinner[1].style.width = 4.0;
        let large = (520, 360);
        let frames = [
            (large, all.clone()),
            (large, all.clone()),
            (large, recoloured),
            (large, all[..1].to_vec()),
            // The same rectangle, now cut off by the right and bottom edges.
            ((200, 100), all[..1].to_vec()),
            (large, all.clone()),
            (large, thinner),
            (large, all),
        ];
        for (i, ((w, h), set)) in frames.iter().enumerate() {
            let mut raw = noise(*w, *h, i % 3 == 2).into_raw();
            raw.rotate_left(i * 68);
            let frame = RgbaImage::from_raw(*w, *h, raw).unwrap();
            let mut actual = frame.clone();
            apply_markups(&mut actual, set, 1.0);
            assert_ne!(actual.as_raw(), frame.as_raw(), "frame {i} drew nothing");
            assert!(
                actual.as_raw() == fresh(&frame, set).as_raw(),
                "frame {i} differs from a fresh draw"
            );
        }
    }

    fn unit_spec(source: (u32, u32), backdrop: Backdrop) -> ComposeSpec {
        let padding = if backdrop.enabled {
            backdrop.padding as u32
        } else {
            0
        };
        ComposeSpec {
            source,
            crop: None,
            backdrop,
            output: (source.0 + 2 * padding, source.1 + 2 * padding),
            images: Default::default(),
            cursor: CursorStyle::default(),
        }
    }

    #[test]
    fn unit_rows_match_the_filter() {
        let styled = Backdrop {
            enabled: true,
            padding: 32.0,
            corner_radius: 14.0,
            shadow: 0.6,
            ..Backdrop::default()
        };
        let square = Backdrop {
            corner_radius: 0.0,
            ..styled.clone()
        };
        let bordered = Backdrop {
            border: Some(snaptern_core::Border {
                width: 3.0,
                color: Color::rgba(255, 255, 255, 180),
            }),
            ..styled.clone()
        };
        let state = |cursor| FrameState {
            camera: Camera::IDENTITY,
            prev_camera: None,
            cursor,
            prev_cursor: None,
            blur: MotionStyle::default(),
            fast: false,
        };
        let cursor = CursorState {
            x: 130.0,
            y: 90.0,
            opacity: 1.0,
            scale: 1.0,
            tilt: 0.0,
            shape: 0,
            click: None,
        };
        let cases = [
            (styled.clone(), false, None),
            (styled.clone(), true, None),
            (styled, false, Some(cursor)),
            (square, false, None),
            (bordered, true, None),
        ];
        for (index, (backdrop, translucent, cursor)) in cases.into_iter().enumerate() {
            let source = noise(320, 200, translucent);
            let spec = unit_spec(source.dimensions(), backdrop);
            let state = state(cursor);
            let mut copied = Compositor::new(spec.clone());
            let fast = copied.frame(&source, &state).clone();
            let unit = copied.taps[..copied.geo.w]
                .iter()
                .all(|taps| taps.w[2] == 0.0);
            assert!(unit, "case {index} is not shown pixel for pixel");
            let mut filtered = Compositor::new(spec);
            filtered.copy_unit_rows = false;
            let slow = filtered.frame(&source, &state);
            assert!(fast.as_raw() == slow.as_raw(), "case {index} differs");
        }
    }
}
