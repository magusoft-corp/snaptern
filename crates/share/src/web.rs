//! Sharing with any device that has a browser: a small web server on the local network
//! at an unguessable address, shown as a QR code. It either offers files to download
//! ([`serve_files`]) or takes files uploaded from the page ([`receive_files`]). Works with
//! iPhones, iPads, Macs and phones without Quick Share; nothing leaves the network.
//!
//! Defenses: it listens on the Wi-Fi/Ethernet address only, answers only requests for that
//! exact host (no DNS rebinding) carrying the random token, limits connections, header
//! size and header time, and uploads need a header that only the page itself sends (no
//! cross-site forms), one exact `Content-Length` and fit a per-session quota. A session's
//! files never change: share other files and you get a new address.

use crate::Error;
use crate::send::mime_type;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The port the download page uses unless it is taken (next to Quick Share's).
pub const WEB_PORT: u16 = 47_824;

const MAX_CONNECTIONS: usize = 32;
const HEADER_LIMIT: usize = 16 * 1024;
const HEADER_DEADLINE: Duration = Duration::from_secs(10);
const MAX_UPLOAD_FILES: usize = 2_000;
const MAX_UPLOAD_BYTES: u64 = 64 << 30;
/// Header the upload page sends; a form on another website can't add it.
const UPLOAD_HEADER: &str = "x-snaptern-upload";

/// Something a visitor did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebEvent {
    /// Someone opened the page.
    Opened { by: IpAddr },
    /// A file was downloaded completely.
    Downloaded { name: String, by: IpAddr },
    /// A file was uploaded and saved here.
    Received { path: PathBuf, by: IpAddr },
}

type Callback = Arc<dyn Fn(WebEvent) + Send + Sync>;

struct Shared {
    token: String,
    /// `ip:port` the page is reachable at; the only accepted `Host`.
    host: String,
    files: Vec<PathBuf>,
    /// Upload page: where uploaded files go. `None` for the download page.
    save_dir: Option<PathBuf>,
    stop: AtomicBool,
    on_event: Callback,
    active: AtomicUsize,
    next_conn: AtomicU64,
    /// Open connections, cut when the page stops.
    conns: Mutex<HashMap<u64, TcpStream>>,
    /// Uploads accepted so far (files, bytes), reserved before writing.
    quota: Mutex<(usize, u64)>,
}

/// A running page; stops when dropped, cutting downloads and uploads in progress.
pub struct WebShare {
    shared: Arc<Shared>,
    url: String,
    thread: Option<JoinHandle<()>>,
}

/// Starts offering `files` on the local network. `on_event` runs on the server's threads.
pub fn serve_files(
    files: Vec<PathBuf>,
    on_event: impl Fn(WebEvent) + Send + Sync + 'static,
) -> Result<WebShare, Error> {
    start(files, None, Arc::new(on_event))
}

/// Starts an upload page on the local network; files sent from it are saved in `dir`
/// (" (2)" is added to taken names). `on_event` runs on the server's threads.
pub fn receive_files(
    dir: PathBuf,
    on_event: impl Fn(WebEvent) + Send + Sync + 'static,
) -> Result<WebShare, Error> {
    start(Vec::new(), Some(dir), Arc::new(on_event))
}

fn start(
    files: Vec<PathBuf>,
    save_dir: Option<PathBuf>,
    on_event: Callback,
) -> Result<WebShare, Error> {
    let ip = lan_address().ok_or_else(|| {
        Error::Io(std::io::Error::other(
            "this computer isn't connected to a network",
        ))
    })?;
    let listener = crate::receive::listen(ip, WEB_PORT)?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let token = crate::endpoint::base64url_encode(&crate::crypto::random_bytes::<12>());
    let host = format!("{ip}:{port}");
    let shared = Arc::new(Shared {
        token: token.clone(),
        host: host.clone(),
        files,
        save_dir,
        stop: AtomicBool::new(false),
        on_event,
        active: AtomicUsize::new(0),
        next_conn: AtomicU64::new(1),
        conns: Mutex::new(HashMap::new()),
        quota: Mutex::new((0, 0)),
    });
    let thread = std::thread::Builder::new()
        .name("nearby-web".into())
        .spawn({
            let shared = shared.clone();
            move || accept_loop(listener, shared)
        })?;
    Ok(WebShare {
        shared,
        url: format!("http://{host}/{token}/"),
        thread: Some(thread),
    })
}

