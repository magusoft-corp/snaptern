//! Region-selection overlay (frozen screen, loupe, window picking, quick markup).
//! Owner: capture-ux agent.
//!
//! One borderless fullscreen window per display shows the screen frozen at the moment the
//! capture started, so selection is pixel-exact and works the same on Wayland. Input goes
//! to Rust; the selection state machine lives in `selection.rs`.

use crate::OverlayWindow;
use crate::app::App;
use crate::selection::{self, CursorKind, Release, Selection};
use slint::ComponentHandle;
use snaptern_capture::{DisplayCapture, RecordTarget, WindowInfo};
use snaptern_core::settings::AfterCapture;
use snaptern_core::{
    AnnotationId, Color, DocState, Document, History, Point, Rect, Shape, Style, TextAlign,
};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Area = 0,
    Window = 1,
    Color = 2,
    Ocr = 3,
    Record = 4,
    Scroll = 5,
}

/// Quick-markup tools, in HUD order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Arrow = 0,
    Rect = 1,
    Pen = 2,
    Text = 3,
    Counter = 4,
    Blur = 5,
}

impl Tool {
    fn from_index(i: i32) -> Option<Tool> {
        Some(match i {
            0 => Tool::Arrow,
            1 => Tool::Rect,
            2 => Tool::Pen,
            3 => Tool::Text,
            4 => Tool::Counter,
            5 => Tool::Blur,
            _ => return None,
        })
    }
}

const LOUPE_CELLS: i32 = 15;
/// Two clicks closer together than this make a double-click.
const DOUBLE_CLICK: Duration = Duration::from_millis(450);
/// Logical font size of quick-markup text.
const TEXT_SIZE: f32 = 20.0;

/// The overlay windows' title (`OverlayWindow` in overlay.slint).
#[cfg(target_os = "windows")]
const OVERLAY_TITLE: &str = "Snaptern Capture";

thread_local! {
    static SESSION: RefCell<Option<Rc<Session>>> = const { RefCell::new(None) };
}

pub fn is_open() -> bool {
    SESSION.with(|s| s.borrow().is_some())
}

/// Freezes every display and shows the selection overlay in `mode`.
pub fn open(app: &Rc<App>, mode: Mode) {
    if is_open() {
        return;
    }
    // The frozen screen must appear and vanish in place, not zoom in and out.
    #[cfg(target_os = "windows")]
    crate::window_flags::disable_transitions_for(OVERLAY_TITLE);
    // The window list must be read before our own overlay windows exist.
    let windows = if matches!(mode, Mode::Color) {
        Vec::new()
    } else {
        snaptern_capture::windows().unwrap_or_default()
    };
    // Where the pointer is while the screen is frozen ("Include the mouse pointer").
    let pointer = if app.settings.borrow().show_cursor && matches!(mode, Mode::Area | Mode::Window)
    {
        snaptern_capture::displays()
            .ok()
            .and_then(|d| crate::pointer::locate(&d))
    } else {
        None
    };
    let captures = match snaptern_capture::capture_all_displays() {
        Ok(c) if !c.is_empty() => c,
        Ok(_) => {
            crate::toast::show_error("No display found");
            return;
        }
        Err(e) => {
            crate::capture_flow::handle_error(app, e);
            return;
        }
    };
    match Session::new(app, mode, captures, windows, true) {
        Ok(session) => {
            if let Some((display, at)) = pointer
                && let Some(s) = session
                    .screens
                    .iter()
                    .find(|s| s.capture.info.id == display)
            {
                s.pointer.set(Some(at));
            }
            let last_area = {
                let settings = app.settings.borrow();
                settings.last_area.filter(|_| settings.remember_last_area)
            };
            if let Some([x, y, w, h]) = last_area
                && matches!(session.mode.get(), Mode::Area | Mode::Record)
            {
                session.preselect(Rect::new(x as f32, y as f32, w as f32, h as f32));
            }
            let record = session.mode.get() == Mode::Record;
            SESSION.with(|s| *s.borrow_mut() = Some(session));
            if record {
                crate::recording::warm_camera(app);
            }
        }
        Err(e) => log::error!("overlay: {e}"),
    }
}

/// Hides the overlay windows. The session is dropped on the next event-loop turn so that
/// a window is never destroyed from inside its own callback.
pub fn close() {
    if let Some(session) = SESSION.with(|s| s.borrow_mut().take()) {
        for s in &session.screens {
            let _ = s.ui.hide();
        }
        slint::Timer::single_shot(Duration::ZERO, move || drop(session));
        crate::recording::release_unused_camera();
    }
}

struct Markup {
    doc: Document,
    renderer: snaptern_render::CanvasRenderer,
    /// Annotation being drawn and where the drag started (crop pixels).
    drawing: Option<(AnnotationId, Point)>,
    /// Where the pending text annotation goes (crop pixels).
    text_at: Option<Point>,
    /// Undo/redo for the quick markup (Cmd/Ctrl+Z, Shift+Cmd/Ctrl+Z).
    history: History,
    /// State before the shape being drawn, recorded once the shape is kept.
    before: Option<DocState>,
}

struct Screen {
    ui: OverlayWindow,
    capture: DisplayCapture,
    /// Physical pixels per logical pixel.
    scale: f32,
    /// Window rects in this display's local logical coordinates, front to back.
    windows: Vec<(Rect, WindowInfo)>,
    sel: RefCell<Selection>,
    cursor: Cell<Point>,
    inside: Cell<bool>,
    hover: Cell<Option<usize>>,
    hud: Cell<bool>,
    markup: RefCell<Option<Markup>>,
    /// Pointer position when the screen was frozen (logical), if it is to be included.
    pointer: Cell<Option<Point>>,
}

impl Screen {
    fn logical_size(&self) -> (f32, f32) {
        (
            self.capture.info.width as f32,
            self.capture.info.height as f32,
        )
    }

    fn window_at(&self, p: Point) -> Option<usize> {
        self.windows.iter().position(|(r, _)| r.contains(p))
    }

    /// Selection rect → physical crop rect.
    fn crop_rect(&self) -> Option<(u32, u32, u32, u32)> {
        let r = self.sel.borrow().rect?;
        let img = &self.capture.image;
        selection::to_physical(r, self.scale, img.width(), img.height())
    }

    fn base_crop(&self) -> Option<image::RgbaImage> {
        let (x, y, w, h) = self.crop_rect()?;
        let mut img = image::imageops::crop_imm(&self.capture.image, x, y, w, h).to_image();
        if let Some(p) = self.pointer.get() {
            let tip = Point::new(p.x * self.scale - x as f32, p.y * self.scale - y as f32);
            crate::pointer::draw(&mut img, tip, self.scale);
        }
        Some(img)
    }

    /// The final image: crop, quick markup and freeform mask applied.
    fn final_image(&self) -> Option<image::RgbaImage> {
        let mut img = match &*self.markup.borrow() {
            Some(m) if !m.doc.state.annotations.is_empty() => snaptern_render::export(&m.doc),
            _ => self.base_crop()?,
        };
        let sel = self.sel.borrow();
        if !sel.lasso.is_empty()
            && let Some(r) = sel.rect
        {
            let poly: Vec<Point> = sel
                .lasso
                .iter()
                .map(|p| Point::new((p.x - r.x) * self.scale, (p.y - r.y) * self.scale))
                .collect();
            selection::mask_outside_polygon(&mut img, &poly);
        }
        Some(img)
    }

    /// Converts a point in window coordinates to crop pixel coordinates.
    fn to_crop(&self, p: Point) -> Point {
        let r = self.sel.borrow().rect.unwrap_or_default();
        Point::new((p.x - r.x) * self.scale, (p.y - r.y) * self.scale)
    }

    /// Selection in desktop logical coordinates.
    fn desktop_rect(&self) -> Option<Rect> {
        let r = self.sel.borrow().rect?;
        let i = &self.capture.info;
        Some(r.translate(i.x as f32, i.y as f32))
    }
}

struct Session {
    app: Rc<App>,
    /// Area/Window and Record switch with the bar's Screenshot / Record buttons.
    mode: Cell<Mode>,
    screens: Vec<Screen>,
    window_mode: Cell<bool>,
    /// Click a display to take all of it.
    screen_mode: Cell<bool>,
    lasso_mode: Cell<bool>,
    /// Space is down: a press moves the selection instead of drawing a new one.
    space: Cell<bool>,
    /// The window a click picked while waiting for confirmation (screen, window index):
    /// Capture then takes the real window, covered parts and shadow included.
    picked: Cell<Option<(usize, usize)>>,
    /// The last click that kept the selection (time, place, screen), for double-click.
    last_click: Cell<Option<(std::time::Instant, Point, usize)>>,
    active: Cell<Option<usize>>,
    tool: Cell<Option<Tool>>,
    color: Cell<Color>,
}

