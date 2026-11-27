//! Pure region-selection logic used by the capture overlay: creating, resizing and moving
//! the selection rectangle, freeform (lasso) paths, handle hit-testing and pixel helpers.
//! All coordinates are logical pixels relative to one overlay window. No Slint here.

use snaptern_core::{Point, Rect};

/// Selections smaller than this (in both directions) count as a click.
pub const MIN_DRAG: f32 = 4.0;
/// Hit radius around handles.
const HANDLE_HIT: f32 = 9.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    NW,
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
    Inside,
}

impl Handle {
    pub const CORNERS_AND_EDGES: [Handle; 8] = [
        Handle::NW,
        Handle::N,
        Handle::NE,
        Handle::E,
        Handle::SE,
        Handle::S,
        Handle::SW,
        Handle::W,
    ];

    /// Position of the handle on `r`.
    pub fn position(self, r: &Rect) -> Point {
        let (cx, cy) = (r.x + r.width / 2.0, r.y + r.height / 2.0);
        match self {
            Handle::NW => Point::new(r.x, r.y),
            Handle::N => Point::new(cx, r.y),
            Handle::NE => Point::new(r.right(), r.y),
            Handle::E => Point::new(r.right(), cy),
            Handle::SE => Point::new(r.right(), r.bottom()),
            Handle::S => Point::new(cx, r.bottom()),
            Handle::SW => Point::new(r.x, r.bottom()),
            Handle::W => Point::new(r.x, cy),
            Handle::Inside => r.center(),
        }
    }

