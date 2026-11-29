//! Menu-bar / system-tray icon. Owner: capture-ux agent.
//!
//! Linux uses the pure-Rust StatusNotifierItem backend (`ksni`): no GTK thread, works on
//! KDE, most wlroots panels and GNOME with the AppIndicator extension. macOS shows a
//! template icon in the menu bar. The app keeps running with no windows open.

use crate::app::App;
use crate::cli::{CaptureMode, Command};
use snaptern_core::settings::Hotkeys;
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::str::FromStr;
use tray_icon::menu::{
    CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, accelerator::Accelerator,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

struct Tray {
    app: Weak<App>,
    _icon: TrayIcon,
    record_item: MenuItem,
    /// "Receive from Nearby Devices" (nearby.rs).
    nearby_item: CheckMenuItem,
    /// Items with a global shortcut, and the shortcuts their hints show.
    accelerated: Vec<(MenuItem, KeysOf)>,
    shown: Hotkeys,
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

/// Whether the tray icon exists (some desktops have no tray, e.g. GNOME without the
/// AppIndicator extension).
pub fn is_available() -> bool {
    TRAY.with(|t| t.borrow().is_some())
}

fn accelerator(keys: &str) -> Option<Accelerator> {
    Accelerator::from_str(keys).ok()
}

fn item(id: &str, text: &str, accel: Option<&str>) -> MenuItem {
    MenuItem::with_id(id, text, true, accel.and_then(accelerator))
}

/// Reads one shortcut from the settings.
type KeysOf = fn(&Hotkeys) -> &String;
/// Menu items that run a global shortcut's action: (id, title, shortcut).
type Accelerated = (&'static str, &'static str, KeysOf);
const ACCELERATED: [Accelerated; 7] = [
    ("area", "Capture Area", |h| &h.capture_area),
    ("screen", "Capture Screen", |h| &h.capture_screen),
    ("window", "Capture Window", |h| &h.capture_window),
    ("repeat", "Capture Last Area Again", |h| &h.repeat_area),
    ("record", "Record Screen", |h| &h.record_screen),
    ("ocr", "Copy Text (OCR)", |h| &h.ocr_area),
    ("color", "Pick Color", |h| &h.color_picker),
];

/// Updates the shortcut hints after the shortcuts changed in Settings.
pub fn sync_accelerators(hotkeys: &Hotkeys) {
    TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let Some(t) = t.as_mut() else { return };
        if &t.shown == hotkeys {
            return;
        }
        for (item, keys) in &t.accelerated {
            if let Err(e) = item.set_accelerator(accelerator(keys(hotkeys))) {
                log::debug!("tray accelerator: {e}");
            }
        }
        t.shown = hotkeys.clone();
    });
}

fn build(app: &Rc<App>) -> anyhow::Result<()> {
    let hk = app.settings.borrow().hotkeys.clone();
    let menu = Menu::new();
    let accelerated: Vec<(MenuItem, KeysOf)> = ACCELERATED
        .iter()
        .map(|(id, title, keys)| (item(id, title, Some(keys(&hk))), *keys))
        .collect();
    let find = |id: &str| {
        let i = ACCELERATED.iter().position(|a| a.0 == id).unwrap_or(0);
        &accelerated[i].0
    };
    let record_item = find("record").clone();
    let nearby_item = CheckMenuItem::with_id(
        "nearby-receive",
        "Receive from Nearby Devices",
        true,
        crate::nearby::is_receiving(),
        None,
    );
    menu.append_items(&[
        find("area"),
        find("screen"),
        find("window"),
        find("repeat"),
        &item("scroll", "Scrolling Capture", None),
        find("record"),
        find("ocr"),
        find("color"),
        &PredefinedMenuItem::separator(),
        &item("paste", "Edit Clipboard Image", None),
        &item("open", "Open…", None),
        &nearby_item,
        &item("receive-qr", "Receive with QR Code…", None),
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
            nearby_item,
            accelerated,
            shown: hk,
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
        "repeat" => Command::Capture(CaptureMode::RepeatArea, None),
        "record" => Command::Record(None),
        "paste" => Command::Paste,
        "ocr" => Command::Capture(CaptureMode::Ocr, None),
        "color" => Command::Capture(CaptureMode::ColorPicker, None),
        "open" => return crate::home::pick_file(&app),
        "nearby-receive" => {
            crate::nearby::set_receiving(&app, !crate::nearby::is_receiving());
            return;
        }
        "receive-qr" => return crate::nearby::open_receive_qr(&app),
        "home" => Command::Home,
        "settings" => Command::Settings,
        "quit" => return app.quit(),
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

/// Shows whether Snaptern is visible to nearby devices (the check mark of the item).
pub fn set_nearby_receiving(on: bool) {
    TRAY.with(|t| {
        if let Some(t) = t.borrow().as_ref() {
            t.nearby_item.set_checked(on);
        }
    });
}

/// Glyph and halo colors for the tray icon. macOS tints template icons itself. Elsewhere
/// the panel color isn't known (Linux) or is read from the Windows theme; a light glyph
/// with a dark halo stays visible on light and dark panels alike.
fn icon_colors() -> ([u8; 3], Option<[u8; 4]>) {
    if cfg!(target_os = "macos") {
        ([0, 0, 0], None)
    } else if light_taskbar() {
        ([0x1f, 0x1f, 0x1f], None)
    } else if cfg!(windows) {
        ([0xff, 0xff, 0xff], None)
    } else {
        ([0xf2, 0xf2, 0xf2], Some([0, 0, 0, 0x8c]))
    }
}

/// Windows: whether the taskbar uses the light theme (white glyphs would vanish there).
#[cfg(windows)]
fn light_taskbar() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let name = wide("SystemUsesLightTheme");
    let mut value: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: the strings are NUL-terminated and `value`/`size` describe a DWORD buffer.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut value as *mut u32).cast(),
            &mut size,
        )
    };
    rc == 0 && value == 1
}