impl Session {
    fn new(
        app: &Rc<App>,
        mode: Mode,
        captures: Vec<DisplayCapture>,
        windows: Vec<WindowInfo>,
        show: bool,
    ) -> anyhow::Result<Rc<Session>> {
        let windows_available = !windows.is_empty();
        let mode = if mode == Mode::Window && !windows_available {
            if show {
                crate::toast::show_info("Window capture isn't available here — select an area");
            }
            Mode::Area
        } else {
            mode
        };
        let color = Color::from_hex(&app.settings.borrow().default_color).unwrap_or(Color::RED);
        let mut screens = Vec::new();
        for capture in captures {
            let ui = OverlayWindow::new()?;
            crate::settings_window::track_appearance(app, &ui);
            let info = &capture.info;
            let scale = capture.image.width() as f32 / info.width.max(1) as f32;
            let local: Vec<(Rect, WindowInfo)> = windows
                .iter()
                .filter_map(|w| {
                    let r = Rect::new(
                        (w.x - info.x) as f32,
                        (w.y - info.y) as f32,
                        w.width as f32,
                        w.height as f32,
                    );
                    let screen = Rect::new(0.0, 0.0, info.width as f32, info.height as f32);
                    r.intersect(&screen).map(|r| (r, w.clone()))
                })
                .collect();
            ui.set_screen(crate::imaging::to_slint(&capture.image));
            ui.set_screen_width(info.width as f32);
            ui.set_screen_height(info.height as f32);
            ui.set_mode(mode as i32);
            ui.set_window_mode(mode == Mode::Window);
            ui.set_windows_available(windows_available);
            ui.set_tool_color(slint_color(color));
            ui.set_text_size(TEXT_SIZE);
            ui.set_loupe_visible(mode == Mode::Color);
            #[cfg(target_os = "macos")]
            ui.set_top_inset(menu_bar_height(info));
            if mode == Mode::Record {
                let settings = app.settings.borrow();
                let system_audio = crate::settings_window::system_audio_support().is_ok();
                ui.set_record_mic(settings.record_microphone);
                ui.set_system_audio_supported(system_audio);
                ui.set_record_system_audio(settings.record_system_audio && system_audio);
                ui.set_camera_supported(snaptern_capture::camera_supported());
                ui.set_record_camera(settings.record_camera);
            }
            screens.push(Screen {
                ui,
                sel: RefCell::new(Selection::new(info.width as f32, info.height as f32)),
                capture,
                scale,
                windows: local,
                cursor: Cell::new(Point::default()),
                inside: Cell::new(false),
                hover: Cell::new(None),
                hud: Cell::new(false),
                markup: RefCell::new(None),
                pointer: Cell::new(None),
            });
        }
        let session = Rc::new(Session {
            app: app.clone(),
            mode: Cell::new(mode),
            screens,
            window_mode: Cell::new(mode == Mode::Window),
            screen_mode: Cell::new(false),
            lasso_mode: Cell::new(false),
            space: Cell::new(false),
            picked: Cell::new(None),
            last_click: Cell::new(None),
            active: Cell::new(None),
            tool: Cell::new(None),
            color: Cell::new(color),
        });
        for (idx, s) in session.screens.iter().enumerate() {
            session.wire(idx);
            if show {
                let info = &s.capture.info;
                let win = s.ui.window();
                win.set_position(slint::LogicalPosition::new(info.x as f32, info.y as f32));
                win.set_size(slint::LogicalSize::new(
                    info.width as f32,
                    info.height as f32,
                ));
                s.ui.show()?;
                cover_display(&s.ui, info, s.capture.image.dimensions());
            }
            session.sync(idx);
        }
        Ok(session)
    }

    fn wire(self: &Rc<Self>, idx: usize) {
        let ui = &self.screens[idx].ui;
        let weak = Rc::downgrade(self);
        let w = weak.clone();
        ui.on_pointer_input(move |kind, button, x, y, shift, _alt| {
            if let Some(s) = w.upgrade() {
                s.pointer(idx, kind, button, Point::new(x, y), shift);
            }
        });
        let w = weak.clone();
        ui.on_key(move |text, shift, ctrl| {
            w.upgrade()
                .is_some_and(|s| s.key(idx, text.as_str(), shift, ctrl))
        });
        let w = weak.clone();
        ui.on_key_up(move |text| {
            if let Some(s) = w.upgrade() {
                s.key_up(idx, text.as_str());
            }
        });
        let w = weak.clone();
        ui.on_action(move |name| {
            if let Some(s) = w.upgrade() {
                s.action(idx, name.as_str());
            }
        });
        let w = weak.clone();
        ui.on_select_tool(move |t| {
            if let Some(s) = w.upgrade() {
                s.select_tool(Tool::from_index(t));
            }
        });
        let w = weak.clone();
        ui.on_cycle_color(move || {
            if let Some(s) = w.upgrade() {
                s.cycle_color();
            }
        });
        let w = weak.clone();
        ui.on_commit_text(move |text| {
            if let Some(s) = w.upgrade() {
                s.commit_text(idx, text.as_str());
            }
        });
        let w: Weak<Session> = weak;
        ui.on_cancel_text(move || {
            if let Some(s) = w.upgrade() {
                s.cancel_text(idx);
            }
        });
    }

