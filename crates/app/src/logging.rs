//! Minimal logger: warnings to stderr by default; with `SNAPTERN_LOG=<file>` everything
//! from info up goes to that file (used by the packaged-app smoke tests and for bug
//! reports). `SNAPTERN_LOG=-` logs info to stderr; `SNAPTERN_LOG_LEVEL=debug` adds detail.

use std::io::Write;
use std::sync::Mutex;

struct Logger {
    level: log::LevelFilter,
    file: Option<Mutex<std::fs::File>>,
}

impl log::Log for Logger {
    fn enabled(&self, meta: &log::Metadata) -> bool {
        meta.level() <= self.level && meta.target().starts_with("snaptern")
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!(
            "{} {:5} {}: {}\n",
            chrono::Local::now().format("%H:%M:%S%.3f"),
            record.level(),
            record.target(),
            record.args()
        );
        match &self.file {
            Some(f) => {
                if let Ok(mut f) = f.lock() {
                    let _ = f.write_all(line.as_bytes());
                    let _ = f.flush();
                }
            }
            None => eprint!("{line}"),
        }
    }

    fn flush(&self) {}
}

pub fn init() {
    let target = std::env::var("SNAPTERN_LOG").ok().filter(|s| !s.is_empty());
    let file = target.as_deref().filter(|t| *t != "-").and_then(|path| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()
    });
    let level = match std::env::var("SNAPTERN_LOG_LEVEL").ok().as_deref() {
        Some("debug") => log::LevelFilter::Debug,
        Some("trace") => log::LevelFilter::Trace,
        _ if target.is_some() => log::LevelFilter::Info,
        _ => log::LevelFilter::Warn,
    };
    let logger = Logger {
        level,
        file: file.map(Mutex::new),
    };
    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(level);
    }
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        log::error!(
            "panic on thread {}: {info}\n{}",
            thread.name().unwrap_or("?"),
            std::backtrace::Backtrace::force_capture()
        );
        default_hook(info);
    }));
}
