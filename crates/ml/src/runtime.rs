use crate::MlError;
use ort::{environment::Environment, session::Session};
use std::{
    collections::{HashMap, hash_map::Entry},
    env,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

const REPO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn executable_dir() -> Option<PathBuf> {
    env::current_exe().ok()?.parent().map(Path::to_owned)
}

pub fn model_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<_> = env::var_os("SNAPTERN_MODELS")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .collect();
    if let Some(bin) = executable_dir() {
        dirs.push(bin.join("models"));
        if cfg!(target_os = "macos") {
            dirs.push(bin.join("../Resources/models"));
        }
    }
    dirs.push(snaptern_core::settings::data_dir().join("models"));
    if cfg!(debug_assertions) {
        dirs.push(Path::new(REPO).join("models"));
    }
    dirs
}

pub(crate) fn model(name: &str) -> Result<PathBuf, MlError> {
    model_dirs()
        .iter()
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
        .ok_or_else(|| MlError::ModelMissing(name.to_owned()))
}

/// Keep each dictionary paired with the weights from the same directory.
pub(crate) fn recognizer(name: &str) -> Option<(PathBuf, PathBuf)> {
    model_dirs().iter().find_map(|dir| {
        let model = dir.join(format!("{name}.onnx"));
        let dict = dir.join(format!("{name}.txt"));
        (model.is_file() && dict.is_file()).then_some((model, dict))
    })
}

/// Locate the native library without loading it. An explicit override may name a file or directory.
pub fn runtime_path() -> Option<PathBuf> {
    let filename = format!(
        "{}onnxruntime{}",
        env::consts::DLL_PREFIX,
        env::consts::DLL_SUFFIX
    );
    let mut paths = Vec::new();
    if let Some(path) = env::var_os("ORT_DYLIB_PATH")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
    {
        paths.push(if path.is_dir() {
            path.join(&filename)
        } else {
            path
        });
    }
    if let Some(bin) = executable_dir() {
        paths.extend([bin.join(&filename), bin.join("../lib").join(&filename)]);
        if cfg!(target_os = "macos") {
            paths
                .extend(["../Frameworks", "../Resources"].map(|dir| bin.join(dir).join(&filename)));
        }
    }
    paths.push(
        snaptern_core::settings::data_dir()
            .join("onnxruntime")
            .join(&filename),
    );
    if cfg!(debug_assertions) {
        paths.push(
            Path::new(REPO)
                .join("third_party/onnxruntime/lib")
                .join(filename),
        );
    }
    paths
        .into_iter()
        .find(|p| p.is_file())
        .and_then(|p| p.canonicalize().ok())
}

#[derive(Default)]
pub(crate) struct Models {
    environment: Option<Environment>,
    sessions: HashMap<PathBuf, Session>,
    dictionaries: HashMap<PathBuf, Arc<Vec<String>>>,
}

impl Models {
    pub(crate) fn session(&mut self, path: &Path) -> Result<&mut Session, MlError> {
        match self.sessions.entry(path.to_owned()) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => {
                if self.environment.is_none() {
                    let lib = runtime_path().ok_or_else(|| {
                        MlError::Other("ONNX Runtime library missing (ORT_DYLIB_PATH)".into())
                    })?;
                    self.environment = Some(
                        ort::init_from(&lib)
                            .map_err(|e| MlError::Other(format!("{}: {e}", lib.display())))?
                            .with_name("Snaptern")
                            .with_telemetry(false)
                            .build()?,
                    );
                }
                let mut builder = Session::builder(self.environment.as_ref().unwrap())?
                    .with_intra_threads(num_cpus::get_physical().min(num_cpus::get()).max(1))?
                    .with_intra_op_spinning(false)?;
                // Full-resolution segmentation has large temporary feature maps.
                // Returning them to the allocator avoids caching GiBs between edits.
                if path.ends_with("birefnet-lite.onnx") {
                    builder = builder
                        .with_execution_providers([ort::ep::CPU::default()
                            .with_arena_allocator(false)
                            .build()])?
                        .with_memory_pattern(false)?;
                }
                let session = builder
                    .commit_from_file(path)
                    .map_err(|e| MlError::Other(format!("{}: {e}", path.display())))?;
                Ok(entry.insert(session))
            }
        }
    }

    pub(crate) fn dictionary(&mut self, path: &Path) -> Result<Arc<Vec<String>>, MlError> {
        let dict = match self.dictionaries.entry(path.to_owned()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let content = std::fs::read_to_string(path)
                    .map_err(|e| MlError::Other(format!("{}: {e}", path.display())))?;
                let mut chars = vec![String::new()]; // CTC blank
                chars.extend(
                    content
                        .trim_start_matches('\u{feff}')
                        .lines()
                        .map(String::from),
                );
                chars.push(" ".into()); // Paddle's use_space_char
                entry.insert(Arc::new(chars))
            }
        };
        Ok(Arc::clone(dict))
    }

    fn clear(&mut self) {
        self.sessions.clear();
        self.dictionaries.clear();
        // ort allows one environment per process. It must survive session eviction.
    }
}

const IDLE: Duration = Duration::from_secs(180);
#[derive(Default)]
struct Cache {
    models: Models,
    last_use: Option<Instant>,
    worker_running: bool,
}
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Mutex::default);

pub(crate) fn with_models<T>(
    f: impl FnOnce(&mut Models) -> Result<T, MlError>,
) -> Result<T, MlError> {
    let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    run_locked(cache, f)
}

/// [`with_models`], or `None` right away when another inference holds the models.
pub(crate) fn try_with_models<T>(
    f: impl FnOnce(&mut Models) -> Result<T, MlError>,
) -> Option<Result<T, MlError>> {
    let cache = match CACHE.try_lock() {
        Ok(cache) => cache,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return None,
    };
    Some(run_locked(cache, f))
}

fn run_locked<T>(
    mut cache: std::sync::MutexGuard<'_, Cache>,
    f: impl FnOnce(&mut Models) -> Result<T, MlError>,
) -> Result<T, MlError> {
    if !cache.worker_running {
        std::thread::Builder::new()
            .name("snaptern-model-idle".into())
            .spawn(evict_idle)
            .map_err(|e| MlError::Other(e.to_string()))?;
        cache.worker_running = true;
    }
    let result = f(&mut cache.models);
    cache.last_use = Some(Instant::now());
    result
}

fn evict_idle() {
    let mut delay = IDLE;
    loop {
        std::thread::sleep(delay);
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        delay = cache
            .last_use
            .map_or(Duration::ZERO, |at| IDLE.saturating_sub(at.elapsed()));
        if delay.is_zero() {
            cache.models.clear();
            cache.worker_running = false;
            return;
        }
    }
}

pub fn release_models() {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.models.clear();
    cache.last_use = None;
}