    /// Starts with `desktop` (logical desktop coordinates) selected on the display that
    /// holds most of it, ready to adjust or to take with Return ("Remember the last area").
    fn preselect(self: &Rc<Self>, desktop: Rect) {
        let best = self
            .screens
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let info = &s.capture.info;
                let screen = Rect::new(
                    info.x as f32,
                    info.y as f32,
                    info.width as f32,
                    info.height as f32,
                );
                let local = desktop.intersect(&screen)?.translate(-screen.x, -screen.y);
                (local.width >= 4.0 && local.height >= 4.0).then_some((i, local))
            })
            .max_by(|a, b| (a.1.width * a.1.height).total_cmp(&(b.1.width * b.1.height)));
        let Some((idx, local)) = best else { return };
        self.set_active(idx);
        let s = &self.screens[idx];
        s.sel.borrow_mut().set_rect(local);
        s.hud.set(true);
        self.sync(idx);
    }

    fn quick_markup(&self) -> bool {
        self.app.settings.borrow().after_capture == AfterCapture::QuickMarkup
    }

    /// Area and window captures keep the selection until Return, a double-click or
    /// Capture ("Adjust the area before capturing", or Quick Markup).
    fn waits_for_confirm(&self) -> bool {
        self.quick_markup() || self.app.settings.borrow().confirm_area
    }

    // ---------------------------------------------------------------- input

    fn pointer(self: &Rc<Self>, idx: usize, kind: i32, button: i32, p: Point, shift: bool) {
        let s = &self.screens[idx];
        match kind {
            // move
            2 => {
                self.enter(idx);
                s.cursor.set(p);
                if s.markup
                    .borrow()
                    .as_ref()
                    .is_some_and(|m| m.drawing.is_some())
                {
                    self.markup_drag(idx, p, shift);
                    return;
                }
                if s.sel.borrow().is_dragging() {
                    s.sel.borrow_mut().drag_to(p, shift);
                } else {
                    self.update_hover(idx, p);
                }
                self.sync(idx);
            }
            // down
            0 => {
                if button == 1 {
                    // Right click: drop the selection, or cancel when there is none.
                    if s.sel.borrow().rect.is_some() && s.markup.borrow().is_none() {
                        self.reset_selection(idx);
                    } else {
                        close();
                    }
                    return;
                }
                if button != 0 {
                    return;
                }
                if self.mode.get() == Mode::Color {
                    self.pick_color(idx, p);
                    return;
                }
                let inside_sel = s.sel.borrow().rect.is_some_and(|r| r.contains(p));
                if self.tool.get().is_some() && inside_sel && self.active.get() == Some(idx) {
                    self.markup_press(idx, p);
                    return;
                }
                if s.markup.borrow().is_some() {
                    // The selection is locked once it has markup.
                    return;
                }
                if self.window_mode.get() || self.screen_mode.get() {
                    return; // handled on release
                }
                // Double-click inside a waiting selection takes it.
                let double = is_double_click(self.last_click.take(), idx, p);
                if double && inside_sel && s.hud.get() && self.tool.get().is_none() {
                    self.action(idx, "confirm");
                    return;
                }
                if self.active.get() != Some(idx) {
                    self.set_active(idx);
                }
                s.hud.set(false);
                let moved = self.space.get() && s.sel.borrow_mut().press_move(p);
                if !moved {
                    s.sel.borrow_mut().press(p);
                }
                self.sync(idx);
            }
            // up
            1 => {
                if button != 0 {
                    return;
                }
                if s.markup
                    .borrow()
                    .as_ref()
                    .is_some_and(|m| m.drawing.is_some())
                {
                    self.markup_release(idx);
                    return;
                }
                if self.window_mode.get() {
                    if let Some(w) = s.window_at(p) {
                        self.window_clicked(idx, w);
                    }
                    return;
                }
                if self.screen_mode.get() {
                    self.screen_clicked(idx);
                    return;
                }
                let release = s.sel.borrow_mut().release(p);
                match release {
                    // A click keeps the selection there was.
                    Release::Click(pt) if s.sel.borrow().rect.is_some() => {
                        self.last_click
                            .set(Some((std::time::Instant::now(), pt, idx)));
                        s.hud.set(true);
                        self.sync(idx);
                    }
                    Release::Click(pt) => match s.window_at(pt) {
                        Some(w) => self.window_clicked(idx, w),
                        None if s.sel.borrow().rect.is_none() && s.hud.get() => {
                            s.hud.set(false);
                            self.sync(idx);
                        }
                        None => self.sync(idx),
                    },
                    Release::Selected(_) => {
                        self.picked.set(None);
                        self.selection_done(idx);
                    }
                    Release::Adjusted(_) => {
                        self.picked.set(None);
                        s.hud.set(true);
                        self.sync(idx);
                    }
                    Release::Nothing => {}
                }
            }
            // cancel: the drag is undone
            _ => {
                if s.sel.borrow().is_dragging() {
                    s.sel.borrow_mut().cancel();
                    s.hud.set(s.sel.borrow().rect.is_some());
                    self.sync(idx);
                }
            }
        }
    }

    fn key(self: &Rc<Self>, idx: usize, text: &str, shift: bool, ctrl: bool) -> bool {
        use slint::platform::Key;
        let Some(c) = text.chars().next() else {
            return false;
        };
        let s = &self.screens[idx];
        let has_sel = s.sel.borrow().rect.is_some() && s.hud.get();
        let is = |k: Key| c == char::from(k);
        if is(Key::Escape) {
            close();
            return true;
        }
        if is(Key::Return) || c == '\n' {
            if self.mode.get() == Mode::Color {
                self.pick_color(idx, s.cursor.get());
            } else if has_sel {
                self.action(idx, "confirm");
            } else if self.screen_mode.get() {
                let at = self
                    .screens
                    .iter()
                    .position(|s| s.inside.get())
                    .unwrap_or(idx);
                self.screen_clicked(at);
            } else if self.mode.get() == Mode::Record {
                self.action(idx, "record-screen");
            }
            return true;
        }
        if is(Key::Shift) {
            let mut sel = s.sel.borrow_mut();
            if sel.is_dragging() {
                sel.drag_to(s.cursor.get(), true);
                drop(sel);
                self.sync(idx);
            }
            return true;
        }
        let arrow = [
            (Key::LeftArrow, -1.0, 0.0),
            (Key::RightArrow, 1.0, 0.0),
            (Key::UpArrow, 0.0, -1.0),
            (Key::DownArrow, 0.0, 1.0),
        ]
        .into_iter()
        .find(|(k, _, _)| is(*k));
        if let Some((_, dx, dy)) = arrow {
            let step = if shift { 10.0 } else { 1.0 };
            if has_sel && s.markup.borrow().is_none() {
                s.sel.borrow_mut().nudge(dx * step, dy * step);
                self.picked.set(None);
            } else {
                self.nudge_cursor(idx, dx * step, dy * step);
            }
            self.sync(idx);
            return true;
        }
        if is(Key::Backspace) || is(Key::Delete) {
            return self.markup_delete_last(idx);
        }
        if ctrl {
            return match c.to_ascii_lowercase() {
                'z' => self.markup_undo(idx, shift),
                'y' => self.markup_undo(idx, true),
                'c' if has_sel => {
                    self.action(idx, "copy");
                    true
                }
                's' if has_sel => {
                    self.action(idx, "save");
                    true
                }
                _ => false,
            };
        }
        let area_like = matches!(self.mode.get(), Mode::Area | Mode::Window);
        if has_sel && area_like {
            let tool = match c.to_ascii_lowercase() {
                'a' => Some(Tool::Arrow),
                'r' => Some(Tool::Rect),
                'p' => Some(Tool::Pen),
                't' => Some(Tool::Text),
                'n' => Some(Tool::Counter),
                'b' => Some(Tool::Blur),
                _ => None,
            };
            if let Some(t) = tool {
                self.select_tool(Some(t));
                return true;
            }
        }
        if c == ' ' {
            if self.space.replace(true) {
                return true; // key repeat
            }
            let drawing = s.sel.borrow().is_creating();
            if drawing {
                s.sel.borrow_mut().space_while_drawing(s.cursor.get(), true);
                self.sync(idx);
                return true;
            }
            if !has_sel
                && !s.sel.borrow().is_dragging()
                && s.ui.get_windows_available()
                && self.mode.get() != Mode::Color
            {
                self.action(idx, "mode-window");
            }
            return true;
        }
        if !has_sel
            && c.eq_ignore_ascii_case(&'l')
            && matches!(self.mode.get(), Mode::Area | Mode::Ocr)
        {
            self.action(idx, "mode-lasso");
            return true;
        }
        false
    }

    fn key_up(&self, idx: usize, text: &str) {
        if text == " " && self.space.replace(false) {
            let s = &self.screens[idx];
            s.sel
                .borrow_mut()
                .space_while_drawing(s.cursor.get(), false);
            self.sync(idx);
        }
    }

    /// Arrow keys without a selection move the cursor by whole pixels (precise selection).
    fn nudge_cursor(&self, idx: usize, dx: f32, dy: f32) {
        let s = &self.screens[idx];
        let (w, h) = s.logical_size();
        let c = s.cursor.get();
        let p = Point::new(
            (c.x + dx).clamp(0.0, w - 1.0),
            (c.y + dy).clamp(0.0, h - 1.0),
        );
        s.cursor.set(p);
        warp_cursor(s.ui.window(), p);
        if s.sel.borrow().is_dragging() {
            s.sel.borrow_mut().drag_to(p, false);
        } else {
            self.update_hover(idx, p);
        }
    }

    /// The pointer entered screen `idx`: hide cursor decorations on the others.
    fn enter(&self, idx: usize) {
        let s = &self.screens[idx];
        if s.inside.replace(true) {
            return;
        }
        for (i, other) in self.screens.iter().enumerate() {
            if i != idx && other.inside.replace(false) {
                other.hover.set(None);
                self.sync(i);
            }
        }
    }

    fn set_active(&self, idx: usize) {
        if let Some(prev) = self.active.replace(Some(idx))
            && prev != idx
        {
            self.reset_selection(prev);
        }
    }

    fn reset_selection(&self, idx: usize) {
        let s = &self.screens[idx];
        if self.picked.get().is_some_and(|(screen, _)| screen == idx) {
            self.picked.set(None);
        }
        s.sel.borrow_mut().clear();
        s.hud.set(false);
        s.markup.borrow_mut().take();
        s.ui.set_markup_visible(false);
        s.ui.set_text_editing(false);
        self.sync(idx);
    }

    fn update_hover(&self, idx: usize, p: Point) {
        let s = &self.screens[idx];
        let hover = if self.window_mode.get() {
            s.window_at(p)
        } else {
            None
        };
        s.hover.set(hover);
    }

    // ------------------------------------------------------------ outcomes

    fn selection_done(self: &Rc<Self>, idx: usize) {
        let s = &self.screens[idx];
        match self.mode.get() {
            Mode::Area | Mode::Window if !self.waits_for_confirm() => self.action(idx, "capture"),
            Mode::Ocr => self.action(idx, "ocr"),
            _ => {
                s.hud.set(true);
                self.sync(idx);
            }
        }
    }

    /// Screen mode: display `idx` was clicked (or Return pressed over it).
    fn screen_clicked(self: &Rc<Self>, idx: usize) {
        let s = &self.screens[idx];
        let (w, h) = s.logical_size();
        match self.mode.get() {
            Mode::Record => self.action(idx, "record-screen"),
            Mode::Area | Mode::Window if !self.waits_for_confirm() => {
                s.sel.borrow_mut().set_rect(Rect::new(0.0, 0.0, w, h));
                self.action(idx, "capture");
            }
            _ => {
                self.screen_mode.set(false);
                for sc in &self.screens {
                    sc.hover.set(None);
                }
                self.set_active(idx);
                s.sel.borrow_mut().set_rect(Rect::new(0.0, 0.0, w, h));
                self.selection_done(idx);
                self.sync_all();
            }
        }
    }

    /// Switches between taking a screenshot and recording, keeping the selection.
    fn set_kind(&self, mode: Mode) {
        if self.mode.get() == mode || (mode == Mode::Area && self.mode.get() == Mode::Window) {
            return;
        }
        self.mode.set(mode);
        self.tool.set(None);
        if mode == Mode::Record {
            self.lasso_mode.set(false);
            crate::recording::warm_camera(&self.app);
        } else {
            crate::recording::release_camera();
        }
        for s in &self.screens {
            if s.markup.borrow_mut().take().is_some() {
                s.ui.set_markup_visible(false);
                s.ui.set_text_editing(false);
                s.sel.borrow_mut().adjustable = true;
            }
            // A freeform selection can't be recorded.
            if mode == Mode::Record && !s.sel.borrow().lasso.is_empty() {
                s.sel.borrow_mut().clear();
                s.hud.set(false);
            }
        }
        self.sync_all();
    }

    fn window_clicked(self: &Rc<Self>, idx: usize, w: usize) {
        let s = &self.screens[idx];
        let (rect, info) = s.windows[w].clone();
        match self.mode.get() {
            Mode::Record => {
                close();
                crate::capture_flow::record(&self.app, RecordTarget::Window(info.id));
            }
            Mode::Area | Mode::Window if !self.waits_for_confirm() => {
                s.sel.borrow_mut().set_rect(rect);
                self.capture_window(idx, w);
            }
            _ => {
                self.window_mode.set(false);
                for (i, sc) in self.screens.iter().enumerate() {
                    sc.hover.set(None);
                    sc.ui.set_window_mode(false);
                    if i != idx {
                        self.sync(i);
                    }
                }
                self.set_active(idx);
                s.sel.borrow_mut().set_rect(rect);
                if matches!(self.mode.get(), Mode::Area | Mode::Window) && !self.quick_markup() {
                    self.picked.set(Some((idx, w)));
                }
                self.selection_done(idx);
            }
        }
    }

    /// Real window capture (covered parts and the shadow included); the frozen-screen
    /// crop of the selection is the fallback.
    fn capture_window(&self, idx: usize, w: usize) {
        let s = &self.screens[idx];
        let id = s.windows[w].1.id;
        let fallback = s.final_image();
        let scale = s.scale;
        self.remember_area(idx);
        close();
        crate::capture_flow::capture_window_after_overlay(&self.app, id, fallback, scale);
    }

    fn action(self: &Rc<Self>, idx: usize, name: &str) {
        let s = &self.screens[idx];
        let app = self.app.clone();
        match name {
            "cancel" => close(),
            "mode-area" => {
                self.window_mode.set(false);
                self.screen_mode.set(false);
                self.lasso_mode.set(false);
                for sc in &self.screens {
                    sc.hover.set(None);
                }
                self.sync_all();
            }
            "mode-screen" => {
                self.screen_mode.set(!self.screen_mode.get());
                self.window_mode.set(false);
                self.lasso_mode.set(false);
                for sc in &self.screens {
                    sc.hover.set(None);
                }
                self.sync_all();
            }
            "kind-screenshot" => self.set_kind(Mode::Area),
            "kind-record" => self.set_kind(Mode::Record),
            "mode-window" => {
                self.window_mode.set(!self.window_mode.get());
                self.screen_mode.set(false);
                self.lasso_mode.set(false);
                for sc in &self.screens {
                    sc.hover.set(None);
                }
                self.update_hover(idx, s.cursor.get());
                self.sync_all();
            }
            "mode-lasso" => {
                self.lasso_mode.set(!self.lasso_mode.get());
                self.window_mode.set(false);
                self.screen_mode.set(false);
                self.sync_all();
            }
            "toggle-mic" | "toggle-system-audio" | "toggle-clicks" => {
                {
                    let mut settings = app.settings.borrow_mut();
                    let flag = match name {
                        "toggle-mic" => &mut settings.record_microphone,
                        "toggle-system-audio" => &mut settings.record_system_audio,
                        _ => &mut settings.record_show_clicks,
                    };
                    *flag = !*flag;
                }
                app.save_settings();
                self.sync_all();
            }
            "toggle-camera" => {
                let on = {
                    let mut settings = app.settings.borrow_mut();
                    settings.record_camera = !settings.record_camera;
                    settings.record_camera
                };
                app.save_settings();
                if on {
                    crate::recording::warm_camera(&app);
                } else {
                    crate::recording::release_camera();
                }
                self.sync_all();
            }
            "record-screen" => {
                let id = s.capture.info.id;
                close();
                crate::capture_flow::record(&app, RecordTarget::Display(id));
            }
            "confirm" => match self.mode.get() {
                Mode::Record => self.action(idx, "record"),
                Mode::Scroll => self.action(idx, "scroll"),
                Mode::Ocr => self.action(idx, "ocr"),
                _ if self.quick_markup() => self.action(idx, "copy"),
                _ => self.action(idx, "capture"),
            },
            "capture" => {
                // A picked window that wasn't adjusted or marked up: take the real window.
                if let Some((screen, w)) = self.picked.get()
                    && screen == idx
                    && s.markup.borrow().is_none()
                    && s.sel.borrow().rect == s.windows.get(w).map(|(r, _)| *r)
                {
                    self.capture_window(idx, w);
                    return;
                }
                let Some(img) = s.final_image() else { return };
                let scale = s.scale;
                self.remember_area(idx);
                close();
                crate::capture_flow::after_capture(&app, img, scale);
            }
            "copy" => {
                let Some(img) = s.final_image() else { return };
                self.remember_area(idx);
                close();
                crate::capture_flow::copy_and_confirm(&app, &img);
                crate::notice::keep_unsaved(&app, &img);
            }
            "save" => {
                let Some(img) = s.final_image() else { return };
                self.remember_area(idx);
                close();
                crate::capture_flow::save_and_confirm(&app, &img);
            }
            "edit" => {
                let Some(img) = s.final_image() else { return };
                let scale = s.scale;
                self.remember_area(idx);
                close();
                crate::notice::keep_unsaved(&app, &img);
                crate::editor::open_image(&app, img, scale);
            }
            "pin" => {
                let Some(img) = s.final_image() else { return };
                let at = s.desktop_rect().map(|r| (r.x, r.y));
                close();
                crate::pin::pin_image_at(&app, img, at);
            }
            "ocr" => {
                let Some(img) = s.base_crop() else { return };
                // Text boxes aren't screenshot areas: "Capture last area again" keeps its own.
                close();
                crate::capture_flow::recognize_and_copy(&app, img);
            }
            "record" => {
                let Some(r) = s.desktop_rect() else { return };
                let id = s.capture.info.id;
                self.remember_area(idx);
                close();
                crate::capture_flow::record(
                    &app,
                    RecordTarget::Region {
                        display: id,
                        x: r.x.round() as i32,
                        y: r.y.round() as i32,
                        width: r.width.round() as u32,
                        height: r.height.round() as u32,
                    },
                );
            }
            "scroll" => {
                let Some(r) = s.sel.borrow().rect else { return };
                let info = s.capture.info.clone();
                let scale = s.scale;
                close();
                crate::capture_flow::start_scrolling(&app, info, r, scale);
            }
            other => log::debug!("overlay: unknown action {other}"),
        }
    }

    fn pick_color(&self, idx: usize, p: Point) {
        let s = &self.screens[idx];
        let img = &s.capture.image;
        let x = ((p.x * s.scale) as u32).min(img.width().saturating_sub(1));
        let y = ((p.y * s.scale) as u32).min(img.height().saturating_sub(1));
        let pixel = *img.get_pixel(x, y);
        let hex = selection::hex(pixel);
        close();
        match crate::clipboard::copy_text(&hex) {
            Ok(()) => crate::toast::show_with_swatch(
                &format!("Copied {hex}"),
                Some(slint::Color::from_rgb_u8(
                    pixel.0[0], pixel.0[1], pixel.0[2],
                )),
            ),
            Err(e) => crate::toast::show_error(&format!("Copy failed: {e}")),
        }
    }

    /// Stores the selection for "Capture last area again" (always) and for pre-selecting
    /// it next time ("Remember the last area").
    fn remember_area(&self, idx: usize) {
        let Some(r) = self.screens[idx].desktop_rect() else {
            return;
        };
        let mut settings = self.app.settings.borrow_mut();
        settings.last_area = Some([
            r.x.round() as i32,
            r.y.round() as i32,
            r.width.round() as i32,
            r.height.round() as i32,
        ]);
        drop(settings);
        self.app.save_settings();
    }

    // --------------------------------------------------------- quick markup

    fn select_tool(&self, tool: Option<Tool>) {
        let tool = if self.tool.get() == tool { None } else { tool };
        self.tool.set(tool);
        self.sync_all();
    }

    fn cycle_color(&self) {
        let palette = Color::PALETTE;
        let i = palette
            .iter()
            .position(|c| *c == self.color.get())
            .map_or(0, |i| (i + 1) % palette.len());
        self.color.set(palette[i]);
        for s in &self.screens {
            s.ui.set_tool_color(slint_color(palette[i]));
        }
    }

    fn style(&self, scale: f32) -> Style {
        let width = self.app.settings.borrow().default_stroke_width.max(1.0);
        Style {
            stroke: self.color.get(),
            width: width * scale,
            ..Style::default()
        }
    }

    fn ensure_markup(&self, idx: usize) {
        let s = &self.screens[idx];
        if s.markup.borrow().is_some() {
            return;
        }
        let Some(base) = s.base_crop() else { return };
        let mut doc = Document::new(base);
        doc.state.scale_factor = s.scale;
        *s.markup.borrow_mut() = Some(Markup {
            doc,
            renderer: snaptern_render::CanvasRenderer::new(),
            drawing: None,
            text_at: None,
            history: History::new(100),
            before: None,
        });
        s.sel.borrow_mut().adjustable = false;
    }

    fn markup_press(&self, idx: usize, p: Point) {
        let Some(tool) = self.tool.get() else { return };
        let s = &self.screens[idx];
        self.ensure_markup(idx);
        let q = s.to_crop(p);
        let style = self.style(s.scale);
        let mut markup = s.markup.borrow_mut();
        let Some(m) = markup.as_mut() else { return };
        let shape = match tool {
            Tool::Arrow => Shape::Arrow {
                from: q,
                to: q,
                control: None,
                double_headed: false,
            },
            Tool::Rect => Shape::Rect {
                rect: Rect::new(q.x, q.y, 0.0, 0.0),
                corner_radius: crate::editor::rect_corner_radius(style.width).max(12.0 * s.scale),
            },
            Tool::Pen => Shape::Freehand { points: vec![q] },
            Tool::Blur => Shape::Blur {
                rect: Rect::new(q.x, q.y, 0.0, 0.0),
                radius: 10.0 * s.scale,
            },
            Tool::Counter => {
                m.history.record(&m.doc.state);
                m.doc.add(
                    Shape::Counter {
                        center: q,
                        number: 0,
                        radius: 14.0 * s.scale,
                    },
                    style,
                );
                drop(markup);
                self.render_markup(idx);
                return;
            }
            Tool::Text => {
                m.text_at = Some(q);
                drop(markup);
                s.ui.set_text_x(p.x);
                s.ui.set_text_y(p.y);
                s.ui.set_text_editing(false);
                s.ui.set_text_editing(true);
                self.sync(idx);
                return;
            }
        };
        m.before = Some(m.doc.state.clone());
        let id = m.doc.add(shape, style);
        m.drawing = Some((id, q));
        drop(markup);
        self.render_markup(idx);
    }

    fn markup_drag(&self, idx: usize, p: Point, shift: bool) {
        let s = &self.screens[idx];
        let mut q = s.to_crop(p);
        {
            let mut markup = s.markup.borrow_mut();
            let Some(m) = markup.as_mut() else { return };
            let Some((id, start)) = m.drawing else { return };
            let Some(a) = m.doc.get_mut(id) else { return };
            match &mut a.shape {
                Shape::Arrow { to, .. } => {
                    if shift {
                        q = snap_angle(start, q);
                    }
                    *to = q;
                }
                Shape::Rect { rect, .. } | Shape::Blur { rect, .. } => {
                    if shift {
                        let side = (q.x - start.x).abs().max((q.y - start.y).abs());
                        q = Point::new(
                            start.x + side * (q.x - start.x).signum(),
                            start.y + side * (q.y - start.y).signum(),
                        );
                    }
                    *rect = Rect::from_points(start, q);
                }
                Shape::Freehand { points }
                    if points.last().is_none_or(|l| l.distance(q) >= 1.5) =>
                {
                    points.push(q);
                }
                _ => {}
            }
        }
        self.render_markup(idx);
    }

    fn markup_release(&self, idx: usize) {
        let s = &self.screens[idx];
        {
            let mut markup = s.markup.borrow_mut();
            let Some(m) = markup.as_mut() else { return };
            if let Some((id, _)) = m.drawing.take() {
                let tiny = m.doc.get(id).is_some_and(|a| {
                    let b = a.bounds().inflate(-(a.style.width / 2.0 + 1.0));
                    b.width < 3.0 && b.height < 3.0
                });
                if tiny {
                    m.doc.remove(id);
                    m.before = None;
                } else if let Some(before) = m.before.take() {
                    m.history.record(&before);
                }
            }
        }
        self.render_markup(idx);
    }

    fn commit_text(&self, idx: usize, text: &str) {
        let s = &self.screens[idx];
        s.ui.set_text_editing(false);
        s.ui.invoke_refocus();
        let style = self.style(s.scale);
        {
            let mut markup = s.markup.borrow_mut();
            let Some(m) = markup.as_mut() else { return };
            let Some(origin) = m.text_at.take() else {
                return;
            };
            if text.trim().is_empty() {
                return;
            }
            m.history.record(&m.doc.state);
            m.doc.add(
                Shape::Text {
                    origin,
                    text: text.to_string(),
                    font_size: TEXT_SIZE * s.scale,
                    bold: true,
                    align: TextAlign::Left,
                    background: None,
                },
                Style {
                    fill: Some(style.stroke),
                    ..style
                },
            );
        }
        self.render_markup(idx);
    }

    fn cancel_text(&self, idx: usize) {
        let s = &self.screens[idx];
        s.ui.set_text_editing(false);
        s.ui.invoke_refocus();
        if let Some(m) = s.markup.borrow_mut().as_mut() {
            m.text_at = None;
        }
    }

    /// Cmd/Ctrl+Z (`redo` with Shift) in the quick markup. Returns whether it applied.
    fn markup_undo(&self, idx: usize, redo: bool) -> bool {
        let s = &self.screens[idx];
        let changed = {
            let mut markup = s.markup.borrow_mut();
            let Some(m) = markup.as_mut() else {
                return false;
            };
            if m.drawing.is_some() {
                return false;
            }
            let Markup { history, doc, .. } = m;
            if redo {
                history.redo(&mut doc.state)
            } else {
                history.undo(&mut doc.state)
            }
        };
        if changed {
            self.render_markup(idx);
        }
        changed
    }

    /// Backspace/Delete in the quick markup: removes the newest mark (undoable).
    fn markup_delete_last(&self, idx: usize) -> bool {
        let s = &self.screens[idx];
        {
            let mut markup = s.markup.borrow_mut();
            let Some(m) = markup.as_mut() else {
                return false;
            };
            let Some(last) = m.doc.state.annotations.last().map(|a| a.id) else {
                return false;
            };
            if m.drawing.is_some() {
                return false;
            }
            m.history.record(&m.doc.state);
            m.doc.remove(last);
        }
        self.render_markup(idx);
        true
    }

    fn render_markup(&self, idx: usize) {
        let s = &self.screens[idx];
        let mut markup = s.markup.borrow_mut();
        let Some(m) = markup.as_mut() else { return };
        let (w, h) = m.doc.base.dimensions();
        let img = m.renderer.frame(
            &m.doc,
            snaptern_render::Viewport {
                source: m.doc.canvas_rect(),
                width: w,
                height: h,
            },
            None,
            None,
        );
        s.ui.set_markup(crate::imaging::to_slint(img));
        s.ui.set_markup_visible(true);
        drop(markup);
        self.sync(idx);
    }

    // ---------------------------------------------------------- UI syncing

    fn sync_all(&self) {
        for i in 0..self.screens.len() {
            self.sync(i);
        }
    }

    /// Pushes the state of screen `idx` to its window.
    fn sync(&self, idx: usize) {
        let s = &self.screens[idx];
        let ui = &s.ui;
        let sel = s.sel.borrow();
        let cursor = s.cursor.get();
        let tool = self.tool.get();
        let window_mode = self.window_mode.get();
        let physical = self.app.settings.borrow().use_physical_pixels;

        let mode = self.mode.get();
        let screen_mode = self.screen_mode.get();
        ui.set_mode(mode as i32);
        ui.set_window_mode(window_mode);
        ui.set_screen_mode(screen_mode);
        ui.set_lasso_mode(self.lasso_mode.get());
        ui.set_can_switch_kind(matches!(mode, Mode::Area | Mode::Window | Mode::Record));
        ui.set_primary_capture(matches!(mode, Mode::Area | Mode::Window) && !self.quick_markup());
        // The bar follows the pointer; before it moves, it shows on the first display.
        let pointer_somewhere = self.screens.iter().any(|s| s.inside.get());
        ui.set_bar_visible(s.inside.get() || (!pointer_somewhere && idx == 0));
        ui.set_dragging(sel.is_dragging());
        ui.set_grip_visible(
            sel.grip_visible() && s.hud.get() && s.markup.borrow().is_none() && tool.is_none(),
        );
        if self.mode.get() == Mode::Record {
            let settings = self.app.settings.borrow();
            let system_audio = crate::settings_window::system_audio_support().is_ok();
            ui.set_record_mic(settings.record_microphone);
            ui.set_system_audio_supported(system_audio);
            ui.set_record_system_audio(settings.record_system_audio && system_audio);
            ui.set_clicks_supported(snaptern_capture::cursor_tracking_supported());
            ui.set_record_clicks(settings.record_show_clicks);
            ui.set_camera_supported(snaptern_capture::camera_supported());
            ui.set_record_camera(settings.record_camera);
        }
        let has_sel = sel.rect.is_some() && s.hud.get();
        let hint = if has_sel && tool.is_some() {
            "Draw inside  ·  Drag outside for a new area"
        } else {
            hint(
                mode,
                ui.get_windows_available(),
                window_mode,
                screen_mode,
                has_sel,
            )
        };
        ui.set_hint(hint.into());
        ui.set_pointer_inside(s.inside.get());
        ui.set_cursor_x(cursor.x);
        ui.set_cursor_y(cursor.y);
        ui.set_tool(tool.map_or(-1, |t| t as i32));

        match sel.rect {
            Some(r) => {
                ui.set_has_selection(true);
                ui.set_sel_x(r.x);
                ui.set_sel_y(r.y);
                ui.set_sel_w(r.width);
                ui.set_sel_h(r.height);
                let (w, h) = if physical {
                    (
                        (r.width * s.scale).round() as i64,
                        (r.height * s.scale).round() as i64,
                    )
                } else {
                    (r.width.round() as i64, r.height.round() as i64)
                };
                ui.set_size_label(format!("{w} × {h}").into());
            }
            None => {
                ui.set_has_selection(false);
                ui.set_size_label("".into());
            }
        }
        ui.set_selecting(sel.is_creating());
        ui.set_adjustable(sel.adjustable);
        ui.set_hud_visible(s.hud.get() && sel.rect.is_some() && !sel.is_dragging());
        let (w, h) = s.logical_size();
        if sel.lasso.len() >= 2 {
            ui.set_lasso_outline(selection::polygon_path(&sel.lasso).into());
            ui.set_dim_path(selection::dim_outside_path(w, h, &sel.lasso).into());
        } else {
            ui.set_lasso_outline("".into());
            ui.set_dim_path("".into());
        }

        // Hovered display (Screen mode) or window.
        let (lw, lh) = s.logical_size();
        if screen_mode && s.inside.get() {
            ui.set_hover_visible(true);
            ui.set_hover_x(0.0);
            ui.set_hover_y(0.0);
            ui.set_hover_w(lw);
            ui.set_hover_h(lh);
            let info = &s.capture.info;
            let (dw, dh) = if physical {
                s.capture.image.dimensions()
            } else {
                (info.width, info.height)
            };
            let name = if self.screens.len() > 1 {
                info.name.as_str()
            } else {
                ""
            };
            ui.set_hover_label(format!("{name}  {dw} × {dh}").trim().into());
        } else {
            match s.hover.get().and_then(|i| s.windows.get(i)) {
                Some((r, info)) if sel.rect.is_none() => {
                    ui.set_hover_visible(true);
                    ui.set_hover_x(r.x);
                    ui.set_hover_y(r.y);
                    ui.set_hover_w(r.width);
                    ui.set_hover_h(r.height);
                    let name = if info.app_name.is_empty() {
                        info.title.clone()
                    } else {
                        info.app_name.clone()
                    };
                    let (ww, wh) = if physical {
                        (
                            (info.width as f32 * s.scale) as u32,
                            (info.height as f32 * s.scale) as u32,
                        )
                    } else {
                        (info.width, info.height)
                    };
                    ui.set_hover_label(format!("{name}  {ww} × {wh}").trim().into());
                }
                _ => ui.set_hover_visible(false),
            }
        }

        // Cursor shape.
        let over_sel = sel.rect.is_some_and(|r| r.contains(cursor));
        let cursor_kind = if self.mode.get() == Mode::Color {
            CursorKind::Crosshair as i32
        } else if tool.is_some() && over_sel {
            if tool == Some(Tool::Text) {
                7
            } else {
                CursorKind::Crosshair as i32
            }
        } else if window_mode || screen_mode {
            CursorKind::Arrow as i32
        } else if let Some(kind) = sel.drag_cursor() {
            kind as i32
        } else if self.space.get() && s.hud.get() && sel.rect.is_some() && sel.adjustable {
            CursorKind::Move as i32
        } else if s.hud.get() && !sel.is_dragging() {
            sel.cursor_at(cursor) as i32
        } else {
            CursorKind::Crosshair as i32
        };
        ui.set_cursor_kind(cursor_kind);

        // Loupe.
        let loupe = match self.mode.get() {
            Mode::Color => true,
            _ => !window_mode && !screen_mode && !s.hud.get() && s.markup.borrow().is_none(),
        };
        ui.set_loupe_visible(loupe);
        if loupe {
            let img = &s.capture.image;
            let (iw, ih) = (img.width() as i32, img.height() as i32);
            let px = ((cursor.x * s.scale) as i32).clamp(0, iw - 1);
            let py = ((cursor.y * s.scale) as i32).clamp(0, ih - 1);
            let half = LOUPE_CELLS / 2;
            let cx = (px - half).clamp(0, (iw - LOUPE_CELLS).max(0));
            let cy = (py - half).clamp(0, (ih - LOUPE_CELLS).max(0));
            ui.set_clip_x(cx);
            ui.set_clip_y(cy);
            ui.set_center_dx(px - cx);
            ui.set_center_dy(py - cy);
            let pixel = *img.get_pixel(px as u32, py as u32);
            ui.set_hex(selection::hex(pixel).into());
            ui.set_hex_color(slint::Color::from_rgb_u8(
                pixel.0[0], pixel.0[1], pixel.0[2],
            ));
            let coords = if physical {
                format!("{px}, {py}")
            } else {
                format!("{}, {}", cursor.x.round() as i32, cursor.y.round() as i32)
            };
            ui.set_coords(coords.into());
        }
    }
}

