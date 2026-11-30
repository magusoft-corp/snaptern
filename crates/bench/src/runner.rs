use std::hint::black_box;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::{alloc, sys};

/// One registered benchmark. `run` builds its inputs, then calls [`Runner::measure`]
/// (or [`Runner::skip`]) exactly once.
pub struct BenchDef {
    pub name: &'static str,
    pub group: &'static str,
    pub about: &'static str,
    pub run: fn(&mut Runner),
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    wall_ns: u64,
    self_cpu_ns: Option<u64>,
    child_cpu_ns: Option<u64>,
    allocs: u64,
    alloc_bytes: u64,
    peak_growth: u64,
}

struct Measurement {
    cold: Sample,
    samples: Vec<Sample>,
    checksum: u64,
}

pub struct Runner {
    iters_scale: f64,
    measurement: Option<Measurement>,
    work: String,
    skipped: Option<String>,
    watched: Option<u32>,
}

impl Runner {
    pub fn new(iters_scale: f64) -> Self {
        Self {
            iters_scale,
            measurement: None,
            work: String::new(),
            skipped: None,
            watched: None,
        }
    }

    /// Runs `f` once cold, `warmup` times unrecorded, then `iters` recorded times (scaled by
    /// `--iters-scale`, at least 1 unless `iters` is 0, which reports only the cold run).
    /// `f` gets a running call index (0 for the cold run) and returns a checksum of its
    /// output, which must not be 0.
    pub fn measure(&mut self, warmup: usize, iters: usize, mut f: impl FnMut(usize) -> u64) {
        assert!(self.measurement.is_none(), "measure called twice");
        let mut checksum = 0u64;
        let mut fold = |sum: u64| {
            assert_ne!(sum, 0, "benchmark returned a zero checksum");
            // Multiply-rotate so repeated identical sums never cancel to 0.
            checksum = ((checksum ^ sum).wrapping_mul(0x9e37_79b9_7f4a_7c15)).rotate_left(29) | 1;
        };
        let watched = self.watched;
        let mut index = 0;
        let cold = sample(watched, || {
            fold(black_box(f(index)));
        });
        index += 1;
        for _ in 0..warmup {
            fold(black_box(f(index)));
            index += 1;
        }
        let iters = if iters == 0 {
            0
        } else {
            ((iters as f64 * self.iters_scale).round() as usize).max(1)
        };
        let samples = (0..iters)
            .map(|_| {
                let s = sample(watched, || fold(black_box(f(index))));
                index += 1;
                s
            })
            .collect();
        self.measurement = Some(Measurement {
            cold,
            samples,
            checksum,
        });
    }

    /// Human note of what one iteration produced, e.g. "3840x2160 frame".
    pub fn work(&mut self, note: impl Into<String>) {
        self.work = note.into();
    }

    /// Counts the CPU of a long-lived process this one has not waited for (a server it
    /// talks to) as child CPU of every sample.
    pub fn watch_process(&mut self, pid: u32) {
        self.watched = Some(pid);
    }

    pub fn skip(&mut self, reason: impl Into<String>) {
        self.skipped = Some(reason.into());
    }

