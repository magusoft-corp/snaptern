//! AirDrop hand-off.
//!
//! * macOS: the system's own AirDrop sheet (`NSSharingService`
//!   `com.apple.share.AirDrop.send`). Receiving is done by macOS itself: files sent to the
//!   Mac land in Downloads.
//! * Linux: only through OpenDrop (`opendrop find` / `opendrop send`), which needs an AWDL
//!   interface (`awdl0`, from the OWL daemon) on a Wi-Fi card with monitor mode and frame
//!   injection. Snaptern only offers it when both are present.
//! * Windows: not possible (no AWDL implementation exists).

use std::path::PathBuf;

/// Where to read about what works and why.
pub const DOCS_URL: &str =
    "https://github.com/magusoft-corp/snaptern/blob/master/docs/USER_GUIDE.md#nearby-sharing";

/// How AirDrop can be used on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Availability {
    /// macOS: hand the files to the system's AirDrop window.
    System,
    /// Linux with OpenDrop and an AWDL interface: Snaptern lists AirDrop devices itself.
    OpenDrop,
    /// Not possible here; the reason is one plain sentence for the UI.
    Unavailable(String),
}

/// Checks what this computer can do (cheap: a path lookup and a file test).
pub fn availability() -> Availability {
    if cfg!(target_os = "macos") {
        return Availability::System;
    }
    if cfg!(windows) {
        return Availability::Unavailable(
            "AirDrop isn't available on Windows: it needs Apple's own Wi-Fi link.".into(),
        );
    }
    if wifi_monitor_mode() == Some(false) {
        return Availability::Unavailable(
            "This computer's Wi-Fi card can't run Apple's AirDrop link. Use the QR code for iPhone and Mac."
                .into(),
        );
    }
    if opendrop_binary().is_none() {
        return Availability::Unavailable(
            "AirDrop on Linux needs OpenDrop and a Wi-Fi card that supports OWL. Use the QR code for iPhone and Mac."
                .into(),
        );
    }
    if !std::path::Path::new("/sys/class/net/awdl0").exists() {
        return Availability::Unavailable(
            "OpenDrop is installed, but the AWDL link (awdl0) isn't running. Start OWL first."
                .into(),
        );
    }
    Availability::OpenDrop
}

/// Linux: whether any Wi-Fi card offers monitor mode, which AirDrop's AWDL link (OWL)
/// needs; `None` when it can't be told (no `iw`). Asked once per run.
fn wifi_monitor_mode() -> Option<bool> {
    static CACHE: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    *CACHE.get_or_init(|| {
        if !cfg!(target_os = "linux") {
            return None;
        }
        let mut child = std::process::Command::new("iw")
            .arg("list")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        let mut stdout = child.stdout.take()?;
        // Read on a helper thread so a hung `iw` costs at most two seconds.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = std::io::Read::read_to_string(&mut stdout, &mut text);
            let _ = tx.send(text);
        });
        let text = rx.recv_timeout(std::time::Duration::from_secs(2)).ok();
        let _ = child.kill();
        let _ = child.wait();
        let text = text.filter(|t| !t.is_empty())?;
        Some(supports_monitor(&text))
    })
}

/// Whether `iw list` output lists monitor among the supported interface modes.
fn supports_monitor(iw_list: &str) -> bool {
    let mut in_modes = false;
    for line in iw_list.lines() {
        let t = line.trim();
        if t.starts_with("Supported interface modes") {
            in_modes = true;
        } else if in_modes {
            match t.strip_prefix("* ") {
                Some(mode) if mode.eq_ignore_ascii_case("monitor") => return true,
                Some(_) => {}
                None => in_modes = false,
            }
        }
    }
    false
}

fn opendrop_binary() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join("opendrop"))
        .find(|p| p.is_file())
}

/// macOS: opens the system AirDrop window for `paths`. Must run on the main thread.
#[cfg(target_os = "macos")]
pub fn send_with_system(paths: &[PathBuf]) -> Result<(), String> {
    use objc2::rc::Retained;
    use objc2_app_kit::{NSSharingService, NSSharingServiceNameSendViaAirDrop};
    use objc2_foundation::{NSArray, NSString, NSURL};

    let urls: Vec<Retained<NSURL>> = paths
        .iter()
        .map(|p| NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy())))
        .collect();
    let items = NSArray::from_retained_slice(&urls);
    // SAFETY: NSURL objects conform to NSPasteboardWriting, as `items` requires.
    let items: Retained<NSArray> = unsafe { Retained::cast_unchecked(items) };
    // SAFETY: reading an AppKit constant.
    let name = unsafe { NSSharingServiceNameSendViaAirDrop };
    let service = NSSharingService::sharingServiceNamed(name)
        .ok_or_else(|| "AirDrop isn't available on this Mac.".to_string())?;
    // SAFETY: the array holds NSURLs only.
    if !unsafe { service.canPerformWithItems(Some(&items)) } {
        return Err("AirDrop is turned off or can't send these files.".into());
    }
    // SAFETY: as above.
    unsafe { service.performWithItems(&items) };
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn send_with_system(_paths: &[PathBuf]) -> Result<(), String> {
    Err("AirDrop's system window exists only on macOS.".into())
}

