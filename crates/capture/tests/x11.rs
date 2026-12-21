//! Integration tests against a real X server. Run them under Xvfb only:
//! `env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE xvfb-run -a -s "-screen 0 1280x800x24" cargo test -p snaptern-capture`
//! They skip themselves when no X display is available or a Wayland session is present
//! (so they never touch a real desktop).

use snaptern_capture::*;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static SERIAL: Mutex<()> = Mutex::new(());

fn x11_available() -> bool {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_none() {
        eprintln!("skipping: needs an X11 display (run under xvfb-run)");
        return false;
    }
    true
}

fn tmp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("snaptern-capture-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Shows a solid-color test window via ImageMagick `display`; killed on drop.
struct TestWindow(Child);

impl TestWindow {
    fn show(dir: &Path, title: &str, w: u32, h: u32, x: i32, y: i32) -> Option<TestWindow> {
        let img = dir.join("win.png");
        image::RgbaImage::from_pixel(w, h, image::Rgba([220, 40, 90, 255]))
            .save(&img)
            .unwrap();
        let child = Command::new("display")
            .args(["-title", title, "-geometry", &format!("+{x}+{y}")])
            .arg(&img)
            .spawn()
            .ok()?;
        let tw = TestWindow(child);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if windows().unwrap().iter().any(|w| w.title.contains(title)) {
                std::thread::sleep(Duration::from_millis(200));
                return Some(tw);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn ffprobe(path: &Path, entries: &str) -> String {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", entries, "-of", "csv=p=0"])
        .arg(path)
        .output()
        .expect("ffprobe");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn duration(path: &Path) -> f64 {
    ffprobe(path, "format=duration").parse().unwrap_or(0.0)
}

#[test]
fn displays_and_screenshots() {
    if !x11_available() {
        return;
    }
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let list = displays().unwrap();
    assert!(!list.is_empty());
    assert_eq!(list.iter().filter(|d| d.primary).count(), 1);
    let shots = capture_all_displays().unwrap();
    assert_eq!(shots.len(), list.len());
    for s in &shots {
        let pw = (s.info.width as f32 * s.info.scale_factor).round() as u32;
        let ph = (s.info.height as f32 * s.info.scale_factor).round() as u32;
        assert_eq!(s.image.dimensions(), (pw, ph));
        assert!(s.image.pixels().all(|p| p.0[3] == 255));
    }
    let one = capture_display(list[0].id).unwrap();
    assert_eq!(one.image.dimensions(), shots[0].image.dimensions());

    // Latency of the shortcut path (all displays, frozen for the overlay).
    let t = Instant::now();
    let n = 10;
    for _ in 0..n {
        capture_all_displays().unwrap();
    }
    let per = t.elapsed() / n;
    let (w, h) = shots[0].image.dimensions();
    eprintln!("capture_all_displays {w}x{h}: {per:?} per call");
}

#[test]
fn window_list_and_capture_with_shadow() {
    if !x11_available() {
        return;
    }
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tmp_dir("window");
    let Some(_win) = TestWindow::show(&dir, "snaptern-test-window", 320, 200, 120, 90) else {
        eprintln!("skipping: ImageMagick `display` is not available");
        return;
    };
    let list = windows().unwrap();
    let info = list
        .iter()
        .find(|w| w.title.contains("snaptern-test-window"))
        .expect("test window listed");
    assert_eq!((info.width, info.height), (320, 200));
    // `display` windows have a 2 px border outside the captured area.
    assert!(
        (120..=124).contains(&info.x) && (90..=94).contains(&info.y),
        "{info:?}"
    );
    // Front-to-back: the newest mapped window is first.
    assert_eq!(list[0].id, info.id);

    let plain = capture_window(info.id, false).unwrap();
    assert_eq!(plain.dimensions(), (320, 200));
    assert_eq!(plain.get_pixel(160, 100).0, [220, 40, 90, 255]);

    let shadowed = capture_window(info.id, true).unwrap();
    let pad = shadow_padding(1.0);
    assert_eq!(
        shadowed.dimensions(),
        (320 + pad.left + pad.right, 200 + pad.top + pad.bottom)
    );
    assert_eq!(
        shadowed.get_pixel(pad.left + 160, pad.top + 100).0,
        [220, 40, 90, 255]
    );
    assert_eq!(shadowed.get_pixel(0, 0).0[3], 0);
    assert!(shadowed.get_pixel(pad.left + 160, pad.top + 200 + 6).0[3] > 30);
    let _ = std::fs::remove_dir_all(dir);
}

fn record_config(output: PathBuf) -> RecordConfig {
    let d = displays().unwrap()[0].clone();
    RecordConfig {
        target: RecordTarget::Region {
            display: d.id,
            x: 10,
            y: 20,
            width: 641,
            height: 361,
        },
        fps: 30,
        microphone: false,
        system_audio: false,
        show_cursor: true,
        cursor: None,
        output,
        click_highlights: false,
        no_dialogs: false,
    }
}

#[test]
fn records_playable_mp4() {
    if !x11_available() {
        return;
    }
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tmp_dir("record");
    let out = dir.join("clip.mp4");
    let t = Instant::now();
    let rec = Recorder::start(record_config(out.clone())).unwrap();
    eprintln!(
        "recorder started in {:?} with {}",
        t.elapsed(),
        rec.encoder_name()
    );
    std::thread::sleep(Duration::from_secs(2));
    let elapsed = rec.elapsed();
    let path = rec.stop().unwrap();
    assert_eq!(path, out);
    let dur = duration(&out);
    eprintln!("recorded {dur:.2}s (elapsed {elapsed:?})");
    assert!(
        (dur - elapsed.as_secs_f64()).abs() < 0.3,
        "duration {dur} vs {elapsed:?}"
    );
    assert_eq!(ffprobe(&out, "stream=width,height"), "640,360");
    assert_eq!(ffprobe(&out, "stream=codec_name"), "h264");
    // Segments are cleaned up; the cursor track sits next to the video.
    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".part"))
        .collect();
    assert!(leftovers.is_empty());
    let track = CursorTrack::load(&cursor_track_path(&out)).unwrap();
    assert_eq!((track.width, track.height), (640, 360));
    assert!(!track.samples.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn pause_resume_concatenates_segments() {
    if !x11_available() {
        return;
    }
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tmp_dir("pause");
    let out = dir.join("paused.mp4");
    let mut rec = Recorder::start(record_config(out.clone())).unwrap();
    let started = std::time::Instant::now();
    std::thread::sleep(Duration::from_millis(1200));
    rec.pause();
    assert!(rec.is_paused());
    let at_pause = rec.elapsed();
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(rec.elapsed(), at_pause);
    rec.resume();
    assert!(!rec.is_paused());
    std::thread::sleep(Duration::from_millis(1200));
    let elapsed = rec.elapsed();
    // The 1 s pause is left out; stopping and starting ffmpeg counts (slow on a busy machine).
    let wall = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(2300) && elapsed + Duration::from_millis(900) <= wall,
        "elapsed {elapsed:?} of {wall:?}"
    );
    rec.stop().unwrap();
    let dur = duration(&out);
    eprintln!("paused recording {dur:.2}s (elapsed {elapsed:?})");
    assert!(
        (dur - elapsed.as_secs_f64()).abs() < 0.4,
        "duration {dur} vs {elapsed:?}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn start_fails_fast_with_ffmpeg_error() {
    if !x11_available() {
        return;
    }
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tmp_dir("fail");
    let mut cfg = record_config(dir.join("nope.mp4"));
    // A directory as output makes ffmpeg exit immediately.
    std::fs::create_dir_all(dir.join("nope.part0.mp4")).unwrap();
    cfg.output = dir.join("nope.mp4");
    let t = Instant::now();
    let err = Recorder::start(cfg).err().expect("start must fail");
    assert!(
        t.elapsed() < Duration::from_secs(3),
        "took {:?}",
        t.elapsed()
    );
    let msg = err.to_string();
    assert!(msg.contains("ffmpeg"), "{msg}");
    let _ = std::fs::remove_dir_all(dir);
}

fn xtool(cmd: &str, args: &[&str]) -> bool {
    Command::new(cmd)
        .args(args)
        .status()
        .is_ok_and(|s| s.success())
}

/// Frame at `t` seconds as an RGBA image.
fn frame_at(video: &Path, t: f64, dir: &Path) -> image::RgbaImage {
    let png = dir.join(format!("frame-{t}.png"));
    let ok = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-ss", &t.to_string(), "-i"])
        .arg(video)
        .args(["-frames:v", "1"])
        .arg(&png)
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "ffmpeg frame extraction");
    image::open(&png).unwrap().to_rgba8()
}

/// Pixels within `r` of `(cx, cy)` that differ clearly from the solid background.
fn foreign_pixels(img: &image::RgbaImage, cx: u32, cy: u32, r: u32) -> usize {
    let bg = img.get_pixel(5, 5).0;
    let mut n = 0;
    for y in cy.saturating_sub(r)..(cy + r).min(img.height()) {
        for x in cx.saturating_sub(r)..(cx + r).min(img.width()) {
            let p = img.get_pixel(x, y).0;
            if (0..3).any(|i| (p[i] as i32 - bg[i] as i32).abs() > 40) {
                n += 1;
            }
        }
    }
    n
}

/// Records with `mode` while xdotool moves the pointer, clicks quickly and the root cursor
/// changes to a text cursor; returns the track and a frame with the pointer at (200, 150).
fn record_with_pointer(mode: RecordCursor, name: &str) -> Option<(CursorTrack, image::RgbaImage)> {
    if !xtool("xdotool", &["version"]) || !xtool("xsetroot", &["-version"]) {
        eprintln!("skipping: xsetroot / xdotool are not available");
        return None;
    }
    let dir = tmp_dir(name);
    let out = dir.join("clip.mp4");
    let mut cfg = record_config(out.clone());
    cfg.cursor = Some(mode);
    // Set up the screen only once the recorder is connected: Xvfb resets itself (root
    // background, pointer position) when its last client disconnects.
    let rec = Recorder::start(cfg).unwrap();
    assert!(xtool(
        "xsetroot",
        &["-solid", "#3366cc", "-cursor_name", "left_ptr"]
    ));
    // Xvfb only draws the pointer while the XTest client that moved it is connected, so
    // this xdotool stays alive until after the frame checked below.
    let mut mover = Command::new("xdotool")
        .args(["mousemove", "200", "150", "sleep", "1.5"])
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(1000));
    // Shorter than one 16 ms poll: only the XInput2 events can see it.
    assert!(xtool("xdotool", &["mousedown", "1", "mouseup", "1"]));
    std::thread::sleep(Duration::from_millis(200));
    assert!(xtool("xdotool", &["click", "3"]));
    std::thread::sleep(Duration::from_millis(200));
    assert!(xtool("xsetroot", &["-cursor_name", "xterm"]));
    assert!(xtool("xdotool", &["mousemove", "300", "200"]));
    std::thread::sleep(Duration::from_millis(500));
    rec.stop().unwrap();
    let _ = mover.wait();
    let _ = xtool("xsetroot", &["-cursor_name", "left_ptr"]);
    let track = CursorTrack::load(&cursor_track_path(&out)).unwrap();
    // Region origin is (10, 20): the pointer at (200, 150) is at (190, 130) in the video.
    let frame = frame_at(&out, 0.8, &dir);
    let _ = std::fs::remove_dir_all(dir);
    Some((track, frame))
}

#[test]
fn editable_cursor_track_has_clicks_shapes_and_clean_frames() {
    if !x11_available() {
        return;
    }
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some((track, frame)) = record_with_pointer(RecordCursor::Editable, "editable") else {
        return;
    };
    assert_eq!(track.version, 2);
    assert!(!track.cursor_in_video);
    assert!(
        track.samples.iter().any(|s| (s.x, s.y) == (190.0, 130.0)),
        "{:?}",
        track.samples
    );
    let lefts = track
        .samples
        .windows(2)
        .filter(|w| w[0].buttons & 1 == 0 && w[1].buttons & 1 != 0)
        .count();
    let rights = track
        .samples
        .windows(2)
        .filter(|w| w[0].buttons & 2 == 0 && w[1].buttons & 2 != 0)
        .count();
    assert_eq!((lefts, rights), (1, 1), "{:?}", track.samples);
    assert_eq!(track.samples.last().unwrap().buttons, 0);
    let shapes: Vec<u8> = track.samples.iter().map(|s| s.shape).collect();
    assert!(shapes.contains(&shape::TEXT), "shapes {shapes:?}");
    assert!(track.samples.windows(2).all(|w| w[0].t <= w[1].t));
    let foreign = foreign_pixels(&frame, 190, 130, 14);
    assert_eq!(foreign, 0, "system cursor found in an Editable recording");
}

#[test]
fn baked_cursor_is_in_the_frames() {
    if !x11_available() {
        return;
    }
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some((track, frame)) = record_with_pointer(RecordCursor::Baked, "baked") else {
        return;
    };
    assert!(track.cursor_in_video);
    assert!(foreign_pixels(&frame, 190, 130, 14) > 10);
}
