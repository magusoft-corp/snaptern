//! Clipboard access (images and text). Owner: capture-ux agent.
//!
//! One long-lived `arboard::Clipboard` lives on a dedicated thread: on X11 and Wayland the
//! process that owns the selection must stay alive and answer paste requests, and encoding
//! a large screenshot for the clipboard must not block the UI thread.
//!
//! CONTRACT used by other windows: `copy_image`, `copy_text`, `copy_files`, `paste_image`,
//! `paste`, `change_count`.

use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};

// On Windows the notification, cache writer and clipboard worker can all
// read the same screenshot. Only the clipboard's DIB conversion mutates pixels.
#[cfg(windows)]
pub type CaptureImage = std::sync::Arc<image::RgbaImage>;
#[cfg(not(windows))]
pub type CaptureImage = image::RgbaImage;

enum Request {
    Image(CaptureImage),
    Text(String),
    Files(Vec<std::path::PathBuf>),
    PasteImage(Sender<Option<image::RgbaImage>>),
    Paste(Sender<Option<Pasted>>),
}

/// What "paste" found on the clipboard.
pub enum Pasted {
    Image(image::RgbaImage),
    /// Files copied in a file manager.
    Files(Vec<std::path::PathBuf>),
}

fn read_image(clipboard: &mut arboard::Clipboard) -> Option<image::RgbaImage> {
    clipboard.get_image().ok().and_then(|d| {
        image::RgbaImage::from_raw(d.width as u32, d.height as u32, d.bytes.into_owned())
    })
}

fn worker() -> anyhow::Result<&'static Sender<Request>> {
    static WORKER: OnceLock<Option<Sender<Request>>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let (tx, rx) = channel::<Request>();
            std::thread::Builder::new()
                .name("snaptern-clipboard".into())
                .spawn(move || {
                    let mut clipboard = match arboard::Clipboard::new() {
                        Ok(c) => c,
                        Err(e) => {
                            log::warn!("clipboard unavailable: {e}");
                            return;
                        }
                    };
                    for req in rx {
                        match req {
                            Request::Image(img) => {
                                let (w, h) = img.dimensions();
                                #[cfg(windows)]
                                let fingerprint = image_hash(&img);
                                // arboard flips the Windows DIB in place. Give it
                                // ownership, copying only if another reader is live.
                                #[cfg(windows)]
                                let img = std::sync::Arc::unwrap_or_clone(img);
                                let data = arboard::ImageData {
                                    width: w as usize,
                                    height: h as usize,
                                    bytes: img.into_raw().into(),
                                };
                                if let Err(e) = clipboard.set_image(data) {
                                    log::warn!("copying image failed: {e}");
                                    continue;
                                }
                                // Clipboard reads are serialized behind this write.
                                #[cfg(windows)]
                                remember_image(fingerprint);
                            }
                            Request::Text(text) => {
                                if let Err(e) = clipboard.set_text(text) {
                                    log::warn!("copying text failed: {e}");
                                }
                            }
                            Request::Files(files) => {
                                if let Err(e) = clipboard.set().file_list(&files) {
                                    log::warn!("copying files failed: {e}");
                                }
                            }
                            Request::PasteImage(reply) => {
                                let _ = reply.send(read_image(&mut clipboard));
                            }
                            Request::Paste(reply) => {
                                let pasted =
                                    read_image(&mut clipboard).map(Pasted::Image).or_else(|| {
                                        let files: Vec<_> = clipboard
                                            .get()
                                            .file_list()
                                            .ok()?
                                            .into_iter()
                                            .filter(|p| p.is_file())
                                            .collect();
                                        (!files.is_empty()).then_some(Pasted::Files(files))
                                    });
                                let _ = reply.send(pasted);
                            }
                        }
                    }
                })
                .ok()
                .map(|_| tx)
        })
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("clipboard thread could not start"))
}

#[cfg(windows)]
pub use snaptern_capture::clipboard_fingerprint as image_hash;

/// Fingerprint of an image's pixels (to recognise one Snaptern copied itself).
#[cfg(not(windows))]
pub fn image_hash(img: &image::RgbaImage) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    img.dimensions().hash(&mut hasher);
    img.as_raw().hash(&mut hasher);
    hasher.finish()
}

static OWN_IMAGE: std::sync::Mutex<Option<u64>> = std::sync::Mutex::new(None);

/// Whether `hash` ([`image_hash`]) is the image Snaptern itself put on the clipboard last.
pub fn is_own_image(hash: u64) -> bool {
    *OWN_IMAGE.lock().unwrap_or_else(|e| e.into_inner()) == Some(hash)
}

