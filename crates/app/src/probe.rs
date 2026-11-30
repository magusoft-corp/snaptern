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
                let (rss, private) = memory_mb().unwrap_or((-1.0, -1.0));
                println!("startup_ms={startup:.1} rss_mb={rss:.1} anon_mb={private:.1}");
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

/// Resident and private memory in MB. Private memory excludes shared libraries such as
/// Mesa's software GL, which CI runners without a GPU load.
#[cfg(target_os = "linux")]
fn memory_mb() -> Option<(f64, f64)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb = |field: &str| -> Option<f64> {
        status
            .lines()
            .find(|l| l.starts_with(field))?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()
    };
    Some((kb("VmRSS:")? / 1024.0, kb("RssAnon:")? / 1024.0))
}

/// Resident memory and the physical footprint, the figure Activity Monitor shows as Memory.
#[cfg(target_os = "macos")]
fn memory_mb() -> Option<(f64, f64)> {
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        libc::proc_pid_rusage(
            std::process::id() as libc::c_int,
            libc::RUSAGE_INFO_V4,
            (&raw mut info).cast(),
        )
    } == 0;
    let mb = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
    ok.then(|| (mb(info.ri_resident_size), mb(info.ri_phys_footprint)))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn memory_mb() -> Option<(f64, f64)> {
    None
}
