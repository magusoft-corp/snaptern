//! One Quick Share TCP connection: framing, the UKEY2 handshake, the encrypted channel and
//! the payload layer. Blocking sockets on plain threads, no async runtime.
//!
//! After the handshake a connection splits into a [`Reader`] (owned by one thread) and a
//! shared [`Writer`] (behind a mutex, so the UI thread can answer a request and the reader
//! can answer keep-alives while another thread streams file chunks).

use crate::Error;
use crate::crypto::{self, KeyPair, RecvKeys, SendKeys};
use crate::endpoint::{self, DeviceInfo, DeviceKind};
use crate::proto::{
    self, OfflineFrame, PayloadTransfer, SharingFrame, Ukey2ClientInit, Ukey2Message,
    Ukey2ServerInit, offline, ukey,
};
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Largest frame accepted from the network (NearDrop uses the same bound).
pub const MAX_FRAME: usize = 5 * 1024 * 1024;
/// Android drops connections that stay silent; it sends a keep-alive every 5 s itself
/// (Galaxy S24, Android 17) and counts any frame it reads as a sign of life.
const KEEP_ALIVE_EVERY: Duration = Duration::from_secs(10);
/// How often a blocked read wakes up to send keep-alives and notice cancellation.
const POLL: Duration = Duration::from_millis(500);
/// Give up when the other side says nothing at all for this long.
const SILENCE_LIMIT: Duration = Duration::from_secs(60);

/// Log target of the frame-by-frame trace (`RUST_LOG=snaptern_share::wire=trace`).
pub const WIRE: &str = "snaptern_share::wire";

/// One line about a frame for the wire trace; file contents are left out.
fn summary(frame: &OfflineFrame) -> String {
    match frame {
        OfflineFrame::PayloadTransfer(p) => format!(
            "payload id={} type={} offset={} len={} total={} flags={}{}",
            p.id,
            p.payload_type,
            p.offset,
            p.body.len(),
            p.total_size,
            p.flags,
            if p.control { " control" } else { "" }
        ),
        other => format!("{other:?}"),
    }
}

/// Shared sending half of a connection.
#[derive(Clone)]
pub struct Writer(Arc<Mutex<WriterState>>);

struct WriterState {
    stream: TcpStream,
    keys: Option<SendKeys>,
    last_write: Instant,
}

