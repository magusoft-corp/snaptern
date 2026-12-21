//! End-to-end tests of the `snaptern-mcp` server and the `snaptern-cli` front end.
//!
//! The protocol, schema and error-handling tests run everywhere. Tests that need the real
//! operations (and ffmpeg / ONNX Runtime for some) are `#[ignore]`d: run them with
//! `cargo test -p snaptern-tools --test cli_mcp -- --include-ignored`.

use serde_json::{Value, json};
use snaptern_tools::spec::{ImageSpec, OverlaySpec};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

const MCP: &str = env!("CARGO_BIN_EXE_snaptern-mcp");
const CLI: &str = env!("CARGO_BIN_EXE_snaptern-cli");

const TOOL_NAMES: &[&str] = &[
    "list_targets",
    "screenshot",
    "record_start",
    "record_stop",
    "record_status",
    "list_displays",
    "list_windows",
    "take_screenshot",
    "capture_webpage",
    "annotate_image",
    "beautify_image",
    "list_backdrop_presets",
    "compose_images",
    "ocr_image",
    "redact_sensitive",
    "remove_background",
    "decode_qr",
    "color_contrast",
    "convert_image",
    "record_screen",
    "video_info",
    "edit_video",
    "extract_frame",
    "list_voices",
    "replace_voice",
    "annotate",
    "redact",
    "export",
    "evidence",
];

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next_id: u64,
    _out: tempfile::TempDir,
    out_dir: PathBuf,
}

impl Mcp {
    fn start() -> Self {
        Self::start_with(MCP, &[])
    }

    fn start_with(exe: &str, args: &[&str]) -> Self {
        let out = tempfile::tempdir().unwrap();
        let out_dir = out.path().to_path_buf();
        let mut child = Command::new(exe)
            .args(args)
            .env("SNAPTERN_OUTPUT_DIR", &out_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start snaptern-mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin,
            lines,
            next_id: 1,
            _out: out,
            out_dir,
        }
    }

