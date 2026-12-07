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
    /// Draw the content under a transparent titlebar, traffic lights over it (macOS).
    pub transparent_titlebar: bool,
    /// A transparent window that draws its own drop shadow. macOS would otherwise add its
    /// window shadow around every visible pixel, which outlines the faint shadow edge.
    pub draws_own_shadow: bool,
}

impl Flags {
    pub const HUD: Flags = Flags {
        inactive: false,
        hidden_from_capture: true,
        tool_window: true,
        transparent_titlebar: false,
        draws_own_shadow: true,
    };
    pub const TOAST: Flags = Flags {
        inactive: true,
        hidden_from_capture: true,
        tool_window: true,
        transparent_titlebar: false,
        draws_own_shadow: true,
    };
}

thread_local! {
    static NEXT: Cell<Flags> = const {
        Cell::new(Flags {
            inactive: false,
            hidden_from_capture: false,
            tool_window: false,
            transparent_titlebar: false,
            draws_own_shadow: false,
        })
    };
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
            #[cfg(target_os = "macos")]
            if flags.transparent_titlebar {
                use slint::winit_030::winit::platform::macos::WindowAttributesExtMacOS;
                attrs = attrs
                    .with_titlebar_transparent(true)
                    .with_fullsize_content_view(true)
                    .with_title_hidden(true);
            }
            #[cfg(target_os = "macos")]
            if flags.draws_own_shadow {
                use slint::winit_030::winit::platform::macos::WindowAttributesExtMacOS;
                attrs = attrs.with_has_shadow(false);
            }
            attrs
        })
        .select();
    if let Err(e) = result {
        log::warn!("winit backend not selected ({e}); window flags disabled");
    }
}

/// Windows plays a zoom-and-fade animation when a window opens and closes. Slint shows a
/// window right after creating it, so this turns the animation off from a window hook for
/// every window titled `title` that this thread creates from now on.
#[cfg(target_os = "windows")]
pub fn disable_transitions_for(title: &'static str) {
    transitions::register(title);
}

/// Turns off the open and close animations of the winit window `w` (Windows).
#[cfg(target_os = "windows")]
pub fn disable_transitions(w: &slint::winit_030::winit::window::Window) {
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = w.window_handle()
        && let RawWindowHandle::Win32(h) = handle.as_raw()
    {
        transitions::disable(h.hwnd.get() as _);
    }
}

#[cfg(target_os = "windows")]
mod transitions {
    use std::cell::RefCell;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CREATESTRUCTW, CWPSTRUCT, CallNextHookEx, GetWindowTextW, HHOOK, SetWindowsHookExW,
        WH_CALLWNDPROC, WM_CREATE, WM_SHOWWINDOW,
    };

    thread_local! {
        static TITLES: RefCell<Vec<Vec<u16>>> = const { RefCell::new(Vec::new()) };
        static HOOK: RefCell<Option<HHOOK>> = const { RefCell::new(None) };
    }

    pub fn register(title: &str) {
        let wide: Vec<u16> = title.encode_utf16().collect();
        TITLES.with(|t| {
            let mut t = t.borrow_mut();
            if !t.contains(&wide) {
                t.push(wide);
            }
        });
        HOOK.with(|h| {
            if h.borrow().is_some() {
                return;
            }
            // SAFETY: a thread-local hook with a valid procedure; it lives as long as the
            // thread (the UI thread runs until the app exits).
            let hook = unsafe {
                SetWindowsHookExW(
                    WH_CALLWNDPROC,
                    Some(hook),
                    std::ptr::null_mut(),
                    GetCurrentThreadId(),
                )
            };
            if hook.is_null() {
                log::warn!("window animations stay on: SetWindowsHookExW failed");
            } else {
                *h.borrow_mut() = Some(hook);
            }
        });
    }

    pub fn disable(hwnd: HWND) {
        let on: i32 = 1;
        // SAFETY: `hwnd` is a live window of this thread; the value is a BOOL.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED as u32,
                (&raw const on).cast(),
                size_of::<i32>() as u32,
            );
        }
    }

    fn registered(title: &[u16]) -> bool {
        TITLES.with(|t| t.borrow().iter().any(|w| w == title))
    }

    /// Reads a NUL-terminated UTF-16 string.
    ///
    /// # Safety
    /// `p` is null or points to a NUL-terminated string.
    unsafe fn wide_str<'a>(p: *const u16) -> &'a [u16] {
        if p.is_null() {
            return &[];
        }
        let mut len = 0;
        // SAFETY: the caller guarantees the terminating NUL.
        unsafe {
            while *p.add(len) != 0 {
                len += 1;
            }
            std::slice::from_raw_parts(p, len)
        }
    }

    unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 && lparam != 0 {
            // SAFETY: for WH_CALLWNDPROC, `lparam` points to the message being sent.
            let msg = unsafe { &*(lparam as *const CWPSTRUCT) };
            let matches = match msg.message {
                // SAFETY: WM_CREATE's lParam is the window's CREATESTRUCTW.
                WM_CREATE if msg.lParam != 0 => unsafe {
                    let cs = &*(msg.lParam as *const CREATESTRUCTW);
                    registered(wide_str(cs.lpszName))
                },
                WM_SHOWWINDOW if msg.wParam != 0 => {
                    let mut buf = [0u16; 128];
                    // SAFETY: the buffer length is passed along.
                    let n = unsafe { GetWindowTextW(msg.hwnd, buf.as_mut_ptr(), buf.len() as i32) };
                    registered(&buf[..n.max(0) as usize])
                }
                _ => false,
            };
            if matches {
                disable(msg.hwnd);
            }
        }
        // SAFETY: passes the message on to the next hook, as every hook must.
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
    }
}

