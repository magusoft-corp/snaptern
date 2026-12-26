//! Renders every window headlessly to PNG files with Slint's software renderer.
//! Used for docs (`snaptern --screenshots DIR`) and by agents to see UI they can't open.
//!
//! Each window module exposes `pub fn shots(app: &Rc<App>, shot: Shot)`: it creates its
//! window, fills it with demo data and calls `shot(name, window, width, height)` once per
//! state worth showing.

use crate::app::App;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter, WindowEvent};
use slint::{LogicalSize, PlatformError};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub type Shot<'a> = &'a mut dyn FnMut(&str, &slint::Window, u32, u32);

thread_local! {
    // Only --screenshots advances Slint's clock manually. Interactive headless
    // tests use elapsed time for real timers and worker threads.
    static SHOT_TIME: Cell<Option<Duration>> = const { Cell::new(None) };
    static WINDOWS: RefCell<Vec<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(Vec::new()) };
}

struct ShotsPlatform {
    start: Instant,
    /// Slint keeps an event-loop proxy for the whole process, so a platform with one can be
    /// installed on one thread only. Tests install a platform per thread and go without.
    queue: bool,
}

type Queued = Box<dyn FnOnce() + Send>;

/// Work that background threads hand to the event loop with `invoke_from_event_loop`.
/// Headless runs have no event loop: [`pump`] runs it.
static QUEUE: std::sync::Mutex<Vec<Queued>> = std::sync::Mutex::new(Vec::new());

struct QueueProxy;

impl slint::platform::EventLoopProxy for QueueProxy {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
        Ok(())
    }

    fn invoke_from_event_loop(&self, event: Queued) -> Result<(), slint::EventLoopError> {
        QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push(event);
        Ok(())
    }
}

impl Platform for ShotsPlatform {
    fn duration_since_start(&self) -> Duration {
        SHOT_TIME.get().unwrap_or_else(|| self.start.elapsed())
    }

    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let w = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        WINDOWS.with(|ws| ws.borrow_mut().push(w.clone()));
        Ok(w)
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn slint::platform::EventLoopProxy>> {
        self.queue
            .then(|| Box::new(QueueProxy) as Box<dyn slint::platform::EventLoopProxy>)
    }
}

/// One headless event-loop turn: timers, then the work background threads queued.
pub fn pump() {
    slint::platform::update_timers_and_animations();
    let queued = std::mem::take(&mut *QUEUE.lock().unwrap_or_else(|e| e.into_inner()));
    for f in queued {
        f();
    }
    slint::platform::update_timers_and_animations();
}

/// Draws `window` at `width`x`height` logical pixels without waiting for animations, the
/// way a real frame is drawn. Returns false when the window isn't headless.
pub fn draw(window: &slint::Window, width: u32, height: u32) -> bool {
    let Some(msw) = WINDOWS.with(|ws| {
        ws.borrow()
            .iter()
            .find(|w| std::ptr::eq(w.window(), window))
            .cloned()
    }) else {
        return false;
    };
    if window.scale_factor() != SCALE {
        window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: SCALE,
        });
    }
    msw.set_size(LogicalSize::new(width as f32, height as f32));
    let _ = window.show();
    let pw = (width as f32 * SCALE) as u32;
    let ph = (height as f32 * SCALE) as u32;
    msw.request_redraw();
    msw.draw_if_needed(|renderer| {
        snaptern_raster::render(renderer, pw, ph);
    });
    true
}

/// Forgets windows that were dropped, as a real platform does when a window closes.
pub fn forget_closed_windows() {
    WINDOWS.with(|ws| ws.borrow_mut().retain(|w| Rc::strong_count(w) > 1));
}

/// Device pixel ratio used for screenshots (crisp on Retina-class displays).
const SCALE: f32 = 2.0;

/// Advance the headless UI, including timers started by demo pointer events.
pub fn advance(tick: Duration) {
    if let Some(now) = SHOT_TIME.get() {
        SHOT_TIME.set(Some(now + tick));
    } else {
        std::thread::sleep(tick);
    }
    slint::platform::update_timers_and_animations();
}

