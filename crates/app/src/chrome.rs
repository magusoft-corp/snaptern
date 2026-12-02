//! Integrated window chrome: on Windows and Linux windows are frameless and draw their own
//! minimize, maximize and close buttons (`WindowControls` in theme.slint). This wires the
//! buttons of one window to the real window.

use slint::ComponentHandle;
use slint::platform::WindowEvent;

use crate::WindowChrome;

/// Connects the `WindowChrome` callbacks of `component` to its window. Call once per window
/// right after creating it.
pub fn install<C>(component: &C)
where
    C: ComponentHandle + 'static,
    for<'a> WindowChrome<'a>: slint::Global<'a, C>,
{
    let chrome = component.global::<WindowChrome>();
    chrome.on_minimize({
        let weak = component.as_weak();
        move || {
            if let Some(c) = weak.upgrade() {
                c.window().set_minimized(true);
            }
        }
    });
    chrome.on_toggle_maximize({
        let weak = component.as_weak();
        move || {
            if let Some(c) = weak.upgrade() {
                let w = c.window();
                w.set_maximized(!w.is_maximized());
            }
        }
    });
    chrome.on_close({
        let weak = component.as_weak();
        move || {
            // After the click finishes: closing may hide or drop the window that is
            // still delivering it.
            let weak = weak.clone();
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                if let Some(c) = weak.upgrade() {
                    // Same path as the system close button, so close handlers (unsaved
                    // changes, keep running in the background) still apply.
                    c.window().dispatch_event(WindowEvent::CloseRequested);
                }
            });
        }
    });
}
