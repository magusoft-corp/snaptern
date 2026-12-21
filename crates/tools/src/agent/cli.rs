//! The agent commands of the `snaptern` executable:
//!
//! ```text
//! snaptern screen|window|area --target T [--out P] [--no-editor] [--json] [--shadow]
//! snaptern record start --target T [--out P] [--fps 30] [--show-clicks] [--max 120s] [--json]
//! snaptern record stop [--id ID] [--json]      snaptern record status [--id ID] [--json]
//! snaptern targets [--json]
//! snaptern mcp [--expect VERSION]              snaptern mcp install [--only ID,…] [--json]
//! snaptern doctor [--fix] [--json]             snaptern grant | revoke [--json]
//! snaptern evidence --steps steps.json --out DIR [--json]
//! snaptern export INPUT [--format gif] [--start S] [--end S] [--speed X] [--width W]
//! ```
//!
//! With `--json` the answer (or `{"error": {code, message, hint}}`) goes to stdout as one JSON
//! object; the exit code tells the error kind ([`super::ErrorCode::exit_code`]).

use super::{AgentError, ErrorCode, Op, RecordStartArgs, ScreenshotArgs, client, setup};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(name = "snaptern", disable_version_flag = true)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(clap::Args, Debug, Clone)]
struct CaptureArgs {
    /// screen[:N], window:"<title regex>", window-id:N, app:<name> or rect:x,y,w,h.
    #[arg(long)]
    target: Option<String>,
    /// Output file (.png, .jpg, .webp…); default in the Snaptern Agent folder.
    #[arg(long, short = 'o', alias = "output")]
    out: Option<PathBuf>,
    /// Save only; never open the editor (always the case for these commands).
    #[arg(long)]
    no_editor: bool,
    /// Add a drop shadow to window captures.
    #[arg(long)]
    shadow: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Screenshot a screen (default: the primary one).
    Screen(CaptureArgs),
    /// Screenshot a window (--target window:"…", app:… or window-id:N).
    Window(CaptureArgs),
    /// Screenshot an area (--target rect:x,y,w,h).
    Area(CaptureArgs),
    /// Record without anyone at the keyboard.
    Record {
        #[command(subcommand)]
        action: RecordCmd,
    },
    /// Screens and windows agents can capture.
    #[command(alias = "list-targets")]
    Targets {
        #[arg(long)]
        json: bool,
    },
    /// The MCP server on stdio, or `mcp install`.
    Mcp {
        #[command(subcommand)]
        action: Option<McpCmd>,
        /// The Snaptern version the agent configuration was written for.
        #[arg(long)]
        expect: Option<String>,
        #[arg(long, short = 'V')]
        version: bool,
    },
    /// Check that agents can use Snaptern, and fix what can be fixed.
    Doctor {
        /// Register the MCP server, refresh the launcher, install the GNOME Shell helper.
        #[arg(long)]
        fix: bool,
        #[arg(long)]
        json: bool,
    },
    /// Allow agents to capture without dialogs (run once, by you, not by an agent).
    Grant {
        #[arg(long)]
        json: bool,
    },
    /// Forget that grant; agents get `permission_required` again.
    Revoke {
        #[arg(long)]
        json: bool,
    },
    /// Collect screenshots and recordings into a numbered set, clip.mp4 and summary.md.
    Evidence {
        /// JSON with {"title": …, "steps": [{"title", "screenshot"|"recording", "note"}]}.
        #[arg(long)]
        steps: PathBuf,
        #[arg(long, short = 'o')]
        out: PathBuf,
        /// Seconds each screenshot shows in clip.mp4 (0 leaves them out).
        #[arg(long)]
        still_secs: Option<f64>,
        #[arg(long)]
        json: bool,
    },
    /// Convert a video to MP4, WebM, GIF or animated WebP (trim, speed, size).
    Export {
        input: PathBuf,
        #[arg(long)]
        format: Option<String>,
        #[arg(long, value_parser = parse_duration)]
        start: Option<f64>,
        #[arg(long, value_parser = parse_duration)]
        end: Option<f64>,
        #[arg(long)]
        speed: Option<f64>,
        #[arg(long)]
        width: Option<u32>,
        #[arg(long)]
        fps: Option<u32>,
        #[arg(long)]
        mute: bool,
        #[arg(long, short = 'o', alias = "output")]
        out: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum RecordCmd {
    /// Start recording; returns {id, path} at once.
    Start {
        #[arg(long)]
        target: String,
        #[arg(long, short = 'o', alias = "output")]
        out: Option<PathBuf>,
        #[arg(long)]
        fps: Option<u32>,
        /// Draw a ring at every mouse click.
        #[arg(long)]
        show_clicks: bool,
        /// Stop by itself after this long (120s, 2m, 1m30s; default 120s).
        #[arg(long, value_parser = parse_duration)]
        max: Option<f64>,
        #[arg(long)]
        json: bool,
    },
    /// Stop and finish the file; returns {path, duration, size}.
    Stop {
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Running and finished agent recordings.
    Status {
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum McpCmd {
    /// Register Snaptern in every Claude Code profile, Codex home and other agent found.
    Install {
        /// Only these agent ids (claude-code, codex, cursor…), comma-separated.
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        #[arg(long)]
        json: bool,
    },
}

/// `120`, `120s`, `2m`, `1m30s`, `1.5`.
pub fn parse_duration(s: &str) -> Result<f64, String> {
    let s = s.trim().to_ascii_lowercase();
    if let Ok(v) = s.parse::<f64>() {
        return Ok(v);
    }
    let mut total = 0.0;
    let mut num = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
            continue;
        }
        let v: f64 = num.parse().map_err(|_| format!("bad duration {s:?}"))?;
        num.clear();
        total += match c {
            'h' => v * 3600.0,
            'm' => v * 60.0,
            's' => v,
            _ => return Err(format!("bad duration {s:?} (use 90, 90s, 2m or 1m30s)")),
        };
    }
    if !num.is_empty() {
        return Err(format!(
            "bad duration {s:?}: a number needs a unit after another"
        ));
    }
    Ok(total)
}

/// Whether `args` (without the program name) are an agent command this module runs.
pub fn wants(args: &[String]) -> bool {
    let first = args.first().map(String::as_str).unwrap_or("");
    let has = |flag: &str| {
        args.iter()
            .any(|a| a == flag || a.starts_with(&format!("{flag}=")))
    };
    match first {
        "screen" | "window" | "area" => {
            has("--target") || has("--out") || has("-o") || has("--json") || has("--no-editor")
        }
        "record" => matches!(
            args.get(1).map(String::as_str),
            Some("start" | "stop" | "status")
        ),
        "targets" | "list-targets" | "mcp" | "doctor" | "evidence" | "export" | "grant"
        | "revoke" => true,
        _ => false,
    }
}

fn absolute(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|d| d.join(p))
            .unwrap_or_else(|_| p.to_path_buf())
    }
}

/// Prints `result` and returns the exit code.
fn finish(json: bool, result: Result<Value, AgentError>, text: impl Fn(&Value) -> String) -> i32 {
    match result {
        Ok(v) => {
            if json {
                println!("{}", serde_json::to_string(&v).unwrap_or_default());
            } else {
                println!("{}", text(&v));
            }
            for w in v["warnings"].as_array().into_iter().flatten() {
                if let Some(w) = w.as_str() {
                    eprintln!("warning: {w}");
                }
            }
            0
        }
        Err(e) => {
            if json {
                println!("{}", json!({ "error": e }));
            } else {
                eprintln!("error: {}", e.message);
                if let Some(h) = &e.hint {
                    eprintln!("hint: {h}");
                }
            }
            e.code.exit_code()
        }
    }
}

fn any_err(e: anyhow::Error) -> AgentError {
    AgentError::failed(format!("{e:#}"))
}

/// Runs an agent command; `args` without the program name. Returns the exit code.
pub fn run(args: &[String]) -> i32 {
    let argv = std::iter::once("snaptern".to_string()).chain(args.iter().cloned());
    let cli = match Cli::try_parse_from(argv) {
        Ok(c) => c,
        Err(e) => {
            let code = if e.use_stderr() { 2 } else { 0 };
            let _ = e.print();
            return code;
        }
    };
    match cli.command {
        Cmd::Screen(a) => screenshot(a, "screen"),
        Cmd::Window(a) => screenshot(a, "window"),
        Cmd::Area(a) => screenshot(a, "area"),
        Cmd::Record { action } => record(action),
        Cmd::Targets { json } => finish(json, client::request(Op::ListTargets), |v| {
            let mut out = String::new();
            for s in v["screens"].as_array().into_iter().flatten() {
                out.push_str(&format!(
                    "{}\t{}\t{}\n",
                    s["target"].as_str().unwrap_or(""),
                    s["name"].as_str().unwrap_or(""),
                    s["bounds"]
                ));
            }
            for w in v["windows"].as_array().into_iter().flatten() {
                out.push_str(&format!(
                    "{}\t{}\t{}{}\n",
                    w["target"].as_str().unwrap_or(""),
                    w["app"].as_str().unwrap_or(""),
                    w["title"].as_str().unwrap_or(""),
                    if w["allowed"] == false {
                        "\t(denied)"
                    } else {
                        ""
                    }
                ));
            }
            if let Some(h) = v["hint"].as_str() {
                out.push_str(&format!("hint: {h}\n"));
            }
            out.trim_end().to_string()
        }),
        Cmd::Mcp {
            action: Some(McpCmd::Install { only, json }),
            ..
        } => finish(
            json,
            setup::mcp_install(&only)
                .map(|r| serde_json::to_value(r).unwrap_or_default())
                .map_err(any_err),
            |v| {
                let mut out = format!("agents start: {}\n", v["command"].as_str().unwrap_or(""));
                for w in v["written"].as_array().into_iter().flatten() {
                    out.push_str(&format!(
                        "{:<10} {:<12} {}{}\n",
                        w["change"].as_str().unwrap_or(""),
                        w["agent"].as_str().unwrap_or(""),
                        w["config"].as_str().unwrap_or(""),
                        w["error"]
                            .as_str()
                            .map(|e| format!(" ({e})"))
                            .unwrap_or_default()
                    ));
                }
                out.push_str("Restart the agents (or start a new session) to load Snaptern.");
                out
            },
        ),
        Cmd::Mcp {
            action: None,
            expect,
            version,
        } => {
            if version {
                println!("snaptern {}", env!("CARGO_PKG_VERSION"));
                return 0;
            }
            if let Some(want) = expect.as_deref()
                && setup::older(env!("CARGO_PKG_VERSION"), want)
            {
                eprintln!(
                    "snaptern mcp: this is Snaptern {} but the agent configuration expects {want}; \
                     run `snaptern doctor`",
                    env!("CARGO_PKG_VERSION")
                );
            }
            match crate::mcp::serve_stdio() {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("snaptern mcp: {e:#}");
                    1
                }
            }
        }
        Cmd::Doctor { fix, json } => doctor(fix, json),
        Cmd::Grant { json } => finish(json, client::request(Op::Grant), |v| {
            let mut out: Vec<String> = v["steps"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str().map(|s| format!("✓ {s}")))
                .collect();
            match v["action_required"].as_str() {
                Some(a) => out.push(format!("One more step: {a}")),
                None => out.push("Agents can now capture without asking.".into()),
            }
            out.join("\n")
        }),
        Cmd::Revoke { json } => finish(json, client::request(Op::Revoke), |v| {
            let mut out: Vec<String> = v["steps"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str().map(|s| format!("✓ {s}")))
                .collect();
            out.push("Agents must be granted access again (`snaptern grant`).".into());
            out.join("\n")
        }),
        Cmd::Evidence {
            steps,
            out,
            still_secs,
            json,
        } => finish(
            json,
            super::evidence::build(&super::evidence::EvidenceParams {
                steps: None,
                steps_file: Some(absolute(&steps)),
                out: absolute(&out),
                still_secs,
            })
            .map(|r| serde_json::to_value(r).unwrap_or_default())
            .map_err(any_err),
            |v| {
                format!(
                    "{}\n\nWrote {} file(s) to {}",
                    v["markdown"].as_str().unwrap_or(""),
                    v["files"].as_array().map_or(0, Vec::len),
                    v["dir"].as_str().unwrap_or("")
                )
            },
        ),
        Cmd::Export {
            input,
            format,
            start,
            end,
            speed,
            width,
            fps,
            mute,
            out,
            json,
        } => finish(
            json,
            crate::export::export(&crate::export::ExportParams {
                input: absolute(&input),
                format,
                start,
                end,
                speed,
                width,
                fps,
                mute,
                output: out.as_deref().map(absolute),
            })
            .map(|r| serde_json::to_value(r).unwrap_or_default())
            .map_err(any_err),
            |v| v["path"].as_str().unwrap_or("").to_string(),
        ),
    }
}

