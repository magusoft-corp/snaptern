//! Hover tooltips shared by the editor windows.
//!
//! Slint draws later siblings over earlier ones and clips children of `clip: true` parents and
//! scroll views, so a tooltip declared next to its button ends up under the canvas, the next
//! row or the window edge. Windows instead declare one `TipCard` as the last child of the
//! window root and report hovers here: the card is above everything, never clipped, and
//! flips above the control near the bottom edge.
//!
//! Behaviour (like macOS): the tip appears after a short hover, moving to the next control
//! shows its tip right away, and tips with a preview grow a looping animation after a long
//! hover.

use crate::{EdRect, EdTip, EditorWindow, VideoWindow};
use slint::{ComponentHandle, Image, SharedString, Timer, TimerMode};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Delay before a tooltip appears, and before it grows its animated preview.
pub const DELAY: Duration = Duration::from_millis(500);
pub const EXPAND_DELAY: Duration = Duration::from_millis(1500);
/// Moving between controls within this time shows the next tooltip right away.
pub const REGRACE: Duration = Duration::from_millis(400);

/// A window with a root-level `TipCard` bound to `tip` and `tip-frame`.
pub trait TipHost: ComponentHandle + 'static {
    fn tip(&self) -> EdTip;
    fn put_tip(&self, tip: EdTip);
    fn put_tip_frame(&self, frame: Image);
}

macro_rules! tip_host {
    ($($window:ty),*) => {$(
        impl TipHost for $window {
            fn tip(&self) -> EdTip {
                self.get_tip()
            }
            fn put_tip(&self, tip: EdTip) {
                self.set_tip(tip);
            }
            fn put_tip_frame(&self, frame: Image) {
                self.set_tip_frame(frame);
            }
        }
    )*};
}
tip_host!(EditorWindow, VideoWindow);

/// Loads the frames of a tooltip's looping preview (called on the first long hover).
pub type Frames = Rc<dyn Fn() -> Option<Rc<Vec<Image>>>>;

pub struct TipContent {
    pub title: SharedString,
    pub shortcut: SharedString,
    pub description: SharedString,
    pub preview: Option<Frames>,
}

impl TipContent {
    /// A one-line tip with just a title.
    pub fn label(title: &str) -> Self {
        Self {
            title: title.into(),
            shortcut: SharedString::new(),
            description: SharedString::new(),
            preview: None,
        }
    }
}

#[derive(Default)]
struct State {
    key: String,
    shown: bool,
    hidden_at: Option<Instant>,
    frames: Option<Rc<Vec<Image>>>,
    frame: usize,
}

pub struct Tooltips<W: TipHost> {
    window: slint::Weak<W>,
    state: RefCell<State>,
    show_timer: Timer,
    expand_timer: Timer,
    anim_timer: Timer,
}

/// Reads a `tip-hover(key, on, x, y, w, h)` callback's anchor.
pub fn anchor(x: f32, y: f32, w: f32, h: f32) -> EdRect {
    EdRect { x, y, w, h }
}

impl<W: TipHost> Tooltips<W> {
    pub fn new(window: &W) -> Rc<Self> {
        Rc::new(Self {
            window: window.as_weak(),
            state: RefCell::new(State::default()),
            show_timer: Timer::default(),
            expand_timer: Timer::default(),
            anim_timer: Timer::default(),
        })
    }

    /// The control `key` (at `anchor`, window coordinates) was entered or left.
    /// `content` is only asked for when the pointer enters; `None` shows nothing.
    pub fn hover(
        self: &Rc<Self>,
        key: &str,
        on: bool,
        anchor: EdRect,
        content: impl FnOnce() -> Option<TipContent>,
    ) {
        if !on {
            if self.state.borrow().key == key {
                self.hide();
            }
            return;
        }
        let Some(content) = content() else {
            self.hide();
            return;
        };
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let quick = {
            let s = self.state.borrow();
            s.shown || s.hidden_at.is_some_and(|at| at.elapsed() < REGRACE)
        };
        self.hide();
        self.state.borrow_mut().key = key.to_string();
        window.put_tip(EdTip {
            visible: false,
            expanded: false,
            has_preview: content.preview.is_some(),
            title: content.title,
            shortcut: content.shortcut,
            description: content.description,
            anchor,
        });
        if quick {
            self.show();
        } else {
            let weak = Rc::downgrade(self);
            self.show_timer
                .start(TimerMode::SingleShot, DELAY, move || {
                    if let Some(this) = weak.upgrade() {
                        this.show();
                    }
                });
        }
        if let Some(preview) = content.preview {
            let weak = Rc::downgrade(self);
            self.expand_timer
                .start(TimerMode::SingleShot, EXPAND_DELAY, move || {
                    if let Some(this) = weak.upgrade() {
                        this.expand(&preview);
                    }
                });
        }
    }

    /// Shows the pending tip now (skips the delay).
    pub fn show(&self) {
        if self.state.borrow().key.is_empty() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        self.show_timer.stop();
        self.state.borrow_mut().shown = true;
        let mut tip = window.tip();
        tip.visible = true;
        window.put_tip(tip);
    }