/// An AirDrop receiver found by OpenDrop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AirDropPeer {
    /// OpenDrop's 12-character receiver ID.
    pub id: String,
    pub name: String,
}

/// Parses one line of `opendrop find` output:
/// `Found  index 0  ID eccb2f2dcfe7  name John’s iPhone`.
pub fn parse_find_line(line: &str) -> Option<AirDropPeer> {
    let rest = line.trim().strip_prefix("Found")?;
    let (_, rest) = rest.split_once(" ID ")?;
    let (id, name) = rest.trim_start().split_once("  name ")?;
    Some(AirDropPeer {
        id: id.trim().to_string(),
        name: name.trim().to_string(),
    })
}

#[cfg(unix)]
mod opendrop {
    use super::{AirDropPeer, opendrop_binary, parse_find_line};
    use crate::SendEvent;
    use std::io::{BufRead, BufReader};
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};

    /// A running `opendrop find`; stopped (and its discovery report written) when dropped.
    pub struct Finder {
        child: Child,
    }

    /// Starts `opendrop find`; `on_found` runs on a reader thread.
    pub fn find(mut on_found: impl FnMut(AirDropPeer) + Send + 'static) -> Result<Finder, String> {
        let bin = opendrop_binary().ok_or("OpenDrop isn't installed")?;
        let mut child = Command::new(bin)
            .arg("find")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Couldn't start OpenDrop: {e}"))?;
        // Python's logging writes to stderr; read both pipes into one callback.
        let (tx, rx) = std::sync::mpsc::channel::<AirDropPeer>();
        let pipes: [Option<Box<dyn std::io::Read + Send>>; 2] = [
            child.stderr.take().map(|p| Box::new(p) as _),
            child.stdout.take().map(|p| Box::new(p) as _),
        ];
        for pipe in pipes.into_iter().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    if let Some(peer) = parse_find_line(&line) {
                        let _ = tx.send(peer);
                    }
                }
            });
        }
        drop(tx);
        std::thread::spawn(move || {
            for peer in rx {
                on_found(peer);
            }
        });
        Ok(Finder { child })
    }

    impl Finder {
        /// Stops the search like Ctrl+C would, so OpenDrop saves the receivers it found.
        pub fn stop(mut self) {
            self.interrupt();
        }

        fn interrupt(&mut self) {
            // SAFETY: plain signal to our own child process.
            unsafe {
                libc::kill(self.child.id() as libc::pid_t, libc::SIGINT);
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while std::time::Instant::now() < deadline {
                if let Ok(Some(_)) = self.child.try_wait() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    impl Drop for Finder {
        fn drop(&mut self) {
            if let Ok(None) = self.child.try_wait() {
                self.interrupt();
            }
        }
    }

    /// Sends `files` one by one with `opendrop send` on a new thread.
    pub fn send(
        receiver: String,
        files: Vec<PathBuf>,
        mut on_event: impl FnMut(SendEvent) + Send + 'static,
    ) {
        std::thread::spawn(move || {
            let Some(bin) = opendrop_binary() else {
                on_event(SendEvent::Failed("OpenDrop isn't installed".into()));
                return;
            };
            on_event(SendEvent::Connecting);
            for file in &files {
                let out = Command::new(&bin)
                    .args(["send", "-r", &receiver, "-f"])
                    .arg(file)
                    .output();
                let text = match out {
                    Ok(o) => format!(
                        "{}{}",
                        String::from_utf8_lossy(&o.stdout),
                        String::from_utf8_lossy(&o.stderr)
                    ),
                    Err(e) => {
                        on_event(SendEvent::Failed(format!("Couldn't start OpenDrop: {e}")));
                        return;
                    }
                };
                if text.contains("Receiver declined") {
                    on_event(SendEvent::Declined("declined".into()));
                    return;
                }
                if !text.contains("Uploading has been successful") {
                    let last = text.lines().last().unwrap_or("OpenDrop failed").to_string();
                    on_event(SendEvent::Failed(last));
                    return;
                }
            }
            on_event(SendEvent::Sent);
        });
    }
}

#[cfg(unix)]
pub use opendrop::{Finder, find, send as send_with_opendrop};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_mode_is_read_from_iw() {
        let ath11k = "Wiphy phy0\n\tSupported interface modes:\n\t\t * managed\n\t\t * AP\n\t\t * P2P-client\n\tBand 1:\n\t\t * monitor-ish\n";
        assert!(!super::supports_monitor(ath11k));
        let mt76 =
            "Wiphy phy1\n\tSupported interface modes:\n\t\t * managed\n\t\t * monitor\n\tBand 1:\n";
        assert!(super::supports_monitor(mt76));
    }

    #[test]
    fn find_output_is_parsed() {
        assert_eq!(
            parse_find_line("Found  index 0  ID eccb2f2dcfe7  name John’s iPhone"),
            Some(AirDropPeer {
                id: "eccb2f2dcfe7".into(),
                name: "John’s iPhone".into(),
            })
        );
        assert_eq!(
            parse_find_line("Looking for receivers. Press Ctrl+C to stop ..."),
            None
        );
    }
}
