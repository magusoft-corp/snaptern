//! Speed sections of the video editor: a lane under the zoom lane where a stretch of the
//! recording plays faster (typing, loading) or slower. Click the lane to add a 2× section,
//! drag to move or resize it, double-click to change its rate, Delete to remove it.
//! Preview and export both honour `VideoProject::speeds`.

use super::Editor;
use super::style::ZoomDrag;
use crate::VideoZoomRow;
use snaptern_core::video::{SpeedSegment, VideoProject};

const DEFAULT_SECONDS: f64 = 2.0;
const MIN_SECONDS: f64 = 0.3;
/// Double-click steps through these rates.
const RATES: [f32; 5] = [2.0, 4.0, 8.0, 0.5, 1.5];

/// Rate after `rate` in [`RATES`] (2× for anything else).
pub fn next_rate(rate: f32) -> f32 {
    RATES
        .iter()
        .position(|r| (r - rate).abs() < 1e-3)
        .map_or(RATES[0], |i| RATES[(i + 1) % RATES.len()])
}

/// Adds a 2× section starting at `at` (shifted left near the next section or the end);
/// returns its index, or `None` when `at` is inside a section or there is no room.
pub fn add_speed(speeds: &mut Vec<SpeedSegment>, at: f64, duration: f64) -> Option<usize> {
    let at = at.clamp(0.0, duration.max(0.0));
    let (mut lo, mut hi) = (0.0_f64, duration);
    for s in speeds.iter() {
        if at >= s.start && at < s.end {
            return None;
        }
        if s.end <= at {
            lo = lo.max(s.end);
        } else {
            hi = hi.min(s.start);
        }
    }
    let end = (at + DEFAULT_SECONDS).min(hi);
    let start = (end - DEFAULT_SECONDS).max(lo).min(at);
    if end - start < MIN_SECONDS {
        return None;
    }
    speeds.push(SpeedSegment {
        start,
        end,
        rate: RATES[0],
    });
    speeds.sort_by(|a, b| a.start.total_cmp(&b.start));
    speeds.iter().position(|s| s.start == start)
}

/// Moves or resizes section `index`, never overlapping its neighbours or leaving
/// `0..duration`. Returns whether it changed.
pub fn set_speed_time(
    speeds: &mut [SpeedSegment],
    index: usize,
    drag: ZoomDrag,
    start: f64,
    end: f64,
    duration: f64,
) -> bool {
    let Some(s) = speeds.get(index).copied() else {
        return false;
    };
    let lo = if index > 0 {
        speeds[index - 1].end
    } else {
        0.0
    };
    let hi = speeds.get(index + 1).map_or(duration, |next| next.start);
    let (a, b) = match drag {
        ZoomDrag::Move => {
            let length = (s.end - s.start).min(hi - lo);
            let a = start.min(hi - length).max(lo);
            (a, a + length)
        }
        ZoomDrag::Start => (start.min(s.end - MIN_SECONDS).max(lo), s.end),
        ZoomDrag::End => (s.start, end.max(s.start + MIN_SECONDS).min(hi)),
    };
    if (a - s.start).abs() < 1e-9 && (b - s.end).abs() < 1e-9 {
        return false;
    }
    speeds[index].start = a;
    speeds[index].end = b;
    true
}

/// Lane rows; ids are index + 1.
pub fn speed_rows(project: &VideoProject, selected: Option<usize>) -> Vec<VideoZoomRow> {
    project
        .speeds
        .iter()
        .enumerate()
        .map(|(i, s)| VideoZoomRow {
            id: i as i32 + 1,
            start: s.start as f32,
            end: s.end as f32,
            label: super::model::format_rate(f64::from(s.rate)).into(),
            selected: selected == Some(i),
            // At 1× a section changes nothing (turned off with a right-click).
            disabled: (s.rate - 1.0).abs() < 1e-3,
            alt: false,
        })
        .collect()
}

fn index(id: i32) -> Option<usize> {
    usize::try_from(id - 1).ok()
}

impl Editor {
    pub(super) fn sync_speeds(&self) {
        let st = self.state.borrow();
        let selected = self
            .selected_speed
            .get()
            .filter(|&i| i < st.project.speeds.len());
        self.selected_speed.set(selected);
        let rows = speed_rows(&st.project, selected);
        super::update_model(&self.speed_rows, rows, |a, b| a.id == b.id);
    }

    /// Applies a speed edit as one undo step and refreshes timeline and preview.
    fn speed_edit(&self, edit: impl FnOnce(&mut VideoProject) -> bool) {
        {
            let mut st = self.state.borrow_mut();
            if !st.loaded {
                return;
            }
            let before = st.project.clone();
            if !edit(&mut st.project) {
                return;
            }
            Editor::push_undo(&mut st, before);
        }
        self.sync_history();
        self.sync_timeline();
        self.sync_speeds();
        self.render_preview();
    }

