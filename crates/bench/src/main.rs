//! Process-isolated benchmarks of Snaptern's window-free hot paths.
//!
//! The parent runs every selected benchmark as `snaptern-bench --one <name>` in a fresh
//! child process, so peak RSS and footprint belong to that benchmark alone, then prints a
//! markdown table and optionally writes all records as JSON. Add a benchmark by adding one
//! [`BenchDef`] to a group's `BENCHES` table; add a group by listing its table in
//! [`registry`].

mod alloc;
mod capture;
mod capture_live;
mod codec;
mod core;
mod input;
mod media;
mod ml;
mod postcapture;
mod render;
mod resources;
mod runner;
mod startup;
mod sys;
mod tools;

use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

use runner::{BenchDef, Record, Runner};

#[global_allocator]
static GLOBAL: alloc::Counting = alloc::Counting;

fn registry() -> Vec<&'static BenchDef> {
    [
        render::BENCHES,
        codec::BENCHES,
        capture::BENCHES,
        core::BENCHES,
        postcapture::BENCHES,
        ml::BENCHES,
        media::BENCHES,
        startup::BENCHES,
        tools::BENCHES,
        capture_live::BENCHES,
    ]
    .into_iter()
    .flatten()
    .collect()
}

const USAGE: &str = "usage: snaptern-bench [--filter <substr>]... [--list] [--json <path>] [--iters-scale <f>] [--runs <n>]";

