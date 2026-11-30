use std::path::PathBuf;

use snaptern_core::cursor::{CURSOR_TRACK_VERSION, CursorSample, CursorTrack, shape};
use snaptern_core::motion::{CameraTrack, CursorPath, auto_zooms};
use snaptern_core::project::{load_project, save_project};
use snaptern_core::settings::Settings;
use snaptern_core::video::{CursorMode, VideoProject};

use crate::input::{K5, digest, hash, mixed_doc, screenshot};
use crate::runner::{BenchDef, Runner};

const GROUP: &str = "core";

pub const BENCHES: &[BenchDef] = &[
    BenchDef {
        name: "core/project-save/5k",
        group: GROUP,
        about: "project::save_project of a 5K document with 20 annotations to a temp file (base stored as PNG)",
        run: project_save,
    },
    BenchDef {
        name: "core/project-load/5k",
        group: GROUP,
        about: "project::load_project of a 5K document with 20 annotations from a temp file",
        run: project_load,
    },
    BenchDef {
        name: "core/camera-track/10min",
        group: GROUP,
        about: "motion::CameraTrack::build for a 10-minute 1080p timeline with auto zooms and a 60 Hz cursor track",
        run: camera_track,
    },
    BenchDef {
        name: "core/cursor-path/10min",
        group: GROUP,
        about: "motion::CursorPath::build (styled cursor) for the same 10-minute timeline",
        run: cursor_path,
    },
    BenchDef {
        name: "core/settings-load",
        group: GROUP,
        about: "Settings::load_from of a file written by Settings::save_to (defaults with auto_copy flipped)",
        run: settings_load,
    },
];

/// A file in the temp dir that is removed when the benchmark ends.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!("snaptern-bench-{}-{name}", std::process::id())))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn file_sum(path: &std::path::Path) -> u64 {
    let len = std::fs::metadata(path).expect("written file").len();
    assert!(len > 0, "file is not empty");
    hash(len) | 1
}

fn project_save(r: &mut Runner) {
    let (doc, _) = mixed_doc(screenshot(K5), 20);
    let file = TempFile::new("save.snaptern");
    r.work("5120x2880 base plus 20 annotations written");
    r.measure(1, 80, |_| {
        save_project(&doc, &file.0).expect("saved");
        file_sum(&file.0)
    });
}

fn project_load(r: &mut Runner) {
    let (doc, _) = mixed_doc(screenshot(K5), 20);
    let expected = digest(&doc.base);
    let file = TempFile::new("load.snaptern");
    save_project(&doc, &file.0).expect("saved");
    r.work(format!(
        "{:.1} MB project read",
        std::fs::metadata(&file.0).expect("written").len() as f64 / 1e6
    ));
    r.measure(1, 80, |_| {
        let loaded = load_project(&file.0).expect("loaded");
        assert_eq!(loaded.state.annotations.len(), 20);
        let sum = digest(&loaded.base);
        assert_eq!(sum, expected, "base round trip");
        sum
    });
}

/// The 10-minute timeline of `ten_minute_timelines_build_quickly` in
/// crates/core/src/motion.rs: a 60 Hz Lissajous cursor with a click every 3 s.
fn timeline() -> (VideoProject, CursorTrack) {
    let duration = 600.0;
    let samples = (0..(duration * 60.0) as usize)
        .map(|i| {
            let t = i as f64 / 60.0;
            CursorSample {
                t,
                x: 960.0 + 700.0 * (t * 0.7).sin() as f32,
                y: 540.0 + 400.0 * (t * 1.1).cos() as f32,
                buttons: u8::from(t % 3.0 < 0.1),
                shape: shape::ARROW,
            }
        })
        .collect();
    let track = CursorTrack {
        version: CURSOR_TRACK_VERSION,
        width: 1920,
        height: 1080,
        samples,
        cursor_in_video: false,
    };
    let mut project = VideoProject::new("a.mp4".into(), duration, 1920, 1080);
    project.zooms = auto_zooms(&track, duration, 2.0);
    assert!(!project.zooms.is_empty(), "auto zooms found");
    project.cursor.mode = CursorMode::Styled;
    (project, track)
}

fn camera_track(r: &mut Runner) {
    let (project, track) = timeline();
    r.work(format!(
        "{} cursor samples, {} zooms",
        track.samples.len(),
        project.zooms.len()
    ));
    r.measure(3, 1500, |_| {
        let cam = CameraTrack::build(&project, Some(&track));
        assert!(!cam.is_empty(), "camera track has keys");
        hash(cam.len() as u64)
    });
}

fn cursor_path(r: &mut Runner) {
    let (project, track) = timeline();
    r.work(format!("{} cursor samples", track.samples.len()));
    r.measure(3, 300, |_| {
        let path = CursorPath::build(&track, &project.cursor, &project);
        assert!(!path.is_empty(), "cursor path has points");
        hash(path.len() as u64)
    });
}

fn settings_load(r: &mut Runner) {
    let file = TempFile::new("settings.json");
    let mut saved = Settings::default();
    // A non-default value, so a parse failure (which falls back to defaults) fails the check.
    saved.auto_copy = !saved.auto_copy;
    saved.save_to(&file.0).expect("settings written");
    let len = std::fs::metadata(&file.0).expect("written").len();
    r.work(format!("{len} byte settings file parsed"));
    r.measure(20, 100_000, |_| {
        let loaded = Settings::load_from(&file.0);
        assert!(loaded == saved, "settings round trip");
        hash(len)
    });
}
