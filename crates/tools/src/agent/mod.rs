//! Capture for AI agents and scripts without a human at the keyboard.
//!
//! The running Snaptern (tray instance) owns screen capture: it holds the desktop grants
//! (Wayland portal token, GNOME Shell extension), keeps recordings alive between commands,
//! shows the recording indicator and applies the user's policy. `snaptern screen|window|area
//! --target …`, `snaptern record start|stop|status` and the MCP tools are thin clients that
//! send one JSON request over a local socket ([`ipc`]) and print the JSON answer.
//!
//! Nothing here ever waits for a person: when the user must act first (grant access, log in
//! again) the answer is an error with code [`ErrorCode::PermissionRequired`] and a one-line
//! instruction.

pub mod cli;
pub mod client;
pub mod evidence;
pub mod finish;
pub mod ipc;
pub mod policy;
pub mod redact;
pub mod service;
pub mod setup;
pub mod target;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Bumped when requests or answers change incompatibly.
pub const PROTOCOL_VERSION: u32 = 1;
/// Longest recording an agent may ask for, and the default limit.
pub const MAX_RECORDING_SECS: f64 = 3600.0;
pub const DEFAULT_RECORDING_SECS: f64 = 120.0;

/// Why a request failed; stable strings for agents (`"code"` in the JSON).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The user has to grant access first (see `hint`).
    PermissionRequired,
    /// No screen or window matches the target.
    TargetNotFound,
    /// Another agent recording runs (stop it first), or the target can't be captured now.
    Busy,
    /// The user's policy forbids capturing this target.
    Denied,
    /// Snaptern isn't running and couldn't be started.
    NotRunning,
    /// Bad arguments.
    InvalidArgument,
    /// The running Snaptern is older or newer than this command.
    VersionMismatch,
    /// Anything else.
    Failed,
}

impl ErrorCode {
    /// The process exit code for the CLI.
    pub fn exit_code(self) -> i32 {
        match self {
            ErrorCode::Failed => 1,
            ErrorCode::InvalidArgument => 2,
            ErrorCode::PermissionRequired => 3,
            ErrorCode::TargetNotFound => 4,
            ErrorCode::Busy => 5,
            ErrorCode::Denied => 6,
            ErrorCode::NotRunning => 7,
            ErrorCode::VersionMismatch => 8,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::PermissionRequired => "permission_required",
            ErrorCode::TargetNotFound => "target_not_found",
            ErrorCode::Busy => "busy",
            ErrorCode::Denied => "denied",
            ErrorCode::NotRunning => "not_running",
            ErrorCode::InvalidArgument => "invalid_argument",
            ErrorCode::VersionMismatch => "version_mismatch",
            ErrorCode::Failed => "failed",
        }
    }
}

/// An error answer: a code, a message and, when the user can fix it, a one-line `hint`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl AgentError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> AgentError {
        AgentError {
            code,
            message: message.into(),
            hint: None,
        }
    }

    pub fn hint(mut self, hint: impl Into<String>) -> AgentError {
        self.hint = Some(hint.into());
        self
    }

    pub fn invalid(message: impl Into<String>) -> AgentError {
        AgentError::new(ErrorCode::InvalidArgument, message)
    }

    pub fn failed(message: impl Into<String>) -> AgentError {
        AgentError::new(ErrorCode::Failed, message)
    }

    /// The access-needed error with the standard instruction.
    pub fn permission(message: impl Into<String>) -> AgentError {
        AgentError::new(ErrorCode::PermissionRequired, message).hint(GRANT_HINT)
    }
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)?;
        if let Some(h) = &self.hint {
            write!(f, " ({h})")?;
        }
        Ok(())
    }
}

impl std::error::Error for AgentError {}

pub const GRANT_HINT: &str =
    "ask the user to run `snaptern grant` once in a terminal (and log in again if it says so)";

/// Translates a capture failure into the agent's vocabulary.
pub fn capture_error(e: snaptern_capture::CaptureError) -> AgentError {
    use snaptern_capture::CaptureError as C;
    match e {
        C::PermissionDenied => AgentError::permission("screen capture permission is needed"),
        C::Unsupported(m) if m.contains("snaptern grant") => AgentError::permission(m),
        C::Unsupported(m) => AgentError::failed(format!("not supported here: {m}")),
        C::Other(m)
            if (m.starts_with("window ") || m.starts_with("display "))
                && m.ends_with("not found") =>
        {
            AgentError::new(ErrorCode::TargetNotFound, m)
        }
        C::Other(m) => AgentError::failed(m),
    }
}

/// One request to the running Snaptern.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// [`PROTOCOL_VERSION`] of the sender.
    #[serde(default = "protocol_version")]
    pub v: u32,
    /// Who asks ("claude-code", "codex", "script"…), for the audit log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    #[serde(flatten)]
    pub op: Op,
}

