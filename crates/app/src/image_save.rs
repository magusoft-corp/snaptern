//! Writing images without blocking the UI: PNG, JPEG and WebP encode in-process in a few
//! dozen milliseconds, AVIF, HEIC and JPEG XL take FFmpeg (or libjxl) 0.2–1 s, so those are
//! written on a worker thread.
//!
//! CONTRACT: `is_quick`, `write_soon`, `is_pending`, `wait_pending`.

use image::RgbaImage;
use snaptern_core::settings::ImageFormat;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

type Done = Box<dyn FnOnce(anyhow::Result<()>)>;

thread_local! {
    /// Completion callbacks of running writes (they hold `Rc`s, so they stay on this thread).
    static CALLBACKS: RefCell<HashMap<u64, Done>> = RefCell::new(HashMap::new());
}

/// Files being written by a worker.
static PENDING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static IDLE: Condvar = Condvar::new();

/// Whether `format` encodes fast enough to do it on the UI thread.
pub fn is_quick(format: ImageFormat) -> bool {
    matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Webp
    )
}

/// Whether a worker is writing `path` (new file names must not take it).
pub fn is_pending(path: &Path) -> bool {
    PENDING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|p| p == path)
}

/// Writes `img` to `path` (atomically, see `image_codec::write_image`): quick formats right
/// away, the others on a worker thread. `done` runs on the UI thread once the file is
/// complete, or failed (immediately for quick formats).
pub fn write_soon(
    img: RgbaImage,
    format: ImageFormat,
    quality: u8,
    path: PathBuf,
    done: impl FnOnce(anyhow::Result<()>) + 'static,
) {
    if is_quick(format) {
        done(write(&img, format, quality, &path));
        return;
    }
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    CALLBACKS.with(|c| c.borrow_mut().insert(id, Box::new(done)));
    PENDING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(path.clone());
    let worker_path = path.clone();
    let spawned = std::thread::Builder::new()
        .name("image-save".into())
        .spawn(move || {
            let result = write(&img, format, quality, &worker_path);
            drop(img);
            finished(&worker_path);
            let _ = slint::invoke_from_event_loop(move || complete(id, result));
        });
    if let Err(e) = spawned {
        finished(&path);
        complete(id, Err(e.into()));
    }
}

fn write(img: &RgbaImage, format: ImageFormat, quality: u8, path: &Path) -> anyhow::Result<()> {
    Ok(snaptern_media::image_codec::write_image(
        img, format, quality, path,
    )?)
}

fn complete(id: u64, result: anyhow::Result<()>) {
    if let Some(done) = CALLBACKS.with(|c| c.borrow_mut().remove(&id)) {
        done(result);
    }
}

fn finished(path: &Path) {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = pending.iter().position(|p| p == path) {
        pending.remove(i);
    }
    IDLE.notify_all();
}

/// Waits (up to a minute) for workers still writing, so quitting never loses a file.
pub fn wait_pending() {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !pending.is_empty() {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            log::warn!(
                "quitting while {} image(s) are still being saved",
                pending.len()
            );
            return;
        }
        pending = IDLE
            .wait_timeout(pending, left)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_formats_write_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        let called = std::rc::Rc::new(std::cell::Cell::new(false));
        let c = called.clone();
        write_soon(
            RgbaImage::new(4, 4),
            ImageFormat::Png,
            100,
            path.clone(),
            move |r| {
                r.unwrap();
                c.set(true);
            },
        );
        assert!(called.get());
        assert!(path.is_file());
        assert!(!is_pending(&path));
        wait_pending();
    }
}