    /// Grows the tip's looping preview now (skips the long-hover delay).
    pub fn expand(self: &Rc<Self>, preview: &Frames) {
        if self.state.borrow().key.is_empty() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let Some(frames) = preview().filter(|f| !f.is_empty()) else {
            return;
        };
        self.show_timer.stop();
        window.put_tip_frame(frames[0].clone());
        {
            let mut s = self.state.borrow_mut();
            s.shown = true;
            s.frames = Some(frames);
            s.frame = 0;
        }
        let mut tip = window.tip();
        tip.visible = true;
        tip.expanded = true;
        window.put_tip(tip);
        let weak = Rc::downgrade(self);
        self.anim_timer.start(
            TimerMode::Repeated,
            Duration::from_millis(crate::editor::tips::FRAME_MS),
            move || {
                let Some(this) = weak.upgrade() else { return };
                let next = {
                    let mut s = this.state.borrow_mut();
                    let Some(frames) = s.frames.clone() else {
                        return;
                    };
                    s.frame = (s.frame + 1) % frames.len();
                    frames[s.frame].clone()
                };
                if let Some(window) = this.window.upgrade() {
                    window.put_tip_frame(next);
                }
            },
        );
    }

    /// Stops the preview animation on frame `index` (demo screenshots).
    pub fn freeze(&self, index: usize) {
        self.anim_timer.stop();
        let frame = self
            .state
            .borrow()
            .frames
            .as_ref()
            .and_then(|f| f.get(index).cloned());
        if let (Some(frame), Some(window)) = (frame, self.window.upgrade()) {
            window.put_tip_frame(frame);
        }
    }

    pub fn hide(&self) {
        self.show_timer.stop();
        self.expand_timer.stop();
        self.anim_timer.stop();
        {
            let mut s = self.state.borrow_mut();
            if s.shown {
                s.hidden_at = Some(Instant::now());
            }
            s.shown = false;
            s.key.clear();
            s.frames = None;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let mut tip = window.tip();
        if tip.visible || tip.expanded {
            tip.visible = false;
            tip.expanded = false;
            window.put_tip(tip);
        }
    }

    /// Key of the control whose tip is pending or shown ("" when none).
    #[cfg(test)]
    pub fn current(&self) -> String {
        self.state.borrow().key.clone()
    }

    #[cfg(test)]
    pub fn is_shown(&self) -> bool {
        self.state.borrow().shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(d: Duration) {
        std::thread::sleep(d + Duration::from_millis(60));
        slint::platform::update_timers_and_animations();
    }

    #[test]
    fn tips_wait_for_a_hover_and_follow_the_pointer() {
        let _ = crate::shots::install_platform();
        let w = VideoWindow::new().unwrap();
        let tips = Tooltips::new(&w);
        let at = anchor(10.0, 10.0, 30.0, 30.0);
        let label = |t: &'static str| move || Some(TipContent::label(t));

        tips.hover("a", true, at.clone(), label("A"));
        assert!(!w.get_tip().visible, "not before the delay");
        wait(DELAY);
        assert!(w.get_tip().visible);
        assert_eq!(w.get_tip().title, "A");
        assert_eq!(w.get_tip().anchor, at.clone());

        // Moving straight to the next control shows its tip right away; the late "left"
        // of the previous control does not hide it.
        tips.hover("b", true, at.clone(), label("B"));
        tips.hover("a", false, at.clone(), label("A"));
        assert!(w.get_tip().visible);
        assert_eq!(w.get_tip().title, "B");

        tips.hover("b", false, at.clone(), label("B"));
        assert!(!w.get_tip().visible);
        assert_eq!(tips.current(), "");

        // After a pause the delay applies again; controls without a tip show nothing.
        wait(REGRACE);
        tips.hover("c", true, at.clone(), label("C"));
        assert!(!w.get_tip().visible);
        tips.hover("d", true, at.clone(), || None);
        wait(DELAY);
        assert!(!w.get_tip().visible);
        assert!(!tips.is_shown());
    }

    #[test]
    fn previews_grow_after_a_long_hover() {
        let _ = crate::shots::install_platform();
        let w = VideoWindow::new().unwrap();
        let tips = Tooltips::new(&w);
        let frames: Frames = Rc::new(|| {
            let pixels = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(4, 4);
            Some(Rc::new(vec![
                Image::from_rgba8(pixels.clone()),
                Image::from_rgba8(pixels),
            ]))
        });
        tips.hover("tool", true, anchor(0.0, 0.0, 30.0, 30.0), || {
            Some(TipContent {
                preview: Some(frames.clone()),
                ..TipContent::label("Tool")
            })
        });
        assert!(w.get_tip().has_preview);
        wait(EXPAND_DELAY);
        assert!(w.get_tip().visible && w.get_tip().expanded);
        tips.hide();
        assert!(!w.get_tip().visible && !w.get_tip().expanded);
    }
}
