//! Image editor window. Owner: editor agent.
//!
//! Public API: [`open_file`], [`open_files`], [`open_image`], [`reopen_last`], [`shots`].
//! The pure model lives in [`model`] and [`view`]; this module binds it to Slint.
//!
//! Viewer mode: a window opened from image files keeps a [`gallery::Gallery`] and steps
//! through it with ← →. Edits of images you step away from stay in memory (with their
//! undo history) while the window is open.
//! Live Text: text is recognized in the background and can be selected on the canvas,
//! see [`livetext`].

mod backdrop;
mod demo;
mod export;
mod gallery;
mod livetext;
mod model;
pub use model::rect_corner_radius;
mod ocr;
pub(crate) mod tips;
mod view;

use crate::app::App;
use crate::tooltip::{Frames, TipContent, Tooltips};
use crate::{
    EdColorInfo, EdCrop, EdHandle, EdQr, EdRect, EdRuler, EdStyle, EdTextEdit, EditorWindow,
};
use model::{Capabilities, Editor, HANDLE_GAP, Mods, Outcome, SaveTarget, Tool, handle_points};
use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};
use snaptern_core::settings::ImageFormat;
use snaptern_core::snap::Axis;
use snaptern_core::{Annotation, Color, Document, Point, Rect, Shape};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};
use view::View;

pub(crate) use demo::probe_edit;
pub use demo::shots;
pub use gallery::is_image as is_viewer_image;

thread_local! {
    static EDITORS: RefCell<Vec<Rc<EditorWin>>> = const { RefCell::new(Vec::new()) };
    /// Annotation copied with ⌘C while something was selected (pasted with ⌘V).
    static ANNOTATION_CLIPBOARD: RefCell<Option<CopiedAnnotation>> = const { RefCell::new(None) };
    /// Tooltip preview animations, rendered on first long hover.
    static TIP_FRAMES: RefCell<HashMap<tips::Preview, Rc<Vec<slint::Image>>>> = RefCell::new(HashMap::new());
}

/// An annotation on the editor's own clipboard and how often it was pasted.
struct CopiedAnnotation {
    annotation: Annotation,
    pastes: u32,
}

/// Text put on the system clipboard when an annotation is copied, so the system
/// clipboard no longer offers an older image and pasting elsewhere is harmless.
const ANNOTATION_MARKER: &str = "Snaptern annotation";

/// Names of `Color::PALETTE`, for screen readers.
const PALETTE_NAMES: [&str; 8] = [
    "Red", "Orange", "Yellow", "Green", "Blue", "Purple", "Black", "White",
];

/// Crop aspect choices of the inspector, in order (`None` = free, `Some(0.0)` = original).
const CROP_ASPECTS: [Option<f32>; 5] = [
    None,
    Some(0.0),
    Some(1.0),
    Some(16.0 / 9.0),
    Some(4.0 / 3.0),
];

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Opens an image file or a `.snaptern` project in a new editor window. An image opens
/// in viewer mode with the other images of its folder, like Windows Photos.
pub fn open_file(app: &Rc<App>, path: &Path) {
    let (list, index) = if gallery::is_image(path) {
        gallery::siblings(path)
    } else {
        (vec![path.to_path_buf()], 0)
    };
    open_gallery(app, gallery::Gallery::new(list, index));
}

/// Opens several images in one editor window that steps through them in this order.
pub fn open_files(app: &Rc<App>, paths: Vec<PathBuf>) {
    open_gallery(app, gallery::Gallery::new(paths, 0));
}

fn open_gallery(app: &Rc<App>, mut gallery: gallery::Gallery) {
    loop {
        let Some(path) = gallery.current().map(Path::to_path_buf) else {
            return;
        };
        match load_document(&path) {
            Ok(doc) => {
                if let Some(w) = EditorWin::create(app, doc, Some(path)) {
                    *w.gallery.borrow_mut() = gallery;
                    w.show();
                }
                return;
            }
            Err(e) => {
                log::error!("opening {}: {e:#}", path.display());
                let index = gallery.index;
                if !gallery.remove(index) {
                    return;
                }
                // Keep going forward from the file that failed.
                gallery.index = index.min(gallery.len() - 1);
            }
        }
    }
}

/// Opens a fresh capture in the editor.
pub fn open_image(app: &Rc<App>, image: image::RgbaImage, scale_factor: f32) {
    open_capture(app, image, scale_factor, None);
}

/// Opens a fresh capture that was already saved to `saved` (auto-save): the window shows
/// its name, and saving changes when closing writes back to that file.
pub fn open_capture(
    app: &Rc<App>,
    image: image::RgbaImage,
    scale_factor: f32,
    saved: Option<PathBuf>,
) {
    let mut doc = Document::new(image);
    doc.state.scale_factor = if scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    if let Some(backdrop) = app.settings.borrow().capture_backdrop.clone() {
        doc.state.backdrop = backdrop;
    }
    if let Some(w) = EditorWin::create(app, doc, saved) {
        w.show();
    }
}

/// Reopens the last edited screenshot with its annotations still editable.
/// Returns false when there is nothing to reopen.
pub fn reopen_last(app: &Rc<App>) -> bool {
    let path = last_project_path();
    if !path.exists() {
        return false;
    }
    match snaptern_core::project::load_project(&path) {
        Ok(doc) => {
            if let Some(w) = EditorWin::create(app, doc, None) {
                w.show();
            }
            true
        }
        Err(e) => {
            log::warn!("reopening last screenshot: {e}");
            false
        }
    }
}

/// Asks every editor window with unsaved changes, one after another, whether to save
/// them (closing each one that was answered). `done(false)` when the user cancelled.
pub fn confirm_close_all(done: crate::app::CloseDecision) {
    let windows: Vec<Rc<EditorWin>> = EDITORS.with(|e| {
        e.borrow()
            .iter()
            .filter(|w| w.has_unsaved_changes())
            .cloned()
            .collect()
    });
    confirm_in_turn(windows, done);
}

fn confirm_in_turn(mut windows: Vec<Rc<EditorWin>>, done: crate::app::CloseDecision) {
    if windows.is_empty() {
        done(true);
        return;
    }
    let w = windows.remove(0);
    let weak = Rc::downgrade(&w);
    w.confirm_close(Box::new(move |close| {
        if !close {
            done(false);
            return;
        }
        if let Some(w) = weak.upgrade() {
            w.close_now();
        }
        confirm_in_turn(windows, done);
    }));
}

/// Saves a document to its own file (see [`SaveTarget`]) and marks it saved.
fn save_in_place(app: &Rc<App>, ed: &mut Editor) -> anyhow::Result<PathBuf> {
    ed.finish_interaction();
    let path = match ed.save_target() {
        SaveTarget::Project(path) => {
            snaptern_core::project::save_project(&ed.doc, &path)?;
            app.add_recent(path.clone());
            path
        }
        SaveTarget::Image(path) => {
            let settings = app.settings.borrow().clone();
            let img = snaptern_render::export(&ed.doc);
            match ImageFormat::from_path(&path).filter(|f| !crate::image_save::is_quick(*f)) {
                // The window is closing: finish on a worker (quitting waits for it).
                Some(format) => {
                    let quality = settings.quality_for(format);
                    let weak = Rc::downgrade(app);
                    let written = path.clone();
                    crate::image_save::write_soon(img, format, quality, path.clone(), move |r| {
                        match r {
                            Ok(()) => {
                                if let Some(app) = weak.upgrade() {
                                    app.add_recent(written);
                                }
                            }
                            Err(e) => crate::toast::show_error(&format!(
                                "Couldn't save {}: {e:#}",
                                file_name(&written)
                            )),
                        }
                    });
                }
                None => {
                    save_image_over(&img, &path, &settings)?;
                    app.add_recent(path.clone());
                }
            }
            path
        }
        SaveTarget::New => crate::capture_flow::save_image(app, &snaptern_render::export(&ed.doc))?,
    };
    ed.mark_saved(Some(path.clone()));
    Ok(path)
}

/// Where the last closed document is kept (`<data_dir>/last.snaptern`).
pub fn last_project_path() -> PathBuf {
    snaptern_core::settings::data_dir().join("last.snaptern")
}

/// User-writable folder for extra ML models (`<data_dir>/models`).
fn user_models_dir() -> PathBuf {
    snaptern_core::settings::data_dir().join("models")
}

fn load_document(path: &Path) -> anyhow::Result<Document> {
    let is_project = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(snaptern_core::project::PROJECT_EXTENSION));
    if is_project {
        Ok(snaptern_core::project::load_project(path)?)
    } else {
        Ok(Document::new(crate::imaging::load(path)?))
    }
}

fn sc(c: Color) -> slint::Color {
    slint::Color::from_argb_u8(c.a, c.r, c.g, c.b)
}

/// How close, in screen pixels, a dragged shape must come to a guide to snap to it.
const SNAP_DISTANCE: f32 = 6.0;

/// Appends a line from `a` to `b` (canvas pixels) to SVG path commands in screen pixels,
/// on the pixel centre so the hairline stays sharp.
fn push_segment(path: &mut String, view: &View, a: Point, b: Point) {
    use std::fmt::Write;
    let (a, b) = (view.screen_point(a), view.screen_point(b));
    let px = |v: f32| v.round() + 0.5;
    let _ = write!(path, "M {} {} L {} {} ", px(a.x), px(a.y), px(b.x), px(b.y));
}

fn er(r: Rect) -> EdRect {
    EdRect {
        x: r.x,
        y: r.y,
        w: r.width,
        h: r.height,
    }
}

/// Opens a folder, file or URL with the platform's default handler.
fn open_external(target: &str) {
    if let Err(e) = open::that_detached(target) {
        log::warn!("opening {target}: {e}");
    }
}

/// Shows a file in the system file manager (selected where supported).
fn reveal(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn();
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        open_external(&dir.display().to_string());
    }
}

/// Inputs of the last canvas render; re-render only when they change.
#[derive(PartialEq, Clone, Copy)]
struct RenderKey {
    generation: u64,
    base_generation: u64,
    editing: Option<u64>,
    plan: view::RenderPlan,
}

