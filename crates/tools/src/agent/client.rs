//! The client side: sends a request to the running Snaptern and starts it in the tray first
//! when nobody answers (never a second window: an instance that already runs answers).

use super::{AgentError, ErrorCode, Op, Request, ipc};
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How to start the app: the AppImage (or its launcher), else `snaptern` next to this
/// executable, else `snaptern` on `PATH`.
fn app_program() -> PathBuf {
    if let Some(image) = super::setup::appimage() {
        return image;
    }
    let name = format!("snaptern{}", std::env::consts::EXE_SUFFIX);
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(&name);
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from(name)
}

/// Starts `snaptern --background` detached and waits until it answers.
pub fn ensure_running() -> Result<(), AgentError> {
    if ipc::is_running() {
        return Ok(());
    }
    if std::env::var_os("SNAPTERN_NO_AUTOSTART").is_some() {
        return Err(not_running("SNAPTERN_NO_AUTOSTART is set"));
    }
    let program = app_program();
    let mut cmd = std::process::Command::new(&program);
    cmd.arg("--background")
        .env_remove(crate::mcp::WORKER_ENV)
        .env_remove(crate::mcp::RESULT_ENV)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
        cmd.creation_flags(0x0000_0008 | 0x0000_0200);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| not_running(&format!("could not start {}: {e}", program.display())))?;
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(150));
        if ipc::is_running() {
            return Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            // It handed `--background` to an instance that runs but doesn't serve agents.
            if status.success() {
                return Err(AgentError::new(
                    ErrorCode::VersionMismatch,
                    "a Snaptern without agent support is running",
                )
                .hint("quit Snaptern (tray menu › Quit) and start the updated version"));
            }
            return Err(not_running(&format!(
                "{} --background exited with {status}",
                program.display()
            )));
        }
    }
    Err(not_running("Snaptern did not start within 20 s"))
}

fn not_running(why: &str) -> AgentError {
    AgentError::new(
        ErrorCode::NotRunning,
        format!("Snaptern is not running and could not be started ({why})"),
    )
    .hint("ask the user to start Snaptern (it lives in the tray), then retry")
}

/// Sends `op` (starting the app when needed) and returns the result.
pub fn request(op: Op) -> Result<Value, AgentError> {
    let req = Request::new(op);
    match ipc::call(&req) {
        Err(e) if e.code == ErrorCode::NotRunning => {
            ensure_running()?;
            ipc::call(&req)?.into_result()
        }
        other => other?.into_result(),
    }
}
