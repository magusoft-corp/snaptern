//! JSON-RPC 2.0 over stdio, one message per line (MCP stdio transport).

use super::{DEFAULT_PROTOCOL_VERSION, INSTRUCTIONS, PROTOCOL_VERSIONS, tools, worker};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// How tool calls run.
#[derive(Debug, Clone)]
pub enum Runner {
    /// In a worker process started from this executable (crash-proof; the default).
    Subprocess(PathBuf),
    /// In this process, panics caught (tests, or when the executable cannot be found).
    InProcess,
}

#[derive(Debug, Clone)]
pub struct Server {
    runner: Runner,
}

/// Serves MCP on stdin/stdout until stdin closes.
pub fn serve_stdio() -> anyhow::Result<()> {
    let runner = match std::env::current_exe() {
        Ok(exe) => Runner::Subprocess(exe),
        Err(e) => {
            eprintln!("snaptern-mcp: running tools in-process ({e})");
            Runner::InProcess
        }
    };
    eprintln!(
        "snaptern-mcp {} ready on stdio (output folder: {})",
        env!("CARGO_PKG_VERSION"),
        crate::default_output_dir().display()
    );
    Server::new(runner).run(std::io::stdin().lock(), std::io::stdout())
}

impl Server {
    pub fn new(runner: Runner) -> Self {
        Self { runner }
    }

    /// Reads messages until EOF. Tool calls run on their own threads so `ping` and other
    /// requests are answered while a long call (recording) is in progress.
    pub fn run<R: BufRead, W: Write + Send + 'static>(
        &self,
        input: R,
        output: W,
    ) -> anyhow::Result<()> {
        let output = Arc::new(Mutex::new(output));
        let mut calls = Vec::new();
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let message = match serde_json::from_str::<Value>(&line) {
                Ok(m) => m,
                Err(e) => {
                    send(
                        &output,
                        &error(Value::Null, PARSE_ERROR, &format!("parse error: {e}")),
                    );
                    continue;
                }
            };
            let is_call = message.get("method").and_then(Value::as_str) == Some("tools/call");
            if is_call || message.is_array() {
                let server = self.clone();
                let output = output.clone();
                calls.push(std::thread::spawn(move || {
                    if let Some(reply) = server.handle(message) {
                        send(&output, &reply);
                    }
                }));
                calls.retain(|c| !c.is_finished());
            } else if let Some(reply) = self.handle(message) {
                send(&output, &reply);
            }
        }
        for call in calls {
            let _ = call.join();
        }
        Ok(())
    }

    /// Handles one message (or batch) and returns the reply, if any.
    pub fn handle(&self, message: Value) -> Option<Value> {
        match message {
            Value::Array(batch) if batch.is_empty() => Some(error(
                Value::Null,
                INVALID_REQUEST,
                "invalid request: empty batch",
            )),
            Value::Array(batch) => {
                let replies: Vec<Value> = batch.into_iter().filter_map(|m| self.one(m)).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            message => self.one(message),
        }
    }

    fn one(&self, message: Value) -> Option<Value> {
        let id = message.get("id").cloned();
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            // A response to a request we never sent, or garbage.
            if message.get("result").is_some() || message.get("error").is_some() {
                return None;
            }
            return Some(error(
                id.unwrap_or(Value::Null),
                INVALID_REQUEST,
                "invalid request: expected a JSON-RPC 2.0 object with a method",
            ));
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let Some(id) = id else {
            // Notifications (initialized, cancelled, …) need no reply.
            return None;
        };
        if !(id.is_string() || id.is_number()) {
            return Some(error(
                Value::Null,
                INVALID_REQUEST,
                "invalid request: id must be a string or number",
            ));
        }
        Some(match self.request(method, params) {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, msg)) => error(id, code, &msg),
        })
    }

    fn request(&self, method: &str, params: Value) -> Result<Value, (i64, String)> {
        match method {
            "initialize" => Ok(initialize(&params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({
                "tools": tools::TOOLS.iter().map(tools::Tool::describe).collect::<Vec<_>>(),
            })),
            "tools/call" => self.call(params),
            "resources/list" => Ok(json!({ "resources": [] })),
            "resources/templates/list" => Ok(json!({ "resourceTemplates": [] })),
            "prompts/list" => Ok(json!({ "prompts": [] })),
            _ => Err((METHOD_NOT_FOUND, format!("method not found: {method}"))),
        }
    }

    fn call(&self, params: Value) -> Result<Value, (i64, String)> {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return Err((INVALID_PARAMS, "tools/call needs params.name".into()));
        };
        if tools::find(name).is_none() {
            let known: Vec<&str> = tools::TOOLS.iter().map(|t| t.name).collect();
            return Err((
                INVALID_PARAMS,
                format!("unknown tool: {name} (available: {})", known.join(", ")),
            ));
        }
        let args = params.get("arguments").cloned().unwrap_or(json!({}));
        if !args.is_object() {
            return Ok(tools::error_result(
                "invalid arguments: `arguments` must be a JSON object",
            ));
        }
        let started = std::time::Instant::now();
        let result = match &self.runner {
            Runner::Subprocess(exe) => worker::call_in_subprocess(exe, name, &args),
            Runner::InProcess => tools::call(name, args).unwrap_or(Value::Null),
        };
        eprintln!(
            "snaptern-mcp: {name} answered in {:.2} s",
            started.elapsed().as_secs_f64()
        );
        Ok(result)
    }
}

