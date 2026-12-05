//! `snaptern --memory-probe [CYCLES]`: runs the capture flow headlessly CYCLES times (freeze
//! the screen, select an area, open it in the editor, draw a rectangle, wait for live text,
//! close the editor) and prints the process memory after each step as one JSON object.
//!
//! The image is a Retina-sized 3024x1964 screen (`SNAPTERN_PROBE_IMAGE` picks a picture to
//! scale to that size). Windows render with Slint's software renderer, so GPU memory of the
//! real window renderer is not part of the numbers; everything the app allocates is.

use crate::app::App;
use snaptern_capture::{DisplayCapture, DisplayInfo};
use std::time::{Duration, Instant};

const SCREEN: (u32, u32) = (1512, 982);
const SCALE: f32 = 2.0;
const EDITOR: (u32, u32) = (1280, 800);

pub fn run(cycles: usize) -> anyhow::Result<()> {
    crate::shots::install_pumped_platform()?;
    let tmp = std::env::temp_dir().join(format!("snaptern-memprobe-{}", std::process::id()));
    // SAFETY: single-threaded at this point; no other threads read the environment.
    unsafe {
        std::env::set_var("SNAPTERN_CONFIG_DIR", tmp.join("config"));
        std::env::set_var("SNAPTERN_DATA_DIR", tmp.join("data"));
    }
    let app = App::new();
    {
        let mut s = app.settings.borrow_mut();
        s.after_capture = snaptern_core::settings::AfterCapture::OpenEditor;
        // The probe must not replace what the user has on the clipboard.
        s.auto_copy = false;
        s.auto_save = false;
    }
    let image = screen_image()?;
    let mut samples = vec![sample("start")];
    let mut frames = Vec::new();
    let mut cycle_ms = Vec::new();
    let mut open_ms = Vec::new();
    for i in 0..cycles {
        let started = Instant::now();
        let capture = DisplayCapture {
            info: DisplayInfo {
                id: 1,
                name: "Probe".into(),
                x: 0,
                y: 0,
                width: SCREEN.0,
                height: SCREEN.1,
                scale_factor: SCALE,
                primary: true,
            },
            image: image.clone(),
        };
        crate::overlay::probe_capture(&app, capture);
        crate::shots::pump();
        open_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        frames.extend(crate::editor::probe_edit(EDITOR.0, EDITOR.1));
        settle(Duration::from_millis(400));
        cycle_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        samples.push(sample(&format!("cycle {}", i + 1)));
    }
    // Live text on the selected area, what each cycle ran in the background.
    let selection = image::imageops::crop_imm(
        &image,
        image.width() / 10,
        image.height() / 10,
        image.width() * 8 / 10,
        image.height() * 8 / 10,
    )
    .to_image();
    let mut ocr_ms: Vec<f64> = (0..8)
        .map(|_| {
            let started = Instant::now();
            let _ = snaptern_ml::recognize_text(&selection);
            started.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    ocr_ms.sort_by(f64::total_cmp);
    open_ms.sort_by(f64::total_cmp);
    drop(selection);
    settle(Duration::from_secs(2));
    samples.push(sample("idle"));
    // What the 180 s idle timer of the ML crate does.
    snaptern_ml::release_models();
    settle(Duration::from_secs(2));
    samples.push(sample("models released"));

    let peak = peak_footprint_mb();
    frames.sort_by(f64::total_cmp);
    cycle_ms.sort_by(f64::total_cmp);
    let samples_json: Vec<String> = samples
        .iter()
        .map(|(name, fp, live)| {
            format!("{{\"at\":\"{name}\",\"footprint_mb\":{fp:.1},\"malloc_live_mb\":{live:.1}}}")
        })
        .collect();
    println!(
        "{{\"cycles\":{cycles},\"peak_footprint_mb\":{peak:.1},\"frame_ms_median\":{:.2},\"frame_ms_p95\":{:.2},\"cycle_ms_median\":{:.0},\"open_ms_median\":{:.0},\"ocr_ms_median\":{:.0},\"ocr_ms_p95\":{:.0},\"samples\":[{}]}}",
        percentile(&frames, 0.5),
        percentile(&frames, 0.95),
        percentile(&cycle_ms, 0.5),
        percentile(&open_ms, 0.5),
        percentile(&ocr_ms, 0.5),
        percentile(&ocr_ms, 0.95),
        samples_json.join(",")
    );
    let _ = std::fs::remove_dir_all(tmp);
    Ok(())
}

fn screen_image() -> anyhow::Result<image::RgbaImage> {
    let (w, h) = (
        (SCREEN.0 as f32 * SCALE) as u32,
        (SCREEN.1 as f32 * SCALE) as u32,
    );
    Ok(match std::env::var_os("SNAPTERN_PROBE_IMAGE") {
        Some(path) => image::imageops::resize(
            &image::open(path)?.to_rgba8(),
            w,
            h,
            image::imageops::FilterType::Triangle,
        ),
        None => crate::shots::demo_image(w, h),
    })
}

/// Runs the headless event loop for `time`, so background threads finish and post back.
fn settle(time: Duration) {
    let started = Instant::now();
    while started.elapsed() < time {
        crate::shots::pump();
        crate::shots::forget_closed_windows();
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

fn sample(name: &str) -> (String, f64, f64) {
    (name.to_string(), footprint_mb(), malloc_live_mb())
}

#[cfg(target_os = "macos")]
fn rusage() -> libc::rusage_info_v4 {
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    // SAFETY: `info` is a valid rusage_info_v4 for the kernel to fill.
    unsafe {
        libc::proc_pid_rusage(
            std::process::id() as libc::c_int,
            libc::RUSAGE_INFO_V4,
            (&raw mut info).cast(),
        );
    }
    info
}

#[cfg(target_os = "macos")]
const MB: f64 = 1024.0 * 1024.0;

/// What Activity Monitor shows as Memory.
#[cfg(target_os = "macos")]
fn footprint_mb() -> f64 {
    rusage().ri_phys_footprint as f64 / MB
}

#[cfg(target_os = "macos")]
fn peak_footprint_mb() -> f64 {
    rusage().ri_lifetime_max_phys_footprint as f64 / MB
}

/// Bytes the system allocator has handed out and not got back, in every malloc zone.
#[cfg(target_os = "macos")]
fn malloc_live_mb() -> f64 {
    #[repr(C)]
    #[derive(Default)]
    struct MallocStatistics {
        blocks_in_use: u32,
        size_in_use: usize,
        max_size_in_use: usize,
        size_allocated: usize,
    }
    unsafe extern "C" {
        fn malloc_zone_statistics(zone: *mut libc::c_void, stats: *mut MallocStatistics);
    }
    let mut stats = MallocStatistics::default();
    // SAFETY: a null zone asks for the sum over all zones.
    unsafe { malloc_zone_statistics(std::ptr::null_mut(), &raw mut stats) };
    stats.size_in_use as f64 / MB
}

#[cfg(target_os = "linux")]
fn footprint_mb() -> f64 {
    proc_status_kb("RssAnon:") / 1024.0
}

#[cfg(target_os = "linux")]
fn peak_footprint_mb() -> f64 {
    proc_status_kb("VmHWM:") / 1024.0
}

#[cfg(target_os = "linux")]
fn malloc_live_mb() -> f64 {
    0.0
}

#[cfg(target_os = "linux")]
fn proc_status_kb(field: &str) -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with(field))?
                .split_whitespace()
                .nth(1)?
                .parse()
                .ok()
        })
        .unwrap_or(0.0)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn footprint_mb() -> f64 {
    0.0
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn peak_footprint_mb() -> f64 {
    0.0
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn malloc_live_mb() -> f64 {
    0.0
}
