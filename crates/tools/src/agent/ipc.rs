//! The local socket between agent commands and the running Snaptern: one JSON [`Request`]
//! line in, one JSON [`Response`] line out.
//!
//! The socket is a file (`$XDG_RUNTIME_DIR/snaptern/agent-<session>.sock` on Linux,
//! `$TMPDIR/snaptern-agent.sock` on macOS) so sandboxes that share the file system but not the
//! network namespace (bubblewrap) can still reach it, and so its folder's permissions keep
//! other users out. Windows uses a named pipe. `SNAPTERN_AGENT_SOCKET` overrides the path.

use super::{AgentError, ErrorCode, Request, Response};
use interprocess::local_socket::{
    GenericFilePath, GenericNamespaced, ListenerOptions, Name, Stream, prelude::*,
};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// The graphical session ("wayland-0", ":1") so each session has its own instance.
fn session_tag() -> String {
    if !cfg!(target_os = "linux") {
        return String::new();
    }
    let display = std::env::var("WAYLAND_DISPLAY")
        .or_else(|_| std::env::var("DISPLAY"))
        .unwrap_or_default();
    let clean: String = display
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if clean.is_empty() {
        String::new()
    } else {
        format!("-{clean}")
    }
}

/// The folder holding the socket (Unix).
pub fn socket_dir() -> PathBuf {
    if cfg!(target_os = "linux")
        && let Some(run) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty())
    {
        return PathBuf::from(run).join("snaptern");
    }
    std::env::temp_dir()
}

/// Where the running Snaptern listens.
pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("SNAPTERN_AGENT_SOCKET").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    if cfg!(target_os = "linux") {
        socket_dir().join(format!("agent{}.sock", session_tag()))
    } else {
        socket_dir().join("snaptern-agent.sock")
    }
}

/// The socket to connect to: [`socket_path`], else the only agent socket in its folder (a
/// sandbox may hide the session variables).
fn connect_path() -> PathBuf {
    let path = socket_path();
    if path.exists() || std::env::var_os("SNAPTERN_AGENT_SOCKET").is_some() {
        return path;
    }
    let others: Vec<PathBuf> = std::fs::read_dir(socket_dir())
        .map(|d| {
            d.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("agent") && n.ends_with(".sock"))
                })
                .collect()
        })
        .unwrap_or_default();
    if others.len() == 1 {
        others.into_iter().next().unwrap_or(path)
    } else {
        path
    }
}

fn pipe_name() -> String {
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_default();
    let clean: String = user
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    format!("snaptern-agent-{clean}")
}

fn name_for(path: &std::path::Path) -> std::io::Result<Name<'static>> {
    if cfg!(windows) && std::env::var_os("SNAPTERN_AGENT_SOCKET").is_none() {
        return pipe_name().to_ns_name::<GenericNamespaced>();
    }
    path.to_path_buf().to_fs_name::<GenericFilePath>()
}

/// How long a client waits for the answer to `req`.
pub fn timeout_for(req: &Request) -> Duration {
    match req.op {
        super::Op::Ping | super::Op::RecordStatus { .. } => Duration::from_secs(5),
        super::Op::ListTargets => Duration::from_secs(10),
        super::Op::Screenshot(_) => Duration::from_secs(60),
        super::Op::RecordStart(_) => Duration::from_secs(30),
        super::Op::RecordStop { .. } => Duration::from_secs(180),
        super::Op::Grant => Duration::from_secs(300),
        super::Op::Revoke => Duration::from_secs(10),
    }
}

/// Sends `req` to the running Snaptern. [`ErrorCode::NotRunning`] when nobody listens.
pub fn call(req: &Request) -> Result<Response, AgentError> {
    call_with_timeout(req, timeout_for(req))
}

pub fn call_with_timeout(req: &Request, timeout: Duration) -> Result<Response, AgentError> {
    let line = serde_json::to_string(req).map_err(|e| AgentError::failed(e.to_string()))?;
    let path = connect_path();
    let (tx, rx) = std::sync::mpsc::channel();
    let target = path.clone();
    std::thread::spawn(move || {
        let result = (|| -> std::io::Result<String> {
            let mut conn = BufReader::new(Stream::connect(name_for(&target)?)?);
            conn.get_mut().write_all(line.as_bytes())?;
            conn.get_mut().write_all(b"\n")?;
            conn.get_mut().flush()?;
            let mut reply = String::new();
            conn.read_line(&mut reply)?;
            Ok(reply)
        })();
        let _ = tx.send(result);
    });
    let reply = match rx.recv_timeout(timeout) {
        Ok(Ok(reply)) if !reply.trim().is_empty() => reply,
        Ok(Ok(_)) => {
            return Err(AgentError::failed(
                "Snaptern closed the connection without an answer",
            ));
        }
        Ok(Err(e)) if sandbox_refusal(&e) => {
            return Err(blocked_by_sandbox(&path, &e));
        }
        Ok(Err(e)) => {
            return Err(AgentError::new(
                ErrorCode::NotRunning,
                format!("Snaptern is not running ({}: {e})", path.display()),
            )
            .hint("start Snaptern (`snaptern --background`) or let the command start it"));
        }
        Err(_) => {
            return Err(AgentError::failed(format!(
                "Snaptern did not answer within {} s",
                timeout.as_secs()
            )));
        }
    };
    serde_json::from_str(reply.trim())
        .map_err(|e| AgentError::failed(format!("unreadable answer from Snaptern: {e}")))
}