    fn send_raw(&mut self, line: &str) {
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn recv(&self, timeout: Duration) -> Value {
        let line = self
            .lines
            .recv_timeout(timeout)
            .expect("no reply from snaptern-mcp");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {line}"))
    }

    /// Sends a request and returns the whole JSON-RPC response.
    fn request_timeout(&mut self, method: &str, params: Value, timeout: Duration) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.send_raw(&msg.to_string());
        loop {
            let reply = self.recv(timeout);
            if reply["id"] == json!(id) {
                assert_eq!(reply["jsonrpc"], "2.0");
                return reply;
            }
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.request_timeout(method, params, Duration::from_secs(60))
    }

    fn initialize(&mut self) -> Value {
        let reply = self.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "cli_mcp-test", "version": "1" }
            }),
        );
        self.send_raw(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        reply
    }

    /// `tools/call` result (asserts it is a result, not a protocol error).
    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.call_timeout(tool, arguments, Duration::from_secs(300))
    }

    fn call_timeout(&mut self, tool: &str, arguments: Value, timeout: Duration) -> Value {
        let reply = self.request_timeout(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
            timeout,
        );
        assert!(reply.get("error").is_none(), "protocol error: {reply}");
        reply["result"].clone()
    }

    /// Calls a tool that must succeed and returns its structured result.
    fn call_ok(&mut self, tool: &str, arguments: Value) -> Value {
        let result = self.call(tool, arguments);
        assert_eq!(result["isError"], false, "{tool} failed: {result}");
        let text = result["content"][0]["text"].as_str().unwrap();
        let from_text: Value = serde_json::from_str(text).unwrap();
        assert_eq!(from_text, result["structuredContent"]);
        result
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn error_text(result: &Value) -> String {
    assert_eq!(result["isError"], true, "expected a tool error: {result}");
    result["content"][0]["text"].as_str().unwrap().to_owned()
}

fn has_png_preview(result: &Value) -> bool {
    result["content"].as_array().unwrap().iter().any(|c| {
        c["type"] == "image" && c["mimeType"] == "image/png" && c["data"].as_str().is_some()
    })
}

// ----- protocol ------------------------------------------------------------------------

#[test]
fn initialize_negotiates_and_describes_the_server() {
    let mut mcp = Mcp::start();
    let reply = mcp.initialize();
    let result = &reply["result"];
    assert_eq!(result["protocolVersion"], "2025-06-18");
    assert_eq!(result["serverInfo"]["name"], "snaptern");
    assert_eq!(result["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(result["capabilities"]["tools"].is_object());
    let instructions = result["instructions"].as_str().unwrap();
    for needle in ["text", "output", "coordinates", "16:9"] {
        assert!(
            instructions.to_lowercase().contains(needle),
            "instructions should mention {needle}"
        );
    }

    let reply = mcp.request("initialize", json!({ "protocolVersion": "2099-01-01" }));
    assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(mcp.request("ping", json!({}))["result"], json!({}));
}

#[test]
fn tools_list_has_every_tool_with_an_object_schema() {
    let mut mcp = Mcp::start();
    mcp.initialize();
    let reply = mcp.request("tools/list", json!({}));
    let tools = reply["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, TOOL_NAMES);
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        assert!(
            tool["description"].as_str().unwrap().len() > 30,
            "{name} needs a description"
        );
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object", "{name}: {schema}");
        assert!(schema["properties"].is_object(), "{name}: {schema}");
        assert!(schema.get("$schema").is_none());
        // Every $ref must resolve inside the tool's own schema.
        let text = schema.to_string();
        for part in text.split("\"$ref\":\"#/$defs/").skip(1) {
            let def = &part[..part.find('"').unwrap()];
            assert!(
                schema["$defs"][def].is_object(),
                "{name}: missing $defs/{def}"
            );
        }
    }
    let annotate = tools
        .iter()
        .find(|t| t["name"] == "annotate_image")
        .unwrap();
    let required = annotate["inputSchema"]["required"].as_array().unwrap();
    assert!(required.contains(&json!("input")) && required.contains(&json!("spec")));
}

#[test]
fn protocol_errors() {
    let mut mcp = Mcp::start();
    mcp.initialize();

    mcp.send_raw("this is not json");
    let reply = mcp.recv(Duration::from_secs(10));
    assert_eq!(reply["error"]["code"], -32700);
    assert_eq!(reply["id"], Value::Null);

    let reply = mcp.request("no/such/method", json!({}));
    assert_eq!(reply["error"]["code"], -32601);

    let reply = mcp.request(
        "tools/call",
        json!({ "name": "make_coffee", "arguments": {} }),
    );
    assert_eq!(reply["error"]["code"], -32602);
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("annotate_image")
    );

    let reply = mcp.request("tools/call", json!({ "arguments": {} }));
    assert_eq!(reply["error"]["code"], -32602);

    mcp.send_raw(r#"{"jsonrpc":"2.0","id":99,"params":{}}"#);
    let reply = mcp.recv(Duration::from_secs(10));
    assert_eq!(reply["error"]["code"], -32600);
    assert_eq!(reply["id"], 99);

    // Still alive.
    assert_eq!(mcp.request("ping", json!({}))["result"], json!({}));
}

#[test]
fn invalid_arguments_are_tool_errors() {
    let mut mcp = Mcp::start();
    mcp.initialize();

    let missing = error_text(&mcp.call("color_contrast", json!({ "foreground": "#000000" })));
    assert!(missing.contains("background"), "{missing}");

    let unknown = error_text(&mcp.call(
        "color_contrast",
        json!({ "fg": "#000000", "foreground": "#000000", "background": "#ffffff" }),
    ));
    assert!(unknown.contains("unknown field(s) fg"), "{unknown}");

    let wrong_type = error_text(&mcp.call(
        "annotate_image",
        json!({ "input": "/x.png", "spec": { "annotations": "arrow" } }),
    ));
    assert!(wrong_type.contains("invalid arguments"), "{wrong_type}");

    let not_object = error_text(&mcp.call("video_info", json!(["a.mp4"])));
    assert!(not_object.contains("object"), "{not_object}");
}

#[test]
fn failing_tool_does_not_kill_the_server() {
    let mut mcp = Mcp::start();
    mcp.initialize();
    // Fails (missing file) once implemented; panics in an unimplemented build. Either way
    // the server must answer with isError and keep serving.
    for _ in 0..2 {
        let message = error_text(&mcp.call(
            "annotate_image",
            json!({
                "input": "/definitely/not/here.png",
                "spec": { "annotations": [] }
            }),
        ));
        assert!(message.starts_with("annotate_image"), "{message}");
    }
    assert_eq!(mcp.request("ping", json!({}))["result"], json!({}));
}

#[test]
fn requests_are_answered_while_a_tool_runs() {
    let mut mcp = Mcp::start();
    mcp.initialize();
    // Send a call and a ping back to back; the ping must be answered regardless of order.
    let call = json!({ "jsonrpc": "2.0", "id": "call", "method": "tools/call",
        "params": { "name": "video_info", "arguments": { "input": "/no/such/video.mp4" } } });
    mcp.send_raw(&call.to_string());
    mcp.send_raw(r#"{"jsonrpc":"2.0","id":"ping","method":"ping"}"#);
    let mut ids: Vec<Value> = (0..2)
        .map(|_| mcp.recv(Duration::from_secs(60))["id"].clone())
        .collect();
    ids.sort_by_key(|v| v.to_string());
    assert_eq!(ids, [json!("call"), json!("ping")]);
}

#[test]
fn cli_runs_the_mcp_server() {
    let mut mcp = Mcp::start_with(CLI, &["mcp"]);
    assert_eq!(mcp.initialize()["result"]["serverInfo"]["name"], "snaptern");
    let result = mcp.call(
        "annotate_image",
        json!({ "input": "/nope.png", "spec": {} }),
    );
    assert_eq!(result["isError"], true);
}

// ----- CLI ---------------------------------------------------------------------------------

fn cli(args: &[&str]) -> Output {
    Command::new(CLI)
        .args(args)
        .env(
            "SNAPTERN_OUTPUT_DIR",
            std::env::temp_dir().join("snaptern-cli-test"),
        )
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn cli_exit_codes() {
    assert_eq!(cli(&["--version"]).status.code(), Some(0));
    assert_eq!(cli(&["--help"]).status.code(), Some(0));
    assert_eq!(cli(&["no-such-command"]).status.code(), Some(2));
    assert_eq!(cli(&["annotate"]).status.code(), Some(2));
    assert_eq!(
        cli(&["video-edit", "a.mp4", "--cut", "9-3"]).status.code(),
        Some(2)
    );

    let out = cli(&["annotate", "/definitely/not/here.png", "--spec", "{}"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(stderr(&out).starts_with("error:"), "{}", stderr(&out));
    assert!(stdout(&out).is_empty());

    let out = cli(&["annotate", "/x.png", "--spec", "{not json"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("invalid JSON"), "{}", stderr(&out));

    let out = cli(&["annotate", "/x.png", "--spec", "/no/such/spec.json"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("spec.json"), "{}", stderr(&out));
}

#[test]
fn cli_prints_schemas() {
    let out = cli(&["schema"]);
    assert!(out.status.success());
    let listing = stdout(&out);
    for name in TOOL_NAMES.iter().chain(&["spec", "overlays"]) {
        assert!(listing.contains(name), "schema list lacks {name}");
    }
    for name in [
        "annotate",
        "annotate_image",
        "spec",
        "overlays",
        "video-edit",
    ] {
        let out = cli(&["schema", name]);
        assert!(out.status.success(), "{name}: {}", stderr(&out));
        let schema: Value = serde_json::from_str(&stdout(&out)).unwrap();
        assert!(schema.is_object(), "{name}");
    }
    assert_eq!(cli(&["schema", "nope"]).status.code(), Some(1));
}

/// Every tool's `tools/list` entry, compared with `tests/snapshots/mcp-tools.json`
/// (regenerate with `UPDATE_SNAPSHOTS=1` and review the diff).
#[test]
fn mcp_schema_snapshot() {
    let tools: Vec<Value> = snaptern_tools::mcp::tools::TOOLS
        .iter()
        .map(|t| t.describe())
        .collect();
    let text = serde_json::to_string_pretty(&tools).unwrap() + "\n";
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/mcp-tools.json");
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        expected.replace("\r\n", "\n") == text,
        "MCP tool schemas changed; run with UPDATE_SNAPSHOTS=1 and review {}",
        path.display()
    );

    // The styling fields are documented for agents.
    let props = |name: &str| {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        tool["inputSchema"]["properties"].clone()
    };
    let edit = props("edit_video");
    for field in [
        "crop",
        "backdrop",
        "zooms",
        "auto_zoom",
        "cursor",
        "motion_blur",
        "speed",
    ] {
        assert!(edit[field]["description"].is_string(), "edit_video.{field}");
    }
    let frame = props("extract_frame");
    assert!(frame["styled"]["description"].is_string());
    assert!(props("record_screen")["cursor"]["description"].is_string());
    let beautify = tools
        .iter()
        .find(|t| t["name"] == "beautify_image")
        .unwrap();
    let backdrop = &beautify["inputSchema"]["$defs"]["BackdropSpec"]["properties"];
    for field in [
        "image",
        "style",
        "seed",
        "blur",
        "inset",
        "inset_color",
        "shadow_opacity",
        "shadow_blur",
        "shadow_distance",
        "border",
        "corners",
    ] {
        assert!(
            backdrop[field]["description"].is_string(),
            "backdrop.{field}"
        );
    }
}

// ----- docs and examples -------------------------------------------------------------------

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn examples_match_the_spec_format() {
    let examples = repo().join("examples/agents");
    let hero = std::fs::read_to_string(examples.join("hero-screenshot.json")).unwrap();
    let spec: ImageSpec = serde_json::from_str(&hero).unwrap();
    assert!(spec.backdrop.is_some() && !spec.annotations.is_empty());

    let overlays = std::fs::read_to_string(examples.join("demo-overlays.json")).unwrap();
    let wrapped: Value = serde_json::from_str(&overlays).unwrap();
    let list: Vec<OverlaySpec> = serde_json::from_value(wrapped["overlays"].clone()).unwrap();
    assert!(list.len() >= 3);
}

#[test]
fn docs_json_blocks_are_valid() {
    let doc = std::fs::read_to_string(repo().join("docs/AUTOMATION.md")).unwrap();
    let mut blocks = Vec::new();
    let mut current: Option<String> = None;
    for line in doc.lines() {
        match (&mut current, line.trim()) {
            (None, "```json") => current = Some(String::new()),
            (Some(block), "```") => {
                blocks.push(std::mem::take(block));
                current = None;
            }
            (Some(block), _) => {
                block.push_str(line);
                block.push('\n');
            }
            _ => {}
        }
    }
    assert!(blocks.len() >= 5);
    for block in &blocks {
        let value: Value =
            serde_json::from_str(block).unwrap_or_else(|e| panic!("{e} in docs block:\n{block}"));
        if value.get("annotations").is_some() {
            serde_json::from_value::<ImageSpec>(value).unwrap();
        } else if value.is_array() {
            serde_json::from_value::<Vec<OverlaySpec>>(value).unwrap();
        }
    }
}

// ----- operations (run after the implementations land) -------------------------------------

fn write_test_png(path: &Path, w: u32, h: u32) {
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        if (x / 40 + y / 40) % 2 == 0 {
            image::Rgba([240, 240, 245, 255])
        } else {
            image::Rgba([40, 90, 200, 255])
        }
    });
    img.save(path).unwrap();
}

fn png_size(path: &Path) -> (u32, u32) {
    image::image_dimensions(path).unwrap()
}

#[test]
#[ignore = "needs the image operations"]
fn contrast_values() {
    let mut mcp = Mcp::start();
    mcp.initialize();
    let result = mcp.call_ok(
        "color_contrast",
        json!({ "foreground": "#000000", "background": "#FFFFFF" }),
    );
    let r = &result["structuredContent"];
    assert!((r["ratio"].as_f64().unwrap() - 21.0).abs() < 0.05, "{r}");
    assert_eq!(r["wcag_aa"], true);
    assert_eq!(r["wcag_aaa"], true);

    let out = cli(&["--json", "contrast", "#777777", "#ffffff"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let r: Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(r["wcag_aaa"], false);
}

#[test]
#[ignore = "needs the image operations"]
fn annotate_and_beautify_a_marketing_image() {
    let mut mcp = Mcp::start();
    mcp.initialize();
    let input = mcp.out_dir.join("source.png");
    write_test_png(&input, 800, 500);
    let output = mcp.out_dir.join("hero.png");
    let result = mcp.call_ok(
        "annotate_image",
        json!({
            "input": input,
            "output": output,
            "spec": {
                "annotations": [
                    { "type": "spotlight", "rect": [100, 100, 300, 200], "padding": 8 },
                    { "type": "arrow", "from": [700, 450], "to": [400, 300], "color": "#FF3B30" },
                    { "type": "text", "at": [40, 40], "text": "Ship faster", "size": 36,
                      "bold": true, "color": "#FFFFFF", "background": "#111827" },
                    { "type": "step", "at": [120, 120] },
                    { "type": "rect", "rect": { "text": "no such text" } }
                ],
                "backdrop": { "colors": ["#7C3AED", "#DB2777"], "padding": 64, "radius": 14,
                              "shadow": true, "aspect": "16:9" }
            }
        }),
    );
    assert!(has_png_preview(&result));
    let r = &result["structuredContent"];
    assert_eq!(r["path"], json!(output));
    let (w, h) = png_size(&output);
    assert_eq!(
        (r["width"].as_u64().unwrap(), r["height"].as_u64().unwrap()),
        (w as u64, h as u64)
    );
    assert!((w as f32 / h as f32 - 16.0 / 9.0).abs() < 0.02, "{w}x{h}");
    assert!(
        !r["warnings"].as_array().unwrap().is_empty(),
        "unresolved target should warn"
    );

    let presets = mcp.call_ok("list_backdrop_presets", json!({}));
    let preset = presets["structuredContent"]["presets"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let result = mcp.call_ok(
        "beautify_image",
        json!({ "input": input, "backdrop": { "preset": preset, "aspect": "1:1" } }),
    );
    let path = PathBuf::from(result["structuredContent"]["path"].as_str().unwrap());
    assert!(
        path.starts_with(&mcp.out_dir),
        "default output goes to SNAPTERN_OUTPUT_DIR"
    );
    let (w, h) = png_size(&path);
    assert_eq!(w, h);

    // Same through the CLI, spec from stdin.
    let cli_out = mcp.out_dir.join("cli.png");
    let mut child = Command::new(CLI)
        .args(["--json", "annotate"])
        .arg(&input)
        .args(["--spec", "-", "-o"])
        .arg(&cli_out)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"annotations":[{"type":"rect","rect":[10,10,100,50]}],"scale":0.5}"#)
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(r["width"], 400);
    assert_eq!(png_size(&cli_out), (400, 250));
}

#[test]
#[ignore = "needs the image operations"]
fn compose_images_in_a_row() {
    let mut mcp = Mcp::start();
    mcp.initialize();
    let a = mcp.out_dir.join("a.png");
    let b = mcp.out_dir.join("b.png");
    write_test_png(&a, 300, 200);
    write_test_png(&b, 300, 200);
    let result = mcp.call_ok(
        "compose_images",
        json!({ "inputs": [a, b], "layout": "row", "gap": 20 }),
    );
    assert!(has_png_preview(&result));
    let r = &result["structuredContent"];
    assert!(r["width"].as_u64().unwrap() >= 620, "{r}");
    assert!(r["height"].as_u64().unwrap() >= 200, "{r}");

    let out = cli(&[
        "compose",
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        "--layout",
        "column",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
}

fn ffmpeg_test_clip(dir: &Path) -> PathBuf {
    let clip = dir.join("clip.mp4");
    let status = Command::new(std::env::var("SNAPTERN_FFMPEG").unwrap_or("ffmpeg".into()))
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg("testsrc2=duration=6:size=1280x720:rate=30")
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=6"])
        .args([
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ])
        .arg(&clip)
        .status()
        .expect("ffmpeg on PATH");
    assert!(status.success());
    clip
}

#[test]
#[ignore = "needs the video operations and ffmpeg"]
fn edit_video_with_timed_overlays() {
    let mut mcp = Mcp::start();
    mcp.initialize();
    let clip = ffmpeg_test_clip(&mcp.out_dir);

    let info = mcp.call_ok("video_info", json!({ "input": clip }));
    let info = &info["structuredContent"];
    assert_eq!(info["width"], 1280);
    assert!((info["duration"].as_f64().unwrap() - 6.0).abs() < 0.2);
    assert_eq!(info["has_audio"], true);

    let overlays = json!([
        { "start": 0.5, "end": 2.5, "type": "text", "at": [40, 40], "text": "Step 1",
          "size": 28, "background": "#111827", "color": "#FFFFFF" },
        { "start": 2.0, "end": 4.0, "type": "arrow", "from": [1200, 660], "to": [640, 360] },
        { "start": 0.0, "end": 5.0, "type": "blur", "rect": [1000, 20, 240, 60] }
    ]);
    let mp4 = mcp.out_dir.join("demo.mp4");
    let result = mcp.call_ok(
        "edit_video",
        json!({ "input": clip, "start": 0.5, "end": 5.5, "cuts": [[2.0, 3.0]],
                "overlays": overlays, "output": mp4 }),
    );
    assert!(
        has_png_preview(&result),
        "video results carry a preview frame"
    );
    let r = &result["structuredContent"];
    assert!((r["duration"].as_f64().unwrap() - 4.0).abs() < 0.3, "{r}");
    assert!(mp4.is_file());

    let gif = mcp.out_dir.join("demo.gif");
    let result = mcp.call_ok(
        "edit_video",
        json!({ "input": mp4, "format": "gif", "size": "480", "fps": 10, "output": gif }),
    );
    assert_eq!(result["structuredContent"]["height"], 480);
    assert!(gif.is_file());

    let frame = mcp.call_ok("extract_frame", json!({ "input": clip, "time": 1.0 }));
    assert!(has_png_preview(&frame));
    assert_eq!(frame["structuredContent"]["width"], 1280);

    // CLI: cuts as A-B, overlays from a file.
    let overlay_file = mcp.out_dir.join("overlays.json");
    std::fs::write(&overlay_file, json!({ "overlays": overlays }).to_string()).unwrap();
    let webm = mcp.out_dir.join("demo.webm");
    let out = cli(&[
        "--json",
        "video-edit",
        clip.to_str().unwrap(),
        "--cut",
        "1-2",
        "--overlays",
        overlay_file.to_str().unwrap(),
        "--mute",
        "-o",
        webm.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    let r: Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert!((r["duration"].as_f64().unwrap() - 5.0).abs() < 0.3, "{r}");
}

/// `snaptern-cli convert` to and from every save format; AVIF/HEIC/JPEG XL are skipped when
/// the ffmpeg in use has no encoder for them.
#[test]
fn cli_converts_every_image_format() {
    use snaptern_core::settings::ImageFormat;
    let dir = tempfile::tempdir().unwrap();
    let src = image::RgbaImage::from_fn(301, 207, |x, y| {
        image::Rgba([(x % 256) as u8, (y % 256) as u8, ((x ^ y) % 256) as u8, 255])
    });
    let png = dir.path().join("in.png");
    src.save(&png).unwrap();
    for format in ImageFormat::ALL {
        if !snaptern_media::image_codec::can_encode(format) {
            eprintln!("skipped {}: no encoder", format.label());
            continue;
        }
        // --format adds the extension to an output without one.
        let stem = dir.path().join(format!("out-{}", format.extension()));
        let out = cli(&[
            "--json",
            "convert",
            png.to_str().unwrap(),
            stem.to_str().unwrap(),
            "--format",
            format.extension(),
        ]);
        assert!(out.status.success(), "{format:?}: {}", stderr(&out));
        let encoded = stem.with_extension(format.extension());
        let r: Value = serde_json::from_str(&stdout(&out)).unwrap();
        assert_eq!(r["path"].as_str(), encoded.to_str());

        let back = dir.path().join(format!("back-{}.png", format.extension()));
        let out = cli(&["convert", encoded.to_str().unwrap(), back.to_str().unwrap()]);
        assert!(out.status.success(), "{format:?}: {}", stderr(&out));
        let back = image::open(&back).unwrap().into_rgba8();
        assert_eq!(back.dimensions(), src.dimensions(), "{format:?}");
        if !format.has_quality() || format == ImageFormat::Jxl {
            assert_eq!(back, src, "{format:?} is lossless");
        }
    }
    let out = cli(&[
        "convert",
        png.to_str().unwrap(),
        dir.path().join("x.png").to_str().unwrap(),
        "--format",
        "avif",
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("doesn't match"), "{}", stderr(&out));
}