fn remember_image(hash: u64) {
    *OWN_IMAGE.lock().unwrap_or_else(|e| e.into_inner()) = Some(hash);
}

/// Queue an image borrowed from an editor, pin or other mutable source.
pub fn copy_image(image: &image::RgbaImage) -> anyhow::Result<()> {
    #[cfg(windows)]
    return copy_capture(&CaptureImage::new(image.clone()));
    #[cfg(not(windows))]
    copy_capture(image)
}

pub fn copy_capture(image: &CaptureImage) -> anyhow::Result<()> {
    #[cfg(not(windows))]
    remember_image(image_hash(image));
    worker()?
        .send(Request::Image(image.clone()))
        .map_err(|_| anyhow::anyhow!("clipboard unavailable"))
}

pub fn copy_text(text: &str) -> anyhow::Result<()> {
    worker()?
        .send(Request::Text(text.to_string()))
        .map_err(|_| anyhow::anyhow!("clipboard unavailable"))
}

/// Puts file references on the clipboard, to paste into a file manager, chat or mail.
pub fn copy_files(files: &[std::path::PathBuf]) -> anyhow::Result<()> {
    worker()?
        .send(Request::Files(files.to_vec()))
        .map_err(|_| anyhow::anyhow!("clipboard unavailable"))
}

/// Image currently on the clipboard, if any (for "paste to combine").
pub fn paste_image() -> Option<image::RgbaImage> {
    let (tx, rx) = channel();
    worker().ok()?.send(Request::PasteImage(tx)).ok()?;
    rx.recv_timeout(std::time::Duration::from_secs(3))
        .ok()
        .flatten()
}

/// A cheap counter that changes whenever the clipboard does, so callers only read the
/// clipboard after a change. `None` when the platform can't tell (e.g. X11 without
/// XFixes, or before the Wayland listener is attached).
pub fn change_count() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let count = objc2_app_kit::NSPasteboard::generalPasteboard().changeCount();
        Some(count as u64)
    }
    #[cfg(windows)]
    {
        // SAFETY: no arguments; only reads the clipboard's sequence number.
        let count =
            unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() };
        (count != 0).then_some(count as u64)
    }
    #[cfg(target_os = "linux")]
    {
        if snaptern_capture::is_wayland() {
            crate::wl_clipboard::generation()
        } else {
            x11_change_count()
        }
    }
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    {
        None
    }
}

/// Counts XFixes selection-owner changes of CLIPBOARD, from a thread with its own X
/// connection (started on first use).
#[cfg(target_os = "linux")]
fn x11_change_count() -> Option<u64> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    static LISTENING: OnceLock<bool> = OnceLock::new();

    fn listen() -> anyhow::Result<std::thread::JoinHandle<()>> {
        use x11rb::connection::Connection;
        use x11rb::protocol::Event;
        use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
        use x11rb::protocol::xproto::ConnectionExt as _;
        let (conn, screen) = x11rb::connect(None)?;
        conn.xfixes_query_version(5, 0)?.reply()?;
        let root = conn.setup().roots[screen].root;
        let clipboard = conn.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
        conn.xfixes_select_selection_input(
            root,
            clipboard,
            SelectionEventMask::SET_SELECTION_OWNER
                | SelectionEventMask::SELECTION_WINDOW_DESTROY
                | SelectionEventMask::SELECTION_CLIENT_CLOSE,
        )?;
        conn.flush()?;
        Ok(std::thread::Builder::new()
            .name("snaptern-x11-clipboard".into())
            .spawn(move || {
                while let Ok(event) = conn.wait_for_event() {
                    if let Event::XfixesSelectionNotify(_) = event {
                        COUNT.fetch_add(1, Ordering::Relaxed);
                    }
                }
                log::debug!("x11 clipboard listener stopped");
            })?)
    }

    let listening = *LISTENING.get_or_init(|| match listen() {
        Ok(_) => true,
        Err(e) => {
            log::debug!("x11 clipboard changes unavailable: {e}");
            false
        }
    });
    listening.then(|| COUNT.load(Ordering::Relaxed))
}

/// Image (or copied image files) currently on the clipboard. On Wayland the app's own
/// connection is asked first (GNOME only shares the clipboard with the focused app).
pub fn paste() -> Option<Pasted> {
    #[cfg(target_os = "linux")]
    if let Some(p) = crate::wl_clipboard::read() {
        return Some(p);
    }
    let (tx, rx) = channel();
    worker().ok()?.send(Request::Paste(tx)).ok()?;
    rx.recv_timeout(std::time::Duration::from_secs(3))
        .ok()
        .flatten()
}
