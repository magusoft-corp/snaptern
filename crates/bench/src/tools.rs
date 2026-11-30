use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

use crate::input::{P1080, hash};
use crate::ml::{EN, QR_TEXT, SK, assert_read, page, qr_image};
use crate::resources::{ml_missing, scratch_dir, sibling};
use crate::runner::{BenchDef, Runner};

const GROUP: &str = "tools";

pub const BENCHES: &[BenchDef] = &[
    BenchDef {
        name: "mcp/startup",
        group: GROUP,
        about: "Spawn target/release/snaptern-mcp, initialize over stdio JSON-RPC, close stdin and wait for exit: what an agent pays per session",
        run: mcp_startup,
    },
    BenchDef {
        name: "mcp/call/qr",
        group: GROUP,
        about: "tools/call decode_qr on a 1080p PNG through a running snaptern-mcp (Runner::Subprocess: one worker process per call); child CPU is the server plus its workers",
        run: |r| mcp_call(r, Tool::Qr),
    },
    BenchDef {
        name: "mcp/call/qr-in-process",
        group: GROUP,
        about: "tools/call decode_qr with Runner::InProcess",
        run: |r| {
            r.skip("snaptern-mcp has no switch for Runner::InProcess; it falls back to it only when current_exe() fails");
        },
    },
    BenchDef {
        name: "mcp/call/ocr",
        group: GROUP,
        about: "tools/call ocr_image on the 1080p OCR fixture page through a running snaptern-mcp; every call is a fresh worker, so models load each time",
        run: |r| mcp_call(r, Tool::Ocr),
    },
    BenchDef {
        name: "cli/qr/1080p",
        group: GROUP,
        about: "snaptern-cli --json qr on a 1080p PNG: one process per call",
        run: |r| cli(r, Tool::Qr),
    },
    BenchDef {
        name: "cli/ocr/1080p",
        group: GROUP,
        about: "snaptern-cli --json ocr on the 1080p OCR fixture page: one process per call, models load each time",
        run: |r| cli(r, Tool::Ocr),
    },
];

#[derive(Clone, Copy)]
enum Tool {
    Qr,
    Ocr,
}

impl Tool {
    fn input(self) -> PathBuf {
        let (file, make): (&str, fn() -> image::RgbaImage) = match self {
            Tool::Qr => ("qr-1080p.png", || qr_image(P1080)),
            Tool::Ocr => ("ocr-page-1080p.png", || page(1)),
        };
        let path = scratch_dir().join(file);
        if !path.is_file() {
            let partial = path.with_extension(format!("{}.png", std::process::id()));
            make().save(&partial).expect("input written");
            std::fs::rename(&partial, &path).expect("input renamed");
        }
        path
    }

    fn mcp_name(self) -> &'static str {
        match self {
            Tool::Qr => "decode_qr",
            Tool::Ocr => "ocr_image",
        }
    }

    fn cli_name(self) -> &'static str {
        match self {
            Tool::Qr => "qr",
            Tool::Ocr => "ocr",
        }
    }

    fn missing(self) -> Option<String> {
        match self {
            Tool::Qr => None,
            Tool::Ocr => ml_missing(),
        }
    }

    /// Checks a result (the CLI's JSON or the MCP structured result) and returns a checksum.
    fn check(self, result: &Value) -> u64 {
        match self {
            Tool::Qr => {
                let codes = result
                    .get("codes")
                    .unwrap_or(result)
                    .as_array()
                    .expect("a code list");
                assert_eq!(codes.len(), 1, "{result}");
                assert_eq!(codes[0]["text"], QR_TEXT);
                hash(codes.len() as u64 + 7)
            }
            Tool::Ocr => {
                let lines = result["lines"].as_array().expect("lines");
                assert_eq!(lines.len(), 6, "{result}");
                for (i, l) in lines.iter().enumerate() {
                    assert_read(
                        l["text"].as_str().expect("text"),
                        if i % 2 == 0 { EN } else { SK },
                    );
                }
                hash(result["text"].as_str().map_or(0, str::len) as u64) | 1
            }
        }
    }
}

