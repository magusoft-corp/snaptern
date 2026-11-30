use snaptern_capture::{DisplayInfo, capture_all_displays, capture_display, displays, windows};

use crate::input::{digest, hash};
use crate::runner::{BenchDef, Runner};

const GROUP: &str = "capture-live";

pub const BENCHES: &[BenchDef] = &[
    BenchDef {
        name: "capture-live/all-displays",
        group: GROUP,
        about: "capture_all_displays(), the frozen screens the region overlay opens on; pixels stay in memory",
        run: all_displays,
    },
    BenchDef {
        name: "capture-live/primary-display",
        group: GROUP,
        about: "capture_display(primary), a full-screen capture; pixels stay in memory",
        run: primary_display,
    },
    BenchDef {
        name: "capture-live/windows",
        group: GROUP,
        about: "windows(), the window list the window-capture picker reads",
        run: window_list,
    },
];

#[cfg(target_os = "macos")]
fn permitted() -> bool {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
    }
    // SAFETY: a read-only query with no arguments; it never shows a prompt.
    unsafe { CGPreflightScreenCaptureAccess() }
}

#[cfg(not(target_os = "macos"))]
fn permitted() -> bool {
    true
}

/// The displays, or None after recording why the benchmark skips.
fn ready(r: &mut Runner) -> Option<Vec<DisplayInfo>> {
    if !permitted() {
        r.skip("no Screen Recording permission for this terminal");
        return None;
    }
    if snaptern_capture::is_wayland() {
        r.skip("Wayland captures go through a portal that asks the user each session");
        return None;
    }
    match displays() {
        Ok(list) if !list.is_empty() => Some(list),
        Ok(_) => {
            r.skip("no displays");
            None
        }
        Err(e) => {
            r.skip(format!("displays(): {e}"));
            None
        }
    }
}

fn size_note(d: &DisplayInfo) -> String {
    format!("{}x{} pt at {}x", d.width, d.height, d.scale_factor)
}

fn all_displays(r: &mut Runner) {
    let Some(list) = ready(r) else { return };
    let n = list.len();
    r.work(format!(
        "{n} display(s): {}",
        list.iter().map(size_note).collect::<Vec<_>>().join(", ")
    ));
    r.measure(1, 15, |_| {
        let caps = capture_all_displays().expect("captured");
        assert_eq!(caps.len(), n);
        caps.iter().fold(1, |a, c| {
            assert!(c.image.width() >= c.info.width, "physical pixels");
            hash(a ^ digest(&c.image))
        }) | 1
    });
}

fn primary_display(r: &mut Runner) {
    let Some(list) = ready(r) else { return };
    let primary = list.iter().find(|d| d.primary).unwrap_or(&list[0]).clone();
    r.work(format!("primary display {}", size_note(&primary)));
    r.measure(1, 20, |_| {
        let cap = capture_display(primary.id).expect("captured");
        assert_eq!(cap.info.id, primary.id);
        assert!(cap.image.width() >= primary.width, "physical pixels");
        digest(&cap.image)
    });
}

fn window_list(r: &mut Runner) {
    if ready(r).is_none() {
        return;
    }
    let n = windows().expect("windows").len();
    r.work(format!("{n} windows listed"));
    r.measure(2, 30, |_| {
        let list = windows().expect("windows");
        hash(list.len() as u64 + 1) | 1
    });
}
