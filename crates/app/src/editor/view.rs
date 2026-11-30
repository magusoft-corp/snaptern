//! Viewport math: zoom, pan and rotation between canvas, display and screen space.
//!
//! * canvas space — document pixels (`Document` coordinates).
//! * display space — the shown frame after rotation, origin at its top-left, canvas units.
//! * screen space — logical pixels inside the canvas area of the window.

use std::borrow::Cow;

use snaptern_core::{Point, Rect, Rotation};
use snaptern_render::Viewport;

pub const MIN_ZOOM: f32 = 0.05;
pub const MAX_ZOOM: f32 = 32.0;
/// Margin around the image when fitting it into the canvas area.
const FIT_MARGIN: f32 = 36.0;
/// Largest render buffer side (keeps memory bounded at extreme sizes).
const MAX_BUFFER_SIDE: f32 = 8192.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// Screen pixels per canvas pixel.
    pub zoom: f32,
    /// Screen position of the display-space origin.
    pub offset: Point,
    /// Size of the canvas area in logical pixels.
    pub area: (f32, f32),
    /// Canvas-space rect being shown (visible rect, or whole canvas while cropping).
    pub frame: Rect,
    pub rotation: Rotation,
    /// Whether the user zoomed/panned manually (otherwise the view keeps fitting).
    pub manual: bool,
    /// Extra room around the frame (backdrop padding, canvas units) kept visible when fitting.
    pub padding: f32,
    /// Image pixels per point (2 for a Retina capture). "100%" shows one point per
    /// logical pixel, like Preview, so an @2x capture opens at its on-screen size.
    pub pixel_scale: f32,
}

/// What to render for the current view and where to put it on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderPlan {
    pub viewport: Viewport,
    /// Screen rect of the rendered image (logical px).
    pub screen: Rect,
    pub rotation: Rotation,
}

impl Default for View {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            offset: Point::default(),
            area: (800.0, 600.0),
            frame: Rect::new(0.0, 0.0, 1.0, 1.0),
            rotation: Rotation::None,
            manual: false,
            padding: 0.0,
            pixel_scale: 1.0,
        }
    }
}

fn swaps(rotation: Rotation) -> bool {
    matches!(rotation, Rotation::Cw90 | Rotation::Cw270)
}

impl View {
    /// Size of the frame in display space (rotation applied).
    pub fn display_size(&self) -> (f32, f32) {
        if swaps(self.rotation) {
            (self.frame.height, self.frame.width)
        } else {
            (self.frame.width, self.frame.height)
        }
    }

    pub fn canvas_to_display(&self, p: Point) -> Point {
        let (u, v) = (p.x - self.frame.x, p.y - self.frame.y);
        let (w, h) = (self.frame.width, self.frame.height);
        match self.rotation {
            Rotation::None => Point::new(u, v),
            Rotation::Cw90 => Point::new(h - v, u),
            Rotation::Cw180 => Point::new(w - u, h - v),
            Rotation::Cw270 => Point::new(v, w - u),
        }
    }

    pub fn display_to_canvas(&self, d: Point) -> Point {
        let (w, h) = (self.frame.width, self.frame.height);
        let (u, v) = match self.rotation {
            Rotation::None => (d.x, d.y),
            Rotation::Cw90 => (d.y, h - d.x),
            Rotation::Cw180 => (w - d.x, h - d.y),
            Rotation::Cw270 => (w - d.y, d.x),
        };
        Point::new(u + self.frame.x, v + self.frame.y)
    }

    pub fn screen_point(&self, p: Point) -> Point {
        let d = self.canvas_to_display(p);
        Point::new(
            self.offset.x + d.x * self.zoom,
            self.offset.y + d.y * self.zoom,
        )
    }

    pub fn canvas_point(&self, x: f32, y: f32) -> Point {
        self.display_to_canvas(Point::new(
            (x - self.offset.x) / self.zoom,
            (y - self.offset.y) / self.zoom,
        ))
    }

