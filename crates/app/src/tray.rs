//! Menu-bar / system-tray icon. Owner: capture-ux agent.
//!
//! Linux uses the pure-Rust StatusNotifierItem backend (`ksni`): no GTK thread, works on
//! KDE, most wlroots panels and GNOME with the AppIndicator extension. macOS shows a
//! template icon in the menu bar. The app keeps running with no windows open.

use crate::app::App;
use crate::cli::{CaptureMode, Command};
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::str::FromStr;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, accelerator::Accelerator};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

struct Tray {
    app: Weak<App>,
    _icon: TrayIcon,
    record_item: MenuItem,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

pub fn install(app: &Rc<App>) {
    if std::env::var_os("SNAPTERN_NO_TRAY").is_some() {
        return;
    }
    // macOS needs the event loop running before the status item is created.
    let weak = Rc::downgrade(app);
    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
        if let Some(app) = weak.upgrade()
            && let Err(e) = build(&app)
        {
            log::warn!("tray icon unavailable: {e}");
        }
    });
}

fn item(id: &str, text: &str, accel: Option<&str>) -> MenuItem {
    let accel = accel.and_then(|a| Accelerator::from_str(a).ok());
    MenuItem::with_id(id, text, true, accel)
}

fn build(app: &Rc<App>) -> anyhow::Result<()> {
    let hk = app.settings.borrow().hotkeys.clone();
    let menu = Menu::new();
    let record_item = item("record", "Record Screen", Some(&hk.record_screen));
    menu.append_items(&[
        &item("area", "Capture Area", Some(&hk.capture_area)),
        &item("screen", "Capture Screen", Some(&hk.capture_screen)),
        &item("window", "Capture Window", Some(&hk.capture_window)),
        &item("scroll", "Scrolling Capture", None),
        &record_item,
        &item("ocr", "Copy Text (OCR)", Some(&hk.ocr_area)),
        &item("color", "Pick Color", Some(&hk.color_picker)),
        &PredefinedMenuItem::separator(),
        &item("paste", "Edit Clipboard Image", None),
        &item("open", "Open…", None),
        &item("home", "Show Home", None),
        &item("settings", "Settings…", None),
        &PredefinedMenuItem::separator(),
        &item("quit", "Quit Snaptern", None),
    ])?;

    MenuEvent::set_event_handler(Some(std::sync::Arc::new(|ev: MenuEvent| {
        let id = ev.id.0;
        let _ = slint::invoke_from_event_loop(move || handle(&id));
    })));

    let (rgba, size) = icon_pixels(if cfg!(target_os = "macos") { 44 } else { 32 });
    let icon = Icon::from_rgba(rgba, size, size)?;
    let tray = TrayIconBuilder::new()
        .with_id("snaptern")
        .with_title_if_linux()
        .with_tooltip("Snaptern")
        .with_platform_icon(icon)
        .with_menu(Box::new(menu))
        .build()?;
    TRAY.with(|t| {
        *t.borrow_mut() = Some(Tray {
            app: Rc::downgrade(app),
            _icon: tray,
            record_item,
        })
    });
    Ok(())
}

trait PlatformBuilder {
    fn with_title_if_linux(self) -> Self;
    fn with_platform_icon(self, icon: Icon) -> Self;
}

impl PlatformBuilder for TrayIconBuilder {
    #[cfg(target_os = "macos")]
    fn with_platform_icon(self, icon: Icon) -> Self {
        self.with_icon_templated(icon)
    }

    #[cfg(not(target_os = "macos"))]
    fn with_platform_icon(self, icon: Icon) -> Self {
        self.with_icon(icon)
    }

    fn with_title_if_linux(self) -> Self {
        if cfg!(target_os = "linux") {
            self.with_title("Snaptern")
        } else {
            self
        }
    }
}

