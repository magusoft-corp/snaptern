//! "Export As…": a sheet picks the format and quality (with the resulting file size), then
//! the save dialog picks the place. Slow formats (AVIF, HEIC, JPEG XL) are written on a
//! worker thread; the window shows "Exporting…" when that takes longer than 150 ms.

use super::{EditorWin, file_name};
use image::RgbaImage;
use slint::{ModelRc, SharedString, Timer, VecModel};
use snaptern_core::settings::ImageFormat;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// Pause after the last change before the file size is estimated.
const ESTIMATE_AFTER: Duration = Duration::from_millis(250);
/// Writes shorter than this finish without a busy indicator.
const BUSY_AFTER: Duration = Duration::from_millis(150);

thread_local! {
    /// Format of the last export, offered first next time (this session).
    static LAST_FORMAT: Cell<Option<ImageFormat>> = const { Cell::new(None) };
}

#[derive(Default)]
pub(super) struct State {
    /// The flattened image while the sheet is open.
    image: RefCell<Option<Arc<RgbaImage>>>,
    format: Cell<ImageFormat>,
    /// Bumped on every change; estimates for older values are dropped.
    serial: Cell<u64>,
    estimate: Timer,
    /// Background writes running for this window.
    writing: Cell<u32>,
    busy: Timer,
}

/// "84 KB", "1.2 MB".
pub(super) fn size_text(bytes: usize) -> String {
    let kb = bytes as f64 / 1000.0;
    if kb < 1000.0 {
        format!("{} KB", kb.round().max(1.0))
    } else {
        format!("{:.1} MB", kb / 1000.0)
    }
}

impl EditorWin {
    pub(super) fn install_export_callbacks(self: &Rc<Self>) {
        let w = &self.window;
        let labels: Vec<SharedString> = ImageFormat::ALL.iter().map(|f| f.label().into()).collect();
        w.set_export_formats(ModelRc::new(VecModel::from(labels)));
        let weak = Rc::downgrade(self);
        w.on_export_format_changed({
            let weak = weak.clone();
            move |i| {
                if let Some(this) = weak.upgrade() {
                    let format = usize::try_from(i)
                        .ok()
                        .and_then(|i| ImageFormat::ALL.get(i).copied())
                        .unwrap_or_default();
                    this.show_export_format(format);
                    this.schedule_estimate();
                }
            }
        });
        w.on_export_quality_changed({
            let weak = weak.clone();
            move |q| {
                if let Some(this) = weak.upgrade() {
                    let format = this.export.format.get();
                    this.app
                        .settings
                        .borrow_mut()
                        .set_quality_for(format, q.round() as u8);
                    this.schedule_estimate();
                }
            }
        });
        w.on_export_answered(move |export| {
            if let Some(this) = weak.upgrade() {
                this.export_answered(export);
            }
        });
    }

    /// Opens the Export sheet for the document as it is now.
    pub(super) fn export_as(self: &Rc<Self>) {
        let img = Arc::new(self.export());
        *self.export.image.borrow_mut() = Some(img);
        let format = LAST_FORMAT
            .get()
            .unwrap_or(self.app.settings.borrow().image_format);
        self.show_export_format(format);
        self.window.set_export_open(true);
        self.schedule_estimate();
    }

    /// The sheet as `--screenshots` shows it (no encoding, a fixed size line).
    pub(super) fn export_sheet_demo(&self, format: ImageFormat, size: &str) {
        self.show_export_format(format);
        self.window.set_export_size(size.into());
        self.window.set_export_open(true);
    }

    fn show_export_format(&self, format: ImageFormat) {
        self.export.format.set(format);
        let w = &self.window;
        let index = ImageFormat::ALL
            .iter()
            .position(|f| *f == format)
            .unwrap_or(0);
        w.set_export_format(index as i32);
        let mut hint = format.hint().to_string();
        if !snaptern_media::image_codec::can_encode(format) {
            hint = format!("This installation can't save {} files.", format.label());
        }
        w.set_export_hint(hint.into());
        w.set_export_has_quality(format.has_quality());
        w.set_export_lossless_at_max(format == ImageFormat::Jxl);
        w.set_export_quality(f32::from(self.app.settings.borrow().quality_for(format)));
    }

    fn schedule_estimate(self: &Rc<Self>) {
        let serial = self.export.serial.get() + 1;
        self.export.serial.set(serial);
        self.window.set_export_size("Estimating file size…".into());
        let weak = Rc::downgrade(self);
        self.export
            .estimate
            .start(slint::TimerMode::SingleShot, ESTIMATE_AFTER, move || {
                if let Some(this) = weak.upgrade() {
                    this.estimate(serial);
                }
            });
    }

