//! Floating always-on-top pinned screenshots. Owner: capture-ux agent.

use crate::PinWindow;
use crate::app::App;
use crate::window_flags::{Flags, with_flags};
use slint::ComponentHandle;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// Transparent margin around the image that holds the drop shadow.
const MARGIN: f32 = 16.0;
const MIN_SIDE: f32 = 48.0;

struct Pin {
    id: u64,
    window: PinWindow,
    image: Rc<image::RgbaImage>,
    /// Displayed image size (logical px) at zoom 1.
    base: (f32, f32),
    /// HiDPI scale of the capture (physical pixels per point), for the editor.
    scale: f32,
    zoom: Cell<f32>,
    label_timer: slint::Timer,
}

thread_local! {
    static PINS: RefCell<Vec<Rc<Pin>>> = const { RefCell::new(Vec::new()) };
    static NEXT_ID: Cell<u64> = const { Cell::new(1) };
    static HINT_SHOWN: Cell<bool> = const { Cell::new(false) };
}

/// Pins `image` as a floating window near the top-left of the display under the cursor.
pub fn pin_image(app: &Rc<App>, image: image::RgbaImage) {
    pin_image_at(app, image, None);
}

/// Pins `image`; `at` is where its top-left corner goes (logical desktop coordinates),
/// e.g. right over the area it was captured from.
pub fn pin_image_at(app: &Rc<App>, image: image::RgbaImage, at: Option<(f32, f32)>) {
    let Ok(window) = with_flags(Flags::HUD, PinWindow::new) else {
        return;
    };
    // Physical capture pixels → logical size; fit within 70% of the display.
    let display = crate::capture_flow::display_under_cursor();
    let scale = display.as_ref().map_or(1.0, |d| d.scale_factor.max(1.0));
    let (iw, ih) = (image.width() as f32 / scale, image.height() as f32 / scale);
    let fit = display.as_ref().map_or(1.0, |d| {
        (d.width as f32 * 0.7 / iw)
            .min(d.height as f32 * 0.7 / ih)
            .min(1.0)
    });
    let base = (iw * fit, ih * fit);
    window.set_image(crate::imaging::to_slint(&image));
    window.set_margin(MARGIN);
    let id = NEXT_ID.with(|n| n.replace(n.get() + 1));
    let pin = Rc::new(Pin {
        id,
        window,
        image: Rc::new(image),
        base,
        scale,
        zoom: Cell::new(1.0),
        label_timer: slint::Timer::default(),
    });
    apply_size(&pin);
    if let Some((x, y)) = at.filter(|_| fit >= 1.0) {
        pin.window
            .window()
            .set_position(slint::LogicalPosition::new(x - MARGIN, y - MARGIN));
    } else if let Some(d) = display {
        let offset = 24.0 * ((id % 6) as f32);
        pin.window
            .window()
            .set_position(slint::LogicalPosition::new(
                d.x as f32 + 80.0 + offset,
                d.y as f32 + 80.0 + offset,
            ));
    }
    wire(app, &pin);
    if let Err(e) = with_flags(Flags::HUD, || pin.window.show()) {
        log::warn!("pin: {e}");
        return;
    }
    PINS.with(|p| p.borrow_mut().push(pin));
    if !HINT_SHOWN.with(|h| h.replace(true)) {
        crate::toast::show_info(
            "Drag to move · scroll to resize · Alt+scroll for opacity · right-click for more",
        );
    }
}

fn apply_size(pin: &Pin) {
    let z = pin.zoom.get();
    let w = (pin.base.0 * z).max(MIN_SIDE) + 2.0 * MARGIN;
    let h = (pin.base.1 * z).max(MIN_SIDE) + 2.0 * MARGIN;
    pin.window
        .window()
        .set_size(slint::LogicalSize::new(w.round(), h.round()));
}