    /// Mouse cursor shown over the handle (matches `cursor-kind` in overlay.slint).
    pub fn cursor(self) -> CursorKind {
        match self {
            Handle::NW | Handle::SE => CursorKind::ResizeNwse,
            Handle::NE | Handle::SW => CursorKind::ResizeNesw,
            Handle::N | Handle::S => CursorKind::ResizeNs,
            Handle::E | Handle::W => CursorKind::ResizeEw,
            Handle::Inside => CursorKind::Move,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorKind {
    Crosshair = 0,
    Move = 1,
    ResizeNwse = 2,
    ResizeNesw = 3,
    ResizeNs = 4,
    ResizeEw = 5,
    Arrow = 6,
}

#[derive(Debug, Clone, PartialEq)]
enum Drag {
    None,
    Creating { anchor: Point },
    Resizing { handle: Handle, orig: Rect },
    Moving { orig: Rect, start: Point },
    Lasso,
}

/// What a pointer release produced.
#[derive(Debug, Clone, PartialEq)]
pub enum Release {
    Nothing,
    /// The pointer was pressed and released without dragging.
    Click(Point),
    /// A new selection was drawn.
    Selected(Rect),
    /// An existing selection was moved or resized.
    Adjusted(Rect),
}

#[derive(Debug, Clone)]
pub struct Selection {
    pub rect: Option<Rect>,
    /// Freeform outline (closed polygon) when the selection was drawn as a lasso.
    pub lasso: Vec<Point>,
    pub lasso_mode: bool,
    /// When false, the selection can't be moved or resized (e.g. after quick markup).
    pub adjustable: bool,
    bounds: (f32, f32),
    drag: Drag,
}

impl Selection {
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            rect: None,
            lasso: Vec::new(),
            lasso_mode: false,
            adjustable: true,
            bounds: (width, height),
            drag: Drag::None,
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.drag != Drag::None
    }

    pub fn is_creating(&self) -> bool {
        matches!(self.drag, Drag::Creating { .. } | Drag::Lasso)
    }

    pub fn clear(&mut self) {
        self.rect = None;
        self.lasso.clear();
        self.drag = Drag::None;
        self.adjustable = true;
    }

    pub fn set_rect(&mut self, r: Rect) {
        self.rect = Some(self.clamp(r));
        self.lasso.clear();
    }

    /// Which handle (or the inside) of the current selection is under `p`.
    pub fn hit(&self, p: Point) -> Option<Handle> {
        let r = self.rect?;
        if !self.adjustable {
            return None;
        }
        if self.lasso.is_empty() {
            let mut best: Option<(f32, Handle)> = None;
            for h in Handle::CORNERS_AND_EDGES {
                let d = h.position(&r).distance(p);
                if d <= HANDLE_HIT && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, h));
                }
            }
            if let Some((_, h)) = best {
                return Some(h);
            }
        }
        r.contains(p).then_some(Handle::Inside)
    }

    pub fn cursor_at(&self, p: Point) -> CursorKind {
        self.hit(p).map_or(CursorKind::Crosshair, Handle::cursor)
    }

    pub fn press(&mut self, p: Point) {
        let p = self.clamp_point(p);
        match self.hit(p) {
            Some(Handle::Inside) => {
                self.drag = Drag::Moving {
                    orig: self.rect.unwrap_or_default(),
                    start: p,
                }
            }
            Some(handle) => {
                self.drag = Drag::Resizing {
                    handle,
                    orig: self.rect.unwrap_or_default(),
                }
            }
            None if self.lasso_mode => {
                self.rect = None;
                self.lasso = vec![p];
                self.drag = Drag::Lasso;
            }
            None => {
                self.drag = Drag::Creating { anchor: p };
            }
        }
    }

    /// Pointer moved while pressed. `square` locks the aspect ratio to 1:1 (Shift).
    pub fn drag_to(&mut self, p: Point, square: bool) {
        let p = self.clamp_point(p);
        match self.drag.clone() {
            Drag::None => {}
            Drag::Creating { anchor } => {
                let q = if square { square_point(anchor, p) } else { p };
                let r = Rect::from_points(anchor, q);
                self.rect = Some(self.clamp(r));
                self.lasso.clear();
            }
            Drag::Lasso => {
                if self.lasso.last().is_none_or(|l| l.distance(p) >= 1.5) {
                    self.lasso.push(p);
                }
                self.rect = Some(Rect::bounding(&self.lasso));
            }
            Drag::Moving { orig, start } => {
                let (bw, bh) = self.bounds;
                let x = (orig.x + p.x - start.x).clamp(0.0, (bw - orig.width).max(0.0));
                let y = (orig.y + p.y - start.y).clamp(0.0, (bh - orig.height).max(0.0));
                self.rect = Some(Rect::new(x, y, orig.width, orig.height));
            }
            Drag::Resizing { handle, orig } => {
                self.rect = Some(self.clamp(resize(orig, handle, p, square)));
            }
        }
    }

    pub fn release(&mut self, p: Point) -> Release {
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        match drag {
            Drag::None => Release::Nothing,
            Drag::Creating { anchor } => match self.rect {
                Some(r) if r.width >= MIN_DRAG || r.height >= MIN_DRAG => {
                    let r = Rect::new(r.x.round(), r.y.round(), r.width.round(), r.height.round());
                    self.rect = Some(Rect::new(r.x, r.y, r.width.max(1.0), r.height.max(1.0)));
                    Release::Selected(self.rect.unwrap())
                }
                _ => {
                    self.rect = None;
                    Release::Click(anchor)
                }
            },
            Drag::Lasso => {
                let r = Rect::bounding(&self.lasso);
                if self.lasso.len() < 3 || (r.width < MIN_DRAG && r.height < MIN_DRAG) {
                    self.lasso.clear();
                    self.rect = None;
                    Release::Click(self.clamp_point(p))
                } else {
                    self.rect = Some(r);
                    Release::Selected(r)
                }
            }
            Drag::Moving { .. } | Drag::Resizing { .. } => match self.rect {
                Some(r) => {
                    let r = Rect::new(r.x.round(), r.y.round(), r.width.round(), r.height.round());
                    let r = Rect::new(r.x, r.y, r.width.max(1.0), r.height.max(1.0));
                    self.rect = Some(r);
                    Release::Adjusted(r)
                }
                None => Release::Nothing,
            },
        }
    }

    /// Moves the selection by whole pixels (arrow keys).
    pub fn nudge(&mut self, dx: f32, dy: f32) {
        if let Some(r) = self.rect
            && self.adjustable
        {
            let (bw, bh) = self.bounds;
            let x = (r.x + dx).clamp(0.0, (bw - r.width).max(0.0));
            let y = (r.y + dy).clamp(0.0, (bh - r.height).max(0.0));
            let (ox, oy) = (x - r.x, y - r.y);
            self.rect = Some(Rect::new(x, y, r.width, r.height));
            for p in &mut self.lasso {
                *p = p.offset(ox, oy);
            }
        }
    }

    fn clamp_point(&self, p: Point) -> Point {
        Point::new(p.x.clamp(0.0, self.bounds.0), p.y.clamp(0.0, self.bounds.1))
    }

    fn clamp(&self, r: Rect) -> Rect {
        let b = Rect::new(0.0, 0.0, self.bounds.0, self.bounds.1);
        r.intersect(&b).unwrap_or(Rect::new(
            r.x.clamp(0.0, b.width),
            r.y.clamp(0.0, b.height),
            0.0,
            0.0,
        ))
    }
}

fn square_point(anchor: Point, p: Point) -> Point {
    let dx = p.x - anchor.x;
    let dy = p.y - anchor.y;
    let side = dx.abs().max(dy.abs());
    Point::new(
        anchor.x + side * dx.signum_or_one(),
        anchor.y + side * dy.signum_or_one(),
    )
}

trait SignumOrOne {
    fn signum_or_one(self) -> f32;
}

impl SignumOrOne for f32 {
    fn signum_or_one(self) -> f32 {
        if self < 0.0 { -1.0 } else { 1.0 }
    }
}

