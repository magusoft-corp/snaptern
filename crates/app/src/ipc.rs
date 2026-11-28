//! Single instance: a second `snaptern …` process forwards its command to the running one
//! over a local socket and exits, so desktop keybindings like `snaptern area` (the way to
//! get global shortcuts on Wayland) act instantly. Owner: capture-ux agent.
//!
//! Protocol: one line, the CLI arguments separated by U+001F, answered with "ok\n".

use crate::app::App;
use interprocess::local_socket::{
    GenericFilePath, GenericNamespaced, ListenerOptions, Name, Stream, prelude::*,
};
use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::rc::{Rc, Weak};
use std::time::Duration;

const SEP: char = '\u{1f}';

thread_local! {
    static APP: RefCell<Weak<App>> = const { RefCell::new(Weak::new()) };
}

fn user_tag() -> String {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default();
    let clean: String = user
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if clean.is_empty() {
        "user".into()
    } else {
        clean
    }
}

/// The graphical session on Linux ("wayland-0", ":1"), so two sessions of one user (or a
/// test display) each get their own instance; empty elsewhere.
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

fn socket_name() -> std::io::Result<Name<'static>> {
    let tag = format!("snaptern-{}{}.sock", user_tag(), session_tag());
    if GenericNamespaced::is_supported() {
        tag.to_ns_name::<GenericNamespaced>()
    } else {
        // macOS has no abstract namespace; $TMPDIR is per-user there.
        std::env::temp_dir()
            .join(tag)
            .to_fs_name::<GenericFilePath>()
    }
}

/// Encodes CLI arguments, making file paths absolute so the running instance (with its
/// own working directory) finds them.
pub fn encode_args(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            let p = std::path::Path::new(a);
            if p.is_relative()
                && p.exists()
                && let Ok(abs) = p.canonicalize()
            {
                return abs.display().to_string();
            }
            a.clone()
        })
        .collect::<Vec<_>>()
        .join(&SEP.to_string())
}

pub fn decode_args(line: &str) -> Vec<String> {
    let line = line.trim_end_matches(['\n', '\r']);
    if line.is_empty() {
        return Vec::new();
    }
    line.split(SEP).map(String::from).collect()
}

/// Sends `args` to a running instance. Returns true when it accepted them (this process
/// should exit).
pub fn forward(args: &[String]) -> bool {
    if std::env::var_os("SNAPTERN_NO_SINGLE_INSTANCE").is_some() {
        return false;
    }
    let payload = encode_args(args);
    // A wedged peer must not hang the CLI: give up after a moment and run standalone.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = (|| -> std::io::Result<bool> {
            let name = socket_name()?;
            let mut conn = BufReader::new(Stream::connect(name)?);
            conn.get_mut().write_all(payload.as_bytes())?;
            conn.get_mut().write_all(b"\n")?;
            let mut reply = String::new();
            conn.read_line(&mut reply)?;
            Ok(reply.trim() == "ok")
        })();
        let _ = tx.send(result.unwrap_or(false));
    });
    rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
}

/// Listens for commands from later instances on a background thread.
pub fn listen(app: &Rc<App>) {
    if std::env::var_os("SNAPTERN_NO_SINGLE_INSTANCE").is_some() {
        return;
    }
    APP.with(|a| *a.borrow_mut() = Rc::downgrade(app));
    let listener = match socket_name().and_then(|name| {
        // Nobody answered `forward`, so an existing socket file is stale.
        ListenerOptions::new()
            .name(name)
            .try_overwrite(true)
            .create_sync()
    }) {
        Ok(l) => l,
        Err(e) => {
            log::warn!("single-instance socket unavailable: {e}");
            return;
        }
    };
    let spawned = std::thread::Builder::new()
        .name("snaptern-ipc".into())
        .spawn(move || {
            for conn in listener.incoming().filter_map(Result::ok) {
                let mut conn = BufReader::new(conn);
                let mut line = String::new();
                if conn.read_line(&mut line).is_err() {
                    continue;
                }
                let args = decode_args(&line);
                let ok = match crate::cli::parse(args.into_iter()) {
                    Ok(cmd) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = APP.with(|a| a.borrow().upgrade()) {
                                app.dispatch(cmd);
                            }
                        });
                        true
                    }
                    Err(e) => {
                        log::warn!("ignoring forwarded command: {e}");
                        false
                    }
                };
                let _ = conn
                    .get_mut()
                    .write_all(if ok { b"ok\n" } else { b"error\n" });
            }
        });
    if let Err(e) = spawned {
        log::warn!("ipc thread: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_roundtrip() {
        let args = vec!["area".to_string(), "--delay".into(), "3".into()];
        assert_eq!(decode_args(&format!("{}\n", encode_args(&args))), args);
        assert!(decode_args("\n").is_empty());
    }

    #[test]
    fn relative_paths_become_absolute() {
        let enc = encode_args(&["open".into(), "Cargo.toml".into()]);
        let dec = decode_args(&enc);
        assert!(std::path::Path::new(&dec[1]).is_absolute());
    }
}