struct Args {
    filters: Vec<String>,
    list: bool,
    json: Option<PathBuf>,
    iters_scale: f64,
    runs: usize,
    one: Option<String>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        filters: Vec::new(),
        list: false,
        json: None,
        iters_scale: 1.0,
        runs: 1,
        one: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |flag: &str| it.next().ok_or_else(|| format!("{flag} needs a value"));
        match arg.as_str() {
            "--filter" => args.filters.push(value("--filter")?),
            "--list" => args.list = true,
            "--json" => args.json = Some(value("--json")?.into()),
            "--iters-scale" => {
                let v = value("--iters-scale")?;
                args.iters_scale = v
                    .parse()
                    .ok()
                    .filter(|f: &f64| *f > 0.0)
                    .ok_or_else(|| format!("--iters-scale: {v} is not a positive number"))?;
            }
            "--runs" => {
                let v = value("--runs")?;
                args.runs = v
                    .parse()
                    .ok()
                    .filter(|n: &usize| *n > 0)
                    .ok_or_else(|| format!("--runs: {v} is not a positive integer"))?;
            }
            "--one" => args.one = Some(value("--one")?),
            "-h" | "--help" => return Err(USAGE.to_owned()),
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    Ok(args)
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let all = registry();
    if let Some(name) = &args.one {
        return run_child(&all, name, args.iters_scale);
    }
    let selected: Vec<&BenchDef> = all
        .into_iter()
        .filter(|d| args.filters.is_empty() || args.filters.iter().any(|f| d.name.contains(f)))
        .collect();
    if args.list {
        for d in &selected {
            println!("{:<36} {}", d.name, d.about);
        }
        return ExitCode::SUCCESS;
    }
    if selected.is_empty() {
        eprintln!("no benchmark matches the filters");
        return ExitCode::from(2);
    }
    if cfg!(debug_assertions) {
        eprintln!(
            "WARNING: this is a debug build. The numbers are NOT valid; build with `cargo build --release -p snaptern-bench`."
        );
    }
    run_parent(&selected, &args)
}

fn run_child(all: &[&BenchDef], name: &str, iters_scale: f64) -> ExitCode {
    let Some(def) = all.iter().find(|d| d.name == name) else {
        eprintln!("no benchmark named {name}");
        return ExitCode::from(2);
    };
    let mut runner = Runner::new(iters_scale);
    (def.run)(&mut runner);
    let record = runner.finish(def);
    println!(
        "{}",
        serde_json::to_string(&record).expect("record serializes")
    );
    ExitCode::SUCCESS
}

fn run_parent(selected: &[&BenchDef], args: &Args) -> ExitCode {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("cannot find own executable: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut environment = sys::Environment::detect();
    environment.runs = args.runs;
    environment.resources = resources::Resources::resolve();
    if let Some(ffmpeg) = &environment.resources.ffmpeg
        && selected.iter().any(|d| d.group == media::GROUP)
        && let Err(e) = media::prepare(ffmpeg)
    {
        eprintln!("preparing the media clips failed: {e}");
    }
    let started = Instant::now();
    let total = selected.len() * args.runs;
    let mut records = Vec::with_capacity(total);
    for run in 1..=args.runs {
        for def in selected {
            eprint!(
                "[{}/{total}] run {run} {} ... ",
                records.len() + 1,
                def.name
            );
            let t = Instant::now();
            let mut record = spawn(&exe, def, args.iters_scale, &environment.resources);
            record.run = run;
            let status = match (&record.error, &record.skipped) {
                (Some(e), _) => format!("FAILED: {e}"),
                (None, Some(reason)) => format!("skipped: {reason}"),
                (None, None) => format!("{:.1} s", t.elapsed().as_secs_f64()),
            };
            eprintln!("{status}");
            records.push(record);
        }
    }
    environment.load_average_end = sys::load_average();
    eprintln!("suite took {:.1} s", started.elapsed().as_secs_f64());
    print_table(selected, &records);
    if let Some(path) = &args.json {
        let doc = serde_json::json!({ "environment": environment, "results": records });
        let text = serde_json::to_string_pretty(&doc).expect("report serializes");
        if let Err(e) = std::fs::write(path, text) {
            eprintln!("cannot write {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
        eprintln!("wrote {}", path.display());
    }
    if records.iter().any(|r| r.error.is_some()) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn spawn(
    exe: &std::path::Path,
    def: &BenchDef,
    iters_scale: f64,
    resources: &resources::Resources,
) -> Record {
    let failed = |error: String| Record {
        name: def.name.to_owned(),
        group: def.group.to_owned(),
        about: def.about.to_owned(),
        error: Some(error),
        ..Record::default()
    };
    let mut cmd = Command::new(exe);
    cmd.args(["--one", def.name, "--iters-scale", &iters_scale.to_string()])
        .stdin(Stdio::null())
        .stderr(Stdio::inherit());
    resources.apply(&mut cmd);
    let output = cmd.output();
    let output = match output {
        Ok(o) => o,
        Err(e) => return failed(format!("could not start child: {e}")),
    };
    if !output.status.success() {
        return failed(format!("child exited with {}", output.status));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let Some(line) = stdout.lines().rev().find(|l| !l.trim().is_empty()) else {
        return failed("child printed no record".to_owned());
    };
    serde_json::from_str(line).unwrap_or_else(|e| failed(format!("unreadable record: {e}")))
}

fn opt(v: Option<f64>, digits: usize) -> String {
    v.map_or_else(|| "-".to_owned(), |v| format!("{v:.digits$}"))
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let mid = v.len() / 2;
    if v.len().is_multiple_of(2) {
        (v[mid - 1] + v[mid]) / 2.0
    } else {
        v[mid]
    }
}

/// Median over runs of a per-run figure, None unless every run has it.
fn median_of(runs: &[&Record], get: fn(&Record) -> Option<f64>) -> Option<f64> {
    runs.iter()
        .map(|r| get(r))
        .collect::<Option<Vec<_>>>()
        .map(median)
}

/// Max over runs of a per-run memory figure.
fn max_of(runs: &[&Record], get: fn(&Record) -> Option<f64>) -> Option<f64> {
    runs.iter().filter_map(|r| get(r)).reduce(f64::max)
}

/// One row per benchmark. With several runs, timings are the median of the per-run medians
/// (min and max per-run median beside it) and memory is the max of any run.
fn print_table(selected: &[&BenchDef], records: &[Record]) {
    println!(
        "| name | median ms | run medians ms | p95 ms | cold ms | CPU ms | child CPU ms | cpu/wall | allocs/iter | MB allocated/iter | peak heap MB | max RSS MB | child RSS MB | footprint MB |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|");
    let blank = "| | | | | | | | | | | | |";
    for def in selected {
        let runs: Vec<&Record> = records.iter().filter(|r| r.name == def.name).collect();
        if let Some(e) = runs.iter().find_map(|r| r.error.as_ref()) {
            println!("| {} | FAILED: {e} {blank}", def.name);
            continue;
        }
        if let Some(reason) = runs.iter().find_map(|r| r.skipped.as_ref()) {
            println!("| {} | skipped: {reason} {blank}", def.name);
            continue;
        }
        let timed = runs.iter().all(|r| r.iters > 0);
        let medians: Vec<f64> = runs.iter().map(|r| r.wall_ms.median).collect();
        let (lo, hi) = medians
            .iter()
            .fold((f64::MAX, f64::MIN), |(lo, hi), &m| (lo.min(m), hi.max(m)));
        let (med, range, p95) = if !timed {
            ("-".to_owned(), "-".to_owned(), "-".to_owned())
        } else {
            (
                format!("{:.3}", median(medians)),
                if runs.len() > 1 {
                    format!("{lo:.3} .. {hi:.3}")
                } else {
                    "-".to_owned()
                },
                format!(
                    "{:.3}",
                    median(runs.iter().map(|r| r.wall_ms.p95).collect())
                ),
            )
        };
        println!(
            "| {} | {med} | {range} | {p95} | {:.3} | {} | {} | {} | {:.1} | {:.2} | {} | {} | {} | {} |",
            def.name,
            median(runs.iter().map(|r| r.cold_ms).collect()),
            opt(median_of(&runs, |r| r.cpu_ms_median), 3),
            opt(median_of(&runs, |r| r.child_cpu_ms_median), 3),
            opt(median_of(&runs, |r| r.cpu_per_wall), 2),
            median(runs.iter().map(|r| r.allocs_per_iter).collect()),
            median(runs.iter().map(|r| r.alloc_bytes_per_iter).collect()) / (1024.0 * 1024.0),
            opt(max_of(&runs, |r| Some(r.peak_live_heap_mb)), 1),
            opt(max_of(&runs, |r| r.max_rss_mb), 0),
            opt(max_of(&runs, |r| r.child_max_rss_mb), 0),
            opt(max_of(&runs, |r| r.peak_footprint_mb), 0),
        );
    }
}
