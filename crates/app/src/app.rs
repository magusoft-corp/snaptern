//! Process-wide state shared by every window. Single-threaded (lives on the UI thread).

use crate::cli::Command;
use snaptern_core::settings::Settings;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

pub struct App {
    pub settings: RefCell<Settings>,
    /// Most recent captures/files first (paths on disk).
    pub recent: RefCell<Vec<PathBuf>>,
}

impl App {
    pub fn new() -> Rc<Self> {
        let settings = Settings::load();
        snaptern_capture::set_wayland_restore_token(settings.wayland_restore_token.clone());
        snaptern_capture::set_wayland_window_restore_token(
            settings.wayland_window_restore_token.clone(),
        );
        Rc::new(Self {
            settings: RefCell::new(settings),
            recent: RefCell::new(load_recent()),
        })
    }

    /// Default settings and no recent files: tests never read or write the user's own.
    #[cfg(test)]
    pub fn for_tests() -> Rc<Self> {
        Rc::new(Self {
            settings: RefCell::new(Settings::default()),
            recent: RefCell::new(Vec::new()),
        })
    }

    pub fn save_settings(&self) {
        let settings = self.settings.borrow();
        if let Err(e) = settings.save() {
            log::warn!("saving settings failed: {e}");
        }
        // Shortcuts may have changed: the tray menu shows them.
        crate::tray::sync_accelerators(&settings.hotkeys);
    }

    pub fn add_recent(self: &Rc<Self>, path: PathBuf) {
        {
            let mut recent = self.recent.borrow_mut();
            recent.retain(|p| p != &path);
            recent.insert(0, path);
            recent.truncate(24);
        }
        self.persist_recent();
    }

    pub fn remove_recent(self: &Rc<Self>, path: &std::path::Path) {
        self.recent.borrow_mut().retain(|p| p != path);
        self.persist_recent();
    }

    fn persist_recent(self: &Rc<Self>) {
        let list: Vec<String> = self
            .recent
            .borrow()
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        let file = snaptern_core::settings::data_dir().join("recent.txt");
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, list.join("\n"));
        crate::home::refresh(self);
    }

    /// Runs the initial command, then the event loop until the user quits.
    pub fn run(self: &Rc<Self>, command: Command) -> anyhow::Result<()> {
        crate::window_flags::install_backend();
        // Wayland: one identity for every portal request (screenshots, shortcuts), so the
        // desktop's one-time permissions stick no matter how Snaptern was started.
        #[cfg(target_os = "linux")]
        if snaptern_capture::is_wayland() {
            snaptern_capture::start_portal_registration(
                crate::desktop_entry::APP_ID.to_string(),
                crate::desktop_entry::ensure_allowed,
            );
        }
        #[cfg(target_os = "macos")]
        crate::macos_open::install(self);
        crate::ipc::listen(self);
        crate::hotkeys::install(self);
        crate::shortcut_conflicts::install(self);
        crate::tray::install(self);
        crate::nearby::install(self);
        // Warm up lazily-initialized subsystems once the first window is up.
        std::thread::spawn(snaptern_capture::warm_up);
        if self.settings.borrow().record_camera {
            std::thread::spawn(snaptern_capture::camera_supported);
        }
        std::thread::spawn(crate::notice::cleanup_cache);
        crate::update::start(self);
        crate::agents::start(self);
        crate::agent_host::start(self);
        slint::Timer::single_shot(
            std::time::Duration::from_millis(400),
            snaptern_render::warm_up,
        );
        // Launched from Finder with files: those arrive as an Apple Event right after the
        // loop starts; show Home only when none came.
        #[cfg(target_os = "linux")]
        if snaptern_capture::is_wayland() {
            let app = self.clone();
            crate::wl_clipboard::start_early(move || app.dispatch(command));
            slint::run_event_loop_until_quit()?;
            crate::agent_host::on_exit();
            crate::recording::wait_finishing();
            crate::image_save::wait_pending();
            crate::nearby::on_exit();
            crate::update::on_exit();
            return Ok(());
        }
        if cfg!(target_os = "macos") && command == Command::Home {
            let app = self.clone();
            slint::Timer::single_shot(std::time::Duration::from_millis(300), move || {
                #[cfg(target_os = "macos")]
                if crate::macos_open::received_files() {
                    return;
                }
                app.dispatch(Command::Home);
            });
        } else {
            self.dispatch(command);
        }
        slint::run_event_loop_until_quit()?;
        crate::agent_host::on_exit();
        crate::recording::wait_finishing();
        crate::image_save::wait_pending();
        crate::nearby::on_exit();
        crate::update::on_exit();
        Ok(())
    }

    /// Executes a command from the CLI, tray, hotkey or a second instance.
    pub fn dispatch(self: &Rc<Self>, command: Command) {
        // The same shortcut may arrive twice (portal + a custom desktop keybinding).
        if matches!(
            command,
            Command::Capture(..) | Command::Record(_) | Command::Paste
        ) {
            thread_local! {
                static LAST: std::cell::RefCell<Option<(Command, std::time::Instant)>> =
                    const { std::cell::RefCell::new(None) };
            }
            let repeated = LAST.with(|l| {
                let mut l = l.borrow_mut();
                let dup = l.as_ref().is_some_and(|(c, t)| {
                    *c == command && t.elapsed() < std::time::Duration::from_millis(600)
                });
                *l = Some((command.clone(), std::time::Instant::now()));
                dup
            });
            if repeated {
                return;
            }
        }
        match command {
            Command::Home if crate::welcome::needed(self) => crate::welcome::open(self),
            Command::Home => crate::home::open(self),
            Command::Capture(mode, delay) => crate::capture_flow::start(self, mode, delay),
            Command::Record(delay) => crate::capture_flow::start_recording(self, delay),
            Command::Paste => {
                crate::capture_flow::open_clipboard(self);
            }
            Command::Open(paths) => self.open_paths(&paths),
            Command::Settings => crate::settings_window::open(self),
            Command::Background | Command::Screenshots(_) => {}
        }
    }

    /// Quits Snaptern (tray "Quit", Cmd/Ctrl+Q in Home and Settings, Quit buttons).
    /// Quits after every window with unsaved changes was saved or discarded (see
    /// [`request_quit`]).
    pub fn quit(self: &Rc<Self>) {
        log::info!("quitting");
        request_quit();
    }

    /// Quits and starts Snaptern again (macOS applies a new screen-capture permission only
    /// to a fresh process). The new instance waits until this one is gone, so it doesn't
    /// hand its launch to us over the single-instance socket.
    pub fn relaunch(self: &Rc<Self>) {
        match relaunch_command() {
            Some(mut cmd) => match cmd.spawn() {
                Ok(_) => self.quit(),
                Err(e) => {
                    log::warn!("relaunch failed: {e}");
                    crate::toast::show_error("Couldn't reopen Snaptern — quit and open it again");
                }
            },
            None => self.quit(),
        }
    }

    /// Opens an image, `.snaptern` project or video in the matching editor. A single
    /// image opens in viewer mode with the other images of its folder (← → to browse).
    pub fn open_path(self: &Rc<Self>, path: &std::path::Path) {
        if is_video(path) {
            crate::video::open(self, path)
        } else {
            crate::editor::open_file(self, path)
        }
    }

    /// Opens several files: all still images go into one editor window that steps
    /// through them in the given order; videos and projects open their own windows.
    pub fn open_paths(self: &Rc<Self>, paths: &[PathBuf]) {
        log::info!("opening {} file(s): {paths:?}", paths.len());
        let (images, others): (Vec<PathBuf>, Vec<PathBuf>) = paths
            .iter()
            .cloned()
            .partition(|p| crate::editor::is_viewer_image(p) && !is_video(p));
        for p in &others {
            self.open_path(p);
        }
        match images.len() {
            0 => {}
            1 => crate::editor::open_file(self, &images[0]),
            _ => crate::editor::open_files(self, images),
        }
    }
}