/// Tells the taskbar that `w` is fullscreen, so it drops below `w` while `w` is active. The
/// shell only guesses that for windows covering the whole monitor, and the overlay is a pixel
/// short of that (see `overlay::cover_winit_window`).
#[cfg(target_os = "windows")]
pub fn mark_fullscreen(w: &slint::winit_030::winit::window::Window) {
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = w.window_handle()
        && let RawWindowHandle::Win32(h) = handle.as_raw()
    {
        taskbar::mark_fullscreen(h.hwnd.get() as _);
    }
}

/// Logical height of the taskbar (or another app bar) docked at the bottom of monitor `m`;
/// 0 when it's elsewhere or hides itself.
#[cfg(target_os = "windows")]
pub fn bottom_inset(m: &slint::winit_030::winit::monitor::MonitorHandle) -> f32 {
    use slint::winit_030::winit::platform::windows::MonitorHandleExtWindows;
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<MONITORINFO>() as u32;
    // SAFETY: a monitor handle from winit and a MONITORINFO with its size set.
    if unsafe { GetMonitorInfoW(m.hmonitor() as _, &mut info) } == 0 {
        return 0.0;
    }
    let physical = (info.rcMonitor.bottom - info.rcWork.bottom).max(0);
    (physical as f64 / m.scale_factor()) as f32
}

#[cfg(target_os = "windows")]
mod taskbar {
    use std::cell::Cell;
    use windows_sys::Win32::Foundation::{HWND, S_OK};
    use windows_sys::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows_sys::core::{BOOL, GUID, HRESULT};

    const CLSID_TASKBAR_LIST: GUID = GUID::from_u128(0x56fdf344_fd6d_11d0_958a_006097c9a090);
    const IID_ITASKBAR_LIST2: GUID = GUID::from_u128(0x602d4995_b13a_429b_a66e_1935e44f4317);

    /// `ITaskbarList2`: IUnknown, then ITaskbarList, then MarkFullscreenWindow.
    #[repr(C)]
    struct Vtbl {
        _query_interface: usize,
        _add_ref: usize,
        _release: usize,
        hr_init: unsafe extern "system" fn(*mut Object) -> HRESULT,
        _add_tab: usize,
        _delete_tab: usize,
        _activate_tab: usize,
        _set_active_alt: usize,
        mark_fullscreen_window: unsafe extern "system" fn(*mut Object, HWND, BOOL) -> HRESULT,
    }

    #[repr(C)]
    struct Object {
        vtbl: *const Vtbl,
    }

    thread_local! {
        // Created once per (UI) thread and kept for the app's lifetime.
        static LIST: Cell<*mut Object> = const { Cell::new(std::ptr::null_mut()) };
    }

    fn list() -> *mut Object {
        LIST.with(|cell| {
            if !cell.get().is_null() {
                return cell.get();
            }
            let mut obj: *mut Object = std::ptr::null_mut();
            // SAFETY: plain COM calls; on this thread COM is already initialized by winit
            // (OleInitialize), in which case CoInitializeEx just returns an error we ignore.
            unsafe {
                CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
                let hr = CoCreateInstance(
                    &CLSID_TASKBAR_LIST,
                    std::ptr::null_mut(),
                    CLSCTX_INPROC_SERVER,
                    &IID_ITASKBAR_LIST2,
                    (&raw mut obj).cast(),
                );
                if hr != S_OK || obj.is_null() {
                    log::warn!("no taskbar list ({hr:#x})");
                    return std::ptr::null_mut();
                }
                if ((*(*obj).vtbl).hr_init)(obj) != S_OK {
                    log::warn!("taskbar list did not initialize");
                    return std::ptr::null_mut();
                }
            }
            cell.set(obj);
            obj
        })
    }

    pub fn mark_fullscreen(hwnd: HWND) {
        let obj = list();
        if obj.is_null() {
            return;
        }
        // SAFETY: a live ITaskbarList2 of this thread and a window of this thread.
        let hr = unsafe { ((*(*obj).vtbl).mark_fullscreen_window)(obj, hwnd, 1) };
        if hr != S_OK {
            log::warn!("taskbar did not take the overlay as fullscreen ({hr:#x})");
        }
    }
}