fn screenshot(a: CaptureArgs, kind: &str) -> i32 {
    let target = match (a.target, kind) {
        (Some(t), _) => t,
        (None, "screen") => "screen".into(),
        (None, _) => {
            return finish(
                a.json,
                Err(AgentError::invalid(format!(
                    "`snaptern {kind}` without the editor needs --target"
                ))),
                |_| String::new(),
            );
        }
    };
    let args = ScreenshotArgs {
        target,
        out: a.out.as_deref().map(absolute),
        shadow: a.shadow,
    };
    finish(a.json, client::request(Op::Screenshot(args)), |v| {
        v["path"].as_str().unwrap_or("").to_string()
    })
}

fn record(action: RecordCmd) -> i32 {
    match action {
        RecordCmd::Start {
            target,
            out,
            fps,
            show_clicks,
            max,
            json,
        } => finish(
            json,
            client::request(Op::RecordStart(RecordStartArgs {
                target,
                out: out.as_deref().map(absolute),
                fps,
                show_clicks,
                max_secs: max,
            })),
            |v| {
                format!(
                    "{}\t{}",
                    v["id"].as_str().unwrap_or(""),
                    v["path"].as_str().unwrap_or("")
                )
            },
        ),
        RecordCmd::Stop { id, json } => finish(json, client::request(Op::RecordStop { id }), |v| {
            format!(
                "{}\t{:.1} s\t{} bytes",
                v["path"].as_str().unwrap_or(""),
                v["duration"].as_f64().unwrap_or(0.0),
                v["size"]
            )
        }),
        RecordCmd::Status { id, json } => {
            // Status never starts the app: nothing can be recording without it.
            let result = super::ipc::call(&super::Request::new(Op::RecordStatus { id }))
                .and_then(|r| r.into_result())
                .or_else(|e| {
                    if e.code == ErrorCode::NotRunning {
                        Ok(json!({ "recordings": [] }))
                    } else {
                        Err(e)
                    }
                });
            finish(json, result, |v| {
                let list = v["recordings"].as_array().cloned().unwrap_or_default();
                if list.is_empty() {
                    return "no agent recordings".into();
                }
                list.iter()
                    .map(|r| {
                        format!(
                            "{}\t{}\t{}",
                            r["id"].as_str().unwrap_or(""),
                            r["state"].as_str().unwrap_or(""),
                            r["path"].as_str().unwrap_or("")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        }
    }
}

fn doctor(fix: bool, json: bool) -> i32 {
    if fix {
        if let Some(image) = setup::appimage() {
            let _ = setup::ensure_launcher(&image);
        }
        if let Err(e) = setup::mcp_install(&[]) {
            eprintln!("mcp install: {e:#}");
        }
        #[cfg(target_os = "linux")]
        if snaptern_capture::is_wayland() {
            let _ = snaptern_capture::gnome_shell::install();
        }
    }
    let report = setup::doctor();
    if json {
        println!("{}", serde_json::to_string(&report).unwrap_or_default());
    } else {
        for c in &report.checks {
            let mark = match c.status {
                "ok" => "✓",
                "warn" => "!",
                _ => "✗",
            };
            println!("{mark} {:<14} {}", c.name, c.detail);
            if let Some(f) = &c.fix {
                println!("  {:<14} fix: {f}", "");
            }
        }
        if report.update_needed {
            println!("\nAn agent expects a newer Snaptern than the one it starts.");
            if offer_update() {
                return 0;
            }
            println!("Update with: snaptern update");
        }
    }
    if report.checks.iter().any(|c| c.status == "fail") {
        1
    } else {
        0
    }
}

/// Asks on a terminal whether to update now and runs `snaptern update`; true when it ran.
fn offer_update() -> bool {
    use std::io::{BufRead, IsTerminal, Write};
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return false;
    }
    print!("Update Snaptern now? [y/N] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    if std::io::stdin().lock().read_line(&mut answer).is_err()
        || !answer.trim().eq_ignore_ascii_case("y")
    {
        return false;
    }
    let program = setup::appimage()
        .or_else(|| std::env::current_exe().ok())
        .unwrap_or_else(|| "snaptern".into());
    match std::process::Command::new(&program).arg("update").status() {
        Ok(s) if s.success() => {
            println!("Updated. Now run: snaptern mcp install");
            true
        }
        Ok(_) | Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("120").unwrap(), 120.0);
        assert_eq!(parse_duration("120s").unwrap(), 120.0);
        assert_eq!(parse_duration("2m").unwrap(), 120.0);
        assert_eq!(parse_duration("1m30s").unwrap(), 90.0);
        assert!(parse_duration("1m30").is_err());
        assert!(parse_duration("x").is_err());
    }

    #[test]
    fn knows_its_commands() {
        let w = |s: &str| wants(&s.split_whitespace().map(String::from).collect::<Vec<_>>());
        assert!(w("screen --target screen:0 --json"));
        assert!(w("window --target=app:chrome"));
        assert!(!w("screen"));
        assert!(!w("area --delay 3"));
        assert!(w("record start --target screen"));
        assert!(!w("record"));
        assert!(!w("record --delay 3"));
        assert!(w("mcp"));
        assert!(w("mcp install"));
        assert!(w("doctor"));
        assert!(!w("settings"));
    }

    #[test]
    fn parses_the_documented_forms() {
        let p = |s: &str| Cli::try_parse_from(s.split_whitespace()).map(|c| c.command);
        assert!(matches!(
            p("snaptern window --target window:Chrome --out /tmp/a.png --no-editor --json")
                .unwrap(),
            Cmd::Window(CaptureArgs {
                json: true,
                no_editor: true,
                ..
            })
        ));
        assert!(matches!(
            p("snaptern record start --target screen --fps 30 --show-clicks --max 120s --json")
                .unwrap(),
            Cmd::Record {
                action: RecordCmd::Start { show_clicks: true, max: Some(m), .. }
            } if m == 120.0
        ));
        assert!(matches!(
            p("snaptern mcp --expect 0.15.0").unwrap(),
            Cmd::Mcp {
                action: None,
                expect: Some(_),
                ..
            }
        ));
        assert!(matches!(
            p("snaptern mcp install --only claude-code,codex").unwrap(),
            Cmd::Mcp {
                action: Some(McpCmd::Install { .. }),
                ..
            }
        ));
    }
}
