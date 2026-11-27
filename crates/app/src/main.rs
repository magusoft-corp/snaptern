// Hide the console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

slint::include_modules!();

mod app;
mod cli;
mod imaging;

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
mod tray;

// Headless rendering of every screen to PNG for docs (`--screenshots DIR`).
mod shots;

fn main() -> anyhow::Result<()> {
    let command = cli::parse(std::env::args().skip(1))?;
    if let cli::Command::Screenshots(dir) = &command {
        return shots::render_all(dir);
    }
    let app = app::App::new();
    app.run(command)
}
