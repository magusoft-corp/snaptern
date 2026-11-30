//! Sending files to a Quick Share receiver.

use crate::Error;
use crate::conn::{self, Event};
use crate::crypto;
use crate::endpoint::DeviceInfo;
use crate::proto::{Consent, FileMetadata, OfflineFrame, PayloadTransfer, SharingFrame};
use crate::proto::{offline, sharing};
use std::io::Read;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// File data per encrypted frame (what NearDrop and Android use).
const CHUNK: usize = 512 * 1024;
/// Per address; a device may announce several and only some are reachable.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// How long the receiving user has to accept (`kReadResponseFrameTimeout` in Google's
/// Nearby Sharing).
const ANSWER_LIMIT: Duration = Duration::from_secs(60);

/// Progress of one transfer, in order. Exactly one of `Sent`, `Declined`, `Cancelled` or
/// `Failed` ends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendEvent {
    Connecting,
    /// Connected; the other device asks its user. Both screens show this PIN.
    WaitingForAccept {
        pin: String,
    },
    Sending {
        sent: u64,
        total: u64,
    },
    Sent,
    /// The other user said no (or the device refused: no space, unsupported type).
    Declined(String),
    Cancelled,
    Failed(String),
}

/// A running transfer; it keeps going when dropped.
pub struct Transfer {
    cancel: Arc<AtomicBool>,
}

