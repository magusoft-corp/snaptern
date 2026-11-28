//! Keystroke recording on X11: run under Xvfb with xdotool installed
//! (`env -u WAYLAND_DISPLAY xvfb-run -a cargo test -p snaptern-capture --test keys_x11`).

#[cfg(target_os = "linux")]
#[test]
fn records_shortcuts_but_not_typing() {
    use std::process::Command;
    if std::env::var_os("DISPLAY").is_none()
        || std::env::var_os("WAYLAND_DISPLAY").is_some()
        || Command::new("xdotool").arg("version").output().is_err()
    {
        eprintln!("skipped: needs X11 (Xvfb) and xdotool");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let screen = dir.path().join("rec.mp4");
    let rec = snaptern_capture::KeyRecorder::start(&screen).expect("XInput2 available");
    std::thread::sleep(std::time::Duration::from_millis(300));
    for keys in ["ctrl+s", "a", "b", "shift+c", "Return", "ctrl+shift+k"] {
        assert!(
            Command::new("xdotool")
                .args(["key", keys])
                .status()
                .unwrap()
                .success()
        );
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    let path = rec.stop().unwrap().expect("shortcuts were recorded");
    let track = snaptern_core::keys::KeyTrack::load(&path).unwrap();
    let keys: Vec<&str> = track.strokes.iter().map(|s| s.keys.as_str()).collect();
    assert_eq!(keys, ["Ctrl+S", "Enter", "Ctrl+Shift+K"]);
    assert!(track.strokes.windows(2).all(|w| w[0].t < w[1].t));
}