struct EditorWin {
    id: u64,
    app: Rc<App>,
    window: EditorWindow,
    ed: RefCell<Editor>,
    view: RefCell<View>,
    renderer: RefCell<snaptern_render::CanvasRenderer>,
    canvas_buffers: RefCell<crate::imaging::FrameBuffers>,
    last_render: Cell<Option<RenderKey>>,
    scheduled: Cell<bool>,
    space_down: Cell<bool>,
    pan_from: Cell<Option<(f32, f32)>>,
    hover: Cell<(f32, f32)>,
    hold_timer: Timer,
    physical_units: Cell<bool>,
    ocr: RefCell<ocr::Ocr>,
    toast_serial: Cell<u64>,
    was_editing: Cell<bool>,
    backdrop: backdrop::State,
    export: export::State,
    // ----- viewer mode -----
    gallery: RefCell<gallery::Gallery>,
    /// Edited images the user stepped away from, by gallery path.
    parked: RefCell<HashMap<PathBuf, Editor>>,
    /// Bumped whenever another document is shown (invalidates background work).
    doc_serial: Cell<u64>,
    // ----- Live Text -----
    live: RefCell<livetext::LiveText>,
    /// (doc_serial, text source key) that `live` was recognized for (or is running for).
    live_for: Cell<Option<(u64, u64)>>,
    /// Canvas position of the recognized image's top-left pixel, and the image itself.
    live_origin: Cell<Point>,
    live_image: RefCell<Option<Arc<image::RgbaImage>>>,
    live_running: Cell<bool>,
    /// Full recognition result for `live_for`, reused by the Copy Text sheet.
    live_result: RefCell<Option<ocr::Recognized>>,
    text_drag: Cell<bool>,
    tips: Rc<Tooltips<EditorWindow>>,
    // ----- closing -----
    /// What to do once the "save changes" sheet is answered: called with true when the
    /// window may close (saved or discarded), false when the user kept it.
    close_pending: RefCell<Option<crate::app::CloseDecision>>,
    /// When the window opened, for the title of a capture that has no file yet.
    created: chrono::DateTime<chrono::Local>,
}

fn new_editor(app: &App, doc: Document, path: Option<PathBuf>) -> Editor {
    let mut ed = Editor::new(doc);
    {
        let s = app.settings.borrow();
        ed.apply_defaults(s.default_stroke_width, Color::from_hex(&s.default_color));
        ed.grid = s.show_grid;
    }
    ed.path = path;
    ed
}

impl EditorWin {
    fn create(app: &Rc<App>, doc: Document, path: Option<PathBuf>) -> Option<Rc<Self>> {
        let window = match EditorWindow::new() {
            Ok(w) => w,
            Err(e) => {
                log::error!("creating editor window: {e}");
                return None;
            }
        };
        crate::chrome::install(&window);
        let ed = new_editor(app, doc, path);
        let physical = app.settings.borrow().use_physical_pixels;
        let tips = Tooltips::new(&window);
        let win = Rc::new(EditorWin {
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            app: app.clone(),
            window,
            ed: RefCell::new(ed),
            view: RefCell::new(View::default()),
            renderer: RefCell::new(snaptern_render::CanvasRenderer::new()),
            canvas_buffers: RefCell::default(),
            last_render: Cell::new(None),
            scheduled: Cell::new(false),
            space_down: Cell::new(false),
            pan_from: Cell::new(None),
            hover: Cell::new((0.0, 0.0)),
            hold_timer: Timer::default(),
            physical_units: Cell::new(physical),
            ocr: RefCell::new(ocr::Ocr::default()),
            toast_serial: Cell::new(0),
            was_editing: Cell::new(false),
            backdrop: backdrop::State::default(),
            export: export::State::default(),
            gallery: RefCell::new(gallery::Gallery::default()),
            parked: RefCell::new(HashMap::new()),
            doc_serial: Cell::new(0),
            live: RefCell::new(livetext::LiveText::default()),
            live_for: Cell::new(None),
            live_running: Cell::new(false),
            live_origin: Cell::new(Point::default()),
            live_image: RefCell::new(None),
            live_result: RefCell::new(None),
            text_drag: Cell::new(false),
            tips,
            close_pending: RefCell::new(None),
            created: chrono::Local::now(),
        });
        win.init_static();
        win.install_callbacks();
        win.install_export_callbacks();
        EDITORS.with(|e| e.borrow_mut().push(win.clone()));
        Some(win)
    }

    fn show(self: &Rc<Self>) {
        if let Err(e) = self.window.show() {
            log::error!("showing editor: {e}");
        }
        self.sync();
        self.window.invoke_focus_canvas();
    }

    fn find(id: u64) -> Option<Rc<EditorWin>> {
        EDITORS.with(|e| e.borrow().iter().find(|w| w.id == id).cloned())
    }

    fn init_static(&self) {
        let w = &self.window;
        let palette: Vec<slint::Color> = Color::PALETTE.iter().map(|c| sc(*c)).collect();
        w.set_palette(ModelRc::new(VecModel::from(palette)));
        let names: Vec<SharedString> = PALETTE_NAMES.iter().map(|n| (*n).into()).collect();
        w.set_palette_names(ModelRc::new(VecModel::from(names)));
        w.set_models_dir(user_models_dir().display().to_string().into());
        w.set_remove_bg_available(snaptern_ml::background_removal_available());
        crate::settings_window::track_appearance(&self.app, w);
    }

    fn install_callbacks(self: &Rc<Self>) {
        let w = &self.window;
        macro_rules! weak {
            ($this:ident, $body:expr) => {{
                let weak: Weak<EditorWin> = Rc::downgrade(self);
                move || {
                    if let Some($this) = weak.upgrade() {
                        $body
                    }
                }
            }};
        }
        let weak = || Rc::downgrade(self);

        w.on_tip_hover({
            let weak = weak();
            move |key, on, x, y, w, h| {
                if let Some(this) = weak.upgrade() {
                    this.tips
                        .hover(&key, on, EdRect { x, y, w, h }, || tip_content(&key));
                }
            }
        });
        w.on_tool_clicked({
            let weak = weak();
            move |i| {
                if let Some(this) = weak.upgrade() {
                    this.select_tool(Tool::from_index(i as usize));
                }
            }
        });
        w.on_action({
            let weak = weak();
            move |a| {
                if let Some(this) = weak.upgrade() {
                    this.action(&a);
                }
            }
        });
        w.on_canvas_pointer({
            let weak = weak();
            move |kind, button, x, y, shift, alt, cmd| {
                if let Some(this) = weak.upgrade() {
                    this.pointer(kind, button, x, y, Mods { shift, alt, cmd });
                }
            }
        });
        w.on_canvas_double({
            let weak = weak();
            move |x, y| {
                if let Some(this) = weak.upgrade() {
                    this.double_click(x, y);
                }
            }
        });
        w.on_canvas_scroll({
            let weak = weak();
            move |x, y, dx, dy, cmd, shift| {
                weak.upgrade()
                    .is_some_and(|this| this.scroll(x, y, dx, dy, cmd, shift))
            }
        });
        w.on_canvas_resized(weak!(this, this.schedule()));
        w.on_key({
            let weak = weak();
            move |text, cmd, shift, alt, repeat| {
                weak.upgrade()
                    .is_some_and(|this| this.key(&text, cmd, shift, alt, repeat))
            }
        });
        w.on_key_released({
            let weak = weak();
            move |text| weak.upgrade().is_some_and(|this| this.key_released(&text))
        });
        w.on_text_edited({
            let weak = weak();
            move |t| {
                if let Some(this) = weak.upgrade() {
                    this.ed.borrow_mut().update_text(&t);
                }
            }
        });
        w.on_style_edit({
            let weak = weak();
            move |k, v| {
                if let Some(this) = weak.upgrade() {
                    this.style_edit(&k, v);
                }
            }
        });
        w.on_hex_edit({
            let weak = weak();
            move |t| {
                if let Some(this) = weak.upgrade() {
                    match Color::from_hex(&t) {
                        Some(c) => this.set_color(c),
                        None => this.toast("Not a valid hex color"),
                    }
                }
            }
        });
        w.on_palette_pick({
            let weak = weak();
            move |i| {
                if let Some(this) = weak.upgrade()
                    && let Some(c) = Color::PALETTE.get(i as usize)
                {
                    this.set_color(*c);
                }
            }
        });
        w.on_backdrop_edit({
            let weak = weak();
            move |k, v| {
                if let Some(this) = weak.upgrade() {
                    this.backdrop_edit(&k, v);
                }
            }
        });
        self.backdrop_install();
        w.on_color_copy({
            let weak = weak();
            move |k| {
                if let Some(this) = weak.upgrade() {
                    this.color_copy(&k);
                }
            }
        });
        w.on_color_swap(weak!(this, {
            this.ed.borrow_mut().swap_contrast();
            this.schedule();
        }));
        w.on_ruler_units({
            let weak = weak();
            move |i| {
                if let Some(this) = weak.upgrade() {
                    this.physical_units.set(i == 1);
                    this.schedule();
                }
            }
        });
        w.on_ocr_copy({
            let weak = weak();
            move |t| {
                if let Some(this) = weak.upgrade() {
                    if t.trim().is_empty() {
                        this.toast("No text to copy");
                    } else {
                        this.copy_text(&t, "Text copied");
                    }
                }
            }
        });
        w.on_ocr_join_toggled({
            let weak = weak();
            move |b| {
                if let Some(this) = weak.upgrade() {
                    let text = {
                        let mut o = this.ocr.borrow_mut();
                        o.join_lines = b;
                        o.text()
                    };
                    this.window.set_ocr_text(text.into());
                    this.sync_ocr();
                }
            }
        });
        w.on_ocr_search({
            let weak = weak();
            move |q| {
                if let Some(this) = weak.upgrade() {
                    this.ocr.borrow_mut().set_query(&q);
                    this.show_ocr_match();
                }
            }
        });
        w.on_crop_edit({
            let weak = weak();
            move |k, v| {
                if let Some(this) = weak.upgrade() {
                    this.crop_edit(&k, v);
                }
            }
        });
        w.on_qr_copy({
            let weak = weak();
            move |i| {
                if let Some(this) = weak.upgrade() {
                    let text = this.ocr.borrow().qr.get(i as usize).map(|q| q.text.clone());
                    if let Some(t) = text {
                        this.copy_text(&t, "QR code copied");
                    }
                }
            }
        });
        w.on_qr_open({
            let weak = weak();
            move |i| {
                if let Some(this) = weak.upgrade() {
                    let text = this.ocr.borrow().qr.get(i as usize).map(|q| q.text.clone());
                    if let Some(t) = text {
                        open_external(&t);
                    }
                }
            }
        });
        w.on_ocr_redact({
            let weak = weak();
            move |blur| {
                if let Some(this) = weak.upgrade() {
                    let rects = this.ocr.borrow().sensitive_rects();
                    let n = this.ed.borrow_mut().redact_rects(&rects, blur);
                    this.close_ocr();
                    this.toast(&format!(
                        "{} {n} item{}",
                        if blur { "Blurred" } else { "Redacted" },
                        if n == 1 { "" } else { "s" }
                    ));
                }
            }
        });
        // Drop image files onto the window to combine them on the canvas.
        {
            use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
            let weak = weak();
            w.window().on_winit_window_event(move |_, ev| {
                let Some(this) = weak.upgrade() else {
                    return EventResult::Propagate;
                };
                match ev {
                    winit::event::WindowEvent::HoveredFile(_) => {
                        this.window.set_drop_hover(true);
                        EventResult::PreventDefault
                    }
                    winit::event::WindowEvent::HoveredFileCancelled => {
                        this.window.set_drop_hover(false);
                        EventResult::PreventDefault
                    }
                    winit::event::WindowEvent::DroppedFile(path) => {
                        this.window.set_drop_hover(false);
                        this.dropped_file(path);
                        EventResult::PreventDefault
                    }
                    winit::event::WindowEvent::PinchGesture { delta, .. } => {
                        this.pinch(*delta as f32);
                        EventResult::PreventDefault
                    }
                    _ => EventResult::Propagate,
                }
            });
        }
        w.on_save_prompt_answered({
            let weak = weak();
            move |choice| {
                if let Some(this) = weak.upgrade() {
                    this.save_prompt_answered(choice);
                }
            }
        });
        w.window().on_close_requested({
            let weak = weak();
            move || {
                let Some(this) = weak.upgrade() else {
                    return slint::CloseRequestResponse::HideWindow;
                };
                if this.has_unsaved_changes() {
                    this.request_close();
                    slint::CloseRequestResponse::KeepWindowShown
                } else {
                    this.on_close();
                    slint::CloseRequestResponse::HideWindow
                }
            }
        });
    }