/// How seccomp filters refuse a unix socket: EPERM/EACCES, or EAFNOSUPPORT (Linux 97,
/// macOS 47) when the address family is disallowed.
fn sandbox_refusal(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::PermissionDenied
        || (cfg!(target_os = "linux") && e.raw_os_error() == Some(97))
        || (cfg!(target_os = "macos") && e.raw_os_error() == Some(47))
}

/// A sandbox (e.g. Claude Code's Bash sandbox, which filters unix sockets) refused the
/// connection: starting another Snaptern wouldn't help.
fn blocked_by_sandbox(path: &std::path::Path, e: &std::io::Error) -> AgentError {
    AgentError::new(
        ErrorCode::PermissionRequired,
        format!(
            "this sandbox blocks the connection to Snaptern ({}: {e})",
            path.display()
        ),
    )
    .hint(
        "use Snaptern's MCP tools (they run outside the sandbox), or allow unix sockets \
         (Claude Code: \"sandbox\": {\"network\": {\"allowAllUnixSockets\": true}})",
    )
}

/// Whether a Snaptern answers on the socket.
pub fn is_running() -> bool {
    call_with_timeout(&Request::new(super::Op::Ping), Duration::from_secs(2)).is_ok_and(|r| r.ok)
}

pub type Handler = Arc<dyn Fn(Request) -> Response + Send + Sync>;

/// Serves requests on a background thread (one thread per connection) until the process
/// exits. Replaces a stale socket file; fails when another instance already listens.
pub fn serve(handler: Handler) -> std::io::Result<PathBuf> {
    let path = socket_path();
    if !cfg!(windows) {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if dir.file_name().is_some_and(|n| n == "snaptern") {
                    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
                }
            }
        }
        if path.exists() {
            if is_running() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AddrInUse,
                    "another Snaptern already serves agents",
                ));
            }
            let _ = std::fs::remove_file(&path);
        }
    }
    let listener = ListenerOptions::new()
        .name(name_for(&path)?)
        .create_sync()?;
    std::thread::Builder::new()
        .name("snaptern-agent".into())
        .spawn(move || {
            for conn in listener.incoming().filter_map(Result::ok) {
                let handler = Arc::clone(&handler);
                let _ = std::thread::Builder::new()
                    .name("snaptern-agent-conn".into())
                    .spawn(move || {
                        let mut conn = BufReader::new(conn);
                        let mut line = String::new();
                        if conn.read_line(&mut line).is_err() || line.trim().is_empty() {
                            return;
                        }
                        let response = match serde_json::from_str::<Request>(line.trim()) {
                            Ok(req) if req.v > super::PROTOCOL_VERSION => Response::err(
                                AgentError::new(
                                    ErrorCode::VersionMismatch,
                                    format!(
                                        "the running Snaptern speaks protocol {} but the command \
                                         needs {}",
                                        super::PROTOCOL_VERSION,
                                        req.v
                                    ),
                                )
                                .hint("update Snaptern (`snaptern update`) and restart it"),
                            ),
                            Ok(req) => handler(req),
                            Err(e) => Response::err(AgentError::invalid(format!(
                                "unreadable request: {e}"
                            ))),
                        };
                        let mut text = serde_json::to_string(&response).unwrap_or_default();
                        text.push('\n');
                        let _ = conn.get_mut().write_all(text.as_bytes());
                    });
            }
        })?;
    Ok(path)
}

/// Removes the socket file (on exit).
pub fn cleanup() {
    if !cfg!(windows) {
        let _ = std::fs::remove_file(socket_path());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::{Op, Response};
    use super::*;

    #[test]
    fn serves_and_answers_requests() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("agent-test.sock");
        // SAFETY: tests in this module are the only ones touching this variable.
        unsafe { std::env::set_var("SNAPTERN_AGENT_SOCKET", &sock) };
        assert!(!is_running());
        let err = call(&Request::new(Op::Ping)).unwrap_err();
        assert_eq!(err.code, ErrorCode::NotRunning);
        serve(Arc::new(|req: Request| match req.op {
            Op::Ping => Response::ok(serde_json::json!({"pong": true})),
            _ => Response::err(AgentError::new(ErrorCode::Busy, "busy")),
        }))
        .unwrap();
        let pong = call(&Request::new(Op::Ping))
            .unwrap()
            .into_result()
            .unwrap();
        assert_eq!(pong["pong"], true);
        let busy = call(&Request::new(Op::ListTargets))
            .unwrap()
            .into_result()
            .unwrap_err();
        assert_eq!(busy.code, ErrorCode::Busy);
        let mut future = Request::new(Op::Ping);
        future.v = 99;
        let e = call(&future).unwrap().into_result().unwrap_err();
        assert_eq!(e.code, ErrorCode::VersionMismatch);
        unsafe { std::env::remove_var("SNAPTERN_AGENT_SOCKET") };
    }
}