impl WebShare {
    /// The address to open (and to put in the QR code). It contains the secret token:
    /// show it, don't log it.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// `ip:port` without the token, for logs.
    pub fn host(&self) -> &str {
        &self.shared.host
    }
}

impl Drop for WebShare {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        for stream in lock(&self.shared.conns).values() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// This computer's address on the local network: an IPv4 address of a Wi-Fi or Ethernet
/// interface first, skipping loopback, virtual networks and mobile data.
pub fn lan_address() -> Option<IpAddr> {
    let mut candidates: Vec<(u8, Ipv4Addr)> = if_addrs::get_if_addrs()
        .ok()?
        .into_iter()
        .filter(|i| !i.is_loopback() && !crate::mdns::is_virtual(&i.name))
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) if !v4.ip.is_link_local() => {
                Some((interface_rank(&i.name), v4.ip))
            }
            _ => None,
        })
        .collect();
    candidates.sort_by_key(|(rank, ip)| (*rank, !ip.is_private()));
    candidates.first().map(|(_, ip)| IpAddr::V4(*ip))
}

/// Lower is better: Wi-Fi and Ethernet, then anything else, then mobile data.
fn interface_rank(name: &str) -> u8 {
    const LAN: [&str; 4] = ["wl", "en", "eth", "Wi-Fi"];
    const CELLULAR: [&str; 4] = ["wwan", "ppp", "rmnet", "ccmni"];
    if LAN.iter().any(|p| name.starts_with(p)) {
        0
    } else if CELLULAR.iter().any(|p| name.starts_with(p)) {
        2
    } else {
        1
    }
}

/// Counts a connection while it lives and forgets its socket at the end.
struct ConnGuard<'a> {
    shared: &'a Shared,
    id: u64,
}