fn resize(orig: Rect, handle: Handle, p: Point, square: bool) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (orig.x, orig.y, orig.right(), orig.bottom());
    match handle {
        Handle::NW => (x0, y0) = (p.x, p.y),
        Handle::N => y0 = p.y,
        Handle::NE => (x1, y0) = (p.x, p.y),
        Handle::E => x1 = p.x,
        Handle::SE => (x1, y1) = (p.x, p.y),
        Handle::S => y1 = p.y,
        Handle::SW => (x0, y1) = (p.x, p.y),
        Handle::W => x0 = p.x,
        Handle::Inside => {}
    }
    let is_corner = matches!(handle, Handle::NW | Handle::NE | Handle::SE | Handle::SW);
    if square && is_corner {
        // The corner opposite to the dragged one stays fixed.
        let anchor = match handle {
            Handle::NW => Point::new(orig.right(), orig.bottom()),
            Handle::NE => Point::new(orig.x, orig.bottom()),
            Handle::SE => Point::new(orig.x, orig.y),
            _ => Point::new(orig.right(), orig.y),
        };
        return Rect::from_points(anchor, square_point(anchor, p));
    }
    Rect::from_points(Point::new(x0, y0), Point::new(x1, y1))
}

/// Logical rect → physical pixel rect clamped to an image of `w × h`.
pub fn to_physical(r: Rect, scale: f32, w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
    Rect::new(r.x * scale, r.y * scale, r.width * scale, r.height * scale)
        .to_pixels(snaptern_core::Size::new(w, h))
}

/// Makes every pixel outside `polygon` (image pixel coordinates) fully transparent.
pub fn mask_outside_polygon(img: &mut image::RgbaImage, polygon: &[Point]) {
    if polygon.len() < 3 {
        return;
    }
    let (w, h) = img.dimensions();
    let mut xs: Vec<f32> = Vec::new();
    for y in 0..h {
        // Scanline fill using the even-odd rule at the pixel center.
        let sy = y as f32 + 0.5;
        xs.clear();
        for i in 0..polygon.len() {
            let a = polygon[i];
            let b = polygon[(i + 1) % polygon.len()];
            if (a.y <= sy && b.y > sy) || (b.y <= sy && a.y > sy) {
                xs.push(a.x + (sy - a.y) / (b.y - a.y) * (b.x - a.x));
            }
        }
        xs.sort_by(f32::total_cmp);
        let (spans, _) = xs.as_chunks::<2>();
        let mut inside_spans = spans.iter();
        let mut next_span = inside_spans.next();
        for x in 0..w {
            let sx = x as f32 + 0.5;
            while let Some(span) = next_span {
                if sx > span[1] {
                    next_span = inside_spans.next();
                } else {
                    break;
                }
            }
            let inside = next_span.is_some_and(|s| sx >= s[0] && sx <= s[1]);
            if !inside {
                img.get_pixel_mut(x, y).0[3] = 0;
            }
        }
    }
}

/// SVG path (Slint `Path.commands`) that covers the whole `w × h` area except `polygon`,
/// filled with the even-odd rule to dim everything outside a lasso.
pub fn dim_outside_path(w: f32, h: f32, polygon: &[Point]) -> String {
    let mut s = format!("M 0 0 L {w} 0 L {w} {h} L 0 {h} Z");
    if polygon.len() >= 3 {
        s.push_str(&polygon_path(polygon));
    }
    s
}

/// Closed SVG path through `points`.
pub fn polygon_path(points: &[Point]) -> String {
    let mut s = String::with_capacity(points.len() * 16);
    for (i, p) in points.iter().enumerate() {
        s.push_str(if i == 0 { " M " } else { " L " });
        s.push_str(&format!("{:.1} {:.1}", p.x, p.y));
    }
    if !points.is_empty() {
        s.push_str(" Z");
    }
    s
}

