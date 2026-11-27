//! `snaptern --startup-probe`: opens the home window, waits for the first rendered frame,
//! then prints `startup_ms=<n> rss_mb=<n>` and exits. Used by CI to enforce budgets.

use slint::ComponentHandle;
use std::time::Instant;

pub fn run(started: Instant) -> anyhow::Result<()> {
    let verbose = std::env::var_os("SNAPTERN_PROBE_VERBOSE").is_some();
    if verbose {
        eprintln!("main: {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
    }
    let window = crate::HomeWindow::new()?;
    if verbose {
        eprintln!(
            "window created: {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    let weak = window.as_weak();
    let mut first_frame: Option<f64> = None;
    window.window().set_rendering_notifier(move |state, _| {
        if matches!(state, slint::RenderingState::AfterRendering) && first_frame.is_none() {
            first_frame = Some(started.elapsed().as_secs_f64() * 1000.0);
            let startup = first_frame.unwrap();
            let weak = weak.clone();
            // Let the app settle into idle before measuring memory.
            slint::Timer::single_shot(std::time::Duration::from_millis(1500), move || {
                println!(
                    "startup_ms={startup:.1} rss_mb={:.1} anon_mb={:.1}",
                    status_mb("VmRSS:").unwrap_or(-1.0),
                    status_mb("RssAnon:").unwrap_or(-1.0)
                );
                if let Some(w) = weak.upgrade() {
                    let _ = w.hide();
                }
                let _ = slint::quit_event_loop();
            });
        }
    })?;
    window.show()?;
    if verbose {
        eprintln!("shown: {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
    }
    slint::run_event_loop()?;
    Ok(())
}

/// A memory field from /proc/self/status in MB. `RssAnon` excludes shared libraries such as
/// Mesa's software GL, which CI runners without a GPU load.
fn status_mb(field: &str) -> Option<f64> {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let kb: f64 = status
            .lines()
            .find(|l| l.starts_with(field))?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()?;
        Some(kb / 1024.0)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = field;
        None
    }
}