    // ----- scheduling and syncing ---------------------------------------------------

    /// Coalesces changes: one sync (and at most one render) per event-loop turn.
    fn schedule(self: &Rc<Self>) {
        if self.scheduled.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        Timer::single_shot(Duration::from_millis(1), move || {
            if let Some(this) = weak.upgrade() {
                this.scheduled.set(false);
                this.sync();
            }
        });
    }

    fn sync(&self) {
        let w = &self.window;
        let (cw, ch) = (w.get_canvas_width(), w.get_canvas_height());
        {
            let ed = self.ed.borrow();
            let mut view = self.view.borrow_mut();
            if cw > 1.0 && ch > 1.0 {
                view.set_area(cw, ch);
            }
            view.set_pixel_scale(ed.doc.state.scale_factor);
            view.set_frame(ed.frame(), ed.doc.state.rotation);
            view.set_padding(self.backdrop_fit_padding());
        }
        self.render_canvas();
        self.sync_overlays();
        self.sync_inspector();
        self.sync_status();
        self.refresh_live_text();
    }

    fn render_canvas(&self) {
        let scale = self.window.window().scale_factor();
        let ed = self.ed.borrow();
        let view = self.view.borrow();
        let Some(plan) = view.render_plan(scale) else {
            return;
        };
        let key = RenderKey {
            generation: ed.generation,
            base_generation: ed.base_generation,
            editing: ed.editing,
            plan,
        };
        let last = self.last_render.get();
        if last == Some(key) {
            return;
        }
        let moved_only = last.is_some_and(|l| {
            let plan = view::RenderPlan {
                screen: plan.screen,
                ..l.plan
            };
            RenderKey { plan, ..l } == key
        });
        if moved_only {
            // Panning a fully visible image: same pixels in a new place.
            self.window.set_image_rect(er(plan.screen));
            self.last_render.set(Some(key));
            return;
        }
        let mut renderer = self.renderer.borrow_mut();
        if last.is_some_and(|l| l.base_generation != key.base_generation) {
            renderer.invalidate();
        }
        let frame = renderer.frame(&ed.doc, plan.viewport, None, ed.editing);
        let img = match plan.rotation {
            snaptern_core::Rotation::None => self.canvas_buffers.borrow_mut().image(frame),
            rotation => crate::imaging::to_slint(&view::rotate_buffer(frame, rotation)),
        };
        self.window.set_canvas_image(img);
        self.window.set_image_rect(er(plan.screen));
        self.last_render.set(Some(key));
    }

    fn sync_overlays(&self) {
        let w = &self.window;
        let ed = self.ed.borrow();
        let view = self.view.borrow();
        let frame = view.frame_on_screen();
        w.set_frame_rect(er(frame));

        // Backdrop preview around the frame.
        let cropping = ed.tool == Tool::Crop;
        self.backdrop_sync_preview(&view, frame, cropping);

        // Selection.
        let selected = ed
            .selected
            .filter(|_| ed.editing.is_none())
            .and_then(|id| ed.doc.get(id));
        w.set_has_selection(selected.is_some());
        // Only handles mark the selection; an outline would cover the drawing.
        w.set_selection_box(false);
        let mut handles = Vec::new();
        if let Some(a) = selected {
            w.set_selection_rect(er(view.rect_to_screen(a.bounds())));
            let gap = view.canvas_len(HANDLE_GAP);
            for (i, h) in handle_points(a, gap).iter().enumerate() {
                let s = view.screen_point(*h);
                let kind = match (&a.shape, i) {
                    (Shape::Arrow { .. }, 2) | (Shape::Magnifier { .. }, 1) => 1,
                    _ => 0,
                };
                handles.push(EdHandle {
                    x: s.x,
                    y: s.y,
                    kind,
                });
            }
        }
        w.set_handles(ModelRc::new(VecModel::from(handles)));

        // Grid and smart guides.
        w.set_show_grid(ed.grid);
        let canvas = ed.doc.canvas_rect();
        let mut grid = String::new();
        if ed.grid && !cropping {
            let spacing = snaptern_core::snap::grid_spacing(canvas);
            for x in snaptern_core::snap::grid_lines(canvas.x, canvas.width, spacing) {
                push_segment(
                    &mut grid,
                    &view,
                    Point::new(x, canvas.y),
                    Point::new(x, canvas.bottom()),
                );
            }
            for y in snaptern_core::snap::grid_lines(canvas.y, canvas.height, spacing) {
                push_segment(
                    &mut grid,
                    &view,
                    Point::new(canvas.x, y),
                    Point::new(canvas.right(), y),
                );
            }
        }
        w.set_grid_path(grid.into());
        let mut guides = String::new();
        for g in &ed.guides {
            let (a, b) = match g.axis {
                Axis::Vertical => (Point::new(g.at, g.from), Point::new(g.at, g.to)),
                Axis::Horizontal => (Point::new(g.from, g.at), Point::new(g.to, g.at)),
            };
            push_segment(&mut guides, &view, a, b);
        }
        w.set_guide_path(guides.into());

        // Crop.
        let crop = ed.crop_draft.filter(|_| cropping);
        w.set_crop_active(crop.is_some());
        if let Some(c) = crop {
            let (k, unit) = self.units(ed.doc.state.scale_factor);
            w.set_crop_rect(er(view.rect_to_screen(c)));
            w.set_crop_size(
                format!(
                    "{} × {} {unit}",
                    (c.width * k).round() as i64,
                    (c.height * k).round() as i64
                )
                .into(),
            );
        }

        // Color picker area and OCR matches.
        w.set_has_color_area(ed.color.area.is_some() && ed.tool == Tool::ColorPicker);
        if let Some(a) = ed.color.area {
            w.set_color_area(er(view.rect_to_screen(a)));
        }
        let highlights: Vec<EdRect> = self
            .ocr
            .borrow()
            .matches()
            .into_iter()
            .map(|r| er(view.rect_to_screen(r)))
            .collect();
        w.set_highlights(ModelRc::new(VecModel::from(highlights)));

        // Live Text selection (image pixels → canvas → screen).
        let off = self.live_origin.get();
        let live = self.live.borrow();
        let spans: Vec<EdRect> = live
            .selection_rects()
            .into_iter()
            .map(|r| er(view.rect_to_screen(r.translate(off.x, off.y))))
            .collect();
        w.set_has_text_selection(!spans.is_empty());
        w.set_text_selection(ModelRc::new(VecModel::from(spans)));
        drop(live);

        // Inline text editor.
        let editing = ed.editing.and_then(|id| ed.doc.get(id));
        if let Some(Shape::Text {
            origin,
            font_size,
            bold,
            background,
            ..
        }) = editing.map(|a| &a.shape)
        {
            let s = view.screen_point(*origin);
            let style = &editing.unwrap().style;
            w.set_text_edit(EdTextEdit {
                active: true,
                x: s.x,
                y: s.y,
                font_size: (font_size * view.zoom).max(6.0),
                color: sc(style.stroke),
                bold: *bold,
                has_bg: background.is_some(),
                bg: background.map(sc).unwrap_or_default(),
            });
        } else {
            w.set_text_edit(EdTextEdit::default());
        }
        let editing_now = editing.is_some();
        if self.was_editing.replace(editing_now) && !editing_now {
            w.invoke_focus_canvas();
        }

        w.set_cursor_kind(self.cursor_kind(&ed, &view));
    }

    fn cursor_kind(&self, ed: &Editor, view: &View) -> i32 {
        if self.pan_from.get().is_some() {
            return 5;
        }
        if self.space_down.get() {
            return 4;
        }
        let (x, y) = self.hover.get();
        let p = view.canvas_point(x, y);
        let tol = view.canvas_len(7.0);
        let gap = view.canvas_len(HANDLE_GAP);
        let on_handle = ed
            .selected
            .and_then(|id| ed.doc.get(id))
            .is_some_and(|a| handle_points(a, gap).iter().any(|h| h.distance(p) <= tol));
        if on_handle {
            return 6;
        }
        match ed.tool {
            Tool::Select => {
                if self.text_drag.get() {
                    3
                } else if ed.doc.hit_test(p, tol).is_some() {
                    2
                } else if self.live_text_at(ed, p, tol).is_some() {
                    3
                } else {
                    0
                }
            }
            Tool::Text => 3,
            _ if ed.grab_at(p, tol).is_some() => 2,
            Tool::Crop => {
                let on_crop_handle = ed.crop_draft.is_some_and(|r| {
                    model::crop_handles(r)
                        .iter()
                        .any(|h| h.distance(p) <= tol * 1.5)
                });
                if on_crop_handle {
                    6
                } else if ed.crop_draft.is_some_and(|r| r.contains(p)) {
                    2
                } else {
                    1
                }
            }
            _ => 1,
        }
    }