fn hint(
    mode: Mode,
    windows: bool,
    window_mode: bool,
    screen_mode: bool,
    has_selection: bool,
) -> &'static str {
    match mode {
        Mode::Color => "Click to copy the color",
        _ if window_mode => "Click a window  ·  Space for area",
        _ if screen_mode && mode == Mode::Record => "Click the display to record",
        _ if screen_mode => "Click the display to capture",
        Mode::Scroll => "Select the area that scrolls",
        Mode::Record if has_selection => "Return to record  ·  Drag for a new area",
        _ if has_selection => "Return to capture  ·  Drag for a new area",
        Mode::Ocr => "Select the text to copy",
        Mode::Record if windows => "Drag to record an area  ·  Click a window",
        Mode::Record => "Drag to record an area  ·  Enter for full screen",
        Mode::Area | Mode::Window if windows => "Drag to select  ·  Click a window",
        Mode::Area | Mode::Window => "Drag to select  ·  Shift for square",
    }
}

/// Whether a press on screen `idx` at `p` completes a double-click with `last`.
fn is_double_click(last: Option<(std::time::Instant, Point, usize)>, idx: usize, p: Point) -> bool {
    last.is_some_and(|(at, q, screen)| {
        screen == idx && at.elapsed() <= DOUBLE_CLICK && q.distance(p) <= selection::MIN_DRAG
    })
}

