// Hide the console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

slint::include_modules!();

mod agent_host;
mod agents;
mod app;
mod chrome;
mod cli;
mod imaging;
mod tooltip;

// Shared backdrop panel mapping (image editor + video inspector) and desktop wallpaper lookup.
mod backdrop_ui;
mod desktop_wallpaper;

// Window controllers — one module per window (see AGENTS.md for ownership).
mod editor;
mod home;
mod overlay;
mod pin;
mod recording;
mod settings_window;
mod video;

// Capture flows and OS integration.
mod capture_flow;
mod clipboard;
mod hotkeys;
mod image_save;
mod tray;
// Capture UX helpers (capture-ux agent).
mod countdown;
#[cfg(target_os = "linux")]
mod desktop_entry;
mod ipc;
mod logging;
// Quick Share / AirDrop sheet, receiver and incoming-request panel (nearby-sharing package).
#[cfg(target_os = "macos")]
mod macos_open;
mod nearby;
mod notice;
mod permission;
mod pointer;
mod scrolling;
mod selection;
mod shortcut_conflicts;
mod toast;
mod update;
mod voice_key;
mod welcome;
mod window_flags;
#[cfg(target_os = "linux")]
mod wl_clipboard;

// Headless rendering of every screen to PNG for docs (`--screenshots DIR`).
mod shots;

// `--startup-probe`: time to first frame and idle memory (CI performance budgets).
mod probe;

// `--memory-probe`: memory over repeated headless capture-and-edit cycles.
mod memprobe;

// Hands freed screenshot-sized buffers back to the OS (see alloc.rs).
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod alloc;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[global_allocator]
static ALLOCATOR: alloc::Allocator = alloc::Allocator;

/// `snaptern-cli` subcommands the main executable runs too.
const TOOL_COMMANDS: &[&str] = &[
    "annotate",
    "redact",
    "beautify",
    "ocr",
    "compose",
    "convert",
    "remove-bg",
    "qr",
    "contrast",
    "webpage",
    "presets",
    "video-info",
    "video-edit",
    "frame",
    "schema",
];

fn main() -> anyhow::Result<()> {
    let started = std::time::Instant::now();
    if std::env::args().nth(1).as_deref() == Some("--startup-probe") {
        return probe::run(started);
    }
    if std::env::args().nth(1).as_deref() == Some("--memory-probe") {
        let cycles = std::env::args().nth(2).and_then(|n| n.parse().ok());
        return memprobe::run(cycles.unwrap_or(10));
    }
    // MCP tool calls run in a worker process started from this executable.
    snaptern_tools::mcp::run_worker_if_requested();
    logging::init();
    // AVIF, HEIC and JPEG XL for every `image::open` (clipboard, backdrops, thumbnails…).
    snaptern_media::image_codec::register_image_hooks();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Release builds on Windows have no console: borrow the terminal that started us, so
    // --help, --version and argument errors are visible there.
    #[cfg(all(windows, not(debug_assertions)))]
    if !args.is_empty() {
        // SAFETY: plain Win32 call without pointers; fails harmlessly without a parent console.
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(
                windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
    }
    // In-app updates: the terminal updater, and the helper that finishes a Windows update
    // after the old process has quit (see update/install.rs).
    match args.first().map(String::as_str) {
        Some("update") => return update::cli::run(&args[1..]),
        Some("--finish-update") => return update::install::finish_update(&args[1..]),
        _ => {}
    }
    // Agent and script commands (`screen --target …`, `record start`, `mcp`, `doctor`…)
    // never open a window: they talk to the running instance over the agent socket.
    if snaptern_tools::agent::cli::wants(&args) {
        std::process::exit(snaptern_tools::agent::cli::run(&args));
    }
    // The image and video tools of `snaptern-cli` (annotate, redact, beautify…).
    if args
        .first()
        .is_some_and(|a| TOOL_COMMANDS.contains(&a.as_str()))
    {
        let mut tool_args = vec![std::ffi::OsString::from("snaptern")];
        tool_args.extend(args.iter().map(std::ffi::OsString::from));
        snaptern_tools::cli::main_with(tool_args);
    }
    let command = cli::parse(args.iter().cloned())?;
    if let cli::Command::Screenshots(dir) = &command {
        return shots::render_all(dir);
    }
    // Hand the command to an already running instance (instant hotkeys via `snaptern area`).
    if ipc::forward(&args) {
        return Ok(());
    }
    let app = app::App::new();
    app.run(command)
}
