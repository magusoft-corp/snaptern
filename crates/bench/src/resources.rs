use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;

use serde::Serialize;

/// Models, ONNX Runtime and FFmpeg as the parent resolved them. Children receive them
/// through the same environment variables the app reads, so every child sees one set.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Resources {
    pub models: Option<PathBuf>,
    pub onnxruntime: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    pub ffmpeg_version: Option<String>,
    /// None when no ffprobe sits next to the resolved ffmpeg; children then probe through
    /// `ffmpeg -i`, as the installed app does with its bundled ffmpeg.
    pub ffprobe: Option<PathBuf>,
    pub scratch_dir: PathBuf,
}

const MODELS: &str = "SNAPTERN_MODELS";
const ORT: &str = "ORT_DYLIB_PATH";
const FFMPEG: &str = "SNAPTERN_FFMPEG";
const FFPROBE: &str = "SNAPTERN_FFPROBE";
const SCRATCH: &str = "SNAPTERN_BENCH_DIR";

fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(target_os = "macos")]
fn installed_app(relative: &str) -> Option<PathBuf> {
    let p = std::path::Path::new("/Applications/Snaptern.app/Contents").join(relative);
    p.exists().then_some(p)
}

#[cfg(not(target_os = "macos"))]
fn installed_app(_relative: &str) -> Option<PathBuf> {
    None
}

impl Resources {
    pub fn resolve() -> Self {
        let models = env_path(MODELS).or_else(|| installed_app("Resources/models"));
        let onnxruntime = env_path(ORT).or_else(|| installed_app("MacOS/libonnxruntime.dylib"));
        let ffmpeg = env_path(FFMPEG)
            .or_else(|| installed_app("MacOS/ffmpeg"))
            .or_else(snaptern_media::ffmpeg_path);
        let ffmpeg_version = ffmpeg.as_ref().and_then(|exe| {
            let out = Command::new(exe).arg("-version").output().ok()?;
            let text = String::from_utf8_lossy(&out.stdout);
            text.lines().next().map(str::to_owned)
        });
        let ffprobe = env_path(FFPROBE).or_else(|| {
            let dir = ffmpeg.as_ref()?.parent()?;
            let p = dir.join(format!("ffprobe{}", std::env::consts::EXE_SUFFIX));
            p.is_file().then_some(p)
        });
        let scratch_dir = std::env::temp_dir().join("snaptern-bench");
        if let Err(e) = std::fs::create_dir_all(&scratch_dir) {
            eprintln!("cannot create {}: {e}", scratch_dir.display());
        }
        Self {
            models,
            onnxruntime,
            ffmpeg,
            ffmpeg_version,
            ffprobe,
            scratch_dir,
        }
    }

    pub fn apply(&self, cmd: &mut Command) {
        for (var, value) in [
            (MODELS, &self.models),
            (ORT, &self.onnxruntime),
            (FFMPEG, &self.ffmpeg),
            (FFPROBE, &self.ffprobe),
        ] {
            if let Some(v) = value {
                cmd.env(var, v);
            }
        }
        cmd.env(SCRATCH, &self.scratch_dir);
        if self.ffprobe.is_none()
            && let Some(path) = path_without("ffprobe")
        {
            cmd.env("PATH", path);
        }
    }
}

/// PATH minus every entry that holds `tool`.
fn path_without(tool: &str) -> Option<OsString> {
    let path = std::env::var_os("PATH")?;
    let file = format!("{tool}{}", std::env::consts::EXE_SUFFIX);
    let kept: Vec<PathBuf> = std::env::split_paths(&path)
        .filter(|dir| !dir.join(&file).is_file())
        .collect();
    std::env::join_paths(kept).ok()
}

/// The shared scratch dir for generated inputs (clips, encoded images), which stay between
/// runs so generating them is paid once.
pub fn scratch_dir() -> PathBuf {
    let dir = env_path(SCRATCH).unwrap_or_else(|| std::env::temp_dir().join("snaptern-bench"));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// A sibling binary of this executable, e.g. `target/release/snaptern-mcp`.
pub fn sibling(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let p = exe
        .parent()?
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    p.is_file().then_some(p)
}

/// The reason ML benchmarks skip, or None when OCR can run.
pub fn ml_missing() -> Option<String> {
    if snaptern_ml::runtime_path().is_none_or(|p| !p.is_file()) {
        return Some("ONNX Runtime library not found (ORT_DYLIB_PATH)".to_owned());
    }
    if !snaptern_ml::ocr_available() {
        return Some("OCR models not found (SNAPTERN_MODELS)".to_owned());
    }
    None
}

pub fn ffmpeg_missing() -> Option<String> {
    snaptern_media::ffmpeg_path()
        .is_none()
        .then(|| "ffmpeg not found (SNAPTERN_FFMPEG or PATH)".to_owned())
}