/// Snaps the end point to 45° steps (Shift while drawing arrows).
fn snap_angle(start: Point, p: Point) -> Point {
    let (dx, dy) = (p.x - start.x, p.y - start.y);
    let len = (dx * dx + dy * dy).sqrt();
    let step = std::f32::consts::FRAC_PI_4;
    let angle = (dy.atan2(dx) / step).round() * step;
    Point::new(start.x + len * angle.cos(), start.y + len * angle.sin())
}

pub fn slint_color(c: Color) -> slint::Color {
    slint::Color::from_argb_u8(c.a, c.r, c.g, c.b)
}

/// Makes the window cover `info`'s display, above everything (incl. the menu bar).
///
/// Slint creates the winit window on the next event-loop turn after the first `show()`, so
/// a fresh overlay usually has none yet and we wait for it. Never fall back to Slint's
/// fullscreen on macOS: that is native fullscreen, which opens a new Space with an animation.
fn cover_display(ui: &OverlayWindow, info: &snaptern_capture::DisplayInfo, physical: (u32, u32)) {
    use slint::winit_030::WinitWindowAccessor;
    if let Some(inset) = ui
        .window()
        .with_winit_window(|w| cover_winit_window(w, info, physical))
    {
        ui.set_bottom_inset(inset);
        return;
    }
    let weak = ui.as_weak();
    let info = info.clone();
    let spawned = slint::spawn_local(async move {
        let Some(ui) = weak.upgrade() else { return };
        match ui.window().winit_window().await {
            Ok(w) => ui.set_bottom_inset(cover_winit_window(&w, &info, physical)),
            Err(e) => {
                log::warn!("overlay has no winit window ({e})");
                #[cfg(not(target_os = "macos"))]
                ui.window().set_fullscreen(true);
            }
        }
    });
    if let Err(e) = spawned {
        log::warn!("could not wait for the overlay window ({e})");
    }
}