impl Writer {
    fn new(stream: TcpStream) -> Self {
        Self(Arc::new(Mutex::new(WriterState {
            stream,
            keys: None,
            last_write: Instant::now(),
        })))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, WriterState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn write_raw(&self, frame: &[u8]) -> Result<(), Error> {
        log::trace!(target: WIRE, "send ukey2 {} bytes", frame.len());
        let mut w = self.lock();
        write_frame(&mut w.stream, frame)?;
        w.last_write = Instant::now();
        Ok(())
    }

    /// Sends an offline frame, encrypted once the handshake is done.
    pub fn send(&self, frame: &OfflineFrame) -> Result<(), Error> {
        let bytes = frame.encode();
        let mut w = self.lock();
        log::trace!(target: WIRE, "send {}{}", summary(frame), if w.keys.is_some() { "" } else { " (plain)" });
        let wire = match w.keys.as_mut() {
            Some(keys) => keys.seal(&bytes),
            None => bytes,
        };
        write_frame(&mut w.stream, &wire)?;
        w.last_write = Instant::now();
        Ok(())
    }

    /// Sends a sharing frame as a BYTES payload: the whole message, then an empty chunk
    /// flagged as the last one (what Android does).
    pub fn send_sharing(&self, frame: &SharingFrame) -> Result<(), Error> {
        log::debug!(target: WIRE, "send sharing {frame:?}");
        let body = frame.encode();
        let id = crypto::random_i64();
        let total = body.len() as i64;
        self.send(&OfflineFrame::PayloadTransfer(PayloadTransfer {
            id,
            payload_type: offline::PAYLOAD_BYTES,
            total_size: total,
            offset: 0,
            flags: 0,
            body,
            control: false,
        }))?;
        self.send(&OfflineFrame::PayloadTransfer(PayloadTransfer {
            id,
            payload_type: offline::PAYLOAD_BYTES,
            total_size: total,
            offset: total,
            flags: offline::FLAG_LAST_CHUNK,
            body: Vec::new(),
            control: false,
        }))
    }

    /// Sends a keep-alive when nothing was written for a while.
    pub fn keep_alive_if_due(&self) -> Result<(), Error> {
        let due = self.lock().last_write.elapsed() >= KEEP_ALIVE_EVERY;
        if due {
            self.send(&OfflineFrame::KeepAlive { ack: false })?;
        }
        Ok(())
    }

    /// Ends the conversation: a disconnection frame, then no more writes.
    pub fn disconnect(&self) {
        let _ = self.send(&OfflineFrame::Disconnection);
        let _ = self.lock().stream.shutdown(std::net::Shutdown::Write);
    }

    /// Closes the socket in both directions (wakes up a blocked reader).
    pub fn abort(&self) {
        let _ = self.lock().stream.shutdown(std::net::Shutdown::Both);
    }
}

fn write_frame(stream: &mut TcpStream, frame: &[u8]) -> Result<(), Error> {
    let len = u32::try_from(frame.len()).map_err(|_| Error::Protocol("frame too large"))?;
    let mut buf = Vec::with_capacity(frame.len() + 4);
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(frame);
    stream.write_all(&buf)?;
    Ok(())
}

/// What the reading side of an established connection delivers.
#[derive(Debug)]
pub enum Event {
    /// A complete sharing-layer frame (carried in a BYTES payload).
    Sharing(SharingFrame),
    /// A chunk of a FILE payload.
    FileChunk(PayloadTransfer),
    Disconnection,
}

/// Receiving half of a connection.
pub struct Reader {
    stream: TcpStream,
    keys: Option<RecvKeys>,
    writer: Writer,
    cancel: Arc<AtomicBool>,
    bytes_payloads: HashMap<i64, Vec<u8>>,
    /// BYTES payloads delivered once complete, whose closing empty chunk may still come.
    finished_bytes: Vec<i64>,
    last_read: Instant,
    /// Give up waiting at this moment even while the other side sends keep-alives.
    deadline: Option<Instant>,
}

impl Reader {
    fn new(stream: TcpStream, writer: Writer, cancel: Arc<AtomicBool>) -> Result<Self, Error> {
        stream.set_read_timeout(Some(POLL))?;
        Ok(Self {
            stream,
            keys: None,
            writer,
            cancel,
            bytes_payloads: HashMap::new(),
            finished_bytes: Vec::new(),
            last_read: Instant::now(),
            deadline: None,
        })
    }