    fn sync_inspector(&self) {
        let w = &self.window;
        let ed = self.ed.borrow();
        let target = ed.style_target();
        let caps = Capabilities::of(target);
        let st = ed.current_style();
        let txt = ed.current_text();
        let amount = ed.current_amount();
        let (amin, amax, atext) = match target {
            Tool::Blur => (2.0, 40.0, format!("{amount:.0} px")),
            Tool::Pixelate => (4.0, 48.0, format!("{amount:.0} px")),
            Tool::Spotlight => (0.1, 0.9, format!("{:.0}%", amount * 100.0)),
            Tool::Magnifier => (1.5, 6.0, format!("{amount:.1}×")),
            _ => (0.0, 1.0, String::new()),
        };
        let shown_color = if target == Tool::Counter {
            st.fill.unwrap_or(st.stroke)
        } else {
            st.stroke
        };
        w.set_style(EdStyle {
            target: if caps.any() {
                target.name().into()
            } else {
                SharedString::new()
            },
            show_color: caps.color,
            show_width: caps.width,
            show_fill: caps.fill,
            show_line_style: caps.line_style,
            show_hand_drawn: caps.hand_drawn,
            show_shadow: caps.shadow,
            show_text: caps.text,
            width_label: if target == Tool::Counter {
                "Size"
            } else {
                "Width"
            }
            .into(),
            width_preview: target != Tool::Counter,
            amount_label: caps.amount.unwrap_or("").into(),
            amount,
            amount_min: amin,
            amount_max: amax,
            amount_text: atext.into(),
            color: sc(shown_color),
            color_index: Color::PALETTE
                .iter()
                .position(|c| *c == shown_color.with_alpha(255))
                .map(|i| i as i32)
                .unwrap_or(-1),
            hex: shown_color.to_hex().into(),
            width: st.width,
            fill: st.fill.is_some(),
            opacity: st.opacity,
            line_style: match st.line_style {
                snaptern_core::LineStyle::Solid => 0,
                snaptern_core::LineStyle::Dashed => 1,
                snaptern_core::LineStyle::Dotted => 2,
            },
            hand_drawn: st.hand_drawn,
            shadow: st.shadow,
            font_size: txt.font_size,
            bold: txt.bold,
            text_bg: txt.background.is_some(),
            align: match txt.align {
                snaptern_core::TextAlign::Left => 0,
                snaptern_core::TextAlign::Center => 1,
                snaptern_core::TextAlign::Right => 2,
            },
        });

        // Crop.
        let (k, unit) = self.units(ed.doc.state.scale_factor);
        let draft = ed.crop_draft.filter(|_| ed.tool == Tool::Crop);
        w.set_crop(EdCrop {
            active: draft.is_some(),
            aspect: match ed.crop_aspect {
                None => 0,
                Some(a) if (a - 1.0).abs() < 0.001 => 2,
                Some(a) if (a - 16.0 / 9.0).abs() < 0.001 => 3,
                Some(a) if (a - 4.0 / 3.0).abs() < 0.001 => 4,
                Some(_) => 1,
            },
            width: draft
                .map(|r| format!("{}", (r.width * k).round()))
                .unwrap_or_default()
                .into(),
            height: draft
                .map(|r| format!("{}", (r.height * k).round()))
                .unwrap_or_default()
                .into(),
            unit: unit.into(),
        });

        self.backdrop_sync_panel();

        // Color tools.
        let probe = &ed.color;
        w.set_show_color(ed.tool == Tool::ColorPicker);
        let mut info = EdColorInfo {
            hint: format!(
                "Click the image to pick a color, {}-click to pick the background, or drag over an area for its average and text colors.",
                tips::key("shift")
            )
            .into(),
            ..EdColorInfo::default()
        };
        if let Some(c) = probe.picked {
            info.has_pick = true;
            info.color = sc(c);
            info.hex = c.to_hex().into();
            info.rgb = c.to_rgb_string().into();
            info.hsl = c.to_hsl_string().into();
            info.oklch = c.to_oklch_string().into();
        }
        if let (Some(avg), Some(dark)) = (probe.average, probe.darkest) {
            info.has_area = true;
            info.average = sc(avg);
            info.average_hex = avg.to_hex().into();
            info.darkest = sc(dark);
            info.darkest_hex = dark.to_hex().into();
        }
        if let (Some(fg), Some(bg)) = (probe.fg, probe.bg) {
            let ratio = fg.contrast_ratio(bg);
            let lc = fg.apca_contrast(bg);
            info.has_contrast = true;
            info.fg = sc(fg);
            info.bg = sc(bg);
            info.fg_hex = fg.to_hex().into();
            info.bg_hex = bg.to_hex().into();
            info.ratio = format!("{ratio:.2}:1").into();
            info.aa = ratio >= 4.5;
            info.aaa = ratio >= 7.0;
            info.aa_large = ratio >= 3.0;
            info.apca = format!("Lc {lc:.1}").into();
            info.apca_level = apca_level(lc.abs()).into();
        }
        w.set_color_info(info);

        // Ruler readout.
        let scale = ed.doc.state.scale_factor;
        let retina = (scale - 1.0).abs() > 0.01;
        let physical = self.physical_units.get() || !retina;
        let ruler = ed.current_ruler().map(|(a, b)| {
            let k = if physical { 1.0 } else { 1.0 / scale.max(0.01) };
            let unit = if physical { "px" } else { "pt" };
            let len = a.distance(b) * k;
            let (dx, dy) = ((b.x - a.x).abs() * k, (b.y - a.y).abs() * k);
            let angle = (b.y - a.y).atan2(b.x - a.x).to_degrees();
            EdRuler {
                has: true,
                length: format!("{len:.0} {unit}").into(),
                detail: format!("Δx {dx:.0} · Δy {dy:.0} · {angle:.0}°").into(),
                retina,
                physical,
            }
        });
        let show_ruler = ed.tool == Tool::Ruler || ed.style_target() == Tool::Ruler;
        w.set_ruler(ruler.filter(|_| show_ruler).unwrap_or_default());
    }