impl Transfer {
    /// Stops the transfer; the other device is told it was cancelled.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Sends `files` to the receiver listening at one of `addrs` (tried in order) on a new
/// thread. `on_event` runs on that thread.
pub fn send_files(
    addrs: Vec<SocketAddr>,
    me: DeviceInfo,
    peer: DeviceInfo,
    files: Vec<PathBuf>,
    mut on_event: impl FnMut(SendEvent) + Send + 'static,
) -> Transfer {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let spawned = std::thread::Builder::new()
        .name("nearby-send".into())
        .spawn(move || {
            on_event(SendEvent::Connecting);
            let end = match run(&addrs, &me, peer, &files, &flag, &mut on_event) {
                Ok(()) => SendEvent::Sent,
                Err(Error::Cancelled) => SendEvent::Cancelled,
                Err(Error::Declined) => SendEvent::Declined("declined".into()),
                Err(e) if flag.load(Ordering::Relaxed) => {
                    log::debug!("send after cancel: {e}");
                    SendEvent::Cancelled
                }
                Err(e) => {
                    log::warn!("nearby send to {addrs:?} failed: {e}");
                    SendEvent::Failed(e.to_string())
                }
            };
            on_event(end);
        });
    if let Err(e) = spawned {
        log::warn!("could not start the send thread: {e}");
    }
    Transfer { cancel }
}

struct Outgoing {
    path: PathBuf,
    meta: FileMetadata,
}

fn run(
    addrs: &[SocketAddr],
    me: &DeviceInfo,
    peer: DeviceInfo,
    files: &[PathBuf],
    cancel: &Arc<AtomicBool>,
    on_event: &mut impl FnMut(SendEvent),
) -> Result<(), Error> {
    let outgoing = files
        .iter()
        .map(|path| {
            let size = std::fs::metadata(path)?.len();
            let name = path
                .file_name()
                .map(|n| sanitize_name(&n.to_string_lossy()))
                .unwrap_or_else(|| "file".into());
            let mime = mime_type(path);
            Ok(Outgoing {
                path: path.clone(),
                meta: FileMetadata {
                    kind: file_kind(mime),
                    name,
                    payload_id: crypto::random_i64(),
                    size: size as i64,
                    mime_type: mime.into(),
                    id: crypto::random_i64(),
                },
            })
        })
        .collect::<Result<Vec<_>, std::io::Error>>()?;
    let total: u64 = outgoing.iter().map(|o| o.meta.size as u64).sum();

    let stream = connect(addrs, cancel)?;
    let mut c = conn::connect_as_client(stream, me, peer, cancel.clone())?;
    let result = (|| {
        conn::exchange_paired_keys(&mut c)?;
        c.writer.send_sharing(&SharingFrame::Introduction {
            files: outgoing.iter().map(|o| o.meta.clone()).collect(),
            texts: Vec::new(),
        })?;
        on_event(SendEvent::WaitingForAccept { pin: c.pin.clone() });
        // Google's senders wait 60 s for the answer; keep-alives alone don't extend it.
        c.reader.set_deadline(Some(Instant::now() + ANSWER_LIMIT));
        let answer = c
            .reader
            .next_sharing_where(|f| matches!(f, SharingFrame::Response(_)));
        c.reader.set_deadline(None);
        match answer {
            Err(Error::Closed) => Err(Error::Protocol(
                "the other device closed the request before answering",
            )),
            // A cancel frame from the receiver means no; our own cancel stays a cancel.
            Err(Error::Cancelled) if !cancel.load(Ordering::Relaxed) => Err(Error::Declined),
            Err(e) => Err(e),
            Ok(SharingFrame::Response(Consent::Accept)) => Ok(()),
            Ok(SharingFrame::Response(Consent::NotEnoughSpace)) => Err(Error::Protocol(
                "the other device doesn't have enough space",
            )),
            Ok(SharingFrame::Response(Consent::UnsupportedType)) => Err(Error::Protocol(
                "the other device can't receive this kind of file",
            )),
            Ok(SharingFrame::Response(Consent::TimedOut)) => Err(Error::Protocol(
                "the other device stopped waiting for someone to accept",
            )),
            Ok(_) => Err(Error::Declined),
        }
    })();
    if let Err(e) = result {
        if matches!(e, Error::Cancelled) {
            let _ = c.writer.send_sharing(&SharingFrame::Cancel);
        }
        c.writer.disconnect();
        return Err(e);
    }

    // From here on a reader thread answers keep-alives and notices a cancel from the
    // other side while this thread streams the files.
    let writer = c.writer.clone();
    let remote_stop = Arc::new(AtomicBool::new(false));
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let mut reader = c.reader;
    std::thread::Builder::new()
        .name("nearby-send-reader".into())
        .spawn({
            let remote_stop = remote_stop.clone();
            move || {
                loop {
                    match reader.next_event() {
                        Ok(Event::Sharing(SharingFrame::Cancel)) | Ok(Event::Disconnection) => {
                            remote_stop.store(true, Ordering::Relaxed);
                            reader.drain(Duration::from_secs(2));
                            break;
                        }
                        Ok(_) => {}
                        Err(_) => {
                            remote_stop.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                }
                let _ = done_tx.send(());
            }
        })?;

    let mut sent = 0u64;
    let mut last_report = Instant::now();
    on_event(SendEvent::Sending { sent, total });
    let streamed = (|| {
        let mut buf = vec![0u8; CHUNK];
        for o in &outgoing {
            let mut file = std::fs::File::open(&o.path)?;
            let mut offset = 0i64;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Error::Cancelled);
                }
                if remote_stop.load(Ordering::Relaxed) {
                    return Err(Error::Protocol("the other device stopped the transfer"));
                }
                let n = read_up_to(&mut file, &mut buf)?;
                let last = n == 0 || offset + n as i64 >= o.meta.size;
                if n > 0 {
                    writer.send(&OfflineFrame::PayloadTransfer(PayloadTransfer {
                        id: o.meta.payload_id,
                        payload_type: offline::PAYLOAD_FILE,
                        total_size: o.meta.size,
                        offset,
                        flags: 0,
                        body: buf[..n].to_vec(),
                        control: false,
                    }))?;
                    offset += n as i64;
                    sent += n as u64;
                }
                if last {
                    if offset != o.meta.size {
                        return Err(Error::Io(std::io::Error::other(format!(
                            "{} changed while it was being sent",
                            o.path.display()
                        ))));
                    }
                    writer.send(&OfflineFrame::PayloadTransfer(PayloadTransfer {
                        id: o.meta.payload_id,
                        payload_type: offline::PAYLOAD_FILE,
                        total_size: o.meta.size,
                        offset,
                        flags: offline::FLAG_LAST_CHUNK,
                        body: Vec::new(),
                        control: false,
                    }))?;
                    break;
                }
                if last_report.elapsed() >= Duration::from_millis(100) {
                    last_report = Instant::now();
                    on_event(SendEvent::Sending { sent, total });
                }
            }
        }
        Ok(())
    })();
    on_event(SendEvent::Sending { sent, total });
    match streamed {
        Ok(()) => {
            // The receiver closes the connection once it has every file; closing first
            // could reset the connection under the last chunks.
            writer.disconnect();
            if done_rx.recv_timeout(Duration::from_secs(15)).is_err() {
                log::debug!("receiver did not close the connection; closing it");
            }
            writer.abort();
            Ok(())
        }
        Err(e) => {
            if matches!(e, Error::Cancelled) {
                let _ = writer.send_sharing(&SharingFrame::Cancel);
            }
            writer.disconnect();
            let _ = done_rx.recv_timeout(Duration::from_secs(2));
            writer.abort();
            Err(e)
        }
    }
}