impl Drop for ConnGuard<'_> {
    fn drop(&mut self) {
        lock(&self.shared.conns).remove(&self.id);
        self.shared.active.fetch_sub(1, Ordering::Relaxed);
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    while !shared.stop.load(Ordering::Relaxed) {
        let (stream, peer) = match listener.accept() {
            Ok(s) => s,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::WouldBlock {
                    log::debug!("web share: accept failed: {e}");
                }
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        if shared.active.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
            continue; // Dropping the stream closes it.
        }
        let Ok(clone) = stream.try_clone() else {
            continue;
        };
        shared.active.fetch_add(1, Ordering::Relaxed);
        let id = shared.next_conn.fetch_add(1, Ordering::Relaxed);
        lock(&shared.conns).insert(id, clone);
        let worker = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("nearby-web-conn".into())
            .spawn(move || {
                let _guard = ConnGuard {
                    shared: &worker,
                    id,
                };
                if let Err(e) = serve(stream, peer.ip(), &worker) {
                    log::debug!("web share: {peer}: {e}");
                }
            });
        if spawned.is_err() {
            lock(&shared.conns).remove(&id);
            shared.active.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

#[derive(Debug, Default)]
struct Request {
    method: String,
    target: String,
    host: Option<String>,
    range: Option<String>,
    length: Option<u64>,
    /// More than one or an unreadable `Content-Length`.
    bad_length: bool,
    chunked: bool,
    upload_header: bool,
}

fn bad_data(msg: &'static str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, msg)
}

/// Reads the request head within [`HEADER_LIMIT`] bytes and [`HEADER_DEADLINE`]; returns
/// it with the body bytes that arrived along with it.
fn read_head(stream: &mut TcpStream) -> std::io::Result<(Request, Vec<u8>)> {
    let deadline = Instant::now() + HEADER_DEADLINE;
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        let from = buf.len().saturating_sub(3);
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf[from..].windows(4).position(|w| w == b"\r\n\r\n") {
            let end = from + pos;
            let rest = buf.split_off(end + 4);
            return Ok((parse_head(&buf[..end])?, rest));
        }
        if buf.len() > HEADER_LIMIT {
            return Err(bad_data("headers too long"));
        }
    }
}

fn parse_head(head: &[u8]) -> std::io::Result<Request> {
    let head = std::str::from_utf8(head).map_err(|_| bad_data("headers aren't text"))?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let mut request = Request {
        method: first.next().unwrap_or_default().to_string(),
        target: first.next().unwrap_or_default().to_string(),
        ..Default::default()
    };
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let (name, value) = (name.trim().to_ascii_lowercase(), value.trim());
        match name.as_str() {
            "host" => request.host = Some(value.to_ascii_lowercase()),
            "range" => request.range = Some(value.to_string()),
            "content-length" => {
                let valid = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
                match (
                    valid.then(|| value.parse::<u64>().ok()).flatten(),
                    request.length,
                ) {
                    (Some(n), None) => request.length = Some(n),
                    _ => request.bad_length = true,
                }
            }
            "transfer-encoding" => request.chunked = true,
            UPLOAD_HEADER => request.upload_header = value == "1",
            _ => {}
        }
    }
    Ok(request)
}

fn serve(mut stream: TcpStream, by: IpAddr, shared: &Shared) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_write_timeout(Some(Duration::from_secs(60)))?;
    let (request, early_body) = read_head(&mut stream)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let head = request.method == "HEAD";
    let not_found =
        |s: &mut TcpStream| respond(s, "404 Not Found", "text/plain", b"Not found", head);
    // Only this page's own address: a page on another site that points a DNS name at
    // this computer can't read or write here.
    if request.host.as_deref() != Some(shared.host.as_str()) {
        return respond(&mut stream, "400 Bad Request", "text/plain", b"", head);
    }
    let (path, query) = request
        .target
        .split_once('?')
        .unwrap_or((request.target.as_str(), ""));
    let Some(rest) = path
        .strip_prefix('/')
        .and_then(|p| p.strip_prefix(shared.token.as_str()))
    else {
        return not_found(&mut stream);
    };
    if request.method == "POST" && rest == "/up" {
        let Some(dir) = shared.save_dir.as_deref() else {
            return not_found(&mut stream);
        };
        if !request.upload_header {
            return respond(&mut stream, "403 Forbidden", "text/plain", b"", false);
        }
        if request.chunked {
            return respond(&mut stream, "501 Not Implemented", "text/plain", b"", false);
        }
        let (false, Some(length)) = (request.bad_length, request.length) else {
            return respond(&mut stream, "411 Length Required", "text/plain", b"", false);
        };
        if !reserve(shared, length) {
            return respond(
                &mut stream,
                "507 Insufficient Storage",
                "text/plain",
                b"Too much for one session",
                false,
            );
        }
        let name = query
            .split('&')
            .find_map(|kv| kv.strip_prefix("name="))
            .map(percent_decode)
            .map(|n| crate::send::sanitize_name(&n))
            .unwrap_or_else(|| "Upload".into());
        let mut body = std::io::Cursor::new(early_body).chain(&stream);
        return match save_upload(&mut body, length, dir, &name) {
            Ok(path) => {
                (shared.on_event)(WebEvent::Received { path, by });
                respond(&mut stream, "200 OK", "text/plain", b"ok", false)
            }
            Err(e) => {
                release(shared, length);
                log::info!("web share: an upload from {by} failed: {e}");
                respond(
                    &mut stream,
                    "500 Internal Server Error",
                    "text/plain",
                    b"The upload failed",
                    false,
                )
            }
        };
    }
    if request.method != "GET" && !head {
        return respond(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            b"",
            head,
        );
    }
    match rest {
        "" => {
            let to = format!("/{}/", shared.token);
            let header = format!(
                "HTTP/1.1 301 Moved Permanently\r\nLocation: {to}\r\nContent-Length: 0\r\n{COMMON_HEADERS}\r\n"
            );
            stream.write_all(header.as_bytes())
        }
        "/" => {
            (shared.on_event)(WebEvent::Opened { by });
            let page = if shared.save_dir.is_some() {
                upload_page()
            } else {
                page(&shared.files)
            };
            respond(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                page.as_bytes(),
                head,
            )
        }
        _ => {
            // "/f/<index>/<name>"
            let index = rest
                .strip_prefix("/f/")
                .and_then(|r| r.split('/').next())
                .and_then(|i| i.parse::<usize>().ok());
            let Some(file) = index.and_then(|i| shared.files.get(i)) else {
                return not_found(&mut stream);
            };
            // Ranges only for GET and in bytes; anything else gets the whole file.
            let range = request
                .range
                .as_deref()
                .filter(|r| !head && r.starts_with("bytes="));
            if send_file(&mut stream, file, range, head)? {
                (shared.on_event)(WebEvent::Downloaded {
                    name: display_name(file),
                    by,
                });
            }
            Ok(())
        }
    }
}