fn protocol_version() -> u32 {
    PROTOCOL_VERSION
}

impl Request {
    pub fn new(op: Op) -> Request {
        Request {
            v: PROTOCOL_VERSION,
            client: Some(client_name()),
            op,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// Version and capabilities of the running Snaptern.
    Ping,
    ListTargets,
    Screenshot(ScreenshotArgs),
    RecordStart(RecordStartArgs),
    RecordStop {
        #[serde(default)]
        id: Option<String>,
    },
    RecordStatus {
        #[serde(default)]
        id: Option<String>,
    },
    /// The user (not an agent) allows capture once: installs the GNOME Shell helper or asks
    /// the desktop portal, whose answer is remembered.
    Grant,
    /// Forgets the remembered grant.
    Revoke,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ScreenshotArgs {
    /// `screen` or `screen:N` (display id), `window:"<title regex>"`, `app:<name>` or
    /// `rect:x,y,w,h` (logical desktop pixels).
    pub target: String,
    /// Absolute output path (.png, .jpg, .webp…); default a PNG in the Snaptern Agent folder.
    #[serde(default)]
    pub out: Option<PathBuf>,
    /// Add a drop shadow around window captures.
    #[serde(default)]
    pub shadow: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RecordStartArgs {
    /// Same targets as for screenshots.
    pub target: String,
    /// Absolute output path (.mp4); default in the Snaptern Agent folder.
    #[serde(default)]
    pub out: Option<PathBuf>,
    /// Frames per second (default 30).
    #[serde(default)]
    pub fps: Option<u32>,
    /// Draw a ring at every mouse click.
    #[serde(default)]
    pub show_clicks: bool,
    /// Stop by itself after this many seconds (default 120, at most 3600).
    #[serde(default)]
    pub max_secs: Option<f64>,
}

/// An answer: `{"ok": true, "result": …}` or `{"ok": false, "error": …}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<AgentError>,
}

impl Response {
    pub fn ok(result: impl Serialize) -> Response {
        Response {
            ok: true,
            result: Some(serde_json::to_value(result).unwrap_or_default()),
            error: None,
        }
    }

    pub fn err(error: AgentError) -> Response {
        Response {
            ok: false,
            result: None,
            error: Some(error),
        }
    }

    pub fn into_result(self) -> Result<serde_json::Value, AgentError> {
        match (self.ok, self.error) {
            (true, _) => Ok(self.result.unwrap_or_default()),
            (false, Some(e)) => Err(e),
            (false, None) => Err(AgentError::failed("the request failed")),
        }
    }
}

impl From<Result<serde_json::Value, AgentError>> for Response {
    fn from(r: Result<serde_json::Value, AgentError>) -> Response {
        match r {
            Ok(v) => Response::ok(v),
            Err(e) => Response::err(e),
        }
    }
}

/// The calling agent, from the environment it sets (for the audit log).
pub fn client_name() -> String {
    if let Ok(c) = std::env::var("SNAPTERN_CLIENT")
        && !c.trim().is_empty()
    {
        return c.trim().to_string();
    }
    let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    if set("CLAUDECODE") || set("CLAUDE_CODE_ENTRYPOINT") {
        "claude-code".into()
    } else if set("CODEX_SANDBOX") || set("CODEX_HOME") || set("CODEX_MANAGED_BY_NPM") {
        "codex".into()
    } else if set("CURSOR_TRACE_ID") {
        "cursor".into()
    } else {
        "cli".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn requests_are_flat_json() {
        let r = Request {
            v: 1,
            client: Some("codex".into()),
            op: Op::Screenshot(ScreenshotArgs {
                target: "window:Chrome".into(),
                out: Some("/tmp/a.png".into()),
                shadow: false,
            }),
        };
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["op"], "screenshot");
        assert_eq!(v["target"], "window:Chrome");
        let back: Request = serde_json::from_value(v).unwrap();
        assert_eq!(back, r);
        let stop: Request = serde_json::from_value(json!({"op": "record_stop"})).unwrap();
        assert_eq!(stop.op, Op::RecordStop { id: None });
        assert_eq!(stop.v, PROTOCOL_VERSION);
    }

    #[test]
    fn errors_have_stable_codes_and_exit_codes() {
        let e = AgentError::permission("x");
        let v = serde_json::to_value(Response::err(e)).unwrap();
        assert_eq!(v["error"]["code"], "permission_required");
        assert!(
            v["error"]["hint"]
                .as_str()
                .unwrap()
                .contains("snaptern grant")
        );
        assert_eq!(ErrorCode::TargetNotFound.exit_code(), 4);
        assert_eq!(ErrorCode::Busy.as_str(), "busy");
    }
}
