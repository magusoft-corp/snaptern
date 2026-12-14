//! Moving and resizing the webcam bubble on the preview. Everything here is in pixels of
//! the composed output, where the bubble is drawn (see `snaptern_render::camera_rect`).

use snaptern_core::snap::{Guide, Snapper};
use snaptern_core::video::{CameraOverlay, Corner};
use snaptern_core::{Point, Rect};
use snaptern_render::camera_rect;

/// The bubble as the preview edits it.
#[derive(Debug, Default)]
pub struct Bubble {
    /// Shows its frame and resize handles; never at the same time as a selected markup.
    pub selected: bool,
    pub drag: Option<Drag>,
    /// Smart guides the bubble being moved lines up with (output pixels).
    pub guides: Vec<Guide>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Drag {
    /// `grab` is where the bubble was pressed, from its centre.
    Move { grab: Point },
    /// The corner across from the handle being dragged, which stays put.
    Resize { anchor: Point },
}

const CORNERS: [Corner; 4] = [
    Corner::TopLeft,
    Corner::TopRight,
    Corner::BottomLeft,
    Corner::BottomRight,
];

/// The resize handles: the corners of the bubble's box, in [`CORNERS`] order.
pub fn handles(r: Rect) -> [Point; 4] {
    [
        Point::new(r.x, r.y),
        Point::new(r.right(), r.y),
        Point::new(r.x, r.bottom()),
        Point::new(r.right(), r.bottom()),
    ]
}

/// What a press at `p` grabs: a handle of the bubble when it is selected, else the bubble.
pub fn press(
    overlay: &CameraOverlay,
    (w, h): (u32, u32),
    p: Point,
    selected: bool,
    tolerance: f32,
) -> Option<Drag> {
    let r = camera_rect(overlay, w, h);
    let corners = handles(r);
    if selected && let Some(i) = corners.iter().position(|c| c.distance(p) <= tolerance) {
        return Some(Drag::Resize {
            anchor: corners[3 - i],
        });
    }
    r.contains(p).then(|| Drag::Move {
        grab: Point::new(p.x - r.x - r.width / 2.0, p.y - r.y - r.height / 2.0),
    })
}

/// The overlay with the bubble dragged to `p`, and the guides it lines up with. A move
/// snaps to the corner places and the centre lines within `snap` pixels.
pub fn drag(
    overlay: &CameraOverlay,
    (w, h): (u32, u32),
    drag: Drag,
    p: Point,
    snap: Option<f32>,
) -> (CameraOverlay, Vec<Guide>) {
    let r = camera_rect(overlay, w, h);
    match drag {
        Drag::Move { grab } => {
            let frame = Rect::new(0.0, 0.0, w as f32, h as f32);
            let moved = inside(
                Rect::new(
                    p.x - grab.x - r.width / 2.0,
                    p.y - grab.y - r.height / 2.0,
                    r.width,
                    r.height,
                ),
                frame,
            );
            let Some(tol) = snap else {
                return (place(overlay, (w, h), moved), Vec::new());
            };
            let margin = camera_rect(
                &CameraOverlay {
                    center: None,
                    corner: Corner::TopLeft,
                    ..*overlay
                },
                w,
                h,
            );
            // Its edges are where the bubble sits in the corners.
            let inset = Rect::new(
                margin.x,
                margin.y,
                frame.width - 2.0 * margin.x,
                frame.height - 2.0 * margin.y,
            );
            let s = Snapper::new(frame, [inset], None).snap_rect(moved, tol);
            let snapped = inside(moved.translate(s.dx, s.dy), frame);
            (place(overlay, (w, h), snapped), s.guides)
        }
        Drag::Resize { anchor } => {
            let k = overlay.aspect.clamp(0.5, 2.0).sqrt();
            let side = ((p.x - anchor.x).abs() / k).max((p.y - anchor.y).abs() * k);
            let resized = CameraOverlay {
                size: (side / w.min(h).max(1) as f32).clamp(0.1, 0.5),
                ..*overlay
            };
            let r = camera_rect(&resized, w, h);
            let x = if p.x >= anchor.x {
                anchor.x
            } else {
                anchor.x - r.width
            };
            let y = if p.y >= anchor.y {
                anchor.y
            } else {
                anchor.y - r.height
            };
            let r = Rect::new(x, y, r.width, r.height);
            (place(&resized, (w, h), r), Vec::new())
        }
    }
}

/// `r` moved the least to lie inside `frame`.
fn inside(r: Rect, frame: Rect) -> Rect {
    Rect::new(
        r.x.clamp(frame.x, (frame.right() - r.width).max(frame.x)),
        r.y.clamp(frame.y, (frame.bottom() - r.height).max(frame.y)),
        r.width,
        r.height,
    )
}

/// The overlay with its bubble at `r`: back in a corner when `r` is exactly there (so the
/// bubble keeps its corner when the output changes size), else free.
fn place(overlay: &CameraOverlay, (w, h): (u32, u32), r: Rect) -> CameraOverlay {
    let corner = CORNERS.into_iter().find_map(|corner| {
        let at = CameraOverlay {
            center: None,
            corner,
            ..*overlay
        };
        let c = camera_rect(&at, w, h);
        ((c.x - r.x).abs() < 0.5 && (c.y - r.y).abs() < 0.5).then_some(at)
    });
    corner.unwrap_or(CameraOverlay {
        center: Some([
            (r.x + r.width / 2.0) / w.max(1) as f32,
            (r.y + r.height / 2.0) / h.max(1) as f32,
        ]),
        ..*overlay
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use snaptern_core::snap::Axis;

    const OUT: (u32, u32) = (1920, 1080);

    /// 360 × 203 in the bottom-right corner, 43 px from the edges.
    fn wide() -> CameraOverlay {
        CameraOverlay {
            enabled: true,
            size: 0.25,
            aspect: 16.0 / 9.0,
            ..Default::default()
        }
    }

    fn center_of(o: &CameraOverlay) -> Point {
        let r = camera_rect(o, OUT.0, OUT.1);
        Point::new(r.x + r.width / 2.0, r.y + r.height / 2.0)
    }

    #[test]
    fn press_grabs_the_bubble_or_a_handle() {
        let o = wide();
        let r = camera_rect(&o, OUT.0, OUT.1);
        let inside = Point::new(r.x + 10.0, r.y + 20.0);
        let Some(Drag::Move { grab }) = press(&o, OUT, inside, false, 8.0) else {
            panic!("the bubble is grabbed");
        };
        assert_eq!(
            (grab.x, grab.y),
            (10.0 - r.width / 2.0, 20.0 - r.height / 2.0)
        );
        assert_eq!(press(&o, OUT, Point::new(100.0, 100.0), true, 8.0), None);
        // Just outside the top-left corner: only a selected bubble has handles there.
        let near = Point::new(r.x - 4.0, r.y - 4.0);
        assert_eq!(press(&o, OUT, near, false, 8.0), None);
        assert_eq!(
            press(&o, OUT, near, true, 8.0),
            Some(Drag::Resize {
                anchor: Point::new(r.right(), r.bottom())
            })
        );
    }

    #[test]
    fn moving_frees_the_bubble_where_it_is_dropped() {
        let o = wide();
        let grab = Point::new(12.0, -7.0);
        let (moved, guides) = drag(
            &o,
            OUT,
            Drag::Move { grab },
            Point::new(612.0, 393.0),
            Some(10.0),
        );
        assert!(guides.is_empty(), "{guides:?}");
        assert_eq!(moved.center, Some([600.0 / 1920.0, 400.0 / 1080.0]));
        let c = center_of(&moved);
        assert_eq!((c.x, c.y), (600.0, 400.0));
        assert_eq!(
            (moved.size, moved.aspect, moved.shape),
            (o.size, o.aspect, o.shape)
        );
    }

    #[test]
    fn moving_snaps_into_a_corner_and_onto_the_centre_lines() {
        let o = wide();
        let r = camera_rect(&o, OUT.0, OUT.1);
        let move_to = |center: Point, snap| {
            drag(
                &o,
                OUT,
                Drag::Move {
                    grab: Point::default(),
                },
                center,
                snap,
            )
        };
        // A few pixels off the top-left corner place: back in that corner.
        let top_left = Point::new(43.0 + r.width / 2.0 + 5.0, 43.0 + r.height / 2.0 - 4.0);
        let (snapped, guides) = move_to(top_left, Some(8.0));
        assert_eq!(snapped.center, None);
        assert_eq!(snapped.corner, Corner::TopLeft);
        assert!(!guides.is_empty());
        // Alt places it freely.
        let (free, _) = move_to(top_left, None);
        assert!(free.center.is_some());
        // Near the middle of the frame: centred.
        let (centred, guides) = move_to(Point::new(963.0, 300.0), Some(8.0));
        let c = center_of(&centred);
        assert_eq!(c.x, 960.0);
        assert!(
            guides
                .iter()
                .any(|g| g.axis == Axis::Vertical && g.at == 960.0)
        );
    }

    #[test]
    fn a_moved_bubble_stays_inside_the_frame() {
        let o = wide();
        let (moved, _) = drag(
            &o,
            OUT,
            Drag::Move {
                grab: Point::default(),
            },
            Point::new(-500.0, 5000.0),
            None,
        );
        let r = camera_rect(&moved, OUT.0, OUT.1);
        assert_eq!((r.x, r.bottom()), (0.0, 1080.0));
        let [cx, cy] = moved.center.expect("the edge is not a corner place");
        let saved = (cx * 1920.0, cy * 1080.0);
        let shown = (r.x + r.width / 2.0, r.y + r.height / 2.0);
        assert!(
            (saved.0 - shown.0).abs() < 0.01 && (saved.1 - shown.1).abs() < 0.01,
            "saved {saved:?}, shown {shown:?}"
        );
    }

    #[test]
    fn resizing_keeps_the_aspect_and_the_far_corner() {
        let o = CameraOverlay {
            center: Some([0.5, 0.5]),
            ..wide()
        };
        let r = camera_rect(&o, OUT.0, OUT.1);
        let anchor = Point::new(r.x, r.y);
        let grow = Point::new(r.right() + 90.0, r.bottom() + 10.0);
        let (bigger, _) = drag(&o, OUT, Drag::Resize { anchor }, grow, Some(8.0));
        let b = camera_rect(&bigger, OUT.0, OUT.1);
        assert!(bigger.size > o.size, "{}", bigger.size);
        assert_eq!(bigger.aspect, o.aspect);
        assert!((b.x - anchor.x).abs() < 0.01 && (b.y - anchor.y).abs() < 0.01);
        assert!((b.width - (r.width + 90.0)).abs() <= 1.0, "{b:?}");
        // Dragged up and left past the anchor, the box grows the other way.
        let (flipped, _) = drag(
            &o,
            OUT,
            Drag::Resize { anchor },
            Point::new(anchor.x - 200.0, anchor.y - 50.0),
            None,
        );
        let f = camera_rect(&flipped, OUT.0, OUT.1);
        assert!((f.right() - anchor.x).abs() < 0.01 && (f.bottom() - anchor.y).abs() < 0.01);
        // Never past half the shorter side, nor below a tenth.
        let (huge, _) = drag(
            &o,
            OUT,
            Drag::Resize { anchor },
            Point::new(1920.0, 1080.0),
            None,
        );
        assert_eq!(huge.size, 0.5);
        let (tiny, _) = drag(&o, OUT, Drag::Resize { anchor }, anchor, None);
        assert_eq!(tiny.size, 0.1);
    }
}