    /// Reads exactly `buf.len()` bytes, sending keep-alives while the line is quiet.
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), Error> {
        let mut pos = 0;
        while pos < buf.len() {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            match self.stream.read(&mut buf[pos..]) {
                Ok(0) => return Err(Error::Closed),
                Ok(n) => {
                    pos += n;
                    self.last_read = Instant::now();
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if self.deadline.is_some_and(|d| Instant::now() >= d) {
                        return Err(Error::TimedOut);
                    }
                    if self.last_read.elapsed() > SILENCE_LIMIT {
                        return Err(Error::Protocol("the other device stopped responding"));
                    }
                    if self.keys.is_some() {
                        self.writer.keep_alive_if_due()?;
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if self.cancel.load(Ordering::Relaxed) => {
                    log::debug!("read after cancel: {e}");
                    return Err(Error::Cancelled);
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    /// One length-prefixed frame as it came off the wire.
    pub fn read_raw(&mut self) -> Result<Vec<u8>, Error> {
        let mut len = [0u8; 4];
        self.fill(&mut len)?;
        let len = u32::from_be_bytes(len) as usize;
        if len > MAX_FRAME {
            return Err(Error::Protocol("frame too large"));
        }
        let mut frame = vec![0u8; len];
        self.fill(&mut frame)?;
        if self.keys.is_none() {
            log::trace!(target: WIRE, "recv {len} bytes before encryption");
        }
        Ok(frame)
    }

    /// One offline frame, decrypted once the handshake is done.
    pub fn read_offline(&mut self) -> Result<OfflineFrame, Error> {
        let raw = self.read_raw()?;
        let plain = match self.keys.as_mut() {
            Some(keys) => keys.open(&raw)?,
            None => raw,
        };
        let frame = OfflineFrame::decode(&plain)?;
        log::trace!(target: WIRE, "recv {}", summary(&frame));
        Ok(frame)
    }

    /// The next event of an established connection; answers keep-alives on the way.
    pub fn next_event(&mut self) -> Result<Event, Error> {
        loop {
            match self.read_offline()? {
                OfflineFrame::PayloadTransfer(p) if p.payload_type == offline::PAYLOAD_BYTES => {
                    if let Some(frame) = self.add_bytes_chunk(p)? {
                        let frame = SharingFrame::decode(&frame)?;
                        log::debug!(target: WIRE, "recv sharing {frame:?}");
                        return Ok(Event::Sharing(frame));
                    }
                }
                OfflineFrame::PayloadTransfer(p) => return Ok(Event::FileChunk(p)),
                OfflineFrame::KeepAlive { ack: false } => {
                    self.writer.send(&OfflineFrame::KeepAlive { ack: true })?;
                }
                OfflineFrame::KeepAlive { ack: true } => {}
                OfflineFrame::Disconnection => return Ok(Event::Disconnection),
                other => log::debug!("ignoring offline frame {other:?}"),
            }
        }
    }

    /// Collects a BYTES payload. It is complete when it reaches its announced size: phones
    /// may hang up right after the data, before the empty closing chunk (a Galaxy did so
    /// with its last answer), so the closing chunk is not waited for and is dropped later.
    fn add_bytes_chunk(&mut self, p: PayloadTransfer) -> Result<Option<Vec<u8>>, Error> {
        if p.total_size < 0 || p.total_size as usize > MAX_FRAME {
            return Err(Error::Protocol("payload too large"));
        }
        if self.finished_bytes.contains(&p.id) {
            if p.flags & offline::FLAG_LAST_CHUNK != 0 {
                self.finished_bytes.retain(|id| *id != p.id);
            }
            return Ok(None);
        }
        let buf = self.bytes_payloads.entry(p.id).or_default();
        if p.offset != buf.len() as i64 || buf.len() + p.body.len() > p.total_size as usize {
            return Err(Error::Protocol("payload chunk out of order"));
        }
        buf.extend_from_slice(&p.body);
        let last = p.flags & offline::FLAG_LAST_CHUNK != 0;
        if last || buf.len() == p.total_size as usize {
            if !last {
                self.finished_bytes.push(p.id);
            }
            return Ok(self.bytes_payloads.remove(&p.id));
        }
        Ok(None)
    }

    /// Fails [`Error::TimedOut`] when nothing but keep-alives arrived by `deadline`.
    pub fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }

    /// The next sharing frame, failing on anything else.
    pub fn next_sharing(&mut self) -> Result<SharingFrame, Error> {
        match self.next_event()? {
            Event::Sharing(f) => Ok(f),
            Event::FileChunk(_) => Err(Error::Protocol("file data before the transfer started")),
            Event::Disconnection => Err(Error::Closed),
        }
    }

    /// The next sharing frame `wanted` accepts. Frames phones interleave on their own
    /// (progress updates, a consent echo before the introduction, paired-key repeats) are
    /// skipped instead of failing the transfer; a cancel ends it.
    pub fn next_sharing_where(
        &mut self,
        wanted: impl Fn(&SharingFrame) -> bool,
    ) -> Result<SharingFrame, Error> {
        loop {
            match self.next_sharing()? {
                SharingFrame::Cancel => return Err(Error::Cancelled),
                f if wanted(&f) => return Ok(f),
                other => log::debug!("skipping sharing frame {other:?}"),
            }
        }
    }

    /// Waits up to `limit` for the other side to close the connection (so a final write is
    /// not lost to a reset).
    pub fn drain(&mut self, limit: Duration) {
        let until = Instant::now() + limit;
        let mut buf = [0u8; 4096];
        while Instant::now() < until {
            match self.stream.read(&mut buf) {
                Ok(0) => return,
                Ok(_) => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => return,
            }
        }
    }
}

/// An established, encrypted connection.
pub struct Connection {
    pub reader: Reader,
    pub writer: Writer,
    pub pin: String,
    /// The other device (known to the server side from its connection request).
    pub peer: DeviceInfo,
}

fn split(stream: TcpStream, cancel: Arc<AtomicBool>) -> Result<(Reader, Writer), Error> {
    stream.set_nodelay(true)?;
    let writer = Writer::new(stream.try_clone()?);
    let reader = Reader::new(stream, writer.clone(), cancel)?;
    Ok((reader, writer))
}

fn ukey_alert(writer: &Writer, kind: i64) {
    let msg = Ukey2Message {
        message_type: ukey::ALERT,
        message_data: proto::encode_alert(kind),
    };
    let _ = writer.write_raw(&msg.encode());
}

fn set_keys(reader: &mut Reader, writer: &Writer, keys: crypto::SessionKeys) -> String {
    reader.keys = Some(keys.recv);
    writer.lock().keys = Some(keys.send);
    keys.pin
}

/// Sending side: connection request, UKEY2 as the client, connection responses.
pub fn connect_as_client(
    stream: TcpStream,
    me: &DeviceInfo,
    peer: DeviceInfo,
    cancel: Arc<AtomicBool>,
) -> Result<Connection, Error> {
    let (mut reader, writer) = split(stream, cancel)?;
    let endpoint_id = endpoint::new_endpoint_id();
    writer.send(&OfflineFrame::ConnectionRequest {
        endpoint_id: String::from_utf8_lossy(&endpoint_id).into_owned(),
        endpoint_name: me.name.clone(),
        endpoint_info: endpoint::encode_info(me),
    })?;

    let keys = KeyPair::generate();
    let client_finished = Ukey2Message {
        message_type: ukey::CLIENT_FINISH,
        message_data: proto::encode_client_finished(&keys.generic_public_key()),
    }
    .encode();
    let client_init = Ukey2Message {
        message_type: ukey::CLIENT_INIT,
        message_data: Ukey2ClientInit {
            version: 1,
            random: crypto::random_bytes::<32>().to_vec(),
            commitments: vec![(ukey::P256_SHA512, crypto::sha512(&client_finished))],
            next_protocol: ukey::NEXT_PROTOCOL.into(),
        }
        .encode(),
    }
    .encode();
    writer.write_raw(&client_init)?;

    let server_init_raw = reader.read_raw()?;
    let msg = Ukey2Message::decode(&server_init_raw)?;
    if msg.message_type == ukey::ALERT {
        return Err(Error::Protocol("the other device refused the key exchange"));
    }
    if msg.message_type != ukey::SERVER_INIT {
        ukey_alert(&writer, ukey::ALERT_BAD_MESSAGE_TYPE);
        return Err(Error::Protocol("expected UKEY2 server init"));
    }
    let server_init = Ukey2ServerInit::decode(&msg.message_data)?;
    if server_init.version != 1 {
        ukey_alert(&writer, ukey::ALERT_BAD_VERSION);
        return Err(Error::Protocol("unsupported UKEY2 version"));
    }
    if server_init.random.len() != 32 {
        ukey_alert(&writer, ukey::ALERT_BAD_RANDOM);
        return Err(Error::Protocol("bad UKEY2 random"));
    }
    if server_init.handshake_cipher != ukey::P256_SHA512 {
        ukey_alert(&writer, ukey::ALERT_BAD_HANDSHAKE_CIPHER);
        return Err(Error::Protocol("unsupported UKEY2 cipher"));
    }
    let secret = keys.agree(&server_init.public_key)?;
    writer.write_raw(&client_finished)?;
    let session = crypto::derive_keys(&secret, &client_init, &server_init_raw, false);

    writer.send(&OfflineFrame::ConnectionResponse { accept: true })?;
    match reader.read_offline()? {
        OfflineFrame::ConnectionResponse { accept: true } => {}
        OfflineFrame::ConnectionResponse { accept: false } => return Err(Error::Declined),
        _ => return Err(Error::Protocol("expected a connection response")),
    }
    let pin = set_keys(&mut reader, &writer, session);
    Ok(Connection {
        reader,
        writer,
        pin,
        peer,
    })
}

/// Receiving side: reads the connection request, runs UKEY2 as the server and exchanges
/// connection responses.
pub fn accept_as_server(stream: TcpStream, cancel: Arc<AtomicBool>) -> Result<Connection, Error> {
    let (mut reader, writer) = split(stream, cancel)?;
    let OfflineFrame::ConnectionRequest {
        endpoint_name,
        endpoint_info,
        ..
    } = reader.read_offline()?
    else {
        return Err(Error::Protocol("expected a connection request"));
    };
    let peer = endpoint::decode_info(&endpoint_info).unwrap_or_else(|| DeviceInfo {
        name: if endpoint_name.is_empty() {
            "Unknown device".into()
        } else {
            endpoint_name
        },
        kind: DeviceKind::Unknown,
    });

    let client_init_raw = reader.read_raw()?;
    let msg = Ukey2Message::decode(&client_init_raw)
        .inspect_err(|_| ukey_alert(&writer, ukey::ALERT_BAD_MESSAGE))?;
    if msg.message_type != ukey::CLIENT_INIT {
        ukey_alert(&writer, ukey::ALERT_BAD_MESSAGE_TYPE);
        return Err(Error::Protocol("expected UKEY2 client init"));
    }
    let client_init = Ukey2ClientInit::decode(&msg.message_data)?;
    if client_init.version != 1 {
        ukey_alert(&writer, ukey::ALERT_BAD_VERSION);
        return Err(Error::Protocol("unsupported UKEY2 version"));
    }
    if client_init.random.len() != 32 {
        ukey_alert(&writer, ukey::ALERT_BAD_RANDOM);
        return Err(Error::Protocol("bad UKEY2 random"));
    }
    let Some((_, commitment)) = client_init
        .commitments
        .iter()
        .find(|(cipher, _)| *cipher == ukey::P256_SHA512)
    else {
        ukey_alert(&writer, ukey::ALERT_BAD_HANDSHAKE_CIPHER);
        return Err(Error::Protocol("no supported UKEY2 cipher"));
    };
    if client_init.next_protocol != ukey::NEXT_PROTOCOL {
        ukey_alert(&writer, ukey::ALERT_BAD_NEXT_PROTOCOL);
        return Err(Error::Protocol("unsupported next protocol"));
    }

    let keys = KeyPair::generate();
    let server_init_raw = Ukey2Message {
        message_type: ukey::SERVER_INIT,
        message_data: Ukey2ServerInit {
            version: 1,
            random: crypto::random_bytes::<32>().to_vec(),
            handshake_cipher: ukey::P256_SHA512,
            public_key: keys.generic_public_key(),
        }
        .encode(),
    }
    .encode();
    writer.write_raw(&server_init_raw)?;

    let client_finished_raw = reader.read_raw()?;
    if crypto::sha512(&client_finished_raw) != *commitment {
        return Err(Error::Protocol("UKEY2 commitment mismatch"));
    }
    let msg = Ukey2Message::decode(&client_finished_raw)?;
    if msg.message_type != ukey::CLIENT_FINISH {
        return Err(Error::Protocol("expected UKEY2 client finished"));
    }
    let client_key = proto::decode_client_finished(&msg.message_data)?;
    let secret = keys
        .agree(&client_key)
        .inspect_err(|_| ukey_alert(&writer, ukey::ALERT_BAD_PUBLIC_KEY))?;
    let session = crypto::derive_keys(&secret, &client_init_raw, &server_init_raw, true);

    writer.send(&OfflineFrame::ConnectionResponse { accept: true })?;
    match reader.read_offline()? {
        OfflineFrame::ConnectionResponse { accept: true } => {}
        OfflineFrame::ConnectionResponse { accept: false } => return Err(Error::Closed),
        _ => return Err(Error::Protocol("expected a connection response")),
    }
    let pin = set_keys(&mut reader, &writer, session);
    Ok(Connection {
        reader,
        writer,
        pin,
        peer,
    })
}

/// The "paired key" exchange both sides run right after the handshake. Without Google
/// account certificates its content is meaningless; random bytes are what NearDrop and
/// rquickshare send, and every side answers UNABLE.
pub fn exchange_paired_keys(conn: &mut Connection) -> Result<(), Error> {
    conn.writer
        .send_sharing(&SharingFrame::PairedKeyEncryption {
            secret_id_hash: crypto::random_bytes::<6>().to_vec(),
            signed_data: crypto::random_bytes::<72>().to_vec(),
        })?;
    // Either side's result may arrive before its encryption frame; answer the encryption
    // frame once and finish when both have been seen.
    let (mut theirs, mut result) = (false, false);
    while !(theirs && result) {
        match conn.reader.next_sharing_where(|f| {
            matches!(
                f,
                SharingFrame::PairedKeyEncryption { .. } | SharingFrame::PairedKeyResult
            )
        })? {
            SharingFrame::PairedKeyEncryption { .. } if !theirs => {
                theirs = true;
                conn.writer.send_sharing(&SharingFrame::PairedKeyResult)?;
            }
            SharingFrame::PairedKeyResult => result = true,
            other => log::debug!("skipping a repeated {other:?}"),
        }
    }
    Ok(())
}
