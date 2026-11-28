//! Clipboard access (images and text). Owner: capture-ux agent.
//!
//! One long-lived `arboard::Clipboard` lives on a dedicated thread: on X11 and Wayland the
//! process that owns the selection must stay alive and answer paste requests, and encoding
//! a large screenshot for the clipboard must not block the UI thread.
//!
//! CONTRACT used by other windows: `copy_image`, `copy_text`, `paste_image`.

use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};

enum Request {
    Image(image::RgbaImage),
    Text(String),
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
                                let data = arboard::ImageData {
                                    width: w as usize,
                                    height: h as usize,
                                    bytes: img.into_raw().into(),
                                };
                                if let Err(e) = clipboard.set_image(data) {
                                    log::warn!("copying image failed: {e}");
                                }
                            }
                            Request::Text(text) => {
                                if let Err(e) = clipboard.set_text(text) {
                                    log::warn!("copying text failed: {e}");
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

/// Puts the image on the clipboard. Returns once the request is queued; the encoding
/// happens on the clipboard thread.
pub fn copy_image(image: &image::RgbaImage) -> anyhow::Result<()> {
    worker()?
        .send(Request::Image(image.clone()))
        .map_err(|_| anyhow::anyhow!("clipboard unavailable"))
}

pub fn copy_text(text: &str) -> anyhow::Result<()> {
    worker()?
        .send(Request::Text(text.to_string()))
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