/// Reserves room for one more upload of `length` bytes in this session's quota.
fn reserve(shared: &Shared, length: u64) -> bool {
    let mut q = lock(&shared.quota);
    let fits = q.0 < MAX_UPLOAD_FILES && q.1.saturating_add(length) <= MAX_UPLOAD_BYTES;
    if fits {
        q.0 += 1;
        q.1 += length;
    }
    fits
}

fn release(shared: &Shared, length: u64) {
    let mut q = lock(&shared.quota);
    q.0 = q.0.saturating_sub(1);
    q.1 = q.1.saturating_sub(length);
}

const COMMON_HEADERS: &str = "Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n";

fn respond(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    head: bool,
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{COMMON_HEADERS}\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    if !head {
        stream.write_all(body)?;
    }
    stream.flush()
}

/// Parses a single `bytes=start-end` range against `len`.
fn parse_range(value: &str, len: u64) -> Option<(u64, u64)> {
    let spec = value.strip_prefix("bytes=")?;
    if spec.contains(',') || len == 0 {
        return None;
    }
    let (start, end) = spec.split_once('-')?;
    let (start, end) = if start.is_empty() {
        let suffix: u64 = end.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        (len.saturating_sub(suffix), len - 1)
    } else {
        let start: u64 = start.parse().ok()?;
        let end = if end.is_empty() {
            len - 1
        } else {
            end.parse::<u64>().ok()?.min(len - 1)
        };
        (start, end)
    };
    (start <= end && start < len).then_some((start, end))
}

/// Streams a file (or the requested byte range); `true` when the whole file went out.
fn send_file(
    stream: &mut TcpStream,
    path: &Path,
    range: Option<&str>,
    head: bool,
) -> std::io::Result<bool> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let name = display_name(path);
    let (status, start, end) = match range.map(|r| parse_range(r, len)) {
        None => ("200 OK", 0, len.saturating_sub(1)),
        Some(Some((s, e))) => ("206 Partial Content", s, e),
        Some(None) => {
            let header = format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nContent-Length: 0\r\n{COMMON_HEADERS}\r\n"
            );
            stream.write_all(header.as_bytes())?;
            return Ok(false);
        }
    };
    let count = if len == 0 { 0 } else { end - start + 1 };
    let mut header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {}\r\nContent-Length: {count}\r\nAccept-Ranges: bytes\r\nContent-Disposition: inline; filename*=UTF-8''{}\r\n{COMMON_HEADERS}",
        mime_type(path),
        percent_encode(&name)
    );
    if status.starts_with("206") {
        header.push_str(&format!("Content-Range: bytes {start}-{end}/{len}\r\n"));
    }
    header.push_str("\r\n");
    stream.write_all(header.as_bytes())?;
    if head {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(start))?;
    let copied = std::io::copy(&mut file.take(count), stream)?;
    stream.flush()?;
    Ok(start == 0 && copied == len)
}