/// Returns the logical height at the bottom of the display that the overlay's controls stay
/// above (the taskbar on Windows).
fn cover_winit_window(
    w: &slint::winit_030::winit::window::Window,
    info: &snaptern_capture::DisplayInfo,
    physical: (u32, u32),
) -> f32 {
    let target = w.available_monitors().find(|m| {
        if m.name().is_some_and(|n| !n.is_empty() && n == info.name) {
            return true;
        }
        let pos = m.position().to_logical::<f64>(m.scale_factor());
        let same_pos = (pos.x - info.x as f64).abs() < 2.0 && (pos.y - info.y as f64).abs() < 2.0;
        let same_size = (m.size().width, m.size().height) == physical;
        same_pos && (same_size || info.name.is_empty())
    });
    // Not simple fullscreen: its hidden menu bar and Dock are app-wide and stayed hidden in
    // the editor after the overlay closed. A window level above both leaves them alone.
    #[cfg(target_os = "macos")]
    {
        if let Some(m) = &target {
            w.set_outer_position(m.position());
            let _ = w.request_inner_size(m.size());
        }
        raise_above_menu_bar(w);
    }
    // Not fullscreen either: the graphics driver turns an OpenGL window that covers a whole
    // monitor into exclusive fullscreen, which blanks every display for a moment when the
    // overlay opens and again when it closes. One pixel row short of the monitor it stays an
    // ordinary composited window; the frozen screen is still drawn at full size, so that row
    // (the bottom edge of the taskbar) is all that isn't covered.
    // Being short of the monitor also means the shell no longer sees a fullscreen window and
    // keeps the taskbar above the overlay, so it is told explicitly. The taskbar's height is
    // returned as well, so the bottom bar stays visible should the taskbar stay on top anyway.
    #[cfg(target_os = "windows")]
    let bottom_inset = {
        crate::window_flags::disable_transitions(w);
        crate::window_flags::mark_fullscreen(w);
        match target.or_else(|| w.current_monitor()) {
            Some(m) => {
                let size = m.size();
                w.set_outer_position(m.position());
                let _ = w.request_inner_size(slint::winit_030::winit::dpi::PhysicalSize::new(
                    size.width,
                    size.height.saturating_sub(1).max(1),
                ));
                crate::window_flags::bottom_inset(&m)
            }
            None => {
                w.set_fullscreen(Some(
                    slint::winit_030::winit::window::Fullscreen::Borderless(None),
                ));
                0.0
            }
        }
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    w.set_fullscreen(Some(
        slint::winit_030::winit::window::Fullscreen::Borderless(target),
    ));
    w.focus_window();
    #[cfg(target_os = "windows")]
    return bottom_inset;
    #[cfg(not(target_os = "windows"))]
    0.0
}

/// Puts the window above the menu bar and Dock, on whichever Space is active (including a
/// fullscreen app's), so showing it never switches Spaces.
#[cfg(target_os = "macos")]
fn raise_above_menu_bar(w: &slint::winit_030::winit::window::Window) {
    use objc2_app_kit::{NSScreenSaverWindowLevel, NSView, NSWindowCollectionBehavior};
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = w.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return;
    };
    // SAFETY: winit hands out the live NSView of this window; we're on the main thread.
    let view: &NSView = unsafe { h.ns_view.cast().as_ref() };
    let Some(window) = view.window() else { return };
    window.setLevel(NSScreenSaverWindowLevel);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
}