/// Continuation of a "save changes?" question: true when the window may close (saved or
/// discarded), false when the user cancelled.
pub type CloseDecision = Box<dyn FnOnce(bool)>;

/// Quits the app once every window with unsaved changes was saved or discarded; the user
/// is asked about each in turn, and Cancel on any of them keeps the app running.
pub fn request_quit() {
    crate::editor::confirm_close_all(Box::new(|quit| {
        if quit {
            crate::video::confirm_close_all(Box::new(|quit| {
                if quit {
                    let _ = slint::quit_event_loop();
                }
            }));
        }
    }));
}

/// `sh -c` script that waits for this process to exit and then opens the app again: the
/// `.app` bundle on macOS, the executable on Linux (`None` on Windows: just quit).
fn relaunch_command() -> Option<std::process::Command> {
    // Inside an AppImage the executable lives in a mount that ends with this process.
    let exe = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| std::env::current_exe().ok())?;
    let bundle = exe
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(std::path::Path::to_path_buf);
    if cfg!(windows) {
        return None;
    }
    let open = match bundle {
        Some(app) => format!("open -n {}", shell_quote(&app.to_string_lossy())),
        None => format!("{} >/dev/null 2>&1 &", shell_quote(&exe.to_string_lossy())),
    };
    let script = format!(
        "while kill -0 {pid} 2>/dev/null; do sleep 0.2; done; {open}",
        pid = std::process::id()
    );
    let mut cmd = std::process::Command::new("/bin/sh");
    cmd.arg("-c").arg(script);
    Some(cmd)
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn is_video(path: &std::path::Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "mov" | "webm" | "mkv" | "m4v" => true,
        "gif" => is_animated(path),
        _ => false,
    }
}

fn is_animated(path: &std::path::Path) -> bool {
    use image::AnimationDecoder;
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    image::codecs::gif::GifDecoder::new(std::io::BufReader::new(file))
        .map(|d| d.into_frames().take(2).count() > 1)
        .unwrap_or(false)
}

fn load_recent() -> Vec<PathBuf> {
    let file = snaptern_core::settings::data_dir().join("recent.txt");
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn shell_quoting() {
        assert_eq!(
            super::shell_quote("/A b/Snaptern.app"),
            "'/A b/Snaptern.app'"
        );
        assert_eq!(super::shell_quote("it's"), "'it'\\''s'");
    }
}