    /// Axis-aligned screen rect of a canvas rect.
    pub fn rect_to_screen(&self, r: Rect) -> Rect {
        let a = self.screen_point(Point::new(r.x, r.y));
        let b = self.screen_point(Point::new(r.right(), r.bottom()));
        Rect::from_points(a, b)
    }

    /// Screen rect of the whole frame.
    pub fn frame_on_screen(&self) -> Rect {
        let (w, h) = self.display_size();
        Rect::new(self.offset.x, self.offset.y, w * self.zoom, h * self.zoom)
    }

    pub fn fit_zoom(&self) -> f32 {
        let (w, h) = self.display_size();
        let (w, h) = (w + 2.0 * self.padding, h + 2.0 * self.padding);
        let aw = (self.area.0 - 2.0 * FIT_MARGIN).max(40.0);
        let ah = (self.area.1 - 2.0 * FIT_MARGIN).max(40.0);
        (aw / w.max(1.0)).min(ah / h.max(1.0)).min(self.unit_zoom())
    }

    /// Zoom shown as "100%": one image point per logical pixel.
    pub fn unit_zoom(&self) -> f32 {
        1.0 / self.pixel_scale.max(0.01)
    }

    /// Zoom as the percentage shown in the status bar (relative to points).
    pub fn percent(&self) -> f32 {
        self.zoom * self.pixel_scale * 100.0
    }

    pub fn set_pixel_scale(&mut self, scale: f32) {
        let scale = if scale > 0.0 { scale } else { 1.0 };
        if scale != self.pixel_scale {
            self.pixel_scale = scale;
            if !self.manual {
                self.fit();
            }
        }
    }

    /// Fits the frame into the area (never upscales past 100%) and centers it.
    pub fn fit(&mut self) {
        self.zoom = self.fit_zoom();
        self.manual = false;
        self.center();
    }

    /// 100% zoom, centered.
    pub fn actual_size(&mut self) {
        self.zoom = self.unit_zoom();
        self.manual = true;
        self.center();
    }

    pub fn center(&mut self) {
        let (w, h) = self.display_size();
        self.offset = Point::new(
            ((self.area.0 - w * self.zoom) / 2.0).round(),
            ((self.area.1 - h * self.zoom) / 2.0).round(),
        );
    }

    /// Zooms keeping the screen point (`sx`, `sy`) fixed.
    pub fn zoom_at(&mut self, zoom: f32, sx: f32, sy: f32) {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let dx = (sx - self.offset.x) / self.zoom;
        let dy = (sy - self.offset.y) / self.zoom;
        self.zoom = zoom;
        self.offset = Point::new(sx - dx * zoom, sy - dy * zoom);
        self.manual = true;
        self.clamp_pan();
    }

    /// Zooms around the area center to the next step of a macOS-like ladder.
    pub fn zoom_step(&mut self, zoom_in: bool) {
        const STEPS: [f32; 15] = [
            0.05, 0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 8.0, 16.0,
        ];
        let z = self.zoom * self.pixel_scale;
        let next = if zoom_in {
            STEPS
                .iter()
                .copied()
                .find(|s| *s > z * 1.01)
                .unwrap_or(MAX_ZOOM)
        } else {
            STEPS
                .iter()
                .rev()
                .copied()
                .find(|s| *s < z / 1.01)
                .unwrap_or(MIN_ZOOM)
        };
        self.zoom_at(
            next / self.pixel_scale,
            self.area.0 / 2.0,
            self.area.1 / 2.0,
        );
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        self.offset = self.offset.offset(dx, dy);
        self.manual = true;
        self.clamp_pan();
    }