/// Logical height of the strip the menu bar or the camera notch takes at the top of `info`'s
/// display, whichever is taller, so overlay controls can sit below it.
#[cfg(target_os = "macos")]
fn menu_bar_height(info: &snaptern_capture::DisplayInfo) -> f32 {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSScreen;
    const FALLBACK: f32 = 38.0;
    let Some(mtm) = MainThreadMarker::new() else {
        return FALLBACK;
    };
    let screens = NSScreen::screens(mtm);
    // Cocoa measures y upwards from the bottom of the primary (first) screen.
    let Some(primary_h) = screens.iter().next().map(|s| s.frame().size.height) else {
        return FALLBACK;
    };
    let cocoa_y = primary_h - (info.y as f64 + info.height as f64);
    let close = |a: f64, b: f64| (a - b).abs() < 1.0;
    screens
        .iter()
        .find(|s| {
            let f = s.frame();
            close(f.origin.x, info.x as f64)
                && close(f.origin.y, cocoa_y)
                && close(f.size.width, info.width as f64)
                && close(f.size.height, info.height as f64)
        })
        .map(|s| {
            let (f, v) = (s.frame(), s.visibleFrame());
            let menu_bar = (f.origin.y + f.size.height) - (v.origin.y + v.size.height);
            menu_bar.max(s.safeAreaInsets().top) as f32
        })
        .unwrap_or(FALLBACK)
}

/// Moves the OS cursor (arrow-key nudging). Not possible on Wayland; there only the
/// overlay's own crosshair moves.
fn warp_cursor(win: &slint::Window, p: Point) {
    use slint::winit_030::{WinitWindowAccessor, winit};
    win.with_winit_window(|w| {
        let _ = w.set_cursor_position(winit::dpi::LogicalPosition::new(p.x as f64, p.y as f64));
    });
}

// ------------------------------------------------------------------ shots

fn demo_session(app: &Rc<App>, mode: Mode, windows: Vec<WindowInfo>) -> Option<Rc<Session>> {
    let info = snaptern_capture::DisplayInfo {
        id: 1,
        name: "Demo".into(),
        x: 0,
        y: 0,
        width: 900,
        height: 600,
        scale_factor: 2.0,
        primary: true,
    };
    let capture = DisplayCapture {
        info,
        image: crate::shots::demo_image(1800, 1200),
    };
    Session::new(app, mode, vec![capture], windows, false).ok()
}

/// One area capture for `--memory-probe` (memprobe.rs): freezes `capture`, selects most of
/// it and confirms, as the user does with the mouse.
pub(crate) fn probe_capture(app: &Rc<App>, capture: DisplayCapture) {
    let (w, h) = (capture.info.width as f32, capture.info.height as f32);
    let Ok(s) = Session::new(app, Mode::Area, vec![capture], Vec::new(), false) else {
        return;
    };
    SESSION.with(|slot| *slot.borrow_mut() = Some(s.clone()));
    crate::shots::draw(s.screens[0].ui.window(), w as u32, h as u32);
    drag(&s, (w * 0.1, h * 0.1), (w * 0.9, h * 0.9), true);
    crate::shots::draw(s.screens[0].ui.window(), w as u32, h as u32);
    s.action(0, "capture");
}

