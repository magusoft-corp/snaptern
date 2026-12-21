//! The webcam next to a real screen recording, started the old way (screen first) and the
//! new way (camera live first). Needs a webcam and an X server; run under Xvfb only:
//! `env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE xvfb-run -a -s "-screen 0 1280x800x24" \
//!   cargo test -p snaptern-capture --test camera_x11 -- --ignored --nocapture`

use snaptern_capture::*;
use std::path::Path;
use std::time::{Duration, Instant};

const LENGTH: Duration = Duration::from_secs(3);

fn screen_config(output: &Path) -> RecordConfig {
    let display = displays().unwrap().into_iter().next().unwrap();
    RecordConfig {
        target: RecordTarget::Display(display.id),
        fps: 30,
        microphone: false,
        system_audio: false,
        show_cursor: false,
        cursor: Some(RecordCursor::Hidden),
        output: output.to_path_buf(),
        click_highlights: false,
        no_dialogs: false,
    }
}

fn duration(path: &Path) -> f64 {
    snaptern_media::probe(path).unwrap().duration
}

fn x11_available() -> bool {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_none() {
        eprintln!("skipping: needs an X11 display (run under xvfb-run)");
        return false;
    }
    true
}

/// Before: the screen started, then the camera was spawned (and not waited for), so the
/// recording began without the camera.
#[test]
#[ignore = "uses the webcam"]
fn old_order_misses_the_start() {
    if !x11_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let screen = dir.path().join("old.mp4");
    let recorder = Recorder::start(screen_config(&screen)).unwrap();
    let spawned_at = recorder.elapsed().as_secs_f64();
    let mut cam = CameraRecorder::open().unwrap();
    cam.wait_ready(CAMERA_START_TIMEOUT).unwrap();
    let live_at = recorder.elapsed().as_secs_f64();
    let started = Instant::now() - recorder.elapsed();
    cam.attach(&screen, started);
    std::thread::sleep(LENGTH);
    let camera = cam.stop().unwrap();
    recorder.stop().unwrap();
    println!(
        "OLD: screen {:.2} s; camera spawned at {spawned_at:.3} s, first frame at {live_at:.3} s \
         of the screen; camera video {:.2} s => no camera for the first {live_at:.3} s",
        duration(&screen),
        duration(&camera)
    );
}

/// After: the camera is opened when the recording is requested and the screen starts once
/// it delivers frames, so the camera covers the recording from its first frame.
#[test]
#[ignore = "uses the webcam"]
fn new_order_covers_the_start() {
    if !x11_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let screen = dir.path().join("new.mp4");
    let requested = Instant::now();
    let mut cam = CameraRecorder::open().unwrap();
    cam.wait_ready(CAMERA_START_TIMEOUT).unwrap();
    let ready = requested.elapsed().as_secs_f64();
    let recorder = Recorder::start(screen_config(&screen)).unwrap();
    let started = Instant::now() - recorder.elapsed();
    cam.attach(&screen, started);
    std::thread::sleep(LENGTH);
    recorder.stop().unwrap();
    let camera = cam.stop().unwrap();
    let offset = snaptern_core::video::camera_offset(&screen);
    let (screen_len, camera_len) = (duration(&screen), duration(&camera));
    println!(
        "NEW: camera live {ready:.3} s after the request; screen {screen_len:.2} s; camera \
         video starts {:.3} s before the screen (offset {offset:.3}); camera covers screen \
         0.00–{:.2} s",
        -offset,
        camera_len + offset
    );
    assert!(offset <= 0.0, "camera began before the screen: {offset}");
    assert!(
        camera_len + offset >= screen_len,
        "camera covers the screen: {camera_len} {offset} {screen_len}"
    );
}