    fn sync_status(&self) {
        let w = &self.window;
        let ed = self.ed.borrow();
        let view = self.view.borrow();
        w.set_zoom_text(format!("{:.0}%", view.percent()).into());
        let r = ed.doc.visible_rect();
        let (pw, ph) = (r.width.round(), r.height.round());
        let scale = ed.doc.state.scale_factor;
        let size = if (scale - 1.0).abs() > 0.01 {
            // "@2x", "@1.5x", "@1.25x": at most two decimals.
            let factor = format!("{scale:.2}");
            let factor = factor.trim_end_matches('0').trim_end_matches('.');
            format!(
                "{pw} × {ph} px  ·  {} × {} pt @{factor}x",
                (pw / scale).round(),
                (ph / scale).round()
            )
        } else {
            format!("{pw} × {ph} px")
        };
        // With a backdrop the saved image is the whole canvas.
        let bd = &ed.doc.state.backdrop;
        let size = if bd.enabled {
            let c = bd.layout(pw.max(1.0) as u32, ph.max(1.0) as u32).canvas;
            format!("{size}  ·  saves {} × {} px", c.width, c.height)
        } else {
            size
        };
        w.set_size_text(size.into());
        let hint = if ed.editing.is_some() {
            format!(
                "Type your text · {} or click outside to finish",
                tips::shortcut("cmd+return")
            )
        } else if self.space_down.get() {
            "Drag to pan".to_string()
        } else if let Some(a) = ed.selected.and_then(|id| ed.doc.get(id)) {
            let name = match a.shape {
                Shape::Image { .. } => "Image",
                _ => Tool::for_shape(&a.shape).name(),
            };
            format!(
                "{name} selected · {} delete · {} duplicate · {} {} arrange",
                tips::key("backspace"),
                tips::shortcut("cmd+d"),
                tips::shortcut("cmd+["),
                tips::shortcut("cmd+]"),
            )
        } else if ed.tool == Tool::Select && self.live.borrow().has_selection() {
            format!(
                "Text selected · {} copy · double-click a line to edit it",
                tips::shortcut("cmd+c")
            )
        } else if ed.tool == Tool::Select && !self.live.borrow().is_empty() {
            "Drag across text to select it · double-click a line to edit it".to_string()
        } else {
            ed.tool.hint()
        };
        w.set_hint_text(hint.into());
        w.set_tool(ed.tool.index() as i32);
        w.set_can_undo(ed.can_undo());
        w.set_can_redo(ed.can_redo());
        w.set_modified(ed.is_modified());
        w.set_has_file(ed.path.is_some());
        let title = ed
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.capture_name());
        w.set_doc_title(title.into());
        let gallery = self.gallery.borrow();
        let width = w
            .window()
            .size()
            .to_logical(w.window().scale_factor())
            .width;
        w.set_toolbar_level(toolbar_level(
            width - WINDOW_CONTROLS_WIDTH,
            gallery.len() > 1,
        ));
        w.set_viewer_active(gallery.len() > 1);
        w.set_viewer_position(gallery.position_text().into());
    }

    fn sync_ocr(&self) {
        let w = &self.window;
        let o = self.ocr.borrow();
        w.set_ocr_visible(o.visible);
        w.set_ocr_phase(o.phase.index());
        w.set_ocr_message(o.message.clone().into());
        w.set_ocr_join(o.join_lines);
        w.set_ocr_summary(o.summary().into());
        w.set_ocr_sensitive(o.sensitive.len() as i32);
        w.set_ocr_matches(o.match_text().into());
        w.set_ocr_match_count(o.matches().len() as i32);
        w.set_ocr_has_text(o.has_text());
        let qr: Vec<EdQr> =
            o.qr.iter()
                .map(|q| EdQr {
                    text: q.text.clone().into(),
                    is_url: q.text.starts_with("http://") || q.text.starts_with("https://"),
                })
                .collect();
        w.set_ocr_qr(ModelRc::new(VecModel::from(qr)));
    }

    /// Factor from canvas pixels to the measuring unit the user chose, and its name:
    /// points for a Retina capture unless "Physical (px)" is selected.
    fn units(&self, scale: f32) -> (f32, &'static str) {
        let retina = (scale - 1.0).abs() > 0.01;
        if retina && !self.physical_units.get() {
            (1.0 / scale.max(0.01), "pt")
        } else {
            (1.0, "px")
        }
    }

    /// Title of a capture that was never saved: "Screenshot 2026-11-28 at 14.32.05".
    fn capture_name(&self) -> String {
        self.created
            .format("Screenshot %Y-%m-%d at %H.%M.%S")
            .to_string()
    }

    // ----- feedback -----------------------------------------------------------------

    fn toast(&self, text: &str) {
        let serial = self.toast_serial.get() + 1;
        self.toast_serial.set(serial);
        self.window.set_toast_text(text.into());
        self.window.set_toast_shown(true);
        let id = self.id;
        Timer::single_shot(Duration::from_millis(1800), move || {
            if let Some(this) = EditorWin::find(id)
                && this.toast_serial.get() == serial
            {
                this.window.set_toast_shown(false);
            }
        });
    }

    fn copy_text(&self, text: &str, done: &str) {
        match crate::clipboard::copy_text(text) {
            Ok(()) => self.toast(done),
            Err(e) => self.toast(&format!("Couldn't copy: {e}")),
        }
    }

    // ----- input --------------------------------------------------------------------

    fn select_tool(self: &Rc<Self>, tool: Tool) {
        self.tips.hide();
        if tool != Tool::Select {
            self.live.borrow_mut().clear_selection();
        }
        self.ed.borrow_mut().set_tool(tool);
        self.schedule();
    }

    fn pointer(self: &Rc<Self>, kind: i32, button: i32, x: f32, y: f32, mods: Mods) {
        self.hover.set((x, y));
        // The OCR sheet is modal; background work replaces the image when it finishes.
        if self.ocr.borrow().visible || self.window.get_busy() {
            return;
        }
        match kind {
            // Down
            0 => {
                if button == 2 || (button == 0 && self.space_down.get()) {
                    self.pan_from.set(Some((x, y)));
                    self.schedule();
                    return;
                }
                if button == 1 {
                    // Right click selects what's under the pointer for the context menu.
                    let (p, tol) = self.to_canvas(x, y);
                    let has = self.ed.borrow_mut().select_at(p, tol);
                    self.window.set_has_selection(has);
                    self.schedule();
                    return;
                }
                if button != 0 {
                    return;
                }
                let (p, tol) = self.to_canvas(x, y);
                if self.text_pointer_down(p, tol) {
                    self.schedule();
                    return;
                }
                let gap = self.view.borrow().canvas_len(HANDLE_GAP);
                let snap = self.view.borrow().canvas_len(SNAP_DISTANCE);
                let outcome = {
                    let mut ed = self.ed.borrow_mut();
                    ed.handle_gap = gap;
                    ed.snap_tol = snap;
                    ed.pointer_down(p, tol, mods)
                };
                self.handle_outcome(outcome);
                if self.ed.borrow().is_freehand_drag() {
                    self.start_hold_timer();
                }
                self.schedule();
            }
            // Up / cancel
            1 | 3 => {
                if self.pan_from.take().is_some() || self.text_drag.replace(false) {
                    self.schedule();
                    return;
                }
                if !self.ed.borrow().is_dragging() {
                    return;
                }
                self.hold_timer.stop();
                let (p, _) = self.to_canvas(x, y);
                let outcome = self.ed.borrow_mut().pointer_up(p, mods);
                self.handle_outcome(outcome);
                self.schedule();
            }
            // Move (hover or drag)
            _ => {
                if let Some((px, py)) = self.pan_from.get() {
                    self.view.borrow_mut().pan(x - px, y - py);
                    self.pan_from.set(Some((x, y)));
                    self.schedule();
                    return;
                }
                if self.text_drag.get() {
                    let (p, _) = self.to_canvas(x, y);
                    let off = self.live_origin.get();
                    let mut live = self.live.borrow_mut();
                    let changed = live
                        .nearest(Point::new(p.x - off.x, p.y - off.y))
                        .is_some_and(|pos| live.extend(pos));
                    drop(live);
                    if changed {
                        self.schedule();
                    }
                    return;
                }
                if self.ed.borrow().is_dragging() {
                    let (p, _) = self.to_canvas(x, y);
                    self.ed.borrow_mut().pointer_move(p, mods);
                    self.schedule();
                } else {
                    let kind = self.cursor_kind(&self.ed.borrow(), &self.view.borrow());
                    self.window.set_cursor_kind(kind);
                }
            }
        }
    }

    fn to_canvas(&self, x: f32, y: f32) -> (snaptern_core::Point, f32) {
        let view = self.view.borrow();
        (view.canvas_point(x, y), view.canvas_len(7.0))
    }

    fn start_hold_timer(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.hold_timer
            .start(TimerMode::Repeated, Duration::from_millis(80), move || {
                let Some(this) = weak.upgrade() else { return };
                let (changed, active) = {
                    let mut ed = this.ed.borrow_mut();
                    (ed.check_hold(Instant::now()), ed.is_freehand_drag())
                };
                if changed {
                    this.schedule();
                }
                if !active {
                    this.hold_timer.stop();
                }
            });
    }

    fn handle_outcome(&self, outcome: Outcome) {
        match outcome {
            Outcome::EditText(_) => self.begin_text_ui(),
            Outcome::ColorPicked => {
                let hex = self.ed.borrow().color.picked.map(|c| c.to_hex());
                if let Some(hex) = hex
                    && self.ed.borrow().color.area.is_none()
                {
                    // Like Shottr: a click copies the HEX value right away.
                    self.copy_text(&hex, &format!("Copied {hex}"));
                }
            }
            Outcome::None => {}
        }
    }

    fn begin_text_ui(&self) {
        let text = self
            .ed
            .borrow()
            .editing_text()
            .map(|(_, t)| t)
            .unwrap_or_default();
        self.window.set_edit_text(text.into());
        self.was_editing.set(true);
        self.sync_overlays();
        self.window.invoke_focus_text();
    }

    fn double_click(self: &Rc<Self>, x: f32, y: f32) {
        if self.ocr.borrow().visible
            || self.window.get_busy()
            || self.ed.borrow().tool == Tool::Crop
        {
            return;
        }
        let (p, tol) = self.to_canvas(x, y);
        let line = {
            let ed = self.ed.borrow();
            (ed.tool == Tool::Select)
                .then(|| self.live_text_at(&ed, p, tol))
                .flatten()
        };
        if let Some(line) = line {
            self.edit_live_line(line);
            return;
        }
        let outcome = self.ed.borrow_mut().double_click(p, tol);
        self.handle_outcome(outcome);
        self.schedule();
    }

    // ----- Live Text ----------------------------------------------------------------

    /// Recognized line under canvas point `p`, unless an annotation covers it.
    fn live_text_at(&self, ed: &Editor, p: Point, tol: f32) -> Option<usize> {
        let live = self.live.borrow();
        if live.is_empty() || ed.editing.is_some() || ed.doc.hit_test(p, tol).is_some() {
            return None;
        }
        let off = self.live_origin.get();
        live.line_at(Point::new(p.x - off.x, p.y - off.y), tol * 0.5)
    }

    /// Starts a text selection when the Select tool presses on recognized text.
    /// Any other press clears the text selection. Returns true when it handled the press.
    fn text_pointer_down(&self, p: Point, tol: f32) -> bool {
        let pos = {
            let ed = self.ed.borrow();
            let gap = self.view.borrow().canvas_len(HANDLE_GAP);
            let on_handle = ed
                .selected
                .and_then(|id| ed.doc.get(id))
                .is_some_and(|a| handle_points(a, gap).iter().any(|h| h.distance(p) <= tol));
            if ed.tool != Tool::Select || on_handle || self.live_text_at(&ed, p, tol).is_none() {
                None
            } else {
                let off = self.live_origin.get();
                self.live
                    .borrow()
                    .nearest(Point::new(p.x - off.x, p.y - off.y))
            }
        };
        let Some(pos) = pos else {
            self.live.borrow_mut().clear_selection();
            return false;
        };
        {
            let mut ed = self.ed.borrow_mut();
            ed.finish_interaction();
            ed.selected = None;
        }
        self.live.borrow_mut().begin(pos);
        self.text_drag.set(true);
        true
    }

    fn copy_live_text(&self) -> bool {
        let text = self.live.borrow().selected_text();
        if text.is_empty() {
            return false;
        }
        self.copy_text(&text, "Text copied");
        true
    }

    /// Double-click on recognized text: replace the line with an editable text annotation.
    fn edit_live_line(self: &Rc<Self>, line: usize) {
        let Some(l) = self.live.borrow().lines.get(line).cloned() else {
            return;
        };
        let id = {
            let mut ed = self.ed.borrow_mut();
            let source = self
                .live_image
                .borrow()
                .clone()
                .unwrap_or_else(|| ed.doc.base.clone());
            let (fg, bg) = livetext::sample_text_colors(&source, l.bbox)
                .unwrap_or((Color::BLACK, Color::WHITE));
            let off = self.live_origin.get();
            ed.replace_text_line(l.bbox.translate(off.x, off.y), &l.text, fg, bg)
        };
        self.live.borrow_mut().clear_selection();
        self.text_drag.set(false);
        if id.is_some() {
            self.begin_text_ui();
            // Typing replaces the recognized line; arrow keys keep parts of it.
            self.window.invoke_select_all_text();
        }
        self.schedule();
    }

    /// Runs text recognition in the background once per shown image (and again only
    /// when its pixels change). Missing models silently disable Live Text.
    /// The (doc_serial, text source key) live text and OCR results belong to.
    fn text_key(&self) -> (u64, u64) {
        (self.doc_serial.get(), self.ed.borrow().text_source_key())
    }

    fn refresh_live_text(&self) {
        if self.live_running.get() {
            return;
        }
        let key = self.text_key();
        if self.live_for.get() == Some(key) {
            return;
        }
        self.live_for.set(Some(key));
        *self.live.borrow_mut() = livetext::LiveText::default();
        *self.live_result.borrow_mut() = None;
        *self.live_image.borrow_mut() = None;
        self.text_drag.set(false);
        if !snaptern_ml::ocr_available() {
            return;
        }
        self.live_running.set(true);
        let (base, origin) = self.ed.borrow().text_source();
        self.live_origin.set(origin);
        *self.live_image.borrow_mut() = Some(base.clone());
        let id = self.id;
        let spawned = std::thread::Builder::new()
            .name("snaptern-livetext".into())
            .spawn(move || {
                log::info!("live text: recognizing {}x{}", base.width(), base.height());
                let result = ocr::run(&base);
                log::info!("live text: done");
                drop(base);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(this) = EditorWin::find(id) {
                        this.finish_live_text(key, result);
                    }
                });
            });
        if spawned.is_err() {
            self.live_running.set(false);
        }
    }

    fn finish_live_text(self: &Rc<Self>, key: (u64, u64), result: ocr::OcrResult) {
        self.live_running.set(false);
        let current = self.text_key();
        if key != current || self.live_for.get() != Some(key) {
            // The image changed meanwhile: recognize the new one.
            self.schedule();
            return;
        }
        self.set_live_result(result.recognized());
        self.schedule();
    }

    fn set_live_result(&self, recognized: Option<ocr::Recognized>) {
        *self.live.borrow_mut() = recognized
            .as_ref()
            .map(|r| livetext::LiveText::new(&r.lines))
            .unwrap_or_default();
        *self.live_result.borrow_mut() = recognized;
    }

    fn scroll(self: &Rc<Self>, x: f32, y: f32, dx: f32, dy: f32, cmd: bool, shift: bool) -> bool {
        {
            let mut view = self.view.borrow_mut();
            if cmd {
                let factor = (dy * 0.003).exp().clamp(0.5, 2.0);
                let z = view.zoom * factor;
                view.zoom_at(z, x, y);
            } else if shift && dx == 0.0 {
                view.pan(dy, 0.0);
            } else {
                view.pan(dx, dy);
            }
        }
        self.schedule();
        true
    }

    /// Trackpad pinch: zoom around the pointer.
    fn pinch(self: &Rc<Self>, delta: f32) {
        let (x, y) = self.hover.get();
        {
            let mut view = self.view.borrow_mut();
            let z = view.zoom * (1.0 + delta).clamp(0.5, 2.0);
            view.zoom_at(z, x, y);
        }
        self.schedule();
    }

    fn key(self: &Rc<Self>, text: &str, cmd: bool, shift: bool, alt: bool, _repeat: bool) -> bool {
        use slint::platform::Key;
        let is = |k: Key| text == SharedString::from(k).as_str();
        let editing = self.ed.borrow().editing.is_some();
        if editing {
            if is(Key::Escape) || (cmd && (is(Key::Return) || text == "\n")) {
                self.ed.borrow_mut().commit_text();
                self.schedule();
                return true;
            }
            return false;
        }
        if self.ocr.borrow().visible {
            if is(Key::Escape) {
                self.close_ocr();
                return true;
            }
            if is(Key::Return) && self.ocr.borrow().matches().len() > 1 {
                self.action(if shift { "ocr-prev" } else { "ocr-next" });
                return true;
            }
            return false;
        }
        if self.window.get_busy() {
            // Keep the image still until background work finishes; closing still works.
            if cmd && text.eq_ignore_ascii_case("w") {
                let _ = self.window.hide();
                self.on_close();
                return true;
            }
            return false;
        }
        let lower = text.to_lowercase();
        let ch = lower.chars().next().unwrap_or('\0');
        let nudge = if shift { 10.0 } else { 1.0 };
        let handled = if cmd {
            match ch {
                'z' if shift => self.action("redo"),
                'z' => self.action("undo"),
                'y' => self.action("redo"),
                'c' => self.copy_live_text() || self.copy_or_copy_selection(),
                'a' => self.select_all_text(),
                'v' => self.paste(),
                'd' => self.ed.borrow_mut().duplicate_selected(),
                's' if shift => self.action("save-project"),
                's' => self.action("save"),
                'e' if shift => self.action("export"),
                '[' | '{' => self.ed.borrow_mut().reorder(false),
                ']' | '}' => self.ed.borrow_mut().reorder(true),
                '=' | '+' => self.action("zoom-in"),
                '-' | '_' => self.action("zoom-out"),
                '0' => self.action("zoom-actual"),
                '\'' => self.action("toggle-grid"),
                '9' => self.action("zoom-fit"),
                'i' | 'ˆ' if alt => self.action("toggle-inspector"),
                't' if shift => self.action("ocr"),
                'p' if shift => self.action("pin"),
                'r' if shift => self.action("rotate-ccw"),
                'r' => self.action("rotate-cw"),
                'w' => {
                    self.request_close();
                    true
                }
                'q' => {
                    self.app.quit();
                    true
                }
                _ => false,
            }
        } else if is(Key::Delete) || is(Key::Backspace) {
            self.ed.borrow_mut().delete_selected()
        } else if is(Key::LeftArrow) || is(Key::RightArrow) {
            let dx = if is(Key::LeftArrow) { -nudge } else { nudge };
            let nudged = self.ed.borrow_mut().nudge(dx, 0.0);
            nudged || self.navigate(if dx < 0.0 { -1 } else { 1 })
        } else if is(Key::UpArrow) {
            self.ed.borrow_mut().nudge(0.0, -nudge)
        } else if is(Key::DownArrow) {
            self.ed.borrow_mut().nudge(0.0, nudge)
        } else if is(Key::Return) || text == "\n" {
            let tool = self.ed.borrow().tool;
            if tool == Tool::Crop {
                self.action("crop-apply")
            } else {
                let sel = self.ed.borrow().selected;
                let started = sel.is_some_and(|id| self.ed.borrow_mut().start_text_edit(id));
                if started {
                    self.begin_text_ui();
                }
                started
            }
        } else if is(Key::Escape) {
            self.live.borrow_mut().clear_selection();
            self.ed.borrow_mut().escape();
            true
        } else if text == " " {
            if !self.space_down.replace(true) {
                self.schedule();
            }
            true
        } else if let Some(tool) = Tool::from_shortcut(ch).filter(|_| !alt && text.len() == 1) {
            self.select_tool(tool);
            true
        } else {
            false
        };
        if handled {
            self.schedule();
        }
        handled
    }

    fn key_released(self: &Rc<Self>, text: &str) -> bool {
        if text == " " && self.space_down.replace(false) {
            self.schedule();
            return true;
        }
        false
    }

    /// ⌘A with the Select tool selects all recognized text.
    fn select_all_text(&self) -> bool {
        if self.ed.borrow().tool != Tool::Select || self.live.borrow().is_empty() {
            return false;
        }
        self.ed.borrow_mut().selected = None;
        self.live.borrow_mut().select_all();
        true
    }

    fn copy_or_copy_selection(self: &Rc<Self>) -> bool {
        let selected = {
            let ed = self.ed.borrow();
            ed.selected.and_then(|id| ed.doc.get(id)).cloned()
        };
        match selected {
            Some(annotation) => {
                ANNOTATION_CLIPBOARD.with(|c| {
                    *c.borrow_mut() = Some(CopiedAnnotation {
                        annotation,
                        pastes: 0,
                    })
                });
                // Replace whatever image the system clipboard held, so ⌘V here pastes
                // the annotation until something else is copied in another app.
                if let Err(e) = crate::clipboard::copy_text(ANNOTATION_MARKER) {
                    log::debug!("clipboard marker: {e}");
                }
                self.toast("Annotation copied");
                true
            }
            None => self.action("copy"),
        }
    }

    /// ⌘V: an image copied anywhere wins over an annotation copied earlier in Snaptern
    /// (which is then forgotten); otherwise the annotation is pasted again.
    fn paste(self: &Rc<Self>) -> bool {
        if let Some(img) = crate::clipboard::paste_image() {
            ANNOTATION_CLIPBOARD.with(|c| c.borrow_mut().take());
            self.ed.borrow_mut().insert_image(img);
            self.view.borrow_mut().manual = false;
            return true;
        }
        let copied = ANNOTATION_CLIPBOARD.with(|c| {
            c.borrow_mut().as_mut().map(|copied| {
                copied.pastes += 1;
                (copied.annotation.clone(), copied.pastes)
            })
        });
        match copied {
            Some((a, nth)) => {
                self.ed.borrow_mut().paste_annotation(&a, nth);
                true
            }
            None => {
                self.toast("No image on the clipboard");
                false
            }
        }
    }

    // ----- inspector edits ----------------------------------------------------------

    fn style_edit(self: &Rc<Self>, key: &str, v: f32) {
        {
            let mut ed = self.ed.borrow_mut();
            let on = v > 0.5;
            match key {
                "width" => ed.edit_width(v.round().max(1.0)),
                "opacity" => ed.edit_style("opacity", |s| s.opacity = v.clamp(0.05, 1.0)),
                "fill" => ed.edit_style("fill", |s| {
                    s.fill = on.then(|| s.stroke.with_alpha(96));
                }),
                "line-style" => ed.set_line_style(v as i32),
                "hand-drawn" => ed.edit_style("hand-drawn", |s| s.hand_drawn = on),
                "shadow" => ed.edit_style("shadow", |s| s.shadow = on),
                "amount" => ed.edit_amount(v),
                "font-size" => ed.edit_text_props("font-size", |t| t.font_size = v.round()),
                "bold" => ed.edit_text_props("bold", |t| t.bold = on),
                "align" => ed.edit_text_props("align", |t| {
                    t.align = match v as i32 {
                        1 => snaptern_core::TextAlign::Center,
                        2 => snaptern_core::TextAlign::Right,
                        _ => snaptern_core::TextAlign::Left,
                    }
                }),
                "text-bg" => {
                    let stroke = ed.current_style().stroke;
                    let bg = if stroke.relative_luminance() > 0.5 {
                        Color::rgba(0, 0, 0, 200)
                    } else {
                        Color::WHITE
                    };
                    ed.edit_text_props("text-bg", |t| t.background = on.then_some(bg));
                }
                _ => {}
            }
        }
        self.schedule();
    }

    fn set_color(self: &Rc<Self>, c: Color) {
        self.ed.borrow_mut().edit_style("color", |s| {
            s.stroke = c.with_alpha(s.stroke.a.max(1));
            if let Some(f) = s.fill {
                s.fill = Some(c.with_alpha(f.a));
            }
        });
        self.schedule();
    }

    /// Crop inspector: aspect choice (index into [`CROP_ASPECTS`]) or a typed width/height
    /// in the measuring unit shown.
    fn crop_edit(self: &Rc<Self>, key: &str, v: f32) {
        {
            let mut ed = self.ed.borrow_mut();
            let (k, _) = self.units(ed.doc.state.scale_factor);
            match key {
                "aspect" => {
                    let aspect = CROP_ASPECTS
                        .get(v as usize)
                        .copied()
                        .flatten()
                        .map(|a| if a == 0.0 { ed.original_aspect() } else { a });
                    ed.set_crop_aspect(aspect);
                }
                "width" if v > 0.0 => ed.set_crop_size(Some(v / k), None),
                "height" if v > 0.0 => ed.set_crop_size(None, Some(v / k)),
                _ => {}
            }
        }
        self.schedule();
    }

    fn color_copy(&self, key: &str) {
        let probe = self.ed.borrow().color.clone();
        let value = match key {
            "hex" => probe.picked.map(|c| c.to_hex()),
            "rgb" => probe.picked.map(|c| c.to_rgb_string()),
            "hsl" => probe.picked.map(|c| c.to_hsl_string()),
            "oklch" => probe.picked.map(|c| c.to_oklch_string()),
            "average" => probe.average.map(|c| c.to_hex()),
            "darkest" => probe.darkest.map(|c| c.to_hex()),
            _ => None,
        };
        if let Some(v) = value {
            self.copy_text(&v, &format!("Copied {v}"));
        }
    }

    // ----- actions ------------------------------------------------------------------

    fn action(self: &Rc<Self>, action: &str) -> bool {
        self.tips.hide();
        match action {
            "undo" => {
                self.ed.borrow_mut().undo();
            }
            "redo" => {
                self.ed.borrow_mut().redo();
            }
            "copy" => {
                ANNOTATION_CLIPBOARD.with(|c| c.borrow_mut().take());
                let img = self.export();
                match crate::clipboard::copy_image(&img) {
                    Ok(()) if self.app.settings.borrow().close_editor_after_copy => {
                        crate::toast::show("Copied to Clipboard");
                        self.close_after_copy();
                        return true;
                    }
                    Ok(()) => self.toast("Copied to Clipboard"),
                    Err(e) => self.toast(&format!("Couldn't copy: {e}")),
                }
            }
            "save" => self.save(),
            "save-project" => self.save_project(),
            "export" => self.export_as(),
            "insert-image" => self.insert_image_dialog(),
            "share-nearby" => {
                let img = self.export();
                crate::nearby::share_image(&self.app, &img, &self.default_file_stem());
            }
            "pin" => {
                let img = self.export();
                crate::pin::pin_image(&self.app, img);
                self.toast("Pinned to screen · Esc closes it, scrolling resizes it");
            }
            "ocr" | "ocr-retry" => self.start_ocr(),
            "ocr-next" | "ocr-prev" => {
                self.ocr
                    .borrow_mut()
                    .step_match(if action == "ocr-next" { 1 } else { -1 });
                self.show_ocr_match();
            }
            "ocr-close" => self.close_ocr(),
            "open-models-dir" => {
                let dir = user_models_dir();
                let _ = std::fs::create_dir_all(&dir);
                open_external(&dir.display().to_string());
            }
            "remove-background" => self.change_background(BackgroundChange::Remove),
            "blur-background" => self.change_background(BackgroundChange::Blur),
            replace if replace.starts_with("replace-background:") => {
                let all = snaptern_core::Scene::ALL;
                let index: usize = replace["replace-background:".len()..].parse().unwrap_or(0);
                self.change_background(BackgroundChange::Replace(all[index.min(all.len() - 1)]));
            }
            "rotate-cw" => self.ed.borrow_mut().rotate(true),
            "toggle-grid" => {
                let on = !self.ed.borrow().grid;
                self.ed.borrow_mut().grid = on;
                self.app.settings.borrow_mut().show_grid = on;
                self.app.save_settings();
            }
            "rotate-ccw" => self.ed.borrow_mut().rotate(false),
            "open-folder" => {
                if let Some(p) = self.ed.borrow().path.clone() {
                    reveal(&p);
                }
            }
            "toggle-inspector" => {
                let v = !self.window.get_inspector_visible();
                self.window.set_inspector_visible(v);
            }
            "zoom-in" | "zoom-out" => self.view.borrow_mut().zoom_step(action == "zoom-in"),
            "zoom-actual" => self.view.borrow_mut().actual_size(),
            "zoom-fit" => self.view.borrow_mut().fit(),
            "copy-annotation" => {
                self.copy_or_copy_selection();
            }
            "paste" => {
                self.paste();
            }
            "duplicate" => {
                self.ed.borrow_mut().duplicate_selected();
            }
            "bring-to-front" | "send-to-back" => {
                self.ed.borrow_mut().reorder(action == "bring-to-front");
            }
            "delete" => {
                self.ed.borrow_mut().delete_selected();
            }
            "crop-apply" => self.ed.borrow_mut().apply_crop(),
            "crop-cancel" => self.ed.borrow_mut().set_tool(Tool::Select),
            "copy-live-text" => {
                self.copy_live_text();
            }
            "prev-image" | "next-image" => {
                self.navigate(if action == "prev-image" { -1 } else { 1 });
            }
            "crop-reset" => {
                let mut ed = self.ed.borrow_mut();
                ed.crop_draft = Some(ed.doc.canvas_rect());
            }
            _ => {
                log::warn!("unknown editor action {action}");
                return false;
            }
        }
        self.schedule();
        true
    }

    /// Flattened full-resolution output of the current document.
    fn export(&self) -> image::RgbaImage {
        let mut ed = self.ed.borrow_mut();
        ed.finish_interaction();
        snaptern_render::export(&ed.doc)
    }

    fn default_file_stem(&self) -> String {
        self.ed
            .borrow()
            .path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.capture_name())
    }

    /// ⌘S: writes over the open image (in its own format) or project. A capture that
    /// was never saved gets a new file in the screenshots folder, and later saves
    /// update that same file.
    fn save(self: &Rc<Self>) {
        let target = self.ed.borrow().save_target();
        let result = match &target {
            SaveTarget::Image(path) => {
                let img = self.export();
                if let Some(format) =
                    ImageFormat::from_path(path).filter(|f| !crate::image_save::is_quick(*f))
                {
                    // AVIF, HEIC, JPEG XL: encode on a worker, keep editing meanwhile.
                    let snapshot = self.ed.borrow().save_snapshot();
                    let id = self.id;
                    let saved_path = path.clone();
                    self.write_image_soon(img, format, path.clone(), "Saving…", move |result| {
                        let Some(this) = EditorWin::find(id) else {
                            return;
                        };
                        match result {
                            Ok(()) => {
                                this.app.add_recent(saved_path.clone());
                                this.ed
                                    .borrow_mut()
                                    .mark_saved_as(saved_path.clone(), snapshot);
                                this.toast(&format!("Saved {}", file_name(&saved_path)));
                                this.sync();
                            }
                            Err(e) => this.toast(&format!("Couldn't save: {e:#}")),
                        }
                    });
                    return;
                }
                let settings = self.app.settings.borrow().clone();
                save_image_over(&img, path, &settings).map(|()| path.clone())
            }
            SaveTarget::Project(path) => {
                let doc = {
                    let mut ed = self.ed.borrow_mut();
                    ed.finish_interaction();
                    ed.doc.clone()
                };
                snaptern_core::project::save_project(&doc, path)
                    .map(|()| path.clone())
                    .map_err(anyhow::Error::from)
            }
            SaveTarget::New => {
                let img = self.export();
                crate::capture_flow::save_image(&self.app, &img)
            }
        };
        match result {
            Ok(path) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if target != SaveTarget::New {
                    self.app.add_recent(path.clone());
                }
                self.ed.borrow_mut().mark_saved(Some(path));
                self.toast(&format!("Saved {name}"));
            }
            Err(e) => self.toast(&format!("Couldn't save: {e:#}")),
        }
    }

    fn save_project(&self) {
        let stem = self.default_file_stem();
        let dir = self.app.settings.borrow().save_dir.clone();
        let Some(mut path) = rfd::FileDialog::new()
            .set_title("Save Project")
            .set_directory(&dir)
            .set_file_name(format!("{stem}.snaptern"))
            .add_filter("Snaptern Project", &["snaptern"])
            .save_file()
        else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("snaptern");
        }
        let doc = {
            let mut ed = self.ed.borrow_mut();
            ed.finish_interaction();
            ed.doc.clone()
        };
        match snaptern_core::project::save_project(&doc, &path) {
            Ok(()) => {
                self.ed.borrow_mut().mark_saved(Some(path.clone()));
                self.app.add_recent(path.clone());
                self.toast(&format!(
                    "Saved {}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
            Err(e) => self.toast(&format!("Couldn't save project: {e}")),
        }
    }

    fn insert_image_dialog(self: &Rc<Self>) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Insert Image")
            .add_filter("Images", snaptern_media::image_codec::OPEN_EXTENSIONS)
            .pick_file()
        else {
            return;
        };
        self.insert_image_file(&path);
    }

    /// A file dropped on the window: images are combined onto the canvas, projects open
    /// in their own window.
    fn dropped_file(self: &Rc<Self>, path: &Path) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let is_project = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(snaptern_core::project::PROJECT_EXTENSION));
        if is_project {
            open_file(&self.app, path);
        } else if gallery::is_image(path) {
            self.insert_image_file(path);
        } else {
            self.toast(&format!("{name} isn't an image Snaptern can open"));
        }
    }

    fn insert_image_file(self: &Rc<Self>, path: &Path) {
        match crate::imaging::load(path) {
            Ok(img) => {
                self.ed.borrow_mut().insert_image(img);
                self.view.borrow_mut().manual = false;
                self.schedule();
            }
            Err(e) => self.toast(&format!("Couldn't open image: {e}")),
        }
    }

    fn start_ocr(self: &Rc<Self>) {
        let (base, origin) = {
            let mut ed = self.ed.borrow_mut();
            ed.finish_interaction();
            ed.text_source()
        };
        let join = self.app.settings.borrow().ocr_join_lines;
        self.ocr.borrow_mut().start(origin, join);
        self.window.set_ocr_text(SharedString::new());
        self.sync_ocr();
        // Live Text already recognized this image: show the results right away.
        let key = self.text_key();
        let cached = self
            .live_result
            .borrow()
            .clone()
            .filter(|_| self.live_for.get() == Some(key) && !self.live_running.get());
        if let Some(r) = cached {
            self.finish_ocr(r.into());
            return;
        }
        let id = self.id;
        std::thread::spawn(move || {
            let result = ocr::run(&base);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(this) = EditorWin::find(id) {
                    this.finish_ocr(result);
                }
            });
        });
    }

    fn finish_ocr(self: &Rc<Self>, result: ocr::OcrResult) {
        let text = {
            let mut o = self.ocr.borrow_mut();
            if !o.visible {
                return;
            }
            o.finish(result);
            o.text()
        };
        self.window.set_ocr_text(text.into());
        self.sync_ocr();
        self.schedule();
    }

    /// Pans the canvas so the current search match is visible beside the OCR panel.
    fn show_ocr_match(self: &Rc<Self>) {
        let target = self.ocr.borrow().current_match();
        if let Some(r) = target {
            let w = &self.window;
            let free_w = (w.get_canvas_width() - w.get_ocr_panel_width()).max(80.0);
            let mut view = self.view.borrow_mut();
            let s = view.rect_to_screen(r);
            let visible = s.x >= 8.0
                && s.right() <= free_w - 8.0
                && s.y >= 8.0
                && s.bottom() <= w.get_canvas_height() - 8.0;
            if !visible {
                view.center_on(r.center(), free_w / 2.0, w.get_canvas_height() / 2.0);
            }
        }
        self.sync_ocr();
        self.schedule();
    }

    fn close_ocr(self: &Rc<Self>) {
        self.ocr.borrow_mut().visible = false;
        self.ocr.borrow_mut().set_query("");
        self.sync_ocr();
        self.window.invoke_focus_canvas();
        self.schedule();
    }

    /// Removes, blurs or replaces the background of the image on a worker thread, as one
    /// undoable edit of the base image.
    fn change_background(self: &Rc<Self>, change: BackgroundChange) {
        if !snaptern_ml::background_removal_available() {
            self.toast("Background removal model isn't installed");
            return;
        }
        if self.window.get_busy() {
            return;
        }
        let (base, started_for, scene) = {
            let mut ed = self.ed.borrow_mut();
            ed.finish_interaction();
            let scene = match change {
                BackgroundChange::Replace(scene) => Some((
                    scene.background(&ed.doc.state.backdrop.background),
                    ed.doc.images.clone(),
                )),
                _ => None,
            };
            (
                ed.doc.base.clone(),
                (self.doc_serial.get(), ed.base_generation),
                scene,
            )
        };
        self.window.set_busy(true);
        self.window.set_busy_text(change.busy().into());
        let id = self.id;
        std::thread::spawn(move || {
            let result = match (change, &scene) {
                (BackgroundChange::Remove, _) => snaptern_ml::remove_background(&base),
                (_, Some((bg, images))) => snaptern_ml::subject_matte(&base).map(|matte| {
                    let (w, h) = base.dimensions();
                    let picture = snaptern_render::render_background(bg, 0.0, w, h, images);
                    let behind = snaptern_render::Behind::Picture(&picture);
                    snaptern_render::put_behind(&base, &matte, behind)
                }),
                (_, None) => snaptern_ml::subject_matte(&base).map(|matte| {
                    snaptern_render::put_behind(&base, &matte, snaptern_render::Behind::Blur)
                }),
            }
            .map_err(|e| e.to_string());
            let _ = slint::invoke_from_event_loop(move || {
                let Some(this) = EditorWin::find(id) else {
                    return;
                };
                this.window.set_busy(false);
                let now = (this.doc_serial.get(), this.ed.borrow().base_generation);
                match result {
                    // Another image is shown, or this one changed: don't paste the
                    // result over it.
                    Ok(_) if now != started_for => {
                        this.toast("The image changed, so its background wasn't changed")
                    }
                    Ok(img) => {
                        this.ed.borrow_mut().replace_base(img);
                        this.toast(change.done());
                    }
                    Err(e) => this.toast(&format!("Couldn't change the background: {e}")),
                }
                this.schedule();
            });
        });
    }

    // ----- viewer mode --------------------------------------------------------------

    /// Shows the image `delta` steps away in the gallery (wrapping around). Edits of
    /// the image being left stay in memory, so coming back restores them with undo.
    fn navigate(self: &Rc<Self>, delta: i32) -> bool {
        if self.gallery.borrow().len() < 2 || self.window.get_busy() {
            return false;
        }
        self.ed.borrow_mut().finish_interaction();
        let mut attempts = self.gallery.borrow().len();
        while attempts > 0 {
            attempts -= 1;
            let Some(target) = self.gallery.borrow().step(delta) else {
                break;
            };
            let path = self.gallery.borrow().paths[target].clone();
            let parked = self.parked.borrow_mut().remove(&path);
            let next = match parked {
                Some(ed) => Ok(ed),
                None => {
                    load_document(&path).map(|doc| new_editor(&self.app, doc, Some(path.clone())))
                }
            };
            match next {
                Ok(mut next) => {
                    let tool = self.ed.borrow().tool;
                    if tool != Tool::Crop && next.tool != tool {
                        next.set_tool(tool);
                    }
                    let old = std::mem::replace(&mut *self.ed.borrow_mut(), next);
                    let leaving = self.gallery.borrow().current().map(Path::to_path_buf);
                    if let Some(leaving) = leaving.filter(|_| old.is_modified() || old.can_undo()) {
                        self.parked.borrow_mut().insert(leaving, old);
                    }
                    self.gallery.borrow_mut().index = target;
                    self.document_switched();
                    return true;
                }
                Err(e) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    log::warn!("opening {}: {e:#}", path.display());
                    self.toast(&format!("Couldn't open {name}"));
                    self.gallery.borrow_mut().remove(target);
                }
            }
        }
        self.schedule();
        false
    }

    /// Resets per-image view state after another document was swapped in.
    fn document_switched(self: &Rc<Self>) {
        self.doc_serial.set(self.doc_serial.get() + 1);
        *self.live.borrow_mut() = livetext::LiveText::default();
        *self.live_result.borrow_mut() = None;
        *self.live_image.borrow_mut() = None;
        self.text_drag.set(false);
        self.pan_from.set(None);
        self.hold_timer.stop();
        if self.ocr.borrow().visible {
            self.close_ocr();
        }
        {
            let mut view = self.view.borrow_mut();
            view.manual = false;
            view.fit();
        }
        self.renderer.borrow_mut().invalidate();
        self.last_render.set(None);
        self.was_editing.set(false);
        self.window.set_edit_text(SharedString::new());
        self.schedule();
    }

    // ----- closing --------------------------------------------------------------------

    /// Documents with unsaved changes: the one shown and edited images stepped away from.
    fn unsaved_count(&self) -> usize {
        self.ed.borrow_mut().finish_interaction();
        let parked = self
            .parked
            .borrow()
            .values()
            .filter(|ed| ed.is_modified())
            .count();
        parked + usize::from(self.ed.borrow().is_modified())
    }

    fn has_unsaved_changes(&self) -> bool {
        self.unsaved_count() > 0
    }

    /// Closes the window, asking first when there are unsaved changes.
    fn request_close(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.confirm_close(Box::new(move |close| {
            if close && let Some(this) = weak.upgrade() {
                this.close_now();
            }
        }));
    }

    /// "Close the editor after copying": the copied image needs no prompt (it stays
    /// reopenable as the last screenshot), but other edited images in the window do.
    fn close_after_copy(self: &Rc<Self>) {
        let others = self.unsaved_count() - usize::from(self.ed.borrow().is_modified());
        if others == 0 {
            self.close_now();
        } else {
            self.request_close();
        }
    }

    /// Asks whether to save unsaved changes (Save / Don't Save / Cancel) and calls `done`
    /// with true when the window may close. Without unsaved changes it closes right away.
    fn confirm_close(self: &Rc<Self>, done: crate::app::CloseDecision) {
        let count = self.unsaved_count();
        if count == 0 {
            done(true);
            return;
        }
        // A newer request (e.g. Quit while the sheet is up) takes over the open sheet.
        if let Some(previous) = self.close_pending.replace(Some(done)) {
            previous(false);
        }
        self.tips.hide();
        if self.ocr.borrow().visible {
            self.close_ocr();
        }
        let title = if count == 1 && !self.ed.borrow().is_modified() {
            "Do you want to save the changes you made to another image?".to_string()
        } else if count == 1 {
            format!(
                "Do you want to save the changes you made to \u{201c}{}\u{201d}?",
                self.window.get_doc_title()
            )
        } else {
            format!("Save the changes to {count} images?")
        };
        self.window.set_save_prompt_title(title.into());
        self.window.set_save_prompt_open(true);
        let _ = self.window.show();
        {
            use slint::winit_030::WinitWindowAccessor;
            self.window.window().with_winit_window(|w| {
                w.set_minimized(false);
                w.focus_window();
            });
        }
    }

    /// 0 = Save, 1 = Don't Save, 2 = Cancel.
    fn save_prompt_answered(self: &Rc<Self>, choice: i32) {
        self.window.set_save_prompt_open(false);
        let Some(done) = self.close_pending.take() else {
            return;
        };
        match choice {
            0 => {
                let saved = self.save_all_in_place();
                if !saved {
                    self.window.invoke_focus_canvas();
                }
                self.schedule();
                done(saved);
            }
            1 => done(true),
            _ => {
                self.window.invoke_focus_canvas();
                done(false);
            }
        }
    }

    /// Saves every document with unsaved changes to its own file (see
    /// [`save_in_place`]). Stops at the first failure, which is shown as a toast.
    fn save_all_in_place(&self) -> bool {
        let result = {
            let mut parked = self.parked.borrow_mut();
            let mut ed = self.ed.borrow_mut();
            std::iter::once(&mut *ed)
                .chain(parked.values_mut())
                .filter(|ed| ed.is_modified())
                .try_for_each(|ed| save_in_place(&self.app, ed).map(drop))
        };
        match result {
            Ok(()) => true,
            Err(e) => {
                self.toast(&format!("Couldn't save: {e:#}"));
                false
            }
        }
    }

    fn close_now(&self) {
        let _ = self.window.hide();
        self.on_close();
    }

    fn on_close(&self) {
        self.tips.hide();
        let doc = {
            let mut ed = self.ed.borrow_mut();
            ed.finish_interaction();
            ed.doc.clone()
        };
        // Keep the document editable for "reopen last screenshot".
        std::thread::spawn(move || {
            let path = last_project_path();
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Err(e) = snaptern_core::project::save_project(&doc, &path) {
                log::warn!("saving last document: {e}");
            }
        });
        let id = self.id;
        // Drop the window outside of its own callback.
        Timer::single_shot(Duration::ZERO, move || {
            EDITORS.with(|e| e.borrow_mut().retain(|w| w.id != id));
        });
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Encodes `img` over `path` in the format its extension names, with the quality from
/// `settings`. Writes a temporary file next to it first, so a failed save never leaves a
/// half-written image.
fn save_image_over(
    img: &image::RgbaImage,
    path: &Path,
    settings: &snaptern_core::settings::Settings,
) -> anyhow::Result<()> {
    if let Some(format) = ImageFormat::from_path(path) {
        return crate::capture_flow::encode(img, format, settings.quality_for(format), path);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let tmp = path.with_file_name(format!(".{}.snaptern-saving", file_name(path)));
    // BMP, GIF, TIFF: the `image` crate's own encoders.
    let written = image::ImageFormat::from_extension(&ext)
        .ok_or_else(|| anyhow::anyhow!("can't write .{ext} files"))
        .and_then(|format| {
            let rgb = matches!(format, image::ImageFormat::Bmp);
            let dynamic = image::DynamicImage::ImageRgba8(img.clone());
            let dynamic = if rgb {
                image::DynamicImage::ImageRgb8(dynamic.to_rgb8())
            } else {
                dynamic
            };
            dynamic
                .save_with_format(&tmp, format)
                .map_err(anyhow::Error::from)
        });
    if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, path).map_err(Into::into)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Toolbar room taken by the integrated window controls (`WindowControls`, Windows and
/// Linux) and the separator before them.
const WINDOW_CONTROLS_WIDTH: f32 = if cfg!(target_os = "macos") {
    0.0
} else {
    110.0
};

/// How much the editor toolbar collapses at a window width (see `toolbar-level` in
/// editor.slint). The viewer's ‹ 2/5 › group needs about 112 px more.
fn toolbar_level(width: f32, viewer: bool) -> i32 {
    let w = width - if viewer { 112.0 } else { 0.0 };
    if w >= 1100.0 {
        0
    } else if w >= 990.0 {
        1
    } else if w >= 890.0 {
        2
    } else {
        3
    }
}

fn apca_level(lc: f32) -> &'static str {
    match lc {
        l if l >= 90.0 => "Preferred body text",
        l if l >= 75.0 => "Body text",
        l if l >= 60.0 => "Content text",
        l if l >= 45.0 => "Large text",
        l if l >= 30.0 => "Spot text only",
        _ => "Too low",
    }
}

/// Toolbar tooltips (see [`tips::info`]); `label:<text>` is a plain one-line tip.
fn tip_content(key: &str) -> Option<TipContent> {
    if let Some(text) = key.strip_prefix("label:") {
        return Some(TipContent::label(text));
    }
    let info = tips::info(key)?;
    Some(TipContent {
        title: info.title.into(),
        shortcut: info.shortcut.into(),
        description: info.description.into(),
        preview: tip_preview(key),
    })
}

/// The looping preview of the tool or action behind a tooltip key (`tool:<index>`, `undo`…),
/// rendered on first use and cached. The video editor reuses them for the same tools.
pub(crate) fn tip_preview(key: &str) -> Option<Frames> {
    let preview = tips::info(key)?.preview?;
    Some(Rc::new(move || {
        Some(TIP_FRAMES.with(|cache| {
            cache
                .borrow_mut()
                .entry(preview)
                .or_insert_with(|| {
                    Rc::new(
                        tips::frames(preview)
                            .iter()
                            .map(crate::imaging::to_slint)
                            .collect(),
                    )
                })
                .clone()
        }))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_collapses_step_by_step() {
        assert_eq!(toolbar_level(1280.0, false), 0);
        assert_eq!(toolbar_level(1280.0, true), 0);
        assert_eq!(toolbar_level(1180.0, true), 1);
        assert_eq!(toolbar_level(1024.0, false), 1);
        assert_eq!(toolbar_level(900.0, false), 2);
        assert_eq!(toolbar_level(760.0, false), 3);
        assert_eq!(toolbar_level(760.0, true), 3);
    }

    #[test]
    fn saving_over_keeps_the_format_and_leaves_no_temp_file() {
        let dir = std::env::temp_dir().join(format!("snaptern-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = image::RgbaImage::from_pixel(8, 6, image::Rgba([10, 200, 30, 255]));
        let settings = snaptern_core::settings::Settings::default();
        for name in ["a.png", "b.jpg", "c.bmp", "d.webp"] {
            let path = dir.join(name);
            std::fs::write(&path, b"old").unwrap();
            save_image_over(&img, &path, &settings).unwrap();
            let back = image::open(&path).unwrap();
            assert_eq!((back.width(), back.height()), (8, 6), "{name}");
        }
        assert!(save_image_over(&img, &dir.join("e.xyz"), &settings).is_err());
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with('.'))
            .collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// What Remove, Blur or Replace Background does behind the subject of the image.
#[derive(Debug, Clone, Copy)]
enum BackgroundChange {
    Remove,
    Blur,
    Replace(snaptern_core::Scene),
}

impl BackgroundChange {
    fn busy(self) -> &'static str {
        match self {
            BackgroundChange::Remove => "Removing background…",
            BackgroundChange::Blur => "Blurring background…",
            BackgroundChange::Replace(_) => "Replacing background…",
        }
    }

    fn done(self) -> &'static str {
        match self {
            BackgroundChange::Remove => "Background removed",
            BackgroundChange::Blur => "Background blurred",
            BackgroundChange::Replace(_) => "Background replaced",
        }
    }
}