/// "#RRGGBB" for a pixel.
pub fn hex(p: image::Rgba<u8>) -> String {
    format!("#{:02X}{:02X}{:02X}", p.0[0], p.0[1], p.0[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sel() -> Selection {
        Selection::new(800.0, 600.0)
    }

    #[test]
    fn drag_creates_selection_and_click_is_click() {
        let mut s = sel();
        s.press(Point::new(100.0, 100.0));
        s.drag_to(Point::new(50.0, 300.0), false);
        assert_eq!(
            s.release(Point::new(50.0, 300.0)),
            Release::Selected(Rect::new(50.0, 100.0, 50.0, 200.0))
        );

        let mut s = sel();
        s.press(Point::new(10.0, 10.0));
        s.drag_to(Point::new(11.0, 12.0), false);
        assert_eq!(
            s.release(Point::new(11.0, 12.0)),
            Release::Click(Point::new(10.0, 10.0))
        );
        assert!(s.rect.is_none());
    }

    #[test]
    fn shift_locks_square() {
        let mut s = sel();
        s.press(Point::new(100.0, 100.0));
        s.drag_to(Point::new(160.0, 120.0), true);
        assert_eq!(s.rect, Some(Rect::new(100.0, 100.0, 60.0, 60.0)));
        s.drag_to(Point::new(80.0, 20.0), true);
        assert_eq!(s.rect, Some(Rect::new(20.0, 20.0, 80.0, 80.0)));
    }

    #[test]
    fn selection_is_clamped_to_screen() {
        let mut s = sel();
        s.press(Point::new(700.0, 500.0));
        s.drag_to(Point::new(900.0, 700.0), false);
        assert_eq!(s.rect, Some(Rect::new(700.0, 500.0, 100.0, 100.0)));
    }

    #[test]
    fn handles_resize_and_inside_moves() {
        let mut s = sel();
        s.set_rect(Rect::new(100.0, 100.0, 200.0, 100.0));
        assert_eq!(s.hit(Point::new(300.0, 200.0)), Some(Handle::SE));
        assert_eq!(s.hit(Point::new(200.0, 101.0)), Some(Handle::N));
        assert_eq!(s.hit(Point::new(150.0, 150.0)), Some(Handle::Inside));
        assert_eq!(s.hit(Point::new(10.0, 10.0)), None);

        s.press(Point::new(300.0, 200.0));
        s.drag_to(Point::new(400.0, 250.0), false);
        assert_eq!(
            s.release(Point::new(400.0, 250.0)),
            Release::Adjusted(Rect::new(100.0, 100.0, 300.0, 150.0))
        );

        // Dragging an edge past the opposite edge flips instead of going negative.
        s.press(Point::new(100.0, 175.0));
        s.drag_to(Point::new(500.0, 175.0), false);
        assert_eq!(s.rect, Some(Rect::new(400.0, 100.0, 100.0, 150.0)));
        s.release(Point::new(500.0, 175.0));

        s.press(Point::new(450.0, 150.0));
        s.drag_to(Point::new(1000.0, 150.0), false);
        assert_eq!(s.rect, Some(Rect::new(700.0, 100.0, 100.0, 150.0)));
    }

    #[test]
    fn locked_selection_ignores_handles() {
        let mut s = sel();
        s.set_rect(Rect::new(100.0, 100.0, 200.0, 100.0));
        s.adjustable = false;
        assert_eq!(s.hit(Point::new(150.0, 150.0)), None);
        s.nudge(5.0, 0.0);
        assert_eq!(s.rect, Some(Rect::new(100.0, 100.0, 200.0, 100.0)));
    }

    #[test]
    fn nudge_moves_within_bounds() {
        let mut s = sel();
        s.set_rect(Rect::new(0.0, 10.0, 100.0, 100.0));
        s.nudge(-10.0, 1.0);
        assert_eq!(s.rect, Some(Rect::new(0.0, 11.0, 100.0, 100.0)));
        s.nudge(10.0, 0.0);
        assert_eq!(s.rect, Some(Rect::new(10.0, 11.0, 100.0, 100.0)));
    }

    #[test]
    fn lasso_selects_bounding_box() {
        let mut s = sel();
        s.lasso_mode = true;
        s.press(Point::new(100.0, 100.0));
        for p in [(200.0, 100.0), (200.0, 200.0), (100.0, 200.0)] {
            s.drag_to(Point::new(p.0, p.1), false);
        }
        assert_eq!(
            s.release(Point::new(100.0, 200.0)),
            Release::Selected(Rect::new(100.0, 100.0, 100.0, 100.0))
        );
        assert_eq!(s.lasso.len(), 4);
    }

    #[test]
    fn polygon_mask_clears_outside() {
        let mut img = image::RgbaImage::from_pixel(10, 10, image::Rgba([1, 2, 3, 255]));
        let tri = [
            Point::new(0.0, 0.0),
            Point::new(10.0, 0.0),
            Point::new(0.0, 10.0),
        ];
        mask_outside_polygon(&mut img, &tri);
        assert_eq!(img.get_pixel(1, 1).0[3], 255);
        assert_eq!(img.get_pixel(9, 9).0[3], 0);
        assert_eq!(img.get_pixel(8, 0).0[3], 255);
    }

    #[test]
    fn physical_rect_and_hex() {
        assert_eq!(
            to_physical(Rect::new(10.0, 10.0, 20.0, 5.0), 2.0, 100, 100),
            Some((20, 20, 40, 10))
        );
        assert_eq!(hex(image::Rgba([255, 59, 48, 255])), "#FF3B30");
        assert!(dim_outside_path(10.0, 10.0, &[]).starts_with("M 0 0"));
    }
}