#[cfg(not(windows))]
fn light_taskbar() -> bool {
    false
}

/// Monochrome viewfinder glyph (four corner brackets and a center dot) as straight RGBA.
pub fn icon_pixels(size: u32) -> (Vec<u8>, u32) {
    let (color, halo) = icon_colors();
    (glyph_pixels(size, color, halo), size)
}

fn glyph_pixels(size: u32, color: [u8; 3], halo: Option<[u8; 4]>) -> Vec<u8> {
    let s = size as f32;
    let stroke = (s / 11.0).max(2.0);
    let inset = s * 0.12;
    let arm = s * 0.28;
    let (x0, y0, x1, y1) = (inset, inset, s - inset, s - inset);
    let dot = s * 0.11;
    let c = s / 2.0;
    let n = size as usize;
    let mut cover = vec![0f32; n * n];
    // 4x4 supersampling for smooth edges.
    for y in 0..size {
        for x in 0..size {
            let mut sum: f32 = 0.0;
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
                        sum += 1.0 / 16.0;
                    }
                }
            }
            cover[y as usize * n + x as usize] = sum;
        }
    }
    let mut px = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let glyph = cover[y * n + x];
            // Halo: the glyph grown by one pixel.
            let ring = halo.map_or(0.0, |h| {
                let mut grown: f32 = 0.0;
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let (gx, gy) = (x as i32 + dx, y as i32 + dy);
                        if gx >= 0 && gy >= 0 && (gx as usize) < n && (gy as usize) < n {
                            grown = grown.max(cover[gy as usize * n + gx as usize]);
                        }
                    }
                }
                grown * f32::from(h[3]) / 255.0
            });
            let alpha = glyph + ring * (1.0 - glyph);
            let i = (y * n + x) * 4;
            if alpha > 0.0 {
                let halo_rgb = halo.unwrap_or([0, 0, 0, 0]);
                for k in 0..3 {
                    let v =
                        f32::from(color[k]) * glyph + f32::from(halo_rgb[k]) * ring * (1.0 - glyph);
                    px[i + k] = (v / alpha).round() as u8;
                }
            }
            px[i + 3] = (alpha * 255.0).round() as u8;
        }
    }
    px
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_has_ink_and_transparency() {
        let (px, size) = super::icon_pixels(32);
        assert_eq!(px.len(), (size * size * 4) as usize);
        let px = super::glyph_pixels(32, [0, 0, 0], None);
        let alpha: Vec<u8> = px.chunks(4).map(|p| p[3]).collect();
        assert!(alpha.contains(&255));
        assert!(alpha.iter().filter(|&&a| a == 0).count() > alpha.len() / 2);
    }

    #[test]
    fn halo_outlines_the_glyph() {
        let px = super::glyph_pixels(32, [0xf2, 0xf2, 0xf2], Some([0, 0, 0, 0x8c]));
        let at = |x: usize, y: usize| &px[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
        // Center dot is light and opaque; right next to the glyph is the dark halo.
        assert_eq!(at(16, 16), [0xf2, 0xf2, 0xf2, 255]);
        let halo = (0..32).map(|x| at(x, 16)).find(|p| p[3] > 0 && p[0] < 0x40);
        assert!(halo.is_some());
    }
}