fn connect(addrs: &[SocketAddr], cancel: &AtomicBool) -> Result<TcpStream, Error> {
    let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, "no address to connect to");
    for addr in addrs {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        log::debug!("nearby: connecting to {addr}");
        let started = std::time::Instant::now();
        match TcpStream::connect_timeout(addr, CONNECT_TIMEOUT) {
            Ok(s) => {
                log::debug!("nearby: connected to {addr} in {:?}", started.elapsed());
                return Ok(s);
            }
            Err(e) => {
                log::info!(
                    "nearby: {addr} unreachable after {:?}: {e}",
                    started.elapsed()
                );
                last = e;
            }
        }
    }
    Err(last.into())
}

fn read_up_to(file: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match file.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// A file name safe on every receiving OS: no folders, control or reserved characters.
pub(crate) fn sanitize_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    let mut out = if cleaned.is_empty() {
        "file".to_string()
    } else {
        cleaned.to_string()
    };
    if out.len() > 200 {
        let ext = Path::new(&out)
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .filter(|e| e.len() < 16)
            .unwrap_or_default();
        let mut end = 200 - ext.len();
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out = format!("{}{ext}", &out[..end]);
    }
    // Windows reserves these device names, with any extension ("NUL.txt").
    let stem = out
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        out.insert(0, '_');
    }
    out
}

pub(crate) fn mime_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "heic" => "image/heic",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

fn file_kind(mime: &str) -> i64 {
    if mime.starts_with("image/") {
        sharing::FILE_IMAGE
    } else if mime.starts_with("video/") {
        sharing::FILE_VIDEO
    } else if mime.starts_with("audio/") {
        sharing::FILE_AUDIO
    } else if mime == "application/pdf" || mime.starts_with("text/") {
        sharing::FILE_DOCUMENT
    } else {
        sharing::FILE_UNKNOWN
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_device_names_are_renamed() {
        assert_eq!(sanitize_name("NUL.txt"), "_NUL.txt");
        assert_eq!(sanitize_name("com1"), "_com1");
        assert_eq!(sanitize_name("Console.png"), "Console.png");
        assert_eq!(sanitize_name("COMET.jpg"), "COMET.jpg");
    }

    #[test]
    fn names_lose_folders_and_reserved_characters() {
        assert_eq!(sanitize_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_name("..\\..\\boot.ini"), "boot.ini");
        assert_eq!(sanitize_name("a:b*c?.png"), "a_b_c_.png");
        assert_eq!(sanitize_name(".."), "file");
        assert_eq!(sanitize_name("  "), "file");
        assert_eq!(sanitize_name("x\u{0}y.txt"), "x_y.txt");
        let long = format!("{}.png", "é".repeat(150));
        let s = sanitize_name(&long);
        assert!(s.len() <= 200 && s.ends_with(".png"));
    }

    #[test]
    fn kinds_follow_the_mime_type() {
        assert_eq!(mime_type(Path::new("a.PNG")), "image/png");
        assert_eq!(
            file_kind(mime_type(Path::new("a.mp4"))),
            sharing::FILE_VIDEO
        );
        assert_eq!(
            file_kind(mime_type(Path::new("a.bin"))),
            sharing::FILE_UNKNOWN
        );
    }
}
