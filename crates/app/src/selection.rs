//! Pure region-selection logic used by the capture overlay: creating, resizing and moving
//! the selection rectangle, freeform (lasso) paths, handle hit-testing and pixel helpers.
//! All coordinates are logical pixels relative to one overlay window. No Slint here.

use snaptern_core::{Point, Rect};

/// Selections smaller than this (in both directions) count as a click.
pub const MIN_DRAG: f32 = 4.0;
/// Hit radius around the corner handles.
const CORNER_HIT: f32 = 15.0;
/// Half the width of the band along each edge that resizes.
const EDGE_HIT: f32 = 4.0;
/// Half the size of the move grip in the middle of the selection.
pub const GRIP_HALF: f32 = 12.0;
/// The grip only shows when the selection is at least this big in both directions, so it
/// never crowds the corners.
pub const GRIP_MIN: f32 = 80.0;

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

/// The selection a new drag replaces; it comes back if the drag turns out to be a click or
/// is cancelled.
#[derive(Debug, Clone, PartialEq, Default)]
struct Previous {
    rect: Option<Rect>,
    lasso: Vec<Point>,
}

#[derive(Debug, Clone, PartialEq)]
enum Drag {
    None,
    Creating {
        anchor: Point,
        prev: Previous,
    },
    /// `grab` is the handle position minus the press point, so the edge doesn't jump to
    /// the pointer.
    Resizing {
        handle: Handle,
        orig: Rect,
        grab: Point,
    },
    Moving {
        orig: Rect,
        start: Point,
    },
    Lasso {
        prev: Previous,
    },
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
    /// While Space moves a rectangle being drawn: where drawing started, the pointer when
    /// Space went down, and the selection the drawing replaces.
    resume: Option<(Point, Point, Previous)>,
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
            resume: None,
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.drag != Drag::None
    }

    pub fn is_creating(&self) -> bool {
        matches!(self.drag, Drag::Creating { .. } | Drag::Lasso { .. })
    }

    /// Whether the selection shows the move grip: a plain rectangle that can move and is
    /// big enough that the grip doesn't crowd the corners.
    pub fn grip_visible(&self) -> bool {
        let Some(r) = self.rect else { return false };
        let (bw, bh) = self.bounds;
        let fills = r.width >= bw - 1.0 && r.height >= bh - 1.0;
        self.adjustable
            && self.lasso.is_empty()
            && !fills
            && r.width >= GRIP_MIN
            && r.height >= GRIP_MIN
    }

    pub fn clear(&mut self) {
        self.rect = None;
        self.lasso.clear();
        self.drag = Drag::None;
        self.resume = None;
        self.adjustable = true;
    }

    pub fn set_rect(&mut self, r: Rect) {
        self.rect = Some(self.clamp(r));
        self.lasso.clear();
    }

    /// Which part of the current selection is under `p`: a corner, an edge, or the move
    /// grip ([`Handle::Inside`]). Anywhere else — including the rest of the inside — a drag
    /// draws a new selection, so a big selection never traps the pointer.
    pub fn hit(&self, p: Point) -> Option<Handle> {
        let r = self.rect?;
        if !self.adjustable || !self.lasso.is_empty() {
            return None;
        }
        // Corners first; the nearest wins when they overlap on a small selection. The
        // handle is drawn inside the display when the corner is on its border.
        let (bw, bh) = self.bounds;
        let inset = |c: Point| Point::new(c.x.clamp(10.0, bw - 10.0), c.y.clamp(10.0, bh - 10.0));
        let corner = [Handle::NW, Handle::NE, Handle::SE, Handle::SW]
            .into_iter()
            .map(|h| {
                let at = h.position(&r);
                (at.distance(p).min(inset(at).distance(p)), h)
            })
            .filter(|(d, _)| *d <= CORNER_HIT)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, h)) = corner {
            return Some(h);
        }
        if self.grip_visible() {
            let c = r.center();
            if (p.x - c.x).abs() <= GRIP_HALF && (p.y - c.y).abs() <= GRIP_HALF {
                return Some(Handle::Inside);
            }
        }
        let within_x = p.x >= r.x - EDGE_HIT && p.x <= r.right() + EDGE_HIT;
        let within_y = p.y >= r.y - EDGE_HIT && p.y <= r.bottom() + EDGE_HIT;
        // A border flush with the display edge is grabbed from the inside only, so the
        // band is just as wide there.
        let band = |d: f32, flush: bool| {
            d.abs() <= EDGE_HIT || (flush && (0.0..=2.0 * EDGE_HIT).contains(&d))
        };
        let edges = [
            (Handle::N, p.y - r.y, r.y <= 0.5, within_x),
            (
                Handle::S,
                r.bottom() - p.y,
                r.bottom() >= bh - 0.5,
                within_x,
            ),
            (Handle::W, p.x - r.x, r.x <= 0.5, within_y),
            (Handle::E, r.right() - p.x, r.right() >= bw - 0.5, within_y),
        ];
        edges
            .into_iter()
            .filter(|(_, d, flush, along)| *along && band(*d, *flush))
            .min_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .map(|(h, ..)| h)
    }

    /// Starts moving the selection from `p` whatever is under it (Space + drag).
    pub fn press_move(&mut self, p: Point) -> bool {
        let p = self.clamp_point(p);
        match self.rect {
            Some(orig) if self.adjustable && self.lasso.is_empty() => {
                self.drag = Drag::Moving { orig, start: p };
                true
            }
            _ => false,
        }
    }

    /// Space pressed while drawing: from now on the drag moves the rectangle being drawn
    /// (as on macOS); releasing Space goes back to drawing from its new position.
    pub fn space_while_drawing(&mut self, p: Point, held: bool) {
        let p = self.clamp_point(p);
        match self.drag.clone() {
            Drag::Creating { anchor, prev } if held => {
                if let Some(orig) = self.rect.filter(|_| anchor.distance(p) >= MIN_DRAG) {
                    self.drag = Drag::Moving { orig, start: p };
                    self.resume = Some((anchor, p, prev));
                }
            }
            Drag::Moving { orig, .. } if !held => {
                if let Some((anchor, corner, prev)) = self.resume.take() {
                    let r = self.rect.unwrap_or(orig);
                    // Keep drawing from the corner opposite the pointer.
                    let ax = if corner.x >= anchor.x { r.x } else { r.right() };
                    let ay = if corner.y >= anchor.y {
                        r.y
                    } else {
                        r.bottom()
                    };
                    self.drag = Drag::Creating {
                        anchor: Point::new(ax, ay),
                        prev,
                    };
                    self.drag_to(p, false);
                }
            }
            _ => {}
        }
    }

    /// Puts back the selection a cancelled drag replaced.
    pub fn cancel(&mut self) {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Creating { prev, .. } | Drag::Lasso { prev } => {
                self.rect = prev.rect;
                self.lasso = prev.lasso;
            }
            Drag::Resizing { orig, .. } | Drag::Moving { orig, .. } => {
                if let Some((_, _, prev)) = self.resume.take() {
                    self.rect = prev.rect;
                    self.lasso = prev.lasso;
                } else {
                    self.rect = Some(orig);
                }
            }
            Drag::None => {}
        }
        self.resume = None;
    }

    /// The cursor to keep while moving or resizing.
    pub fn drag_cursor(&self) -> Option<CursorKind> {
        match self.drag {
            Drag::Moving { .. } => Some(CursorKind::Move),
            Drag::Resizing { handle, .. } => Some(handle.cursor()),
            _ => None,
        }
    }

    pub fn cursor_at(&self, p: Point) -> CursorKind {
        self.hit(p).map_or(CursorKind::Crosshair, Handle::cursor)
    }

    pub fn press(&mut self, p: Point) {
        let p = self.clamp_point(p);
        self.resume = None;
        let prev = Previous {
            rect: self.rect,
            lasso: self.lasso.clone(),
        };
        match self.hit(p) {
            Some(Handle::Inside) => {
                self.drag = Drag::Moving {
                    orig: self.rect.unwrap_or_default(),
                    start: p,
                }
            }
            Some(handle) => {
                let orig = self.rect.unwrap_or_default();
                let at = handle.position(&orig);
                self.drag = Drag::Resizing {
                    handle,
                    orig,
                    grab: Point::new(at.x - p.x, at.y - p.y),
                }
            }
            None if self.lasso_mode => {
                self.drag = Drag::Lasso { prev };
                self.lasso = vec![p];
                self.rect = None;
            }
            // The old selection stays until the pointer really drags.
            None => self.drag = Drag::Creating { anchor: p, prev },
        }
    }

    /// Pointer moved while pressed. `square` locks the aspect ratio to 1:1 (Shift).
    pub fn drag_to(&mut self, p: Point, square: bool) {
        let p = self.clamp_point(p);
        match self.drag.clone() {
            Drag::None => {}
            Drag::Creating { anchor, prev } => {
                let q = if square { square_point(anchor, p) } else { p };
                let r = Rect::from_points(anchor, q);
                if r.width < MIN_DRAG && r.height < MIN_DRAG && prev.rect.is_some() {
                    self.rect = prev.rect;
                    self.lasso = prev.lasso;
                } else {
                    self.rect = Some(self.clamp(r));
                    self.lasso.clear();
                }
            }
            Drag::Lasso { .. } => {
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
            Drag::Resizing { handle, orig, grab } => {
                let q = self.clamp_point(Point::new(p.x + grab.x, p.y + grab.y));
                self.rect = Some(self.clamp(resize(orig, handle, q, square)));
            }
        }
    }

    pub fn release(&mut self, p: Point) -> Release {
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        match drag {
            Drag::None => Release::Nothing,
            Drag::Creating { anchor, prev } => match self.rect {
                Some(r) if prev.rect == Some(r) && prev.lasso == self.lasso => {
                    // A click keeps the current selection.
                    Release::Click(anchor)
                }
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
            Drag::Lasso { prev } => {
                let r = Rect::bounding(&self.lasso);
                if self.lasso.len() < 3 || (r.width < MIN_DRAG && r.height < MIN_DRAG) {
                    self.rect = prev.rect;
                    self.lasso = prev.lasso;
                    Release::Click(self.clamp_point(p))
                } else {
                    self.rect = Some(r);
                    Release::Selected(r)
                }
            }
            Drag::Moving { .. } | Drag::Resizing { .. } => match self.rect {
                // Space released after moving a rectangle being drawn: it is a new one.
                Some(r) if self.resume.take().is_some() => {
                    let r = Rect::new(r.x.round(), r.y.round(), r.width.round(), r.height.round());
                    self.rect = Some(r);
                    Release::Selected(r)
                }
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
    fn corners_edges_and_grip_adjust_everything_else_redraws() {
        let mut s = sel();
        s.set_rect(Rect::new(100.0, 100.0, 200.0, 100.0));
        assert_eq!(s.hit(Point::new(300.0, 200.0)), Some(Handle::SE));
        assert_eq!(s.hit(Point::new(311.0, 209.0)), Some(Handle::SE));
        assert_eq!(s.hit(Point::new(160.0, 101.0)), Some(Handle::N));
        assert_eq!(s.hit(Point::new(160.0, 97.0)), Some(Handle::N));
        assert_eq!(s.hit(Point::new(299.0, 150.0)), Some(Handle::E));
        assert_eq!(s.hit(Point::new(200.0, 150.0)), Some(Handle::Inside));
        assert_eq!(
            s.hit(Point::new(150.0, 130.0)),
            None,
            "inside, away from the grip"
        );
        assert_eq!(s.hit(Point::new(10.0, 10.0)), None);

        // Resizing keeps the offset between the pointer and the corner.
        s.press(Point::new(305.0, 205.0));
        s.drag_to(Point::new(405.0, 255.0), false);
        assert_eq!(
            s.release(Point::new(405.0, 255.0)),
            Release::Adjusted(Rect::new(100.0, 100.0, 300.0, 150.0))
        );

        // Dragging an edge past the opposite edge flips instead of going negative.
        s.press(Point::new(100.0, 175.0));
        s.drag_to(Point::new(500.0, 175.0), false);
        assert_eq!(s.rect, Some(Rect::new(400.0, 100.0, 100.0, 150.0)));
        s.release(Point::new(500.0, 175.0));

        // The grip moves.
        s.press(Point::new(450.0, 175.0));
        s.drag_to(Point::new(1000.0, 175.0), false);
        assert_eq!(s.rect, Some(Rect::new(700.0, 100.0, 100.0, 150.0)));
        s.release(Point::new(1000.0, 175.0));

        // A drag elsewhere inside draws a new selection.
        s.press(Point::new(720.0, 120.0));
        s.drag_to(Point::new(760.0, 160.0), false);
        assert_eq!(
            s.release(Point::new(760.0, 160.0)),
            Release::Selected(Rect::new(720.0, 120.0, 40.0, 40.0))
        );
    }

    #[test]
    fn full_screen_selection_never_traps_the_pointer() {
        let mut s = sel();
        s.set_rect(Rect::new(0.0, 0.0, 800.0, 600.0));
        assert!(!s.grip_visible());
        // Flush edges and corners still resize from the inside...
        assert_eq!(s.hit(Point::new(3.0, 3.0)), Some(Handle::NW));
        assert_eq!(s.hit(Point::new(400.0, 6.0)), Some(Handle::N));
        assert_eq!(s.hit(Point::new(794.0, 300.0)), Some(Handle::E));
        // ...and the rest draws a new one.
        assert_eq!(s.hit(Point::new(400.0, 300.0)), None);
        s.press(Point::new(200.0, 200.0));
        s.drag_to(Point::new(300.0, 260.0), false);
        assert_eq!(
            s.release(Point::new(300.0, 260.0)),
            Release::Selected(Rect::new(200.0, 200.0, 100.0, 60.0))
        );
    }

    #[test]
    fn click_or_cancel_keeps_the_previous_selection() {
        let mut s = sel();
        let r = Rect::new(100.0, 100.0, 300.0, 200.0);
        s.set_rect(r);
        s.press(Point::new(150.0, 150.0));
        s.drag_to(Point::new(152.0, 151.0), false);
        assert_eq!(s.rect, Some(r), "below the drag threshold nothing changes");
        assert_eq!(
            s.release(Point::new(152.0, 151.0)),
            Release::Click(Point::new(150.0, 150.0))
        );
        assert_eq!(s.rect, Some(r));

        s.press(Point::new(500.0, 400.0));
        s.drag_to(Point::new(600.0, 500.0), false);
        assert_ne!(s.rect, Some(r));
        s.cancel();
        assert_eq!(s.rect, Some(r));
        assert!(!s.is_dragging());
    }

    #[test]
    fn space_moves_the_selection_or_the_one_being_drawn() {
        let mut s = sel();
        s.set_rect(Rect::new(100.0, 100.0, 100.0, 100.0));
        assert!(s.press_move(Point::new(120.0, 120.0)));
        s.drag_to(Point::new(140.0, 130.0), false);
        assert_eq!(
            s.release(Point::new(140.0, 130.0)),
            Release::Adjusted(Rect::new(120.0, 110.0, 100.0, 100.0))
        );

        // Drawing: Space moves the rectangle, releasing Space keeps drawing.
        let mut s = sel();
        s.press(Point::new(100.0, 100.0));
        s.drag_to(Point::new(200.0, 150.0), false);
        s.space_while_drawing(Point::new(200.0, 150.0), true);
        s.drag_to(Point::new(250.0, 170.0), false);
        assert_eq!(s.rect, Some(Rect::new(150.0, 120.0, 100.0, 50.0)));
        s.space_while_drawing(Point::new(250.0, 170.0), false);
        s.drag_to(Point::new(300.0, 200.0), false);
        assert_eq!(
            s.release(Point::new(300.0, 200.0)),
            Release::Selected(Rect::new(150.0, 120.0, 150.0, 80.0))
        );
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
