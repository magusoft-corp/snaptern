//! Receiving files: a TCP listener, its mDNS announcement and one thread per sender.

use crate::Error;
use crate::conn::{self, Event, Writer};
use crate::endpoint::{self, DeviceInfo};
use crate::mdns::Advertiser;
use crate::proto::{Consent, SharingFrame, offline};
use crate::send::sanitize_name;
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How the receiver runs.
#[derive(Debug, Clone)]
pub struct ReceiverConfig {
    /// Name and class other devices see.
    pub device: DeviceInfo,
    /// Where accepted files are written (created when missing).
    pub save_dir: PathBuf,
    /// Announce this computer over mDNS (tests connect directly and skip it).
    pub advertise: bool,
    /// Address to listen on; all interfaces, IPv6 and IPv4, by default.
    pub bind: IpAddr,
    /// Port to listen on; another one is picked when it is taken. `0` picks any. The
    /// default stays the same across restarts, so a firewall rule for it keeps working.
    pub port: u16,
}

/// The port a receiver listens on unless it is taken.
pub const DEFAULT_PORT: u16 = 47_823;

impl ReceiverConfig {
    pub fn new(device: DeviceInfo, save_dir: PathBuf) -> Self {
        Self {
            device,
            save_dir,
            advertise: true,
            bind: IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            port: DEFAULT_PORT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingFile {
    pub name: String,
    pub size: u64,
    pub mime: String,
}

/// Someone wants to send files; answer with [`Receiver::respond`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingRequest {
    pub id: u64,
    pub from: DeviceInfo,
    /// Shown on both devices so the user can check they talk to the right one.
    pub pin: String,
    pub files: Vec<IncomingFile>,
}

impl IncomingRequest {
    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// Events of the receiver, delivered on its threads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiveEvent {
    Request(IncomingRequest),
    Progress {
        id: u64,
        received: u64,
        total: u64,
    },
    /// Every file arrived; these are their paths.
    Received {
        id: u64,
        paths: Vec<PathBuf>,
    },
    /// The transfer stopped (sender cancelled, network failure); partial files are gone.
    Failed {
        id: u64,
        error: String,
    },
}

type Callback = Arc<dyn Fn(ReceiveEvent) + Send + Sync>;

struct Shared {
    save_dir: Mutex<PathBuf>,
    on_event: Callback,
    stop: AtomicBool,
    sessions: Mutex<HashMap<u64, Arc<Session>>>,
}

/// A transfer waiting for an answer or in progress.
struct Session {
    writer: Writer,
    cancel: Arc<AtomicBool>,
    state: Mutex<Inbound>,
}

#[derive(Default)]
struct Inbound {
    /// The user's answer; `None` while the request is shown.
    accepted: Option<bool>,
    /// Payload ID → destination, in the sender's order.
    files: Vec<Sink>,
}

struct Sink {
    payload_id: i64,
    name: String,
    size: u64,
    path: Option<PathBuf>,
    file: Option<File>,
    written: u64,
    done: bool,
}

/// A listening receiver; stops listening and withdraws the announcement when dropped or
/// [retired](Receiver::retire). Transfers already running finish.
pub struct Receiver {
    shared: Arc<Shared>,
    port: u16,
    endpoint_id: [u8; 4],
    advertiser: Mutex<Option<Advertiser>>,
    listener: Mutex<Option<JoinHandle<()>>>,
}

impl Receiver {
    /// Starts listening (and announcing, if configured). `on_event` runs on the receiver's
    /// threads.
    pub fn start(
        config: ReceiverConfig,
        on_event: impl Fn(ReceiveEvent) + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        let listener = listen(config.bind, config.port)?;
        let local = listener.local_addr()?;
        let port = local.port();
        // Polled, so stopping never depends on waking a blocked accept().
        listener.set_nonblocking(true)?;
        let shared = Arc::new(Shared {
            save_dir: Mutex::new(config.save_dir),
            on_event: Arc::new(on_event),
            stop: AtomicBool::new(false),
            sessions: Mutex::new(HashMap::new()),
        });
        let endpoint_id = endpoint::session_endpoint_id();
        let advertiser = if config.advertise {
            // An IPv4-only listener must not be announced on IPv6 addresses.
            let ipv6 = local.is_ipv6();
            Some(Advertiser::start(endpoint_id, &config.device, port, ipv6)?)
        } else {
            None
        };
        let thread = std::thread::Builder::new()
            .name("nearby-listen".into())
            .spawn({
                let shared = shared.clone();
                move || accept_loop(listener, shared)
            })?;
        Ok(Self {
            shared,
            port,
            endpoint_id,
            advertiser: Mutex::new(advertiser),
            listener: Mutex::new(Some(thread)),
        })
    }

    /// Withdraws the announcement and stops taking new senders; requests already reported
    /// can still be answered and their transfers finish. Senders that had connected but
    /// not yet asked are declined.
    pub fn retire(&self) {
        let mut listener = lock(&self.listener);
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = listener.take() {
            let _ = thread.join();
        }
        lock(&self.advertiser).take();
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The four-character ID this receiver announces.
    pub fn endpoint_id(&self) -> String {
        String::from_utf8_lossy(&self.endpoint_id).into_owned()
    }

    /// Changes where later transfers are saved.
    pub fn set_save_dir(&self, dir: PathBuf) {
        *lock(&self.shared.save_dir) = dir;
    }

    /// Accepts or declines a request. Accepting creates the files right away (with
    /// " (2)" suffixes when names are taken) and lets the sender start.
    pub fn respond(&self, id: u64, accept: bool) {
        let Some(session) = lock(&self.shared.sessions).get(&id).cloned() else {
            return;
        };
        let dir = lock(&self.shared.save_dir).clone();
        let mut state = lock(&session.state);
        if state.accepted.is_some() {
            return;
        }
        if accept && let Err(e) = create_files(&dir, &mut state.files) {
            log::warn!("can't save received files in {}: {e}", dir.display());
            remove_partial(&mut state.files);
            state.accepted = Some(false);
            drop(state);
            let _ = session
                .writer
                .send_sharing(&SharingFrame::Response(Consent::NotEnoughSpace));
            session.writer.disconnect();
            (self.shared.on_event)(ReceiveEvent::Failed {
                id,
                error: format!("Couldn't save to {}: {e}", dir.display()),
            });
            return;
        }
        state.accepted = Some(accept);
        drop(state);
        let consent = if accept {
            Consent::Accept
        } else {
            Consent::Reject
        };
        if let Err(e) = session
            .writer
            .send_sharing(&SharingFrame::Response(consent))
        {
            log::debug!("sending the answer failed: {e}");
        }
        if !accept {
            session.writer.disconnect();
        }
    }

    /// Stops a running or pending transfer from this side.
    pub fn cancel(&self, id: u64) {
        if let Some(session) = lock(&self.shared.sessions).get(&id) {
            session.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.retire();
    }
}

/// Listens on `ip`:`port`, or on any free port when that one is taken. The IPv6 wildcard
/// also takes IPv4 connections, since mDNS announces this computer's IPv6 addresses too;
/// where IPv6 is unavailable it falls back to the IPv4 wildcard.
pub(crate) fn listen(ip: IpAddr, port: u16) -> std::io::Result<TcpListener> {
    let ports = if port == 0 { vec![0] } else { vec![port, 0] };
    let mut last = None;
    for port in ports {
        let attempt = if ip == IpAddr::V6(Ipv6Addr::UNSPECIFIED) {
            dual_stack(port).or_else(|e| {
                // A port taken on IPv6 must not be shared with another program on IPv4:
                // IPv6 senders would reach that program.
                if e.kind() == std::io::ErrorKind::AddrInUse {
                    return Err(e);
                }
                log::debug!("nearby: no IPv6 listener ({e}), using IPv4 only");
                TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
            })
        } else {
            TcpListener::bind((ip, port))
        };
        match attempt {
            Ok(l) => return Ok(l),
            Err(e) => {
                if port != 0 {
                    log::info!("nearby: port {port} is taken ({e}), picking another");
                }
                last = Some(e);
            }
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no port")))
}

fn dual_stack(port: u16) -> std::io::Result<TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_only_v6(false)?;
    #[cfg(not(windows))]
    socket.set_reuse_address(true)?;
    // Windows lets a second program bind the same port unless it is claimed exclusively.
    #[cfg(windows)]
    exclusive(&socket)?;
    socket.bind(&SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), port).into())?;
    socket.listen(16)?;
    Ok(socket.into())
}

#[cfg(windows)]
fn exclusive(socket: &socket2::Socket) -> std::io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{SO_EXCLUSIVEADDRUSE, SOL_SOCKET, setsockopt};
    let on: i32 = 1;
    // SAFETY: a valid socket handle and a pointer to an `i32` of the given length.
    let r = unsafe {
        setsockopt(
            socket.as_raw_socket() as usize,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            (&on as *const i32).cast(),
            std::mem::size_of::<i32>() as i32,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Request IDs, unique in the process so requests of a receiver that was turned off and
/// one started after it never share an ID.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    while !shared.stop.load(Ordering::Relaxed) {
        let stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::WouldBlock {
                    log::debug!("accept failed: {e}");
                }
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        // Accepted sockets inherit non-blocking mode on Windows and macOS.
        if let Err(e) = stream.set_nonblocking(false) {
            log::debug!("can't make the connection blocking: {e}");
            continue;
        }
        let shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("nearby-receive".into())
            .spawn(move || {
                let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
                let peer = stream.peer_addr().ok();
                log::info!("nearby: connection {id} from {peer:?}");
                if let Err(e) = handle(stream, id, &shared) {
                    log::info!("nearby transfer from {peer:?} ended: {e}");
                }
                lock(&shared.sessions).remove(&id);
            });
        if let Err(e) = spawned {
            log::warn!("could not start a receive thread: {e}");
        }
    }
}

fn handle(stream: TcpStream, id: u64, shared: &Arc<Shared>) -> Result<(), Error> {
    let cancel = Arc::new(AtomicBool::new(false));
    let mut c = conn::accept_as_server(stream, cancel.clone())?;
    // Galaxy phones sometimes send their own consent frame before the introduction.
    let introduction = conn::exchange_paired_keys(&mut c).and_then(|()| {
        c.reader
            .next_sharing_where(|f| matches!(f, SharingFrame::Introduction { .. }))
    });
    let SharingFrame::Introduction { files, texts } = (match introduction {
        Ok(f) => f,
        Err(e) => {
            // Say goodbye properly so the phone ends its side instead of waiting.
            c.writer.disconnect();
            return Err(e);
        }
    }) else {
        unreachable!("only introductions are accepted")
    };
    if files.is_empty() || !texts.is_empty() {
        // Text, links and Wi-Fi credentials have no place in a screenshot folder.
        c.writer
            .send_sharing(&SharingFrame::Response(Consent::UnsupportedType))?;
        c.writer.disconnect();
        return Ok(());
    }
    if shared.stop.load(Ordering::Relaxed) {
        // Turned off while this sender was connecting.
        c.writer
            .send_sharing(&SharingFrame::Response(Consent::Reject))?;
        c.writer.disconnect();
        return Err(Error::Declined);
    }
    let session = Arc::new(Session {
        writer: c.writer.clone(),
        cancel,
        state: Mutex::new(Inbound {
            accepted: None,
            files: files
                .iter()
                .map(|f| Sink {
                    payload_id: f.payload_id,
                    name: sanitize_name(&f.name),
                    size: f.size.max(0) as u64,
                    path: None,
                    file: None,
                    written: 0,
                    done: false,
                })
                .collect(),
        }),
    });
    lock(&shared.sessions).insert(id, session.clone());
    let request = IncomingRequest {
        id,
        from: c.peer.clone(),
        pin: c.pin.clone(),
        files: files
            .iter()
            .map(|f| IncomingFile {
                name: sanitize_name(&f.name),
                size: f.size.max(0) as u64,
                mime: f.mime_type.clone(),
            })
            .collect(),
    };
    let total = request.total_size();
    (shared.on_event)(ReceiveEvent::Request(request));

    let result = receive_files(&mut c.reader, &session, id, total, shared);
    let mut state = lock(&session.state);
    match result {
        Ok(paths) => {
            drop(state);
            c.writer.disconnect();
            c.reader.drain(Duration::from_secs(2));
            (shared.on_event)(ReceiveEvent::Received { id, paths });
            Ok(())
        }
        Err(e) => {
            let declined = state.accepted == Some(false);
            remove_partial(&mut state.files);
            drop(state);
            if matches!(e, Error::Cancelled) {
                let _ = c.writer.send_sharing(&SharingFrame::Cancel);
            }
            c.writer.disconnect();
            if !declined {
                let error = match &e {
                    Error::Closed => "The other device stopped sending.".to_string(),
                    Error::Cancelled => "Cancelled.".to_string(),
                    e => format!("The transfer failed: {e}"),
                };
                (shared.on_event)(ReceiveEvent::Failed { id, error });
            }
            Err(e)
        }
    }
}

/// Reads file chunks until every file is complete.
fn receive_files(
    reader: &mut conn::Reader,
    session: &Session,
    id: u64,
    total: u64,
    shared: &Shared,
) -> Result<Vec<PathBuf>, Error> {
    let mut received = 0u64;
    let mut last_report = Instant::now();
    loop {
        match reader.next_event()? {
            Event::FileChunk(p) => {
                if p.control {
                    return Err(Error::Closed);
                }
                let mut state = lock(&session.state);
                if state.accepted != Some(true) {
                    return Err(Error::Protocol(
                        "file data before the transfer was accepted",
                    ));
                }
                let sink = state
                    .files
                    .iter_mut()
                    .find(|s| s.payload_id == p.id)
                    .ok_or(Error::Protocol("unknown file payload"))?;
                if sink.done || p.offset < 0 || p.offset as u64 != sink.written {
                    return Err(Error::Protocol("file chunk out of order"));
                }
                if sink.written + p.body.len() as u64 > sink.size {
                    return Err(Error::Protocol("file is larger than announced"));
                }
                if let Some(f) = sink.file.as_mut() {
                    f.write_all(&p.body)?;
                }
                sink.written += p.body.len() as u64;
                received += p.body.len() as u64;
                if p.flags & offline::FLAG_LAST_CHUNK != 0 {
                    if sink.written != sink.size {
                        return Err(Error::Protocol("file is smaller than announced"));
                    }
                    if let Some(f) = sink.file.take() {
                        f.sync_all()?;
                    }
                    sink.done = true;
                }
                if state.files.iter().all(|s| s.done) {
                    (shared.on_event)(ReceiveEvent::Progress {
                        id,
                        received,
                        total,
                    });
                    return Ok(state.files.iter().filter_map(|s| s.path.clone()).collect());
                }
                drop(state);
                if last_report.elapsed() >= Duration::from_millis(100) {
                    last_report = Instant::now();
                    (shared.on_event)(ReceiveEvent::Progress {
                        id,
                        received,
                        total,
                    });
                }
            }
            Event::Sharing(SharingFrame::Cancel) => return Err(Error::Closed),
            Event::Sharing(other) => log::debug!("ignoring sharing frame {other:?}"),
            Event::Disconnection => return Err(Error::Closed),
        }
    }
}

fn create_files(dir: &Path, files: &mut [Sink]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for sink in files {
        let (file, path) = create_unique(dir, &sink.name)?;
        sink.file = Some(file);
        sink.path = Some(path);
    }
    Ok(())
}

/// Creates `dir/name`, or `name (2).ext`, `name (3).ext`… when taken.
pub(crate) fn create_unique(dir: &Path, name: &str) -> std::io::Result<(File, PathBuf)> {
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for i in 1..10_000 {
        let candidate = if i == 1 {
            dir.join(name)
        } else {
            dir.join(format!("{stem} ({i}){ext}"))
        };
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => return Ok((f, candidate)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("too many files with this name"))
}

fn remove_partial(files: &mut [Sink]) {
    for sink in files {
        sink.file = None;
        if !sink.done
            && let Some(path) = sink.path.take()
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conn::connect_as_client;
    use crate::endpoint::DeviceKind;
    use crate::proto::{FileMetadata, OfflineFrame, PayloadTransfer};

    fn device(name: &str, kind: DeviceKind) -> DeviceInfo {
        DeviceInfo {
            name: name.into(),
            kind,
        }
    }

    /// Galaxy order seen in a 500 MB transfer: introduction, its own consent, a progress
    /// update, then the file with a bandwidth-upgrade retry and keep-alives in between.
    #[test]
    fn ignores_upgrade_retries_and_keep_alives_between_file_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut config = ReceiverConfig::new(device("Desk", DeviceKind::Laptop), dir.path().into());
        config.advertise = false;
        config.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
        config.port = 0;
        let receiver = Receiver::start(config, move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, receiver.port())).unwrap();
        let mut phone = connect_as_client(
            stream,
            &device("Galaxy", DeviceKind::Phone),
            device("Desk", DeviceKind::Laptop),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        conn::exchange_paired_keys(&mut phone).unwrap();
        let w = phone.writer.clone();
        let body: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        let (payload_id, size) = (77, body.len() as i64);
        w.send_sharing(&SharingFrame::Introduction {
            files: vec![FileMetadata {
                name: "clip.mp4".into(),
                kind: 2,
                payload_id,
                size,
                mime_type: "video/mp4".into(),
                id: 9,
            }],
            texts: Vec::new(),
        })
        .unwrap();
        w.send_sharing(&SharingFrame::Response(Consent::Accept))
            .unwrap();
        let wait = Duration::from_secs(10);
        let request = loop {
            if let ReceiveEvent::Request(r) = rx.recv_timeout(wait).unwrap() {
                break r;
            }
        };
        receiver.respond(request.id, true);
        phone
            .reader
            .next_sharing_where(|f| matches!(f, SharingFrame::Response(_)))
            .unwrap();
        w.send_sharing(&SharingFrame::Other(7)).unwrap();
        let half = body.len() / 2;
        let chunk = |offset: usize, data: &[u8], flags| {
            OfflineFrame::PayloadTransfer(PayloadTransfer {
                id: payload_id,
                payload_type: offline::PAYLOAD_FILE,
                total_size: size,
                offset: offset as i64,
                flags,
                body: data.to_vec(),
                control: false,
            })
        };
        w.send(&chunk(0, &body[..half], 0)).unwrap();
        w.send(&OfflineFrame::Other(12)).unwrap();
        w.send(&OfflineFrame::KeepAlive { ack: false }).unwrap();
        w.send(&chunk(half, &body[half..], 0)).unwrap();
        w.send(&chunk(body.len(), &[], offline::FLAG_LAST_CHUNK))
            .unwrap();
        let paths = loop {
            match rx.recv_timeout(wait).unwrap() {
                ReceiveEvent::Received { paths, .. } => break paths,
                ReceiveEvent::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        };
        assert_eq!(std::fs::read(&paths[0]).unwrap(), body);
    }

    /// A Galaxy that stops waiting for its user sends its answer and hangs up before the
    /// empty closing chunk; the sender must still read the answer.
    #[test]
    fn sender_reads_an_answer_cut_short_by_a_hang_up() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("shot.png");
        std::fs::write(&file, b"png").unwrap();
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let phone = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut c = conn::accept_as_server(stream, Arc::new(AtomicBool::new(false))).unwrap();
            conn::exchange_paired_keys(&mut c).unwrap();
            c.reader
                .next_sharing_where(|f| matches!(f, SharingFrame::Introduction { .. }))
                .unwrap();
            let answer = SharingFrame::Response(Consent::TimedOut).encode();
            c.writer
                .send(&OfflineFrame::PayloadTransfer(PayloadTransfer {
                    id: 5,
                    payload_type: offline::PAYLOAD_BYTES,
                    total_size: answer.len() as i64,
                    offset: 0,
                    flags: 0,
                    body: answer,
                    control: false,
                }))
                .unwrap();
            c.writer.disconnect();
            c.reader.drain(Duration::from_secs(2));
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let _t = crate::send_files(
            vec![addr],
            device("Desk", DeviceKind::Laptop),
            device("Galaxy", DeviceKind::Phone),
            vec![file],
            move |e| {
                let _ = tx.send(e);
            },
        );
        let end = loop {
            match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                crate::SendEvent::Failed(why) => break why,
                crate::SendEvent::Sent | crate::SendEvent::Declined(_) => panic!("wrong end"),
                _ => {}
            }
        };
        assert!(end.contains("stopped waiting"), "{end}");
        phone.join().unwrap();
    }

    /// A Galaxy S24 (Android 17) sometimes sends its own consent frame and a progress
    /// update before the introduction; the transfer must still go through.
    #[test]
    fn accepts_frames_interleaved_before_the_introduction() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut config = ReceiverConfig::new(device("Desk", DeviceKind::Laptop), dir.path().into());
        config.advertise = false;
        config.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
        config.port = 0;
        let receiver = Receiver::start(config, move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, receiver.port())).unwrap();
        let mut phone = connect_as_client(
            stream,
            &device("Galaxy", DeviceKind::Phone),
            device("Desk", DeviceKind::Laptop),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let w = phone.writer.clone();
        w.send_sharing(&SharingFrame::PairedKeyResult).unwrap();
        w.send_sharing(&SharingFrame::PairedKeyEncryption {
            secret_id_hash: vec![1; 6],
            signed_data: vec![2; 72],
        })
        .unwrap();
        phone
            .reader
            .next_sharing_where(|f| matches!(f, SharingFrame::PairedKeyResult))
            .unwrap();
        w.send_sharing(&SharingFrame::Response(Consent::Accept))
            .unwrap();
        w.send_sharing(&SharingFrame::Other(7)).unwrap();
        let body = b"hello from a galaxy".to_vec();
        let (payload_id, size) = (42, body.len() as i64);
        w.send_sharing(&SharingFrame::Introduction {
            files: vec![FileMetadata {
                name: "note.txt".into(),
                kind: 0,
                payload_id,
                size,
                mime_type: "text/plain".into(),
                id: 7,
            }],
            texts: Vec::new(),
        })
        .unwrap();
        let wait = Duration::from_secs(10);
        let request = loop {
            if let ReceiveEvent::Request(r) = rx.recv_timeout(wait).unwrap() {
                break r;
            }
        };
        receiver.respond(request.id, true);
        let answer = phone
            .reader
            .next_sharing_where(|f| matches!(f, SharingFrame::Response(_)))
            .unwrap();
        assert_eq!(answer, SharingFrame::Response(Consent::Accept));
        for (offset, flags, chunk) in [
            (0, 0, body.clone()),
            (size, offline::FLAG_LAST_CHUNK, vec![]),
        ] {
            w.send(&OfflineFrame::PayloadTransfer(PayloadTransfer {
                id: payload_id,
                payload_type: offline::PAYLOAD_FILE,
                total_size: size,
                offset,
                flags,
                body: chunk,
                control: false,
            }))
            .unwrap();
        }
        let paths = loop {
            match rx.recv_timeout(wait).unwrap() {
                ReceiveEvent::Received { paths, .. } => break paths,
                ReceiveEvent::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        };
        assert_eq!(std::fs::read(&paths[0]).unwrap(), body);
    }

    #[test]
    fn taken_names_get_a_number() {
        let dir = tempfile::tempdir().unwrap();
        let (_, a) = create_unique(dir.path(), "shot.png").unwrap();
        let (_, b) = create_unique(dir.path(), "shot.png").unwrap();
        let (_, c) = create_unique(dir.path(), "README").unwrap();
        let (_, d) = create_unique(dir.path(), "README").unwrap();
        assert_eq!(a.file_name().unwrap(), "shot.png");
        assert_eq!(b.file_name().unwrap(), "shot (2).png");
        assert_eq!(c.file_name().unwrap(), "README");
        assert_eq!(d.file_name().unwrap(), "README (2)");
    }
}