fn wire(app: &Rc<App>, pin: &Rc<Pin>) {
    let w = &pin.window;
    let id = pin.id;
    w.on_close_pin(move || close(id));
    let a = app.clone();
    w.on_quit(move || a.quit());
    let weak = Rc::downgrade(pin);
    w.on_menu(move |x, y| {
        if let Some(pin) = weak.upgrade() {
            show_menu(&pin, x, y);
        }
    });
    let weak = Rc::downgrade(pin);
    w.on_wheel(move |dy, alt, _ctrl| {
        let Some(pin) = weak.upgrade() else { return };
        let step = if dy > 0.0 { 1.0 } else { -1.0 };
        if alt {
            let o = (pin.window.get_image_opacity() + step * 0.1).clamp(0.2, 1.0);
            pin.window.set_image_opacity(o);
            show_label(&pin, format!("{}%", (o * 100.0).round()));
        } else {
            let z = (pin.zoom.get() * if step > 0.0 { 1.1 } else { 1.0 / 1.1 }).clamp(0.1, 8.0);
            pin.zoom.set(z);
            apply_size(&pin);
            show_label(&pin, format!("{}%", (z * 100.0).round()));
        }
    });
    let weak = Rc::downgrade(pin);
    w.on_copy(move || {
        if let Some(pin) = weak.upgrade() {
            match crate::clipboard::copy_image(&pin.image) {
                Ok(()) => crate::toast::show("Copied to clipboard"),
                Err(e) => crate::toast::show_error(&format!("Copy failed: {e}")),
            }
        }
    });
    let weak = Rc::downgrade(pin);
    let a = app.clone();
    w.on_save(move || {
        if let Some(pin) = weak.upgrade() {
            crate::capture_flow::save_and_confirm(&a, &pin.image);
        }
    });
    let weak = Rc::downgrade(pin);
    let a = app.clone();
    w.on_edit(move || {
        if let Some(pin) = weak.upgrade() {
            crate::editor::open_image(&a, (*pin.image).clone(), pin.scale);
            close(pin.id);
        }
    });
}

thread_local! {
    /// The open pin menu (one at a time).
    static MENU: RefCell<Option<crate::PinMenu>> = const { RefCell::new(None) };
}

fn close_menu() {
    if let Some(m) = MENU.with(|m| m.borrow_mut().take()) {
        let _ = m.hide();
    }
}

/// Copy / Save / Open in Editor / Close in a small window at window position `x`, `y` of
/// the pin, so it is never clipped by a small pin.
fn show_menu(pin: &Rc<Pin>, x: f32, y: f32) {
    close_menu();
    let Ok(menu) = with_flags(Flags::HUD, crate::PinMenu::new) else {
        return;
    };
    let win = pin.window.window();
    let origin = win.position().to_logical(win.scale_factor());
    menu.window().set_position(slint::LogicalPosition::new(
        origin.x + x - 4.0,
        origin.y + y - 4.0,
    ));
    let target = Rc::downgrade(pin);
    menu.on_chosen(move |choice| {
        close_menu();
        let Some(pin) = target.upgrade() else { return };
        match choice {
            0 => pin.window.invoke_copy(),
            1 => pin.window.invoke_save(),
            2 => pin.window.invoke_edit(),
            _ => pin.window.invoke_close_pin(),
        }
    });
    menu.on_dismiss(close_menu);
    use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
    {
        // The right-click that opened it can still move focus around; ignore that.
        let opened = std::time::Instant::now();
        menu.window().on_winit_window_event(move |_, ev| {
            if matches!(ev, winit::event::WindowEvent::Focused(false))
                && opened.elapsed() > std::time::Duration::from_millis(400)
            {
                slint::Timer::single_shot(std::time::Duration::ZERO, close_menu);
            }
            EventResult::Propagate
        });
    }
    if menu.show().is_ok() {
        menu.window().with_winit_window(|w| w.focus_window());
        MENU.with(|m| *m.borrow_mut() = Some(menu));
    }
}

fn show_label(pin: &Rc<Pin>, text: String) {
    pin.window.set_zoom_label(text.into());
    pin.window.set_zoom_label_visible(true);
    let weak = pin.window.as_weak();
    pin.label_timer.start(
        slint::TimerMode::SingleShot,
        Duration::from_millis(900),
        move || {
            if let Some(w) = weak.upgrade() {
                w.set_zoom_label_visible(false);
            }
        },
    );
}

fn close(id: u64) {
    let pin = PINS.with(|p| {
        let mut p = p.borrow_mut();
        let i = p.iter().position(|x| x.id == id)?;
        Some(p.remove(i))
    });
    if let Some(pin) = pin {
        let _ = pin.window.hide();
        // Drop after the current callback returns.
        slint::Timer::single_shot(Duration::ZERO, move || drop(pin));
    }
}

/// Demo states for `--screenshots` (see shots.rs).
pub fn shots(app: &Rc<App>, shot: crate::shots::Shot) {
    let _ = app;
    if let Ok(w) = PinWindow::new() {
        crate::settings_window::track_appearance(app, &w);
        let demo = crate::shots::demo_image(900, 600);
        let crop = image::imageops::crop_imm(&demo, 100, 70, 560, 360).to_image();
        w.set_image(crate::imaging::to_slint(&crop));
        w.set_margin(40.0);
        w.set_backdrop(crate::imaging::to_slint(&crate::shots::demo_image(
            720, 520,
        )));
        w.set_zoom_label("110%".into());
        w.set_zoom_label_visible(true);
        shot("pin", w.window(), 360, 260);
    }
}
