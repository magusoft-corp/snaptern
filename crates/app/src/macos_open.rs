//! macOS: files opened from Finder ("Open With", double-click, drag onto the Dock icon)
//! arrive as an `application:openURLs:` call on the application delegate instead of
//! command-line arguments. winit's delegate doesn't implement it, so it is added to the
//! delegate's class at runtime and forwarded to [`App::open_paths`].

use crate::app::App;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{msg_send, sel};
use objc2_app_kit::NSApplication;
use objc2_foundation::{MainThreadMarker, NSArray, NSURL};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

thread_local! {
    static APP: RefCell<Weak<App>> = const { RefCell::new(Weak::new()) };
    static RECEIVED: Cell<bool> = const { Cell::new(false) };
}

/// Whether Finder has asked to open files since launch.
pub fn received_files() -> bool {
    RECEIVED.with(Cell::get)
}

unsafe extern "C-unwind" fn open_urls(
    _this: &AnyObject,
    _cmd: Sel,
    _sender: &AnyObject,
    urls: &NSArray<NSURL>,
) {
    let paths: Vec<PathBuf> = urls
        .iter()
        .filter_map(|url| url.path())
        .map(|p| PathBuf::from(p.to_string()))
        .collect();
    if paths.is_empty() {
        return;
    }
    RECEIVED.with(|r| r.set(true));
    log::info!("Finder asked to open {} file(s)", paths.len());
    // Leave the AppKit callback before creating windows.
    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
        if let Some(app) = APP.with(|a| a.borrow().upgrade()) {
            app.open_paths(&paths);
        }
    });
}

/// Adds `application:openURLs:` to the running delegate. Call after the Slint backend
/// (and with it winit's NSApplication delegate) exists, before the event loop starts.
pub fn install(app: &Rc<App>) {
    APP.with(|a| *a.borrow_mut() = Rc::downgrade(app));
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let ns_app = NSApplication::sharedApplication(mtm);
    let delegate: Option<Retained<AnyObject>> = unsafe { msg_send![&ns_app, delegate] };
    let Some(delegate) = delegate else {
        log::warn!("no application delegate; Finder file opening is unavailable");
        return;
    };
    let class: &AnyClass = delegate.class();
    let imp: Imp = unsafe {
        std::mem::transmute::<
            unsafe extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &NSArray<NSURL>),
            Imp,
        >(open_urls)
    };
    let added = unsafe {
        objc2::ffi::class_addMethod(
            class as *const AnyClass as *mut AnyClass,
            sel!(application:openURLs:),
            imp,
            c"v@:@@".as_ptr(),
        )
    };
    if !added.as_bool() {
        log::warn!("the application delegate already handles openURLs");
    }
}