    pub(super) fn speed_add(&self, time: f64) {
        self.pause();
        let mut added = None;
        self.speed_edit(|p| {
            added = add_speed(&mut p.speeds, time, p.duration);
            added.is_some()
        });
        match added {
            Some(i) => self.select_speed(Some(i)),
            None => self.toast("There is no room for a speed section here"),
        }
    }

    pub(super) fn select_speed(&self, index: Option<usize>) {
        self.selected_speed.set(index);
        if index.is_some() {
            self.state.borrow_mut().selected = None;
            self.sync_markups();
        }
        self.sync_speeds();
    }

    pub(super) fn speed_cycle(&self, id: i32) {
        let Some(i) = index(id) else { return };
        self.speed_edit(|p| match p.speeds.get_mut(i) {
            Some(s) => {
                s.rate = next_rate(s.rate);
                true
            }
            None => false,
        });
        self.select_speed(Some(i));
    }

    /// Right-click on a section: off (1×, kept in the lane) or back to 2×.
    pub(super) fn speed_toggled(&self, id: i32) {
        let Some(i) = index(id) else { return };
        let mut off = false;
        self.speed_edit(|p| match p.speeds.get_mut(i) {
            Some(s) => {
                off = (s.rate - 1.0).abs() >= 1e-3;
                s.rate = if off { 1.0 } else { RATES[0] };
                true
            }
            None => false,
        });
        self.toast(if off {
            "Speed section turned off"
        } else {
            "Speed section turned on"
        });
    }

    pub(super) fn speed_time(&self, id: i32, start: f64, end: f64, mode: i32, done: bool) {
        let Some(i) = index(id) else { return };
        self.pause();
        self.begin_gesture();
        {
            let mut st = self.state.borrow_mut();
            let duration = st.project.duration;
            set_speed_time(
                &mut st.project.speeds,
                i,
                ZoomDrag::from_index(mode),
                start,
                end,
                duration,
            );
        }
        if done {
            self.end_gesture();
            self.sync_history();
            self.sync_timeline();
        }
        self.sync_speeds();
    }

    /// Delete / Backspace on a selected section; `None` when no section is selected.
    pub(super) fn speed_key(&self, text: &str) -> Option<bool> {
        use slint::platform::Key;
        let is = |key: Key| text == slint::SharedString::from(key).as_str();
        let i = self.selected_speed.get()?;
        if self.state.borrow().selected.is_some() {
            return None;
        }
        if is(Key::Delete) || is(Key::Backspace) {
            self.speed_edit(|p| {
                if i < p.speeds.len() {
                    p.speeds.remove(i);
                    true
                } else {
                    false
                }
            });
            self.select_speed(None);
            Some(true)
        } else if is(Key::Escape) {
            self.select_speed(None);
            None
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(start: f64, end: f64) -> SpeedSegment {
        SpeedSegment {
            start,
            end,
            rate: 2.0,
        }
    }

    #[test]
    fn adds_into_gaps_only() {
        let mut s = vec![seg(4.0, 6.0)];
        assert_eq!(add_speed(&mut s, 1.0, 10.0), Some(0));
        assert_eq!((s[0].start, s[0].end), (1.0, 3.0));
        // Fills the gap up to the next section.
        assert_eq!(add_speed(&mut s, 3.2, 10.0), Some(1));
        assert_eq!((s[1].start, s[1].end), (3.0, 4.0));
        assert_eq!(add_speed(&mut s, 5.0, 10.0), None, "inside a section");
        // Shifted left near the end.
        assert_eq!(add_speed(&mut s, 9.5, 10.0), Some(3));
        assert_eq!((s[3].start, s[3].end), (8.0, 10.0));
    }

    #[test]
    fn moves_and_resizes_without_overlap() {
        let mut s = vec![seg(1.0, 2.0), seg(4.0, 6.0)];
        assert!(set_speed_time(&mut s, 1, ZoomDrag::Move, 0.0, 0.0, 10.0));
        assert_eq!((s[1].start, s[1].end), (2.0, 4.0));
        assert!(set_speed_time(&mut s, 1, ZoomDrag::End, 0.0, 30.0, 10.0));
        assert_eq!(s[1].end, 10.0);
        assert!(set_speed_time(&mut s, 0, ZoomDrag::Start, 1.9, 0.0, 10.0));
        assert!((s[0].start - 1.7).abs() < 1e-9, "keeps the minimum length");
    }

    #[test]
    fn rates_cycle() {
        assert_eq!(next_rate(2.0), 4.0);
        assert_eq!(next_rate(1.5), 2.0);
        assert_eq!(next_rate(3.0), 2.0);
    }
}