    /// Keeps at least part of the image on screen.
    pub fn clamp_pan(&mut self) {
        let (w, h) = self.display_size();
        let (sw, sh) = (w * self.zoom, h * self.zoom);
        let clamp_axis = |off: f32, size: f32, area: f32| {
            let keep = 80f32.min(size).min(area);
            off.clamp(keep - size, area - keep)
        };
        self.offset.x = clamp_axis(self.offset.x, sw, self.area.0);
        self.offset.y = clamp_axis(self.offset.y, sh, self.area.1);
    }

    /// Updates the area size, keeping the view fitted unless the user zoomed manually.
    pub fn set_area(&mut self, w: f32, h: f32) {
        if (w, h) == self.area {
            return;
        }
        let old = self.area;
        self.area = (w.max(1.0), h.max(1.0));
        if self.manual {
            self.offset = self.offset.offset((w - old.0) / 2.0, (h - old.1) / 2.0);
            self.clamp_pan();
        } else {
            self.fit();
        }
    }

    /// Changes the frame (crop applied/cancelled, rotation, canvas grew).
    pub fn set_frame(&mut self, frame: Rect, rotation: Rotation) {
        if frame == self.frame && rotation == self.rotation {
            return;
        }
        self.frame = frame;
        self.rotation = rotation;
        if self.manual {
            self.clamp_pan();
        } else {
            self.fit();
        }
    }

    pub fn set_padding(&mut self, padding: f32) {
        if padding != self.padding {
            self.padding = padding;
            if !self.manual {
                self.fit();
            }
        }
    }

    /// The part of the frame visible on screen, as a renderer viewport. `scale` is the
    /// window's device pixel ratio so the result is crisp on HiDPI screens.
    ///
    /// The frame origin snaps to whole device pixels, so a pan moves the image by
    /// whole pixels: a fully visible frame keeps the same viewport (nothing to
    /// re-render) and a clipped one shifts it, which the renderer reuses.
    pub fn render_plan(&self, scale: f32) -> Option<RenderPlan> {
        let k = self.zoom * scale;
        let (w, h) = self.display_size();
        let ox = (self.offset.x * scale).round();
        let oy = (self.offset.y * scale).round();
        let x0 = ox.max(0.0);
        let y0 = oy.max(0.0);
        let x1 = (ox + w * k).min(self.area.0 * scale).ceil();
        let y1 = (oy + h * k).min(self.area.1 * scale).ceil();
        if x1 <= x0 || y1 <= y0 || !k.is_finite() || k <= 0.0 {
            return None;
        }
        let a = self.display_to_canvas(Point::new((x0 - ox) / k, (y0 - oy) / k));
        let b = self.display_to_canvas(Point::new((x1 - ox) / k, (y1 - oy) / k));
        let source = Rect::from_points(a, b);
        if source.is_empty() {
            return None;
        }
        let (mut px_w, mut px_h) = (x1 - x0, y1 - y0);
        let limit = px_w.max(px_h) / MAX_BUFFER_SIDE;
        if limit > 1.0 {
            px_w /= limit;
            px_h /= limit;
        }
        let (width, height) = if swaps(self.rotation) {
            (px_h, px_w)
        } else {
            (px_w, px_h)
        };
        Some(RenderPlan {
            viewport: Viewport {
                source,
                width: (width.round() as u32).max(1),
                height: (height.round() as u32).max(1),
            },
            screen: Rect::new(x0 / scale, y0 / scale, (x1 - x0) / scale, (y1 - y0) / scale),
            rotation: self.rotation,
        })
    }

    /// Pans so canvas point `p` lands on screen point (`sx`, `sy`).
    pub fn center_on(&mut self, p: Point, sx: f32, sy: f32) {
        let d = self.canvas_to_display(p);
        self.offset = Point::new(sx - d.x * self.zoom, sy - d.y * self.zoom);
        self.manual = true;
        self.clamp_pan();
    }

    /// Converts a screen distance into canvas pixels.
    pub fn canvas_len(&self, screen_px: f32) -> f32 {
        screen_px / self.zoom
    }
}