/// Writes `length` body bytes to a hidden staging file in `dir`, then gives it its real
/// name (" (2)" when taken); a broken upload leaves nothing.
fn save_upload(
    body: &mut impl Read,
    length: u64,
    dir: &Path,
    name: &str,
) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let stage = dir.join(format!(
        ".snaptern-upload-{}.part",
        crate::endpoint::base64url_encode(&crate::crypto::random_bytes::<9>())
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&stage)?;
    let copied = std::io::copy(&mut body.take(length), &mut file).and_then(|n| {
        file.flush()?;
        Ok(n)
    });
    drop(file);
    match copied {
        Ok(n) if n == length => publish(&stage, dir, name).inspect_err(|_| {
            let _ = std::fs::remove_file(&stage);
        }),
        result => {
            let _ = std::fs::remove_file(&stage);
            Err(result
                .err()
                .unwrap_or_else(|| std::io::Error::other("the upload stopped early")))
        }
    }
}

/// Renames a finished upload to `name`, or `name (2).ext`… when taken.
fn publish(stage: &Path, dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    let p = Path::new(name);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string());
    let ext = p
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for i in 1..10_000 {
        let candidate = if i == 1 {
            dir.join(name)
        } else {
            dir.join(format!("{stem} ({i}){ext}"))
        };
        if candidate.exists() {
            continue;
        }
        std::fs::rename(stage, &candidate)?;
        return Ok(candidate);
    }
    Err(std::io::Error::other("no free file name"))
}

