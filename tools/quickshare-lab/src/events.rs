//! Everything the lab observes becomes an event: a line in the running attempt's
//! `events.jsonl` and an entry in a ring buffer the web page polls.

use serde::Serialize;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{LineWriter, Write};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub seq: u64,
    /// Milliseconds since the attempt started (since the lab started when idle).
    pub t: u64,
    /// Unix time in milliseconds.
    pub wall: u64,
    pub src: String,
    pub level: String,
    pub msg: String,
}

struct Inner {
    seq: u64,
    started: Instant,
    file: Option<LineWriter<File>>,
    ring: VecDeque<Event>,
}

pub struct Recorder(Mutex<Inner>);

const RING: usize = 4000;

static REC: OnceLock<Recorder> = OnceLock::new();

pub fn rec() -> &'static Recorder {
    REC.get_or_init(|| {
        Recorder(Mutex::new(Inner {
            seq: 0,
            started: Instant::now(),
            file: None,
            ring: VecDeque::new(),
        }))
    })
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Recorder {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts writing to `path` and restarts the clock.
    pub fn begin(&self, path: &Path) -> std::io::Result<()> {
        let file = LineWriter::new(File::create(path)?);
        let mut inner = self.lock();
        inner.file = Some(file);
        inner.started = Instant::now();
        Ok(())
    }

    pub fn end(&self) {
        let mut inner = self.lock();
        if let Some(mut f) = inner.file.take() {
            let _ = f.flush();
        }
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.lock().started.elapsed().as_millis() as u64
    }

    pub fn push(&self, src: &str, level: &str, msg: String) {
        let mut inner = self.lock();
        inner.seq += 1;
        let event = Event {
            seq: inner.seq,
            t: inner.started.elapsed().as_millis() as u64,
            wall: now_ms(),
            src: src.to_string(),
            level: level.to_string(),
            msg,
        };
        if let Some(f) = inner.file.as_mut()
            && let Ok(line) = serde_json::to_string(&event)
        {
            let _ = writeln!(f, "{line}");
        }
        if inner.ring.len() >= RING {
            inner.ring.pop_front();
        }
        inner.ring.push_back(event);
    }

    pub fn since(&self, seq: u64, max_level_all: bool) -> Vec<Event> {
        let inner = self.lock();
        inner
            .ring
            .iter()
            .filter(|e| e.seq > seq)
            .filter(|e| {
                max_level_all || matches!(e.level.as_str(), "info" | "warn" | "error" | "milestone")
            })
            .cloned()
            .collect()
    }
}

/// Records an event: `ev!("ble", "info", "...", args)`.
#[macro_export]
macro_rules! ev {
    ($src:expr, $level:expr, $($arg:tt)*) => {
        $crate::events::rec().push($src, $level, format!($($arg)*))
    };
}

/// Routes the `log` crate (Snaptern's share crate, mdns-sd) into the recorder.
struct Logger;

impl log::Log for Logger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        let t = m.target();
        if t.starts_with("snaptern_share") || t.starts_with("quickshare_lab") {
            true
        } else {
            m.level() <= log::Level::Info
        }
    }

    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let src = if r.target().starts_with("snaptern_share::wire") {
            "wire"
        } else if r.target().starts_with("snaptern_share") {
            "share"
        } else if r.target().starts_with("mdns_sd") {
            "mdns-sd"
        } else {
            "lib"
        };
        let level = match r.level() {
            log::Level::Error => "error",
            log::Level::Warn => "warn",
            log::Level::Info => "info",
            log::Level::Debug => "debug",
            log::Level::Trace => "trace",
        };
        rec().push(src, level, r.args().to_string());
    }

    fn flush(&self) {}
}

pub fn install_logger() {
    static LOGGER: Logger = Logger;
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Trace);
}