    /// Encodes the image on a worker to show what the file will weigh.
    fn estimate(&self, serial: u64) {
        let Some(img) = self.export.image.borrow().clone() else {
            return;
        };
        let format = self.export.format.get();
        if !snaptern_media::image_codec::can_encode(format) {
            self.window.set_export_size("".into());
            return;
        }
        let quality = self.app.settings.borrow().quality_for(format);
        let id = self.id;
        let spawned = std::thread::Builder::new()
            .name("export-estimate".into())
            .spawn(move || {
                let size = snaptern_media::image_codec::encode_image(&img, format, quality)
                    .map(|b| b.len());
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(this) = EditorWin::find(id) else {
                        return;
                    };
                    if this.export.serial.get() != serial || !this.window.get_export_open() {
                        return;
                    }
                    let text = match size {
                        Ok(bytes) => format!("File size: about {}", size_text(bytes)),
                        Err(_) => String::new(),
                    };
                    this.window.set_export_size(text.into());
                });
            });
        if spawned.is_err() {
            self.window.set_export_size("".into());
        }
    }

    fn export_answered(self: &Rc<Self>, export: bool) {
        self.window.set_export_open(false);
        self.export.serial.set(self.export.serial.get() + 1);
        self.export.estimate.stop();
        self.app.save_settings();
        let img = self.export.image.borrow_mut().take();
        self.window.invoke_focus_canvas();
        let Some(img) = img.filter(|_| export) else {
            return;
        };
        let format = self.export.format.get();
        LAST_FORMAT.set(Some(format));
        let stem = self.default_file_stem();
        let dir = self.app.settings.borrow().save_dir.clone();
        let Some(mut path) = rfd::FileDialog::new()
            .set_title("Export As")
            .set_directory(&dir)
            .set_file_name(format!("{stem}.{}", format.extension()))
            .add_filter(format.label(), format.extensions())
            .save_file()
        else {
            return;
        };
        // A typed extension of another format wins; none (or an unknown one) gets ours.
        let format = match ImageFormat::from_path(&path) {
            Some(typed) => typed,
            None => {
                let name = format!("{}.{}", file_name(&path), format.extension());
                path.set_file_name(name);
                format
            }
        };
        let img = Arc::unwrap_or_clone(img);
        // An export is a copy: the window keeps its document, file and unsaved state.
        let id = self.id;
        let written = path.clone();
        self.write_image_soon(img, format, path, "Exporting…", move |result| {
            let Some(this) = EditorWin::find(id) else {
                return;
            };
            match result {
                Ok(()) => {
                    this.app.add_recent(written.clone());
                    this.toast(&format!("Exported {}", file_name(&written)));
                }
                Err(e) => this.toast(&format!("Couldn't export: {e:#}")),
            }
        });
    }

    /// Writes `img` to `path` (see `image_save::write_soon`), showing the busy indicator
    /// while a slow write takes longer than [`BUSY_AFTER`].
    pub(super) fn write_image_soon(
        self: &Rc<Self>,
        img: RgbaImage,
        format: ImageFormat,
        path: PathBuf,
        label: &'static str,
        done: impl FnOnce(anyhow::Result<()>) + 'static,
    ) {
        let quality = self.app.settings.borrow().quality_for(format);
        if !crate::image_save::is_quick(format) {
            self.export.writing.set(self.export.writing.get() + 1);
            let weak = Rc::downgrade(self);
            self.export
                .busy
                .start(slint::TimerMode::SingleShot, BUSY_AFTER, move || {
                    if let Some(this) = weak.upgrade()
                        && this.export.writing.get() > 0
                    {
                        this.window.set_busy(true);
                        this.window.set_busy_text(label.into());
                    }
                });
        }
        let id = self.id;
        let quick = crate::image_save::is_quick(format);
        crate::image_save::write_soon(img, format, quality, path, move |result| {
            if !quick && let Some(this) = EditorWin::find(id) {
                let left = this.export.writing.get().saturating_sub(1);
                this.export.writing.set(left);
                if left == 0 {
                    this.export.busy.stop();
                    this.window.set_busy(false);
                }
            }
            done(result);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(size_text(84_400), "84 KB");
        assert_eq!(size_text(300), "1 KB");
        assert_eq!(size_text(1_240_000), "1.2 MB");
    }
}
