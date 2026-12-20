//! Menu-bar / system-tray icon. Owner: capture-ux agent.
//!
//! Linux uses the pure-Rust StatusNotifierItem backend (`ksni`): no GTK thread, works on
//! KDE, most wlroots panels and GNOME with the AppIndicator extension. macOS shows a
//! template icon in the menu bar. Every platform shows Lucide glyphs next to the menu
//! items. The app keeps running with no windows open.

use crate::app::App;
use crate::cli::{CaptureMode, Command};
use snaptern_core::settings::Hotkeys;
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::str::FromStr;
use tray_icon::menu::{
    CheckMenuItem, IconMenuItem, Menu, MenuEvent, PredefinedMenuItem, accelerator::Accelerator,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

struct Tray {
    app: Weak<App>,
    _icon: TrayIcon,
    menu: Menu,
    record_item: IconMenuItem,
    /// "Pause Recording" and "Discard Recording": in the menu only while recording.
    pause_item: IconMenuItem,
    discard_item: IconMenuItem,
    /// Last title and tooltip set while recording.
    label: String,
    /// "Receive from Nearby Devices" (nearby.rs).
    nearby_item: CheckMenuItem,
    /// Items with a global shortcut, and the shortcuts their hints show.
    accelerated: Vec<(IconMenuItem, KeysOf)>,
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

fn item(id: &str, text: &str, accel: Option<&str>) -> IconMenuItem {
    let item = IconMenuItem::with_id(id, text, true, None, accel.and_then(accelerator));
    set_icon(&item, id);
    item
}

/// Shows the glyph for `icon` (a menu item id, or "stop"). On macOS it is a template image,
/// so the system tints it for the menu and the highlighted row like its own menu icons.
fn set_icon(item: &IconMenuItem, icon: &str) {
    let glyph = menu_icon::render(icon, &menu_icon::STYLE);
    #[cfg(target_os = "macos")]
    item.set_icon_templated(glyph);
    #[cfg(not(target_os = "macos"))]
    item.set_icon(glyph);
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
    let accelerated: Vec<(IconMenuItem, KeysOf)> = ACCELERATED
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
    let pause_item = item("pause-recording", "Pause Recording", None);
    set_icon(&pause_item, "pause");
    let discard_item = item("discard-recording", "Discard Recording", None);
    set_icon(&discard_item, "discard");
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

    let (rgba, size) = icon_pixels(tray_icon_size());
    let icon = Icon::from_rgba(rgba, size, size)?;
    let tray = TrayIconBuilder::new()
        .with_id("snaptern")
        .with_title_if_linux()
        .with_tooltip("Snaptern")
        .with_platform_icon(icon)
        .with_menu(Box::new(menu.clone()))
        .build()?;
    TRAY.with(|t| {
        *t.borrow_mut() = Some(Tray {
            app: Rc::downgrade(app),
            _icon: tray,
            menu,
            record_item,
            pause_item,
            discard_item,
            label: String::new(),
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
        "pause-recording" => return crate::recording::toggle_pause(),
        "discard-recording" => return crate::recording::discard(),
        "home" => Command::Home,
        "settings" => Command::Settings,
        "quit" => return app.quit(),
        _ => return,
    };
    // Windows fades the menu out, the clicked item last: a capture started right away
    // freezes it into the screenshot.
    #[cfg(target_os = "windows")]
    if matches!(cmd, Command::Capture(..) | Command::Record(..)) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(600);
        return when_menu_gone(deadline, Box::new(move || app.dispatch(cmd)));
    }
    app.dispatch(cmd);
}

/// Runs `f` once no menu or menu fade is on screen (or at `deadline`).
#[cfg(target_os = "windows")]
fn when_menu_gone(deadline: std::time::Instant, f: Box<dyn FnOnce()>) {
    if std::time::Instant::now() >= deadline || !menu_on_screen() {
        f();
        return;
    }
    slint::Timer::single_shot(std::time::Duration::from_millis(15), move || {
        when_menu_gone(deadline, f)
    });
}

/// Whether a popup menu (`#32768`) or the window fading out its clicked item is visible.
#[cfg(target_os = "windows")]
fn menu_on_screen() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, IsWindowVisible};
    ["#32768", "SysFader", "SysFadeWin"].iter().any(|class| {
        let class: Vec<u16> = class.encode_utf16().chain([0]).collect();
        let mut w = std::ptr::null_mut();
        loop {
            // SAFETY: NUL-terminated class name; `w` is null or a window it returned.
            w = unsafe { FindWindowExW(std::ptr::null_mut(), w, class.as_ptr(), std::ptr::null()) };
            if w.is_null() {
                return false;
            }
            // SAFETY: `w` was just returned by FindWindowExW.
            if unsafe { IsWindowVisible(w) } != 0 {
                return true;
            }
        }
    })
}

/// Switches the tray to its recording state: a red icon, "Stop Recording" with "Pause" and
/// "Discard" next to it, and the elapsed time as title and tooltip (see [`set_elapsed`]).
pub fn set_recording(recording: bool) {
    TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let Some(t) = t.as_mut() else { return };
        t.record_item.set_text(if recording {
            "Stop Recording"
        } else {
            "Record Screen"
        });
        set_icon(&t.record_item, if recording { "stop" } else { "record" });
        let at = t
            .menu
            .items()
            .iter()
            .position(|i| i.id() == t.record_item.id())
            .map_or(0, |i| i + 1);
        let _ = t.menu.remove(&t.pause_item);
        let _ = t.menu.remove(&t.discard_item);
        if recording {
            let _ = t.menu.insert(&t.pause_item, at);
            let _ = t.menu.insert(&t.discard_item, at + 1);
        }
        t.pause_item.set_text("Pause Recording");
        set_icon(&t.pause_item, "pause");
        t.label.clear();
        let (rgba, size) = if recording {
            recording_icon_pixels(tray_icon_size())
        } else {
            icon_pixels(tray_icon_size())
        };
        if let Ok(icon) = Icon::from_rgba(rgba, size, size) {
            #[cfg(target_os = "macos")]
            let _ = if recording {
                t._icon.set_icon(Some(icon))
            } else {
                t._icon.set_icon_templated(Some(icon))
            };
            #[cfg(not(target_os = "macos"))]
            let _ = t._icon.set_icon(Some(icon));
        }
        let title = recording.then(|| "Snaptern: recording".to_string());
        t._icon.set_title(title.as_deref().or(Some("Snaptern")));
        let _ = t._icon.set_tooltip(Some("Snaptern"));
    });
}

