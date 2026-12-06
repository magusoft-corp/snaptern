//! A running ffmpeg subprocess with captured stderr and graceful shutdown.

use crate::{MediaError, ffmpeg_path};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub use crate::ffprobe_path;

const STDERR_LINES: usize = 64;
const QUIT_TIMEOUT: Duration = Duration::from_secs(5);
/// Options whose value ffmpeg (7.0 and later) can also read from a file as `-/option path`.
const FILE_OPTIONS: [&str; 4] = ["-filter_complex", "-lavfi", "-vf", "-af"];
/// Longer filter graphs (music ducking over a long talk, many markups) go to ffmpeg through a
/// file: a Windows command line holds at most 32 767 characters.
const MAX_INLINE_VALUE: usize = 8 * 1024;

/// How the child's standard streams are wired.
#[derive(Debug, Clone, Default)]
pub struct SpawnOptions {
    /// Pipe stdin (lets the caller write frames or send `q`); otherwise `-nostdin` is passed.
    pub pipe_stdin: bool,
    /// Pipe stdout (raw frames or `-progress pipe:1`); otherwise it is discarded.
    pub pipe_stdout: bool,
    /// Receives `pts_time` of every frame a `showinfo` filter logs (those lines are not kept
    /// in the stderr tail). Gives progress where `-progress` cannot, e.g. before palettegen emits.
    pub frame_times: Option<Sender<f64>>,
}

pub struct FfmpegProcess {
    /// Shared with [`KillHandle`]s, so another thread can stop a process whose output is
    /// being waited for.
    child: Arc<Mutex<Child>>,
    stdin: Option<ChildStdin>,
    user_stdin: bool,
    stdout: Option<ChildStdout>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    stderr_thread: Option<JoinHandle<()>>,
    status: Option<ExitStatus>,
    /// Set when we asked it to stop, so the resulting exit code counts as success.
    stopping: bool,
    /// Files holding option values too long for the command line; deleted with the process.
    _value_files: Vec<tempfile::TempPath>,
}

/// Stops an [`FfmpegProcess`] from another thread (e.g. one blocked reading its output).
#[derive(Clone)]
pub struct KillHandle(Arc<Mutex<Child>>);

impl KillHandle {
    /// Kills the process (a no-op once it has exited and was waited for).
    pub fn kill(&self) {
        let mut child = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = child.kill();
    }
}

impl FfmpegProcess {
    fn lock(&self) -> std::sync::MutexGuard<'_, Child> {
        self.child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn kill_handle(&self) -> KillHandle {
        KillHandle(self.child.clone())
    }

    /// Spawns `ffmpeg -hide_banner -nostats [-nostdin] <args>` with stderr captured to a ring buffer.
    pub fn spawn(args: &[String], pipe_stdin: bool) -> Result<FfmpegProcess, MediaError> {
        Self::spawn_with(
            args,
            SpawnOptions {
                pipe_stdin,
                ..Default::default()
            },
        )
    }