fn handle(id: &str) {
    let Some(app) = TRAY.with(|t| t.borrow().as_ref().and_then(|t| t.app.upgrade())) else {
        return;
    };
    let cmd = match id {
        "area" => Command::Capture(CaptureMode::Area, None),
        "screen" => Command::Capture(CaptureMode::Screen, None),
        "window" => Command::Capture(CaptureMode::Window, None),
        "scroll" => Command::Capture(CaptureMode::Scrolling, None),
        "record" => Command::Record(None),
        "paste" => Command::Paste,
        "ocr" => Command::Capture(CaptureMode::Ocr, None),
        "color" => Command::Capture(CaptureMode::ColorPicker, None),
        // The home window has the file picker.
        "open" | "home" => Command::Home,
        "settings" => Command::Settings,
        "quit" => {
            let _ = slint::quit_event_loop();
            return;
        }
        _ => return,
    };
    app.dispatch(cmd);
}

/// Switches the Record item to "Stop Recording" while a recording runs.
pub fn set_recording(recording: bool) {
    TRAY.with(|t| {
        if let Some(t) = t.borrow().as_ref() {
            t.record_item.set_text(if recording {
                "Stop Recording"
            } else {
                "Record Screen"
            });
        }
    });
}

/// Monochrome viewfinder glyph (four corner brackets and a center dot) as straight RGBA.
/// Black on transparent: macOS tints template icons; other platforms get a light variant
/// when the panel is dark is not knowable, so a mid-gray with a white halo is used there.
pub fn icon_pixels(size: u32) -> (Vec<u8>, u32) {
    let s = size as f32;
    let stroke = (s / 11.0).max(2.0);
    let inset = s * 0.12;
    let arm = s * 0.28;
    let (x0, y0, x1, y1) = (inset, inset, s - inset, s - inset);
    let dot = s * 0.11;
    let c = s / 2.0;
    let color: [u8; 3] = if cfg!(target_os = "macos") {
        [0, 0, 0]
    } else {
        [0xe8, 0xe8, 0xe8]
    };
    let mut px = vec![0u8; (size * size * 4) as usize];
    // 4x4 supersampling for smooth edges.
    for y in 0..size {
        for x in 0..size {
            let mut cover: f32 = 0.0;
            for sy in 0..4 {
                for sx in 0..4 {
                    let fx = x as f32 + (sx as f32 + 0.5) / 4.0;
                    let fy = y as f32 + (sy as f32 + 0.5) / 4.0;
                    let on_v = |vx: f32| (fx - vx).abs() <= stroke / 2.0;
                    let on_h = |hy: f32| (fy - hy).abs() <= stroke / 2.0;
                    let in_x = |a: f32, b: f32| {
                        fx >= a.min(b) - stroke / 2.0 && fx <= a.max(b) + stroke / 2.0
                    };
                    let in_y = |a: f32, b: f32| {
                        fy >= a.min(b) - stroke / 2.0 && fy <= a.max(b) + stroke / 2.0
                    };
                    let bracket = (on_v(x0) && in_y(y0, y0 + arm))
                        || (on_h(y0) && in_x(x0, x0 + arm))
                        || (on_v(x1) && in_y(y0, y0 + arm))
                        || (on_h(y0) && in_x(x1, x1 - arm))
                        || (on_v(x0) && in_y(y1, y1 - arm))
                        || (on_h(y1) && in_x(x0, x0 + arm))
                        || (on_v(x1) && in_y(y1, y1 - arm))
                        || (on_h(y1) && in_x(x1, x1 - arm));
                    let center = (fx - c).powi(2) + (fy - c).powi(2) <= dot * dot;
                    if bracket || center {
                        cover += 1.0 / 16.0;
                    }
                }
            }
            let i = ((y * size + x) * 4) as usize;
            px[i..i + 3].copy_from_slice(&color);
            px[i + 3] = (cover * 255.0).round() as u8;
        }
    }
    (px, size)
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_has_ink_and_transparency() {
        let (px, size) = super::icon_pixels(32);
        assert_eq!(px.len(), (size * size * 4) as usize);
        let alpha: Vec<u8> = px.chunks(4).map(|p| p[3]).collect();
        assert!(alpha.contains(&255));
        assert!(alpha.iter().filter(|&&a| a == 0).count() > alpha.len() / 2);
    }
}