fn binary(r: &mut Runner, name: &str) -> Option<PathBuf> {
    let found = sibling(name);
    if found.is_none() {
        r.skip(format!(
            "{name} not next to snaptern-bench (cargo build --release -p snaptern-tools)"
        ));
    }
    found
}

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Mcp {
    fn spawn(exe: &Path) -> Mcp {
        let mut child = Command::new(exe)
            .env("SNAPTERN_OUTPUT_DIR", scratch_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("snaptern-mcp started");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        Mcp {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        writeln!(self.stdin, "{msg}").expect("request sent");
        self.stdin.flush().expect("request flushed");
        let mut line = String::new();
        loop {
            line.clear();
            let n = self.stdout.read_line(&mut line).expect("reply read");
            assert!(n > 0, "snaptern-mcp closed stdout during {method}");
            let reply: Value = serde_json::from_str(&line).expect("reply is JSON");
            if reply["id"] == id {
                assert!(reply.get("error").is_none(), "{method}: {reply}");
                return reply["result"].clone();
            }
        }
    }

    fn initialize(&mut self) {
        let result = self.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "snaptern-bench", "version": env!("CARGO_PKG_VERSION") },
            }),
        );
        assert!(result["serverInfo"]["name"].is_string(), "{result}");
        let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        writeln!(self.stdin, "{note}").expect("notification sent");
        self.stdin.flush().expect("notification flushed");
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let result = self.request(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        );
        assert_eq!(result["isError"], false, "{tool}: {result}");
        let text = result["content"][0]["text"].as_str().expect("text content");
        serde_json::from_str(text).expect("tool result is JSON")
    }

    fn close(self) {
        let Mcp {
            mut child, stdin, ..
        } = self;
        drop(stdin);
        let status = child.wait().expect("snaptern-mcp exited");
        assert!(status.success(), "snaptern-mcp exit {status}");
    }
}

fn mcp_startup(r: &mut Runner) {
    let Some(exe) = binary(r, "snaptern-mcp") else {
        return;
    };
    r.work("1 server spawned, initialized and shut down");
    r.measure(1, 20, |i| {
        let mut mcp = Mcp::spawn(&exe);
        mcp.initialize();
        mcp.close();
        hash(i as u64) | 1
    });
}

fn mcp_call(r: &mut Runner, tool: Tool) {
    if let Some(reason) = tool.missing() {
        return r.skip(reason);
    }
    let Some(exe) = binary(r, "snaptern-mcp") else {
        return;
    };
    let input = tool.input();
    let mut mcp = Mcp::spawn(&exe);
    mcp.initialize();
    r.watch_process(mcp.child.id());
    r.work(format!(
        "1 {} call on {}",
        tool.mcp_name(),
        input.file_name().unwrap_or_default().to_string_lossy()
    ));
    let iters = match tool {
        Tool::Qr => 20,
        Tool::Ocr => 5,
    };
    r.measure(1, iters, |_| {
        let result = mcp.call(tool.mcp_name(), json!({ "input": input }));
        tool.check(&result)
    });
    mcp.close();
}

fn cli(r: &mut Runner, tool: Tool) {
    if let Some(reason) = tool.missing() {
        return r.skip(reason);
    }
    let Some(exe) = binary(r, "snaptern-cli") else {
        return;
    };
    let input = tool.input();
    r.work(format!(
        "1 process, {} on {}",
        tool.cli_name(),
        input.file_name().unwrap_or_default().to_string_lossy()
    ));
    let iters = match tool {
        Tool::Qr => 20,
        Tool::Ocr => 5,
    };
    r.measure(1, iters, |_| {
        let out = Command::new(&exe)
            .env("SNAPTERN_OUTPUT_DIR", scratch_dir())
            .args(["--json", tool.cli_name()])
            .arg(&input)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .expect("snaptern-cli ran");
        assert!(out.status.success(), "snaptern-cli exit {}", out.status);
        let result: Value = serde_json::from_slice(&out.stdout).expect("JSON output");
        tool.check(&result)
    });
}