fn percent_decode(s: &str) -> String {
    fn hex(b: u8) -> Option<u8> {
        (b as char).to_digit(16).map(|d| d as u8)
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let decoded = match bytes[i] {
            b'%' if i + 2 < bytes.len() => hex(bytes[i + 1]).zip(hex(bytes[i + 2])),
            _ => None,
        };
        match (decoded, bytes[i]) {
            (Some((hi, lo)), _) => {
                out.push(hi << 4 | lo);
                i += 3;
            }
            (None, b'+') => {
                out.push(b' ');
                i += 1;
            }
            (None, b) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

const STYLE: &str = r#":root{--bg:#f2f2f7;--card:#fff;--text:#1c1c1e;--sub:#6e6e73;--accent:#007aff}
@media (prefers-color-scheme:dark){:root{--bg:#000;--card:#1c1c1e;--text:#f2f2f7;--sub:#98989d;--accent:#0a84ff}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--text);font:16px/1.4 -apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif}
main{max-width:640px;margin:0 auto;padding:24px 16px 40px}h1{font-size:22px;margin:0 0 4px}p{color:var(--sub);margin:0 0 20px;font-size:14px}
ul{list-style:none;margin:0;padding:0;display:grid;gap:12px}li{background:var(--card);border-radius:14px;overflow:hidden}
img,video{display:block;width:100%;max-height:60vh;object-fit:contain;background:#0000000d}
.row{display:flex;align-items:center;gap:12px;padding:12px 14px}.meta{flex:1;min-width:0}
.name{font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.size{color:var(--sub);font-size:13px}
.save{background:var(--accent);color:#fff;text-decoration:none;font-weight:600;padding:8px 18px;border-radius:999px;border:0;font-size:16px}
.big{display:block;width:100%;padding:14px;text-align:center;margin-bottom:16px}
progress{width:100%;height:6px;accent-color:var(--accent)}.ok{color:#34c759;font-weight:600}.err{color:#ff3b30;font-weight:600}"#;

/// The upload page: pick photos, videos or files; each is sent with its own request so
/// progress shows per file and nothing needs multipart parsing.
fn upload_page() -> String {
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="color-scheme" content="light dark"><title>Send to Snaptern</title><style>{STYLE}</style></head><body><main><h1>Send to this computer</h1><p>Choose photos, videos or files. They're saved on the computer running Snaptern, over this Wi-Fi only.</p>
<label class="save big" for="pick">Choose Files</label><input id="pick" type="file" multiple hidden><ul id="list"></ul></main>
<script>
const pick=document.getElementById('pick'),list=document.getElementById('list');
pick.addEventListener('change',async()=>{{const files=[...pick.files];pick.value='';
const rows=files.map(f=>{{const li=document.createElement('li');li.innerHTML='<div class="row"><div class="meta"><div class="name"></div><progress max="1" value="0"></progress></div><span class="state size">Waiting</span></div>';li.querySelector('.name').textContent=f.name;list.prepend(li);return li}});
for(let i=0;i<files.length;i++)await send(files[i],rows[i]);}});
function send(f,li){{return new Promise(done=>{{const x=new XMLHttpRequest(),bar=li.querySelector('progress'),st=li.querySelector('.state');
x.open('POST','up?name='+encodeURIComponent(f.name));x.setRequestHeader('X-Snaptern-Upload','1');x.upload.onprogress=e=>{{if(e.lengthComputable)bar.value=e.loaded/e.total;st.textContent=Math.round(bar.value*100)+'%'}};
x.onload=()=>{{bar.value=1;st.className=x.status==200?'state ok':'state err';st.textContent=x.status==200?'Sent':'Failed';done()}};
x.onerror=()=>{{st.className='state err';st.textContent='Failed';done()}};x.send(f)}})}}
</script></body></html>"#
    )
}

fn display_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into())
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn format_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} KB", b / 1e3)
    } else {
        format!("{bytes} bytes")
    }
}

/// The download page: each file with a preview (images and videos) and a Save button.
fn page(files: &[PathBuf]) -> String {
    let mut items = String::new();
    for (i, path) in files.iter().enumerate() {
        let name = display_name(path);
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let href = format!("f/{i}/{}", percent_encode(&name));
        let mime = mime_type(path);
        let preview = if mime.starts_with("image/") {
            format!(r#"<a href="{href}"><img src="{href}" alt=""></a>"#)
        } else if mime.starts_with("video/") {
            format!(r#"<video src="{href}" controls playsinline preload="metadata"></video>"#)
        } else {
            String::new()
        };
        items.push_str(&format!(
            r#"<li>{preview}<div class="row"><div class="meta"><div class="name">{}</div><div class="size">{}</div></div><a class="save" href="{href}" download="{}">Save</a></div></li>"#,
            html_escape(&name),
            format_size(size),
            html_escape(&name),
        ));
    }
    let title = match files.len() {
        1 => "1 file from Snaptern".to_string(),
        n => format!("{n} files from Snaptern"),
    };
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="color-scheme" content="light dark"><title>{title}</title><style>{STYLE}</style></head><body><main><h1>{title}</h1><p>Tap Save to download. On iPhone, you can also touch and hold a picture and choose Save to Photos.</p><ul>{items}</ul></main></body></html>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_parsed_like_browsers_send_them() {
        assert_eq!(parse_range("bytes=0-", 10), Some((0, 9)));
        assert_eq!(parse_range("bytes=0-1", 10), Some((0, 1)));
        assert_eq!(parse_range("bytes=5-100", 10), Some((5, 9)));
        assert_eq!(parse_range("bytes=-3", 10), Some((7, 9)));
        assert_eq!(parse_range("bytes=10-", 10), None);
        assert_eq!(parse_range("bytes=0-1,4-5", 10), None);
        assert_eq!(parse_range("items=0-1", 10), None);
    }

    #[test]
    fn upload_names_are_decoded() {
        assert_eq!(percent_decode("IMG%200001.HEIC"), "IMG 0001.HEIC");
        assert_eq!(percent_decode("caf%C3%A9+1.jpg"), "café 1.jpg");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }

    #[test]
    fn mobile_data_and_virtual_networks_come_last() {
        assert!(interface_rank("wlp3s0") < interface_rank("wwan0"));
        assert!(interface_rank("enp2s0") < interface_rank("utun3"));
    }

    #[test]
    fn names_are_escaped_in_the_page() {
        let html = page(&[PathBuf::from("/nope/<b>&.png")]);
        assert!(html.contains("&lt;b&gt;&amp;.png"));
        assert!(html.contains("f/0/%3Cb%3E%26.png"));
    }
}