    pub fn finish(self, def: &BenchDef) -> Record {
        let mut record = Record {
            name: def.name.to_owned(),
            group: def.group.to_owned(),
            about: def.about.to_owned(),
            work: self.work,
            skipped: self.skipped,
            max_rss_mb: sys::max_rss_bytes().map(mb),
            child_max_rss_mb: sys::child_max_rss_bytes().map(mb),
            peak_footprint_mb: sys::peak_footprint_bytes().map(mb),
            ..Record::default()
        };
        if record.skipped.is_some() {
            return record;
        }
        let m = self
            .measurement
            .unwrap_or_else(|| panic!("{} neither measured nor skipped", def.name));
        let iters = m.samples.len();
        let samples = if iters == 0 { vec![m.cold] } else { m.samples };
        let n = samples.len() as f64;
        let mut wall: Vec<f64> = samples.iter().map(|s| ms(s.wall_ns)).collect();
        wall.sort_by(f64::total_cmp);
        let sorted = |get: fn(&Sample) -> Option<u64>| {
            let mut v: Vec<f64> = samples.iter().filter_map(get).map(ms).collect();
            v.sort_by(f64::total_cmp);
            (v.len() == samples.len()).then_some(v)
        };
        let self_cpu = sorted(|s| s.self_cpu_ns);
        let child_cpu = sorted(|s| s.child_cpu_ns);
        let cpu = sorted(|s| Some(s.self_cpu_ns? + s.child_cpu_ns?));
        let total_wall: f64 = wall.iter().sum();
        record.iters = iters;
        record.cold_ms = ms(m.cold.wall_ns);
        record.wall_ms = Stats {
            median: percentile(&wall, 0.5),
            p95: percentile(&wall, 0.95),
            min: wall[0],
            max: wall[wall.len() - 1],
        };
        record.cpu_ms_median = cpu.as_deref().map(|v| percentile(v, 0.5));
        record.self_cpu_ms_median = self_cpu.as_deref().map(|v| percentile(v, 0.5));
        record.child_cpu_ms_median = child_cpu.as_deref().map(|v| percentile(v, 0.5));
        record.cpu_per_wall = cpu
            .as_deref()
            .filter(|_| total_wall > 0.0)
            .map(|v| v.iter().sum::<f64>() / total_wall);
        record.allocs_per_iter = samples.iter().map(|s| s.allocs).sum::<u64>() as f64 / n;
        record.alloc_bytes_per_iter = samples.iter().map(|s| s.alloc_bytes).sum::<u64>() as f64 / n;
        record.peak_live_heap_mb = mb(samples.iter().map(|s| s.peak_growth).max().unwrap_or(0));
        record.checksum = m.checksum;
        record
    }
}

fn sample(watched: Option<u32>, f: impl FnOnce()) -> Sample {
    let watched_cpu = || match watched {
        Some(pid) => sys::pid_cpu_ns(pid),
        None => Some(0),
    };
    let base = alloc::reset_peak();
    let before = alloc::snapshot();
    let cpu_before = sys::cpu_times();
    let watched_before = watched_cpu();
    let start = Instant::now();
    f();
    let wall_ns = start.elapsed().as_nanos() as u64;
    let watched_after = watched_cpu();
    let cpu_after = sys::cpu_times();
    let after = alloc::snapshot();
    let delta = |a: Option<u64>, b: Option<u64>| a.zip(b).map(|(a, b)| b.saturating_sub(a));
    let watched_delta = delta(watched_before, watched_after);
    Sample {
        wall_ns,
        self_cpu_ns: delta(cpu_before.map(|c| c.0), cpu_after.map(|c| c.0)),
        child_cpu_ns: delta(cpu_before.map(|c| c.1), cpu_after.map(|c| c.1))
            .zip(watched_delta)
            .map(|(c, w)| c + w),
        allocs: after.count - before.count,
        alloc_bytes: after.bytes - before.bytes,
        peak_growth: alloc::peak().saturating_sub(base),
    }
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    let i = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted[i]
}

fn ms(ns: u64) -> f64 {
    ns as f64 / 1e6
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Stats {
    pub median: f64,
    pub p95: f64,
    pub min: f64,
    pub max: f64,
}

/// What a child prints for its one benchmark; the parent collects them into the report.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Record {
    pub name: String,
    pub group: String,
    /// 1-based index of the `--runs` pass this record belongs to.
    pub run: usize,
    pub about: String,
    pub iters: usize,
    pub cold_ms: f64,
    pub wall_ms: Stats,
    /// Self plus child CPU.
    pub cpu_ms_median: Option<f64>,
    pub self_cpu_ms_median: Option<f64>,
    /// CPU of waited-for child processes (ffmpeg, snaptern-cli) plus any watched server.
    pub child_cpu_ms_median: Option<f64>,
    /// Self plus child CPU over wall time.
    pub cpu_per_wall: Option<f64>,
    pub allocs_per_iter: f64,
    pub alloc_bytes_per_iter: f64,
    pub peak_live_heap_mb: f64,
    pub max_rss_mb: Option<f64>,
    /// Largest max RSS of a single waited-for child.
    pub child_max_rss_mb: Option<f64>,
    pub peak_footprint_mb: Option<f64>,
    pub checksum: u64,
    pub work: String,
    pub skipped: Option<String>,
    /// Set by the parent when the child crashed or printed no record.
    pub error: Option<String>,
}