/// The MCP client's name from `initialize` (`clientInfo.name`), for the agent audit log.
pub(super) static CLIENT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn initialize(params: &Value) -> Value {
    if let Some(name) = params
        .pointer("/clientInfo/name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        let _ = CLIENT.set(name.chars().take(64).collect());
    }
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let version = requested
        .filter(|v| PROTOCOL_VERSIONS.contains(v))
        .unwrap_or(DEFAULT_PROTOCOL_VERSION);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": {
            "name": "snaptern",
            "title": "Snaptern",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": INSTRUCTIONS,
    })
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn send<W: Write>(output: &Mutex<W>, message: &Value) {
    let mut out = output.lock().unwrap_or_else(|e| e.into_inner());
    let written = writeln!(out, "{message}").and_then(|()| out.flush());
    if let Err(e) = written {
        eprintln!("snaptern-mcp: cannot write to stdout: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Server {
        Server::new(Runner::InProcess)
    }

    #[test]
    fn negotiates_protocol_version() {
        let reply = server()
            .handle(json!({"jsonrpc":"2.0","id":1,"method":"initialize",
                "params":{"protocolVersion":"2025-03-26","capabilities":{},
                "clientInfo":{"name":"t","version":"1"}}}))
            .unwrap();
        assert_eq!(reply["result"]["protocolVersion"], "2025-03-26");
        let reply = server()
            .handle(json!({"jsonrpc":"2.0","id":1,"method":"initialize",
                "params":{"protocolVersion":"1999-01-01"}}))
            .unwrap();
        assert_eq!(reply["result"]["protocolVersion"], DEFAULT_PROTOCOL_VERSION);
    }

    #[test]
    fn notifications_get_no_reply() {
        assert!(
            server()
                .handle(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
                .is_none()
        );
    }

    #[test]
    fn panicking_tool_is_a_tool_error() {
        // Any tool whose body panics must come back as isError, not unwind out.
        let reply = tools::call(
            "annotate_image",
            json!({"input": "/nonexistent.png", "spec": {}}),
        )
        .unwrap();
        assert_eq!(reply["isError"], true);
    }

    #[test]
    fn unknown_argument_is_reported() {
        let reply = tools::call("color_contrast", json!({"fg": "#000"})).unwrap();
        assert_eq!(reply["isError"], true);
        let text = reply["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("unknown field(s) fg"), "{text}");
    }

    #[test]
    fn batch_replies_in_order() {
        let reply = server()
            .handle(json!([
                {"jsonrpc":"2.0","id":1,"method":"ping"},
                {"jsonrpc":"2.0","method":"notifications/initialized"},
                {"jsonrpc":"2.0","id":2,"method":"nope"}
            ]))
            .unwrap();
        let replies = reply.as_array().unwrap();
        assert_eq!(replies.len(), 2);
        assert_eq!(replies[1]["error"]["code"], METHOD_NOT_FOUND);
    }
}
