//! One tool call in a child process: `<exe>` with [`WORKER_ENV`] = tool name, arguments as
//! JSON on stdin, the `CallToolResult` written to the file named by [`RESULT_ENV`].

use super::{RESULT_ENV, WORKER_ENV, tools};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

/// Call first thing in `main` of every binary that can serve MCP: when started as a worker
/// this runs the requested tool and exits; otherwise it returns.
pub fn run_worker_if_requested() {
    let Some(name) = std::env::var_os(WORKER_ENV) else {
        return;
    };
    let Some(result_path) = std::env::var_os(RESULT_ENV) else {
        eprintln!("snaptern-mcp worker: {RESULT_ENV} is not set");
        std::process::exit(2);
    };
    let name = name.to_string_lossy().into_owned();
    let mut input = String::new();
    let args = match std::io::stdin().read_to_string(&mut input) {
        Ok(_) if input.trim().is_empty() => Value::Null,
        Ok(_) => serde_json::from_str(&input)
            .unwrap_or_else(|e| Value::String(format!("arguments are not valid JSON: {e}"))),
        Err(e) => Value::String(format!("could not read arguments: {e}")),
    };
    let result = match args {
        Value::String(message) => tools::error_result(message),
        args => tools::call(&name, args)
            .unwrap_or_else(|| tools::error_result(format!("unknown tool: {name}"))),
    };
    let code = match std::fs::write(&result_path, result.to_string()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("snaptern-mcp worker: cannot write result: {e}");
            1
        }
    };
    std::process::exit(code);
}

/// Runs `tool` in a worker process started from `exe` and returns its `CallToolResult`.
pub(super) fn call_in_subprocess(exe: &Path, tool: &str, args: &Value) -> Value {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let result_path = std::env::temp_dir().join(format!(
        "snaptern-mcp-{}-{}.json",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_file(&result_path);

    let mut command = Command::new(exe);
    if let Some(client) = super::server::CLIENT.get() {
        command.env("SNAPTERN_CLIENT", client);
    }
    let spawned = command
        .env(WORKER_ENV, tool)
        .env(RESULT_ENV, &result_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::from(std::io::stderr()))
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            return tools::error_result(format!(
                "{tool}: could not start a worker ({}): {e}",
                exe.display()
            ));
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(args.to_string().as_bytes());
    }
    // Forward the worker's log to ours and keep its tail for crash reports.
    let mut tail = VecDeque::new();
    if let Some(stderr) = child.stderr.take() {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            eprintln!("{line}");
            if tail.len() == 12 {
                tail.pop_front();
            }
            tail.push_back(line);
        }
    }
    let status = child.wait();

    let result = std::fs::read_to_string(&result_path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    let _ = std::fs::remove_file(&result_path);
    if let Some(result) = result {
        return result;
    }
    let status = match status {
        Ok(s) => s.to_string(),
        Err(e) => e.to_string(),
    };
    let detail: Vec<&str> = tail
        .iter()
        .map(String::as_str)
        .filter(|l| !l.trim().is_empty() && !l.starts_with("note: run with `RUST_BACKTRACE"))
        .collect();
    tools::error_result(format!(
        "{tool} crashed ({status}). This is a bug in Snaptern; try different parameters or \
         another tool.{}",
        if detail.is_empty() {
            String::new()
        } else {
            format!("\n{}", detail.join("\n"))
        }
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn crashed_worker_is_a_tool_error() {
        // `false` lives in /usr/bin on macOS and in /bin (or both) on Linux.
        let exe = ["/usr/bin/false", "/bin/false"]
            .into_iter()
            .map(Path::new)
            .find(|p| p.exists())
            .expect("a `false` executable");
        let result = call_in_subprocess(exe, "annotate_image", &json!({}));
        assert_eq!(result["isError"], true);
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("annotate_image crashed"), "{text}");
    }

    #[test]
    fn missing_executable_is_a_tool_error() {
        let result = call_in_subprocess(Path::new("/no/such/exe"), "video_info", &json!({}));
        assert_eq!(result["isError"], true);
    }
}
