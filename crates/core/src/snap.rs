//! Smart guides and grid snapping for placing shapes, in the spirit of PowerPoint: a
//! shape being moved, drawn or resized pulls its edges and centre onto the canvas's
//! edges and centre lines and onto the edges and centres of the other shapes, and a
//! guide line shows what it lines up with. With the grid on, anything not caught by a
//! guide snaps to the grid, which is laid out from the canvas centre.

use crate::geom::{Point, Rect};

/// Which way a guide line runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// A vertical line at `x = at`.
    Vertical,
    /// A horizontal line at `y = at`.
    Horizontal,
}

/// A guide line to show while dragging: at `at` on its axis, from `from` to `to` along it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Guide {
    pub axis: Axis,
    pub at: f32,
    pub from: f32,
    pub to: f32,
}

/// How far to move what is being dragged, and the guides it now lines up with.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snap {
    pub dx: f32,
    pub dy: f32,
    pub guides: Vec<Guide>,
}

#[derive(Debug, Clone, Copy)]
struct Line {
    at: f32,
    from: f32,
    to: f32,
}

/// The lines a dragged shape can snap to.
#[derive(Debug, Clone)]
pub struct Snapper {
    canvas: Rect,
    /// Lines `x = at` (vertical guides) and `y = at` (horizontal guides).
    xs: Vec<Line>,
    ys: Vec<Line>,
    grid: Option<f32>,
}

/// Lines closer than this count as lined up when collecting guides.
const ALIGNED: f32 = 0.5;

impl Snapper {
    /// `others` are the boxes of the shapes that stay put; `grid` is the grid spacing
    /// when snapping to the grid is on.
    pub fn new(canvas: Rect, others: impl IntoIterator<Item = Rect>, grid: Option<f32>) -> Self {
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        for r in std::iter::once(canvas).chain(others) {
            for at in [r.x, r.x + r.width / 2.0, r.right()] {
                xs.push(Line {
                    at,
                    from: r.y,
                    to: r.bottom(),
                });
            }
            for at in [r.y, r.y + r.height / 2.0, r.bottom()] {
                ys.push(Line {
                    at,
                    from: r.x,
                    to: r.right(),
                });
            }
        }
        Self {
            canvas,
            xs,
            ys,
            grid: grid.filter(|g| *g > 0.0),
        }
    }

    /// Moves a box being dragged so one of its edges or its centre lands on the nearest
    /// line within `tol` (or the grid), in each direction on its own.
    pub fn snap_rect(&self, r: Rect, tol: f32) -> Snap {
        let fx = [r.x, r.x + r.width / 2.0, r.right()];
        let fy = [r.y, r.y + r.height / 2.0, r.bottom()];
        let dx = self.offset(&self.xs, &fx, self.canvas.x + self.canvas.width / 2.0, tol);
        let dy = self.offset(&self.ys, &fy, self.canvas.y + self.canvas.height / 2.0, tol);
        let moved = r.translate(dx, dy);
        Snap {
            dx,
            dy,
            guides: self.guides(moved, &moved_features(moved)),
        }
    }

    /// Snaps a single point (a corner being resized, the end of an arrow).
    pub fn snap_point(&self, p: Point, tol: f32) -> Snap {
        let dx = self.offset(
            &self.xs,
            &[p.x],
            self.canvas.x + self.canvas.width / 2.0,
            tol,
        );
        let dy = self.offset(
            &self.ys,
            &[p.y],
            self.canvas.y + self.canvas.height / 2.0,
            tol,
        );
        let q = p.offset(dx, dy);
        let at = Rect::new(q.x, q.y, 0.0, 0.0);
        Snap {
            dx,
            dy,
            guides: self.guides(at, &([q.x], [q.y])),
        }
    }

    /// The nearest snap of any of `features` within `tol`, else onto the grid.
    fn offset(&self, lines: &[Line], features: &[f32], center: f32, tol: f32) -> f32 {
        let guide = nearest(lines.iter().map(|l| l.at), features).filter(|d| d.abs() <= tol);
        if let Some(d) = guide {
            return d;
        }
        let Some(g) = self.grid else { return 0.0 };
        let grid_lines = features
            .iter()
            .map(|f| center + ((f - center) / g).round() * g);
        nearest(grid_lines, features).unwrap_or(0.0)
    }

    fn guides<const N: usize>(&self, moved: Rect, (fx, fy): &([f32; N], [f32; N])) -> Vec<Guide> {
        let mut out = Vec::new();
        collect(
            &mut out,
            Axis::Vertical,
            &self.xs,
            fx,
            moved.y,
            moved.bottom(),
        );
        collect(
            &mut out,
            Axis::Horizontal,
            &self.ys,
            fy,
            moved.x,
            moved.right(),
        );
        out
    }
}

fn moved_features(r: Rect) -> ([f32; 3], [f32; 3]) {
    (
        [r.x, r.x + r.width / 2.0, r.right()],
        [r.y, r.y + r.height / 2.0, r.bottom()],
    )
}