pub fn render_window(window: &slint::Window, width: u32, height: u32) -> Option<image::RgbImage> {
    let msw = WINDOWS.with(|ws| {
        ws.borrow()
            .iter()
            .find(|w| std::ptr::eq(w.window(), window))
            .cloned()
    })?;
    window.dispatch_event(WindowEvent::ScaleFactorChanged {
        scale_factor: SCALE,
    });
    msw.set_size(LogicalSize::new(width as f32, height as f32));
    window.show().ok()?;
    // Let layouts, timers and short animations settle.
    slint::platform::update_timers_and_animations();
    for _ in 0..3 {
        advance(Duration::from_millis(120));
    }
    let pw = (width as f32 * SCALE) as u32;
    let ph = (height as f32 * SCALE) as u32;
    let mut pixels = None;
    msw.request_redraw();
    msw.draw_if_needed(|renderer| {
        pixels = Some(snaptern_raster::render(renderer, pw, ph));
    });
    let _ = window.hide();
    image::RgbImage::from_raw(pw, ph, pixels?.as_bytes().to_vec())
}

pub fn install_platform() -> anyhow::Result<()> {
    set_platform(false)
}

/// Like [`install_platform`], and work that background threads hand to the event loop waits
/// for [`pump`]. Only one thread per process can install it.
pub fn install_pumped_platform() -> anyhow::Result<()> {
    set_platform(true)
}

fn set_platform(queue: bool) -> anyhow::Result<()> {
    slint::platform::set_platform(Box::new(ShotsPlatform {
        queue,
        start: Instant::now(),
    }))
    .map_err(|e| anyhow::anyhow!("{e:?}"))
}

pub fn render_all(dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    install_platform()?;
    SHOT_TIME.set(Some(Duration::ZERO));
    // Keep the user's real settings untouched.
    let tmp = std::env::temp_dir().join(format!("snaptern-shots-{}", std::process::id()));
    // SAFETY: no other thread reads the environment: `--screenshots` is single-threaded
    // here, and the screenshot test runs on its own (`--exact`).
    unsafe {
        std::env::set_var("SNAPTERN_CONFIG_DIR", tmp.join("config"));
        std::env::set_var("SNAPTERN_DATA_DIR", tmp.join("data"));
    }
    let app = App::new();
    // SNAPTERN_SHOTS_THEME=dark (or light) renders every window in that appearance.
    match std::env::var("SNAPTERN_SHOTS_THEME").as_deref() {
        Ok("dark") => app.settings.borrow_mut().theme = snaptern_core::settings::Theme::Dark,
        Ok("light") => app.settings.borrow_mut().theme = snaptern_core::settings::Theme::Light,
        _ => {}
    }
    let only = std::env::var("SNAPTERN_SHOTS_ONLY").ok();
    let mut saves = Vec::new();
    let mut shot = |name: &str, window: &slint::Window, w: u32, h: u32| {
        if only.as_deref().is_some_and(|o| !name.starts_with(o)) {
            return;
        }
        match render_window(window, w, h) {
            Some(img) => {
                let path = dir.join(format!("{name}.png"));
                saves.push(std::thread::spawn(move || {
                    let saved = img.save(&path);
                    match &saved {
                        Ok(()) => println!("{}", path.display()),
                        Err(e) => eprintln!("saving {}: {e}", path.display()),
                    }
                    saved.is_ok()
                }));
            }
            None => eprintln!("could not render {name}"),
        }
    };
    #[cfg(test)]
    let group = std::env::var("SNAPTERN_SHOTS_GROUP").ok();
    #[cfg(not(test))]
    let group: Option<String> = None;
    let include = |name| group.as_deref().is_none_or(|g| g == name);
    if include("other") {
        crate::welcome::shots(&app, &mut shot);
        crate::home::shots(&app, &mut shot);
        crate::overlay::shots(&app, &mut shot);
    }
    if include("editor") {
        crate::editor::shots(&app, &mut shot);
    }
    if include("video") {
        crate::video::shots(&app, &mut shot);
    }
    if include("other") {
        crate::recording::shots(&app, &mut shot);
        crate::agent_host::shots(&app, &mut shot);
        crate::settings_window::shots(&app, &mut shot);
        crate::pin::shots(&app, &mut shot);
        crate::nearby::shots(&app, &mut shot);
    }
    let count = saves
        .into_iter()
        .filter_map(|save| save.join().ok())
        .filter(|saved| *saved)
        .count();
    eprintln!("{count} screenshots written to {}", dir.display());
    let _ = std::fs::remove_dir_all(tmp);
    Ok(())
}