    pub fn spawn_with(args: &[String], opts: SpawnOptions) -> Result<FfmpegProcess, MediaError> {
        let exe = ffmpeg_path().ok_or(MediaError::FfmpegMissing)?;
        let mut cmd = Command::new(exe);
        cmd.arg("-hide_banner").arg("-nostats");
        // A console-less child on Windows can't receive CTRL_BREAK, so stdin is always
        // piped there and `quit()` sends `q`; callers still only see stdin if they asked.
        let pipe_stdin = opts.pipe_stdin || cfg!(windows);
        if !pipe_stdin {
            cmd.arg("-nostdin");
        }
        let (args, value_files) = move_long_values_to_files(args)?;
        cmd.args(&args);
        cmd.stdin(if pipe_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        cmd.stdout(if opts.pipe_stdout {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        cmd.stderr(Stdio::piped());
        hide_console(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => MediaError::FfmpegMissing,
            _ => MediaError::Io(e),
        })?;
        let stderr = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_LINES)));
        let stderr_thread = child.stderr.take().map(|pipe| {
            let buf = Arc::clone(&stderr);
            let frames = opts.frame_times.clone();
            std::thread::Builder::new()
                .name("ffmpeg-stderr".into())
                .spawn(move || collect_stderr(pipe, &buf, frames))
                .expect("spawn stderr reader")
        });
        Ok(FfmpegProcess {
            stdin: child.stdin.take(),
            user_stdin: opts.pipe_stdin,
            stdout: child.stdout.take(),
            child: Arc::new(Mutex::new(child)),
            stderr,
            stderr_thread,
            status: None,
            stopping: false,
            _value_files: value_files,
        })
    }

    pub fn stdin(&mut self) -> Option<&mut ChildStdin> {
        if !self.user_stdin {
            return None;
        }
        self.stdin.as_mut()
    }

    pub fn stdout(&mut self) -> Option<&mut ChildStdout> {
        self.stdout.as_mut()
    }

    /// Takes ownership of stdout, e.g. to read it on another thread.
    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.stdout.take()
    }

    /// Closes stdin (signals end of input when frames are piped in).
    pub fn close_stdin(&mut self) {
        self.stdin = None;
    }

    pub fn id(&self) -> u32 {
        self.lock().id()
    }

    /// Asks ffmpeg to finish cleanly: `q` on stdin when piped, otherwise SIGINT (Unix).
    /// Waits up to 5 s, then kills. Errors if ffmpeg failed or had to be killed.
    pub fn quit(&mut self) -> Result<(), MediaError> {
        if !self.is_running() {
            return self.result();
        }
        self.stopping = true;
        let mut asked = false;
        if let Some(stdin) = self.stdin.as_mut() {
            asked = stdin.write_all(b"q").and_then(|_| stdin.flush()).is_ok();
        }
        if !asked {
            asked = interrupt(&self.lock());
        }
        if asked {
            let deadline = Instant::now() + QUIT_TIMEOUT;
            while Instant::now() < deadline {
                if !self.is_running() {
                    return self.result();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        self.kill();
        Err(MediaError::Ffmpeg(format!(
            "ffmpeg did not exit within {} s and was killed\n{}",
            QUIT_TIMEOUT.as_secs(),
            self.stderr_tail()
        )))
    }

    pub fn kill(&mut self) {
        self.stopping = true;
        self.stdin = None;
        if self.status.is_none() {
            let mut child = self.lock();
            let _ = child.kill();
            let status = child.wait().ok();
            drop(child);
            self.status = status;
        }
    }

    /// Waits for exit; the error carries the stderr tail.
    pub fn wait(mut self) -> Result<(), MediaError> {
        self.finish()
    }

    /// Like [`wait`](Self::wait) without consuming the handle (closes stdin first).
    pub fn finish(&mut self) -> Result<(), MediaError> {
        self.stdin = None;
        if self.status.is_none() {
            let status = self.lock().wait()?;
            self.status = Some(status);
        }
        self.result()
    }

    pub fn is_running(&mut self) -> bool {
        if self.status.is_some() {
            return false;
        }
        let state = self.lock().try_wait();
        match state {
            Ok(Some(s)) => {
                self.status = Some(s);
                false
            }
            Ok(None) => true,
            Err(_) => false,
        }
    }

    /// The last lines ffmpeg wrote to stderr.
    pub fn stderr_tail(&self) -> String {
        let lines = self.stderr.lock().unwrap_or_else(|e| e.into_inner());
        lines
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn result(&mut self) -> Result<(), MediaError> {
        if let Some(t) = self.stderr_thread.take() {
            let _ = t.join();
        }
        match self.status {
            Some(s) if s.success() || self.stopping => Ok(()),
            Some(s) => Err(MediaError::Ffmpeg(format!(
                "ffmpeg exited with {s}\n{}",
                self.stderr_tail()
            ))),
            None => Ok(()),
        }
    }
}

impl Drop for FfmpegProcess {
    fn drop(&mut self) {
        let mut child = self.lock();
        if self.status.is_none() && matches!(child.try_wait(), Ok(None)) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Replaces `-filter_complex <graph>` (and the other [`FILE_OPTIONS`]) by
/// `-/filter_complex <file>` when the graph is longer than [`MAX_INLINE_VALUE`].
fn move_long_values_to_files(
    args: &[String],
) -> Result<(Vec<String>, Vec<tempfile::TempPath>), MediaError> {
    let mut out = Vec::with_capacity(args.len());
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if FILE_OPTIONS.contains(&args[i].as_str())
            && let Some(value) = args.get(i + 1)
            && value.len() > MAX_INLINE_VALUE
        {
            let mut file = tempfile::Builder::new()
                .prefix("snaptern-ffmpeg-")
                .suffix(".txt")
                .tempfile()?;
            file.write_all(value.as_bytes())?;
            let path = file.into_temp_path();
            out.push(format!("-/{}", &args[i][1..]));
            out.push(path.to_string_lossy().into_owned());
            files.push(path);
            i += 2;
        } else {
            out.push(args[i].clone());
            i += 1;
        }
    }
    Ok((out, files))
}

fn collect_stderr(mut pipe: impl Read, buf: &Mutex<VecDeque<String>>, frames: Option<Sender<f64>>) {
    let mut chunk = [0u8; 4096];
    let mut line = Vec::new();
    let push = |line: &mut Vec<u8>| {
        if line.starts_with(b"[Parsed_showinfo") {
            let text = String::from_utf8_lossy(line);
            if let Some(tx) = &frames
                && let Some(t) = text
                    .split("pts_time:")
                    .nth(1)
                    .and_then(|r| r.split_whitespace().next())
                    .and_then(|v| v.parse::<f64>().ok())
            {
                let _ = tx.send(t);
            }
        } else if line.iter().any(|b| !b.is_ascii_whitespace()) {
            let mut lines = buf.lock().unwrap_or_else(|e| e.into_inner());
            if lines.len() == STDERR_LINES {
                lines.pop_front();
            }
            lines.push_back(String::from_utf8_lossy(line).trim_end().to_string());
        }
        line.clear();
    };
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                for &b in &chunk[..n] {
                    if b == b'\n' || b == b'\r' {
                        push(&mut line);
                    } else {
                        line.push(b);
                    }
                }
            }
        }
    }
    push(&mut line);
}

#[cfg(windows)]
pub(crate) fn hide_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub(crate) fn hide_console(_cmd: &mut Command) {}

#[cfg(unix)]
fn interrupt(child: &Child) -> bool {
    let Ok(pid) = libc::pid_t::try_from(child.id()) else {
        return false;
    };
    // SAFETY: plain kill(2) on our own child's pid.
    unsafe { libc::kill(pid, libc::SIGINT) == 0 }
}

/// A console-less child cannot receive CTRL_BREAK from us; pipe stdin to stop gracefully on Windows.
#[cfg(not(unix))]
fn interrupt(_child: &Child) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn a_kill_handle_ends_a_blocked_read() {
        if crate::ffmpeg_path().is_none() {
            eprintln!("skipped: ffmpeg not found");
            return;
        }
        let args: Vec<String> = [
            "-re",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x64:rate=1",
            "-f",
            "rawvideo",
            "pipe:1",
        ]
        .map(String::from)
        .to_vec();
        let mut p = FfmpegProcess::spawn_with(
            &args,
            SpawnOptions {
                pipe_stdout: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut out = p.take_stdout().unwrap();
        let handle = p.kill_handle();
        let reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            out.read_to_end(&mut buf).map(|_| buf.len())
        });
        std::thread::sleep(Duration::from_millis(300));
        let started = std::time::Instant::now();
        handle.kill();
        assert!(reader.join().unwrap().is_ok());
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