/// Shows the elapsed time of the recording as the tray's title and tooltip (where the panel
/// renders them) and switches the pause item between "Pause" and "Resume".
pub fn set_elapsed(elapsed: &str, paused: bool) {
    TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let Some(t) = t.as_mut() else { return };
        let label = recording_label(elapsed, paused);
        if t.label == label {
            return;
        }
        t._icon.set_title(Some(&label));
        let _ = t._icon.set_tooltip(Some(&label));
        t.pause_item.set_text(if paused {
            "Resume Recording"
        } else {
            "Pause Recording"
        });
        set_icon(&t.pause_item, if paused { "play" } else { "pause" });
        t.label = label;
    });
}

fn recording_label(elapsed: &str, paused: bool) -> String {
    if paused {
        format!("Snaptern: paused {elapsed}")
    } else {
        format!("Snaptern: recording {elapsed}")
    }
}

fn tray_icon_size() -> u32 {
    if cfg!(target_os = "macos") { 44 } else { 32 }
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

/// The tray glyph in red, shown while recording.
fn recording_icon_pixels(size: u32) -> (Vec<u8>, u32) {
    let (_, halo) = icon_colors();
    (glyph_pixels(size, [0xff, 0x3b, 0x30], halo), size)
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

/// Menu item glyphs: the Lucide icons Home and the capture bar use for the same actions.
mod menu_icon {
    use resvg::{tiny_skia, usvg};
    use tray_icon::menu::Icon;

    pub(super) struct Style {
        /// Width and height of the bitmap.
        pub pixels: u32,
        /// Size the 24-unit Lucide canvas is drawn at, centered in the bitmap.
        pub glyph: f32,
        pub color: [u8; 3],
    }

    /// 18 pt (the tallest icon a menu row fits without growing) at 2x for Retina. The glyph
    /// is inset to 15 pt so it sits as light as the SF Symbols in system menus. A template
    /// image uses only the alpha, so the color doesn't matter.
    pub(super) const MACOS: Style = Style {
        pixels: 36,
        glyph: 30.0,
        color: [0, 0, 0],
    };
    /// muda draws menu bitmaps at 16x16. The tray menu is always light (the app doesn't opt
    /// into dark menus), so the glyph is dark like the text.
    pub(super) const WINDOWS: Style = Style {
        pixels: 16,
        glyph: 16.0,
        color: [0x20, 0x20, 0x20],
    };
    /// The panel draws the menu in its own theme, light or dark, which the app can't know,
    /// so a mid gray stays readable on both. 32 px so HiDPI panels scale it down, not up.
    pub(super) const LINUX: Style = Style {
        pixels: 32,
        glyph: 32.0,
        color: [0x8a, 0x8a, 0x8e],
    };

    pub(super) const STYLE: Style = if cfg!(target_os = "macos") {
        MACOS
    } else if cfg!(windows) {
        WINDOWS
    } else {
        LINUX
    };

    pub(super) fn svg(icon: &str) -> Option<&'static [u8]> {
        macro_rules! lucide {
            ($name:literal) => {
                include_bytes!(concat!("../ui/icons/", $name, ".svg"))
            };
        }
        Some(match icon {
            "area" => lucide!("square-dashed"),
            "screen" => lucide!("monitor"),
            "window" => lucide!("app-window-mac"),
            "repeat" => lucide!("rotate-ccw"),
            "scroll" => lucide!("scroll-text"),
            "record" => lucide!("video"),
            "stop" => lucide!("circle-stop"),
            "ocr" => lucide!("scan-text"),
            "color" => lucide!("pipette"),
            "paste" => lucide!("clipboard-paste"),
            "open" => lucide!("folder-open"),
            "receive-qr" => lucide!("qr-code"),
            "home" => lucide!("house"),
            "settings" => lucide!("settings"),
            "quit" => lucide!("power"),
            "pause" => lucide!("pause"),
            "play" => lucide!("play"),
            "discard" => lucide!("trash-2"),
            _ => return None,
        })
    }

    /// Straight RGBA of the glyph in the style's color on transparent.
    pub(super) fn pixels(icon: &str, style: &Style) -> Option<Vec<u8>> {
        let tree = usvg::Tree::from_data(svg(icon)?, &usvg::Options::default()).ok()?;
        let mut pixmap = tiny_skia::Pixmap::new(style.pixels, style.pixels)?;
        let scale = style.glyph / tree.size().width().max(tree.size().height());
        let inset = (style.pixels as f32 - style.glyph) / 2.0;
        resvg::render(
            &tree,
            tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, inset, inset),
            &mut pixmap.as_mut(),
        );
        Some(
            pixmap
                .pixels()
                .iter()
                .flat_map(|p| {
                    let [r, g, b] = style.color;
                    [r, g, b, p.alpha()]
                })
                .collect(),
        )
    }

    pub(super) fn render(icon: &str, style: &Style) -> Option<Icon> {
        Icon::from_rgba(pixels(icon, style)?, style.pixels, style.pixels).ok()
    }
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
    fn recording_icon_is_red() {
        let (px, size) = super::recording_icon_pixels(32);
        assert_eq!(px.len(), (size * size * 4) as usize);
        let c = (16 * 32 + 16) * 4;
        assert_eq!(&px[c..c + 4], [0xff, 0x3b, 0x30, 255]);
    }

    #[test]
    fn recording_label_shows_state_and_time() {
        assert_eq!(
            super::recording_label("01:05", false),
            "Snaptern: recording 01:05"
        );
        assert_eq!(
            super::recording_label("01:05", true),
            "Snaptern: paused 01:05"
        );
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

    /// Every menu item with an action shows a glyph on every platform, so the titles line up.
    #[test]
    fn every_menu_item_has_a_glyph() {
        let ids = super::ACCELERATED.iter().map(|a| a.0);
        let rest = [
            "scroll",
            "stop",
            "pause",
            "play",
            "discard",
            "paste",
            "open",
            "receive-qr",
            "home",
            "settings",
            "quit",
        ];
        use super::menu_icon::{LINUX, MACOS, WINDOWS, pixels};
        for style in [MACOS, WINDOWS, LINUX] {
            for id in ids.clone().chain(rest) {
                let px = pixels(id, &style).unwrap_or_else(|| panic!("no glyph for {id}"));
                assert_eq!(px.len(), (style.pixels * style.pixels * 4) as usize);
                let ink: Vec<&[u8]> = px.chunks(4).filter(|p| p[3] > 0).collect();
                assert!(ink.len() > style.pixels as usize, "{id} rendered empty");
                assert!(ink.iter().all(|p| p[..3] == style.color), "{id} off color");
                // Nothing is clipped at the edges of the bitmap.
                let n = style.pixels as usize;
                let edge =
                    |i: usize| i.is_multiple_of(n) || i % n == n - 1 || i < n || i >= n * (n - 1);
                assert!(
                    px.chunks(4)
                        .enumerate()
                        .all(|(i, p)| !edge(i) || p[3] < 0x80),
                    "{id} touches the edge at {n} px"
                );
            }
        }
    }
}