/// Rotates a rendered buffer into display orientation.
pub fn rotate_buffer(img: &image::RgbaImage, rotation: Rotation) -> Cow<'_, image::RgbaImage> {
    match rotation {
        Rotation::None => Cow::Borrowed(img),
        Rotation::Cw90 => Cow::Owned(image::imageops::rotate90(img)),
        Rotation::Cw180 => Cow::Owned(image::imageops::rotate180(img)),
        Rotation::Cw270 => Cow::Owned(image::imageops::rotate270(img)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(rotation: Rotation) -> View {
        let mut v = View {
            area: (1000.0, 800.0),
            frame: Rect::new(10.0, 20.0, 400.0, 200.0),
            rotation,
            ..View::default()
        };
        v.fit();
        v
    }

    #[test]
    fn screen_roundtrip_all_rotations() {
        for r in [
            Rotation::None,
            Rotation::Cw90,
            Rotation::Cw180,
            Rotation::Cw270,
        ] {
            let v = view(r);
            let p = Point::new(123.0, 77.0);
            let s = v.screen_point(p);
            let back = v.canvas_point(s.x, s.y);
            assert!(
                (back.x - p.x).abs() < 1e-3 && (back.y - p.y).abs() < 1e-3,
                "{r:?}"
            );
        }
    }

    #[test]
    fn fit_never_upscales_and_centers() {
        let v = view(Rotation::None);
        assert_eq!(v.zoom, 1.0);
        let f = v.frame_on_screen();
        assert_eq!(f.x, 300.0);
        assert_eq!(f.y, 300.0);
    }

    #[test]
    fn rotation_swaps_frame() {
        let v = view(Rotation::Cw90);
        assert_eq!(v.display_size(), (200.0, 400.0));
        // Canvas top-left lands at the display top-right after a clockwise turn.
        let d = v.canvas_to_display(Point::new(10.0, 20.0));
        assert_eq!(d, Point::new(200.0, 0.0));
    }

    #[test]
    fn zoom_at_keeps_point_fixed() {
        let mut v = view(Rotation::None);
        let before = v.canvas_point(400.0, 350.0);
        v.zoom_at(3.0, 400.0, 350.0);
        let after = v.canvas_point(400.0, 350.0);
        assert!((before.x - after.x).abs() < 1e-3 && (before.y - after.y).abs() < 1e-3);
    }

    #[test]
    fn render_plan_clips_to_area() {
        let mut v = view(Rotation::None);
        v.zoom_at(4.0, 500.0, 400.0);
        let plan = v.render_plan(2.0).unwrap();
        assert!(plan.screen.width <= 1000.0 && plan.screen.height <= 800.0);
        assert_eq!(plan.viewport.width, (plan.screen.width * 2.0) as u32);
        let rotated = view(Rotation::Cw90).render_plan(1.0).unwrap();
        assert_eq!(rotated.viewport.width, 400);
        assert_eq!(rotated.viewport.height, 200);
    }

    #[test]
    fn retina_captures_open_at_point_size() {
        let mut v = View {
            area: (1000.0, 800.0),
            frame: Rect::new(0.0, 0.0, 800.0, 400.0),
            ..View::default()
        };
        v.set_pixel_scale(2.0);
        assert_eq!(v.zoom, 0.5);
        assert_eq!(v.percent(), 100.0);
        v.zoom_step(true);
        assert_eq!(v.percent(), 125.0);
        v.actual_size();
        assert_eq!(v.zoom, 0.5);
        v.zoom_step(false);
        assert_eq!(v.percent(), 75.0);
    }

    #[test]
    fn center_on_moves_a_point_to_the_target() {
        let mut v = view(Rotation::None);
        v.zoom_at(2.0, 0.0, 0.0);
        v.center_on(Point::new(100.0, 100.0), 300.0, 200.0);
        let s = v.screen_point(Point::new(100.0, 100.0));
        assert!((s.x - 300.0).abs() < 1e-3 && (s.y - 200.0).abs() < 1e-3);
    }
}