fn drag(s: &Rc<Session>, from: (f32, f32), to: (f32, f32), release: bool) {
    s.pointer(0, 2, 0, Point::new(from.0, from.1), false);
    s.pointer(0, 0, 0, Point::new(from.0, from.1), false);
    let steps = 8;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let p = Point::new(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
        s.pointer(0, 2, 0, p, false);
    }
    if release {
        s.pointer(0, 1, 0, Point::new(to.0, to.1), false);
    }
}

/// Demo states for `--screenshots` (see shots.rs).
pub fn shots(app: &Rc<App>, shot: crate::shots::Shot) {
    // Selecting: crosshair selection in progress with loupe and size label.
    if let Some(s) = demo_session(app, Mode::Area, Vec::new()) {
        drag(&s, (190.0, 150.0), (560.0, 372.0), false);
        shot("overlay-select", s.screens[0].ui.window(), 900, 600);
    }

    // Released: the area waits for Return, a double-click or Capture.
    if let Some(s) = demo_session(app, Mode::Area, Vec::new()) {
        drag(&s, (190.0, 150.0), (560.0, 372.0), true);
        s.pointer(0, 2, 0, Point::new(470.0, 250.0), false);
        shot("overlay-confirm", s.screens[0].ui.window(), 900, 600);
    }

    // Quick markup: finished selection, HUD toolbar and a few annotations.
    let previous = app.settings.borrow().after_capture;
    app.settings.borrow_mut().after_capture = AfterCapture::QuickMarkup;
    if let Some(s) = demo_session(app, Mode::Area, Vec::new()) {
        drag(&s, (170.0, 110.0), (700.0, 430.0), true);
        s.select_tool(Some(Tool::Rect));
        drag(&s, (240.0, 168.0), (480.0, 222.0), true);
        s.select_tool(Some(Tool::Arrow));
        drag(&s, (620.0, 360.0), (490.0, 230.0), true);
        s.select_tool(Some(Tool::Counter));
        drag(&s, (230.0, 300.0), (230.0, 300.0), true);
        drag(&s, (230.0, 350.0), (230.0, 350.0), true);
        s.select_tool(Some(Tool::Arrow));
        s.screens[0].cursor.set(Point::new(600.0, 300.0));
        s.sync(0);
        shot("overlay-markup", s.screens[0].ui.window(), 900, 600);
    }
    app.settings.borrow_mut().after_capture = previous;

    // Window mode: hovering a window highlights it.
    let demo_window = WindowInfo {
        id: 7,
        title: "Notes".into(),
        app_name: "Notes".into(),
        x: 112,
        y: 75,
        width: 675,
        height: 450,
    };
    if let Some(s) = demo_session(app, Mode::Window, vec![demo_window]) {
        s.pointer(0, 2, 0, Point::new(420.0, 300.0), false);
        shot("overlay-window", s.screens[0].ui.window(), 900, 600);
    }

    // Color picker: loupe only.
    if let Some(s) = demo_session(app, Mode::Color, Vec::new()) {
        s.pointer(0, 2, 0, Point::new(126.0, 82.0), false);
        shot("overlay-color", s.screens[0].ui.window(), 900, 600);
    }

    // Remembered area: the previous selection is ready to take with Return.
    if let Some(s) = demo_session(app, Mode::Area, Vec::new()) {
        s.preselect(Rect::new(240.0, 160.0, 420.0, 260.0));
        shot("overlay-last-area", s.screens[0].ui.window(), 900, 600);
    }

    // The remembered area filled the screen: a drag inside it draws a new one.
    app.settings.borrow_mut().after_capture = AfterCapture::QuickMarkup;
    if let Some(s) = demo_session(app, Mode::Area, Vec::new()) {
        s.preselect(Rect::new(0.0, 0.0, 900.0, 600.0));
        shot("overlay-full-area", s.screens[0].ui.window(), 900, 600);
        drag(&s, (260.0, 170.0), (640.0, 400.0), true);
        s.pointer(0, 2, 0, Point::new(450.0, 285.0), false);
        shot("overlay-redraw", s.screens[0].ui.window(), 900, 600);
    }
    app.settings.borrow_mut().after_capture = previous;

    // Screen mode: the display under the pointer is highlighted.
    if let Some(s) = demo_session(app, Mode::Area, Vec::new()) {
        s.action(0, "mode-screen");
        s.pointer(0, 2, 0, Point::new(450.0, 300.0), false);
        shot("overlay-screen", s.screens[0].ui.window(), 900, 600);
    }

    // Record: the bar before a selection, then area selected, record HUD. The demo shows
    // the camera toggle whether or not this machine has a webcam.
    if let Some(s) = demo_session(app, Mode::Record, Vec::new()) {
        let camera = |s: &Session| {
            for sc in &s.screens {
                sc.ui.set_camera_supported(true);
                sc.ui.set_record_camera(true);
            }
        };
        s.pointer(0, 2, 0, Point::new(450.0, 300.0), false);
        camera(&s);
        shot("overlay-record-bar", s.screens[0].ui.window(), 900, 600);
        drag(&s, (220.0, 140.0), (680.0, 420.0), true);
        camera(&s);
        shot("overlay-record", s.screens[0].ui.window(), 900, 600);
    }

    crate::capture_flow::shots(app, shot);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(windows: Vec<WindowInfo>) -> (Rc<App>, Rc<Session>) {
        let _ = crate::shots::install_platform();
        let app = App::for_tests();
        let s = demo_session(&app, Mode::Area, windows).expect("overlay");
        (app, s)
    }

    #[test]
    fn a_drawn_area_waits_for_confirmation() {
        let (_app, s) = session(Vec::new());
        assert!(s.waits_for_confirm(), "on by default");
        drag(&s, (100.0, 100.0), (400.0, 300.0), true);
        let sc = &s.screens[0];
        assert_eq!(
            sc.sel.borrow().rect,
            Some(Rect::new(100.0, 100.0, 300.0, 200.0))
        );
        assert!(sc.hud.get(), "the selection stays with its toolbar");
        assert!(sc.ui.get_primary_capture());
        assert!(sc.ui.get_hint().contains("Return to capture"));

        // A click inside keeps it and arms a double-click there.
        s.pointer(0, 0, 0, Point::new(200.0, 200.0), false);
        s.pointer(0, 1, 0, Point::new(200.0, 200.0), false);
        assert_eq!(
            sc.sel.borrow().rect,
            Some(Rect::new(100.0, 100.0, 300.0, 200.0))
        );
        let last = s.last_click.get();
        assert!(is_double_click(last, 0, Point::new(201.0, 202.0)));
        assert!(
            !is_double_click(last, 0, Point::new(260.0, 200.0)),
            "too far"
        );
        assert!(
            !is_double_click(last, 1, Point::new(200.0, 200.0)),
            "other display"
        );
        let old = last.map(|(at, q, i)| (at - Duration::from_secs(1), q, i));
        assert!(
            !is_double_click(old, 0, Point::new(200.0, 200.0)),
            "too slow"
        );
    }

    #[test]
    fn a_clicked_window_waits_and_is_taken_as_a_window() {
        let window = WindowInfo {
            id: 7,
            title: "Notes".into(),
            app_name: "Notes".into(),
            x: 100,
            y: 80,
            width: 500,
            height: 300,
        };
        let (_app, s) = session(vec![window]);
        s.pointer(0, 2, 0, Point::new(300.0, 200.0), false);
        s.pointer(0, 0, 0, Point::new(300.0, 200.0), false);
        s.pointer(0, 1, 0, Point::new(300.0, 200.0), false);
        let sc = &s.screens[0];
        assert_eq!(
            sc.sel.borrow().rect,
            Some(Rect::new(100.0, 80.0, 500.0, 300.0))
        );
        assert!(sc.hud.get());
        assert_eq!(s.picked.get(), Some((0, 0)));

        // Adjusting it makes it a plain area again.
        s.key(
            0,
            &char::from(slint::platform::Key::RightArrow).to_string(),
            false,
            false,
        );
        assert_eq!(s.picked.get(), None);
    }

    #[test]
    fn capture_right_away_when_waiting_is_off() {
        let (app, s) = session(Vec::new());
        app.settings.borrow_mut().confirm_area = false;
        assert!(!s.waits_for_confirm());
        app.settings.borrow_mut().after_capture = AfterCapture::QuickMarkup;
        assert!(s.waits_for_confirm(), "Quick Markup always waits");
    }
}