/// The smallest signed distance from any feature to any line.
fn nearest(lines: impl Iterator<Item = f32> + Clone, features: &[f32]) -> Option<f32> {
    features
        .iter()
        .flat_map(|f| lines.clone().map(move |at| at - f))
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
}

/// One guide per line position a feature sits on, spanning the shapes it joins.
fn collect(out: &mut Vec<Guide>, axis: Axis, lines: &[Line], features: &[f32], from: f32, to: f32) {
    for l in lines {
        if !features.iter().any(|f| (f - l.at).abs() <= ALIGNED) {
            continue;
        }
        let (from, to) = (from.min(l.from), to.max(l.to));
        match out
            .iter_mut()
            .find(|g| g.axis == axis && (g.at - l.at).abs() <= ALIGNED)
        {
            Some(g) => {
                g.from = g.from.min(from);
                g.to = g.to.max(to);
            }
            None => out.push(Guide {
                axis,
                at: l.at,
                from,
                to,
            }),
        }
    }
}

/// Grid spacing for a canvas: a round number that gives roughly 16 cells across its
/// shorter side.
pub fn grid_spacing(canvas: Rect) -> f32 {
    let target = canvas.width.min(canvas.height).max(1.0) / 16.0;
    const STEPS: [f32; 12] = [
        4.0, 5.0, 8.0, 10.0, 16.0, 20.0, 25.0, 32.0, 40.0, 50.0, 64.0, 100.0,
    ];
    let mut scale = 1.0;
    loop {
        if let Some(s) = STEPS.iter().map(|s| s * scale).find(|s| *s >= target * 0.8) {
            return s;
        }
        scale *= 10.0;
    }
}

/// Positions of the grid lines inside `canvas` along one axis, laid out from its centre.
pub fn grid_lines(start: f32, len: f32, spacing: f32) -> Vec<f32> {
    if spacing <= 0.0 || len <= 0.0 {
        return Vec::new();
    }
    let center = start + len / 2.0;
    let n = (len / 2.0 / spacing).floor() as i32;
    (-n..=n)
        .map(|i| center + i as f32 * spacing)
        .filter(|at| *at > start + 0.5 && *at < start + len - 0.5)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANVAS: Rect = Rect::new(0.0, 0.0, 1000.0, 600.0);

    #[test]
    fn a_box_near_the_centre_snaps_onto_it() {
        let s = Snapper::new(CANVAS, [], None);
        let snap = s.snap_rect(Rect::new(447.0, 100.0, 100.0, 50.0), 6.0);
        assert_eq!((snap.dx, snap.dy), (3.0, 0.0));
        let v: Vec<_> = snap
            .guides
            .iter()
            .filter(|g| g.axis == Axis::Vertical)
            .collect();
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].at, v[0].from, v[0].to), (500.0, 0.0, 600.0));
    }

    #[test]
    fn edges_line_up_with_other_shapes() {
        let other = Rect::new(100.0, 100.0, 200.0, 80.0);
        let s = Snapper::new(CANVAS, [other], None);
        // Left edge 4px right of the other's left edge; nothing near vertically.
        let snap = s.snap_rect(Rect::new(104.0, 313.0, 50.0, 50.0), 6.0);
        assert_eq!((snap.dx, snap.dy), (-4.0, 0.0));
        let g = snap
            .guides
            .iter()
            .find(|g| g.axis == Axis::Vertical && g.at == 100.0)
            .unwrap();
        assert_eq!((g.from, g.to), (100.0, 363.0));
    }

    #[test]
    fn far_away_shapes_do_not_snap() {
        let s = Snapper::new(CANVAS, [Rect::new(100.0, 100.0, 50.0, 50.0)], None);
        let snap = s.snap_rect(Rect::new(220.0, 320.0, 30.0, 30.0), 6.0);
        assert_eq!(snap, Snap::default());
    }

    #[test]
    fn the_grid_catches_what_guides_do_not() {
        let s = Snapper::new(CANVAS, [], Some(50.0));
        // Grid lines run through the centre (500, 300) every 50px.
        let snap = s.snap_point(Point::new(212.0, 141.0), 6.0);
        assert_eq!((snap.dx, snap.dy), (-12.0, 9.0));
        assert!(snap.guides.is_empty());
    }

    #[test]
    fn grid_spacing_is_a_round_number() {
        assert_eq!(grid_spacing(Rect::new(0.0, 0.0, 1920.0, 1080.0)), 64.0);
        assert_eq!(grid_spacing(Rect::new(0.0, 0.0, 400.0, 300.0)), 16.0);
        let lines = grid_lines(0.0, 1000.0, 100.0);
        assert_eq!(lines.first(), Some(&100.0));
        assert!(lines.contains(&500.0));
        assert_eq!(lines.len(), 9);
    }
}
