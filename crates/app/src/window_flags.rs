//! Per-window winit attributes that Slint has no properties for (don't take focus, exclude
//! from screen capture, keep out of the taskbar). Owner: capture-ux agent.
//!
//! Slint only offers a backend-wide window-attributes hook, so callers announce the flags
//! for the window they're about to create with [`with_flags`] and the hook applies them.

use std::cell::Cell;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Flags {
    /// Don't steal keyboard focus when shown (toasts).
    pub inactive: bool,
    /// Exclude from screenshots and recordings (macOS, Windows 10 2004+).
    pub hidden_from_capture: bool,
    /// Keep out of the taskbar / window switcher (Windows).
    pub tool_window: bool,
}

impl Flags {
    pub const HUD: Flags = Flags {
        inactive: false,
        hidden_from_capture: true,
        tool_window: true,
    };
    pub const TOAST: Flags = Flags {
        inactive: true,
        hidden_from_capture: true,
        tool_window: true,
    };
}

thread_local! {
    static NEXT: Cell<Flags> = const { Cell::new(Flags { inactive: false, hidden_from_capture: false, tool_window: false }) };
}

/// Runs `f` (which creates and/or shows a window) with `flags` applied to any winit window
/// created meanwhile.
pub fn with_flags<T>(flags: Flags, f: impl FnOnce() -> T) -> T {
    let prev = NEXT.with(|n| n.replace(flags));
    let out = f();
    NEXT.with(|n| n.set(prev));
    out
}

/// Selects the winit backend with the attributes hook. Call before creating any window;
/// failures fall back to Slint's default backend selection.
pub fn install_backend() {
    let result = slint::BackendSelector::new()
        .backend_name("winit".into())
        .with_winit_window_attributes_hook(|attrs| {
            let flags = NEXT.with(Cell::get);
            let mut attrs = attrs;
            // Wayland app_id / X11 WM_CLASS = the desktop entry id, so the desktop matches
            // our windows to the app the portal knows (GNOME's permission dialogs only
            // appear for the focused app, compared by this id).
            #[cfg(target_os = "linux")]
            {
                use slint::winit_030::winit::platform::wayland::WindowAttributesExtWayland;
                attrs = attrs.with_name("com.magusoft.snaptern", "snaptern");
            }
            if flags.inactive {
                attrs = attrs.with_active(false);
            }
            if flags.hidden_from_capture {
                attrs = attrs.with_content_protected(true);
            }
            #[cfg(target_os = "windows")]
            if flags.tool_window {
                use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
                attrs = attrs.with_skip_taskbar(true);
            }
            attrs
        })
        .select();
    if let Err(e) = result {
        log::warn!("winit backend not selected ({e}); window flags disabled");
    }
}