/// A synthetic "desktop screenshot" used as demo content (no real screen needed).
pub fn demo_image(width: u32, height: u32) -> image::RgbaImage {
    let mut img = image::RgbaImage::from_fn(width, height, |x, y| {
        let t = (x + y) as f32 / (width + height) as f32;
        image::Rgba([
            (40.0 + 60.0 * t) as u8,
            (90.0 + 50.0 * t) as u8,
            (170.0 + 50.0 * t) as u8,
            255,
        ])
    });
    // A fake app window with a title bar and some "text" lines.
    let (wx, wy, ww, wh) = (width / 8, height / 8, width * 3 / 4, height * 3 / 4);
    for y in wy..wy + wh {
        for x in wx..wx + ww {
            let in_title = y < wy + 28;
            let c = if in_title {
                [236, 236, 236, 255]
            } else {
                [255, 255, 255, 255]
            };
            img.put_pixel(x, y, image::Rgba(c));
        }
    }
    for (i, c) in [[255u8, 95, 87], [254, 188, 46], [40, 200, 64]]
        .iter()
        .enumerate()
    {
        let cx = wx + 16 + i as u32 * 20;
        let cy = wy + 14;
        for y in cy - 6..=cy + 6 {
            for x in cx - 6..=cx + 6 {
                if (x as i32 - cx as i32).pow(2) + (y as i32 - cy as i32).pow(2) <= 36 {
                    img.put_pixel(x, y, image::Rgba([c[0], c[1], c[2], 255]));
                }
            }
        }
    }
    for line in 0..((wh - 60) / 28) {
        let y0 = wy + 52 + line * 28;
        let len = ww * (55 + (line * 37) % 40) / 100;
        for y in y0..y0 + 10 {
            for x in wx + 32..(wx + 32 + len).min(wx + ww - 32) {
                img.put_pixel(x, y, image::Rgba([200, 204, 212, 255]));
            }
        }
    }
    img
}

#[cfg(test)]
mod tests {
    /// The screenshots CI uploads, rendered by the test binary that `cargo test` already
    /// built, so CI does not compile the app a second time as a plain binary:
    /// `SNAPTERN_SHOTS_DIR=out cargo test -p snaptern --bin snaptern -- --ignored --exact shots::tests::screenshots`
    /// A relative directory is taken from the workspace root, not from `crates/app`, where
    /// cargo runs the test.
    #[test]
    #[ignore = "renders every screen; CI runs it on its own with --ignored"]
    fn screenshots() {
        // Slint's platform, clock and demo settings need process isolation.
        // Reuse the built test binary for all three independent groups.
        if std::env::var_os("SNAPTERN_SHOTS_GROUP").is_none()
            && std::env::var_os("SNAPTERN_SHOTS_ONLY").is_none()
            && std::env::var_os("SNAPTERN_SHOTS_DIR").is_some()
        {
            let exe = std::env::current_exe().unwrap();
            let mut children = ["editor", "video", "other"].map(|group| {
                std::process::Command::new(&exe)
                    .args(["--ignored", "--exact", "shots::tests::screenshots"])
                    .env("SNAPTERN_SHOTS_GROUP", group)
                    .spawn()
                    .expect("starting headless renderer")
            });
            let results = children.each_mut().map(|child| child.wait());
            assert!(results.into_iter().all(|r| r.unwrap().success()));
            return;
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dir = std::env::var_os("SNAPTERN_SHOTS_DIR")
            .map(|d| root.join(d))
            .unwrap_or_else(|| std::env::temp_dir().join("snaptern-shots"));
        // What `main` installs before `--screenshots` renders.
        snaptern_media::image_codec::register_image_hooks();
        super::render_all(&dir).expect("rendering the screenshots");
        assert!(
            std::fs::read_dir(&dir)
                .expect("screenshot dir")
                .any(|e| e.is_ok_and(|e| e.path().extension().is_some_and(|x| x == "png"))),
            "no screenshot rendered into {}",
            dir.display()
        );
    }
}
