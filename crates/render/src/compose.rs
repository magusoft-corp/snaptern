//! Video frame compositor: crop, backdrop, zoom camera, styled cursor, click effects and
//! accumulation motion blur. One `Compositor` serves the editor preview and export.

use crate::background::Images;
use image::RgbaImage;
use snaptern_core::motion::{Camera, CursorState};
use snaptern_core::video::{CursorStyle, MotionStyle};
use snaptern_core::{Annotation, Backdrop, Rect};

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

/// Caches the background-plus-shadow, corner mask and cursor sprites for one [`ComposeSpec`].
#[derive(Debug)]
pub struct Compositor {
    spec: ComposeSpec,
    out: RgbaImage,
}

impl Compositor {
    /// Prepares caches for `spec` (the expensive part; done once per session).
    pub fn new(spec: ComposeSpec) -> Self {
        let out = RgbaImage::new(spec.output.0, spec.output.1);
        Self { spec, out }
    }

    pub fn output_size(&self) -> (u32, u32) {
        self.spec.output
    }

    /// Composes one frame into `out` (`output_size` RGBA, straight alpha): the camera zooms
    /// the whole card (content, corners, inset, shadow) over the static background; the
    /// cursor is drawn in camera space; motion blur accumulates K sub-frames when the camera
    /// moved more than one pixel. With scale 1, no backdrop and no cursor the output equals
    /// the source exactly. No allocation per frame after warm-up.
    pub fn frame_into(&mut self, source: &RgbaImage, state: &FrameState, out: &mut [u8]) {
        let _ = (source, state, out, &self.out);
        todo!("WP3: Compositor::frame_into")
    }

    /// Same as [`Compositor::frame_into`], into an internal buffer.
    pub fn frame(&mut self, source: &RgbaImage, state: &FrameState) -> &RgbaImage {
        let _ = (source, state);
        todo!("WP3: Compositor::frame")
    }
}

/// Draws the markups visible at source time `t` onto the decoded source frame in place,
/// including blur, pixelate and spotlight (they sample `source`), so they zoom with the content.
pub fn apply_markups(source: &mut RgbaImage, markups: &[Annotation], t: f64) {
    let _ = (source, markups, t);
    todo!("WP3: apply_markups")
}
