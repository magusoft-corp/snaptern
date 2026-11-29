//! The few protobuf messages Quick Share uses, encoded and decoded by hand.
//!
//! Field numbers follow Google's `.proto` files as collected by NearDrop
//! (`offline_wire_formats.proto`, `wire_format.proto`, `ukey.proto`, `securemessage.proto`,
//! `securegcm.proto`, `device_to_device_messages.proto`). Only the fields Snaptern reads or
//! writes are modelled; unknown fields are skipped, as protobuf requires. A hand-written
//! codec keeps `prost`, `protoc` and generated code out of the build.

use crate::Error;

// ----- wire format -----------------------------------------------------------------------

const VARINT: u8 = 0;
const FIXED64: u8 = 1;
const LEN: u8 = 2;
const FIXED32: u8 = 5;

/// Appends protobuf fields to a buffer.
#[derive(Default)]
pub struct Writer(pub Vec<u8>);

impl Writer {
    fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
    }

    fn key(&mut self, field: u32, wire: u8) {
        self.varint(u64::from(field) << 3 | u64::from(wire));
    }

    /// `int32`, `int64`, `uint32`, enums and bools (negative numbers take ten bytes).
    pub fn int(&mut self, field: u32, v: i64) -> &mut Self {
        self.key(field, VARINT);
        self.varint(v as u64);
        self
    }

    pub fn bool(&mut self, field: u32, v: bool) -> &mut Self {
        self.int(field, i64::from(v))
    }

    pub fn bytes(&mut self, field: u32, v: &[u8]) -> &mut Self {
        self.key(field, LEN);
        self.varint(v.len() as u64);
        self.0.extend_from_slice(v);
        self
    }

    pub fn string(&mut self, field: u32, v: &str) -> &mut Self {
        self.bytes(field, v.as_bytes())
    }
}

fn message(build: impl FnOnce(&mut Writer)) -> Vec<u8> {
    let mut w = Writer::default();
    build(&mut w);
    w.0
}

/// One decoded field: a number or a length-delimited slice.
#[derive(Debug, Clone, Copy)]
pub enum Value<'a> {
    Int(u64),
    Bytes(&'a [u8]),
}

impl<'a> Value<'a> {
    pub fn int(self) -> Result<i64, Error> {
        match self {
            Value::Int(v) => Ok(v as i64),
            Value::Bytes(_) => Err(Error::Protocol("expected a number")),
        }
    }

    pub fn bytes(self) -> Result<&'a [u8], Error> {
        match self {
            Value::Bytes(b) => Ok(b),
            Value::Int(_) => Err(Error::Protocol("expected bytes")),
        }
    }

    pub fn string(self) -> Result<String, Error> {
        String::from_utf8(self.bytes()?.to_vec()).map_err(|_| Error::Protocol("invalid UTF-8"))
    }
}

/// Iterates over the fields of one serialized message.
pub struct Reader<'a> {
    buf: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf }
    }

    fn varint(&mut self) -> Result<u64, Error> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let (&b, rest) = self
                .buf
                .split_first()
                .ok_or(Error::Protocol("truncated varint"))?;
            self.buf = rest;
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(Error::Protocol("varint too long"))
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        if n > self.buf.len() {
            return Err(Error::Protocol("truncated field"));
        }
        let (head, rest) = self.buf.split_at(n);
        self.buf = rest;
        Ok(head)
    }

    /// The next `(field number, value)`, skipping fixed-width fields nobody here uses.
    pub fn next_field(&mut self) -> Result<Option<(u32, Value<'a>)>, Error> {
        loop {
            if self.buf.is_empty() {
                return Ok(None);
            }
            let key = self.varint()?;
            let field = u32::try_from(key >> 3).map_err(|_| Error::Protocol("bad field"))?;
            match (key & 7) as u8 {
                VARINT => return Ok(Some((field, Value::Int(self.varint()?)))),
                LEN => {
                    let n = usize::try_from(self.varint()?)
                        .map_err(|_| Error::Protocol("bad length"))?;
                    return Ok(Some((field, Value::Bytes(self.take(n)?))));
                }
                FIXED64 => {
                    self.take(8)?;
                }
                FIXED32 => {
                    self.take(4)?;
                }
                _ => return Err(Error::Protocol("unsupported wire type")),
            }
        }
    }
}

/// Calls `f` for each field of `buf`.
fn fields<'a>(
    buf: &'a [u8],
    mut f: impl FnMut(u32, Value<'a>) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut r = Reader::new(buf);
    while let Some((field, value)) = r.next_field()? {
        f(field, value)?;
    }
    Ok(())
}

// ----- UKEY2 (ukey.proto, securemessage.proto) ------------------------------------------

pub mod ukey {
    pub const ALERT: i64 = 1;
    pub const CLIENT_INIT: i64 = 2;
    pub const SERVER_INIT: i64 = 3;
    pub const CLIENT_FINISH: i64 = 4;
    pub const P256_SHA512: i64 = 100;
    pub const NEXT_PROTOCOL: &str = "AES_256_CBC-HMAC_SHA256";
    pub const ALERT_BAD_MESSAGE: i64 = 1;
    pub const ALERT_BAD_MESSAGE_TYPE: i64 = 2;
    pub const ALERT_BAD_VERSION: i64 = 100;
    pub const ALERT_BAD_RANDOM: i64 = 101;
    pub const ALERT_BAD_HANDSHAKE_CIPHER: i64 = 102;
    pub const ALERT_BAD_NEXT_PROTOCOL: i64 = 103;
    pub const ALERT_BAD_PUBLIC_KEY: i64 = 104;
}

/// `Ukey2Message`: a type and the serialized inner message.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Ukey2Message {
    pub message_type: i64,
    pub message_data: Vec<u8>,
}

impl Ukey2Message {
    pub fn encode(&self) -> Vec<u8> {
        message(|w| {
            w.int(1, self.message_type).bytes(2, &self.message_data);
        })
    }

    pub fn decode(buf: &[u8]) -> Result<Self, Error> {
        let mut m = Self::default();
        fields(buf, |f, v| {
            match f {
                1 => m.message_type = v.int()?,
                2 => m.message_data = v.bytes()?.to_vec(),
                _ => {}
            }
            Ok(())
        })?;
        Ok(m)
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Ukey2ClientInit {
    pub version: i64,
    pub random: Vec<u8>,
    /// `(handshake_cipher, commitment)` pairs.
    pub commitments: Vec<(i64, Vec<u8>)>,
    pub next_protocol: String,
}

impl Ukey2ClientInit {
    pub fn encode(&self) -> Vec<u8> {
        message(|w| {
            w.int(1, self.version).bytes(2, &self.random);
            for (cipher, commitment) in &self.commitments {
                let c = message(|c| {
                    c.int(1, *cipher).bytes(2, commitment);
                });
                w.bytes(3, &c);
            }
            w.string(4, &self.next_protocol);
        })
    }

    pub fn decode(buf: &[u8]) -> Result<Self, Error> {
        let mut m = Self::default();
        fields(buf, |f, v| {
            match f {
                1 => m.version = v.int()?,
                2 => m.random = v.bytes()?.to_vec(),
                3 => {
                    let (mut cipher, mut commitment) = (0, Vec::new());
                    fields(v.bytes()?, |f, v| {
                        match f {
                            1 => cipher = v.int()?,
                            2 => commitment = v.bytes()?.to_vec(),
                            _ => {}
                        }
                        Ok(())
                    })?;
                    m.commitments.push((cipher, commitment));
                }
                4 => m.next_protocol = v.string()?,
                _ => {}
            }
            Ok(())
        })?;
        Ok(m)
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Ukey2ServerInit {
    pub version: i64,
    pub random: Vec<u8>,
    pub handshake_cipher: i64,
    /// Serialized [`GenericPublicKey`].
    pub public_key: Vec<u8>,
}

impl Ukey2ServerInit {
    pub fn encode(&self) -> Vec<u8> {
        message(|w| {
            w.int(1, self.version)
                .bytes(2, &self.random)
                .int(3, self.handshake_cipher)
                .bytes(4, &self.public_key);
        })
    }

    pub fn decode(buf: &[u8]) -> Result<Self, Error> {
        let mut m = Self::default();
        fields(buf, |f, v| {
            match f {
                1 => m.version = v.int()?,
                2 => m.random = v.bytes()?.to_vec(),
                3 => m.handshake_cipher = v.int()?,
                4 => m.public_key = v.bytes()?.to_vec(),
                _ => {}
            }
            Ok(())
        })?;
        Ok(m)
    }
}

/// `Ukey2ClientFinished` carries only the client's serialized [`GenericPublicKey`].
pub fn encode_client_finished(public_key: &[u8]) -> Vec<u8> {
    message(|w| {
        w.bytes(1, public_key);
    })
}

pub fn decode_client_finished(buf: &[u8]) -> Result<Vec<u8>, Error> {
    let mut key = None;
    fields(buf, |f, v| {
        if f == 1 {
            key = Some(v.bytes()?.to_vec());
        }
        Ok(())
    })?;
    key.ok_or(Error::Protocol("client finished without a key"))
}

pub fn encode_alert(kind: i64) -> Vec<u8> {
    message(|w| {
        w.int(1, kind);
    })
}

/// `GenericPublicKey { type: EC_P256, ec_p256_public_key: { x, y } }` with x and y as
/// big-endian two's-complement integers (Java `BigInteger.toByteArray()` style).
pub fn encode_p256_key(x: &[u8], y: &[u8]) -> Vec<u8> {
    let ec = message(|w| {
        w.bytes(1, &signed_be(x)).bytes(2, &signed_be(y));
    });
    message(|w| {
        w.int(1, 1).bytes(2, &ec);
    })
}

/// The x and y coordinates (32 bytes each) of a serialized `GenericPublicKey`.
pub fn decode_p256_key(buf: &[u8]) -> Result<([u8; 32], [u8; 32]), Error> {
    let mut ec = None;
    fields(buf, |f, v| {
        if f == 2 {
            ec = Some(v.bytes()?);
        }
        Ok(())
    })?;
    let ec = ec.ok_or(Error::Protocol("not a P-256 key"))?;
    let (mut x, mut y) = (None, None);
    fields(ec, |f, v| {
        match f {
            1 => x = Some(unsigned_32(v.bytes()?)?),
            2 => y = Some(unsigned_32(v.bytes()?)?),
            _ => {}
        }
        Ok(())
    })?;
    Ok((
        x.ok_or(Error::Protocol("key without x"))?,
        y.ok_or(Error::Protocol("key without y"))?,
    ))
}

/// Minimal two's-complement big-endian form of an unsigned number.
pub fn signed_be(unsigned: &[u8]) -> Vec<u8> {
    let start = unsigned
        .iter()
        .position(|&b| b != 0)
        .unwrap_or(unsigned.len());
    let digits = &unsigned[start..];
    let mut out = Vec::with_capacity(digits.len() + 1);
    if digits.first().is_none_or(|&b| b & 0x80 != 0) {
        out.push(0);
    }
    out.extend_from_slice(digits);
    out
}

/// A non-negative big-endian integer of up to 32 significant bytes, left-padded to 32.
fn unsigned_32(v: &[u8]) -> Result<[u8; 32], Error> {
    let start = v.iter().position(|&b| b != 0).unwrap_or(v.len());
    let digits = &v[start..];
    if digits.len() > 32 {
        return Err(Error::Protocol("key coordinate too long"));
    }
    let mut out = [0u8; 32];
    out[32 - digits.len()..].copy_from_slice(digits);
    Ok(out)
}

// ----- SecureMessage (securemessage.proto, securegcm.proto, d2d) -------------------------

pub const SIG_HMAC_SHA256: i64 = 1;
pub const ENC_AES_256_CBC: i64 = 2;
const GCM_DEVICE_TO_DEVICE_MESSAGE: i64 = 13;

/// `SecureMessage { header_and_body, signature }`.
pub fn encode_secure_message(header_and_body: &[u8], signature: &[u8]) -> Vec<u8> {
    message(|w| {
        w.bytes(1, header_and_body).bytes(2, signature);
    })
}

pub fn decode_secure_message(buf: &[u8]) -> Result<(&[u8], &[u8]), Error> {
    let (mut hb, mut sig) = (None, None);
    fields(buf, |f, v| {
        match f {
            1 => hb = Some(v.bytes()?),
            2 => sig = Some(v.bytes()?),
            _ => {}
        }
        Ok(())
    })?;
    Ok((
        hb.ok_or(Error::Protocol("secure message without body"))?,
        sig.ok_or(Error::Protocol("secure message without signature"))?,
    ))
}

/// `HeaderAndBody` with the header Quick Share always uses: HMAC-SHA256, AES-256-CBC,
/// the IV and `GcmMetadata { type: DEVICE_TO_DEVICE_MESSAGE, version: 1 }`.
pub fn encode_header_and_body(iv: &[u8], body: &[u8]) -> Vec<u8> {
    let metadata = message(|w| {
        w.int(1, GCM_DEVICE_TO_DEVICE_MESSAGE).int(2, 1);
    });
    let header = message(|w| {
        w.int(1, SIG_HMAC_SHA256)
            .int(2, ENC_AES_256_CBC)
            .bytes(5, iv)
            .bytes(6, &metadata);
    });
    message(|w| {
        w.bytes(1, &header).bytes(2, body);
    })
}

/// The IV and encrypted body of a `HeaderAndBody`; other schemes are refused.
pub fn decode_header_and_body(buf: &[u8]) -> Result<(Vec<u8>, &[u8]), Error> {
    let (mut header, mut body) = (None, None);
    fields(buf, |f, v| {
        match f {
            1 => header = Some(v.bytes()?),
            2 => body = Some(v.bytes()?),
            _ => {}
        }
        Ok(())
    })?;
    let header = header.ok_or(Error::Protocol("secure message without header"))?;
    let (mut sig, mut enc, mut iv) = (0, 0, None);
    fields(header, |f, v| {
        match f {
            1 => sig = v.int()?,
            2 => enc = v.int()?,
            5 => iv = Some(v.bytes()?.to_vec()),
            _ => {}
        }
        Ok(())
    })?;
    if sig != SIG_HMAC_SHA256 || enc != ENC_AES_256_CBC {
        return Err(Error::Protocol("unsupported secure message scheme"));
    }
    Ok((
        iv.ok_or(Error::Protocol("secure message without IV"))?,
        body.ok_or(Error::Protocol("secure message without body"))?,
    ))
}

/// `DeviceToDeviceMessage { message, sequence_number }`.
pub fn encode_d2d(msg: &[u8], seq: i32) -> Vec<u8> {
    message(|w| {
        w.bytes(1, msg).int(2, i64::from(seq));
    })
}

pub fn decode_d2d(buf: &[u8]) -> Result<(Vec<u8>, i32), Error> {
    let (mut msg, mut seq) = (None, None);
    fields(buf, |f, v| {
        match f {
            1 => msg = Some(v.bytes()?.to_vec()),
            2 => seq = Some(v.int()? as i32),
            _ => {}
        }
        Ok(())
    })?;
    Ok((
        msg.ok_or(Error::Protocol("d2d message without payload"))?,
        seq.ok_or(Error::Protocol("d2d message without sequence number"))?,
    ))
}

// ----- Nearby Connections (offline_wire_formats.proto) ----------------------------------

pub mod offline {
    pub const CONNECTION_REQUEST: i64 = 1;
    pub const CONNECTION_RESPONSE: i64 = 2;
    pub const PAYLOAD_TRANSFER: i64 = 3;
    pub const KEEP_ALIVE: i64 = 5;
    pub const DISCONNECTION: i64 = 6;
    pub const MEDIUM_WIFI_LAN: i64 = 5;
    pub const RESPONSE_ACCEPT: i64 = 1;
    pub const OS_LINUX: i64 = 100;
    pub const OS_WINDOWS: i64 = 3;
    pub const OS_APPLE: i64 = 4;
    pub const PACKET_DATA: i64 = 1;
    pub const PAYLOAD_BYTES: i64 = 1;
    pub const PAYLOAD_FILE: i64 = 2;
    pub const FLAG_LAST_CHUNK: i64 = 1;
}

/// `PayloadTransferFrame` with a DATA chunk (the only kind Quick Share sends).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PayloadTransfer {
    pub id: i64,
    pub payload_type: i64,
    pub total_size: i64,
    pub offset: i64,
    pub flags: i64,
    pub body: Vec<u8>,
    /// A CONTROL packet (the sender cancelled or failed this payload), not data.
    pub control: bool,
}

/// The `OfflineFrame` kinds Snaptern sends and understands.
#[derive(Debug, Clone, PartialEq)]
pub enum OfflineFrame {
    ConnectionRequest {
        endpoint_id: String,
        endpoint_name: String,
        endpoint_info: Vec<u8>,
    },
    ConnectionResponse {
        accept: bool,
    },
    PayloadTransfer(PayloadTransfer),
    KeepAlive {
        ack: bool,
    },
    Disconnection,
    /// A frame type Snaptern ignores (bandwidth upgrades and the like).
    Other(i64),
}

impl OfflineFrame {
    pub fn encode(&self) -> Vec<u8> {
        let (kind, field, inner) = match self {
            OfflineFrame::ConnectionRequest {
                endpoint_id,
                endpoint_name,
                endpoint_info,
            } => (
                offline::CONNECTION_REQUEST,
                2,
                message(|w| {
                    w.string(1, endpoint_id)
                        .string(2, endpoint_name)
                        .int(5, offline::MEDIUM_WIFI_LAN)
                        .bytes(6, endpoint_info);
                }),
            ),
            OfflineFrame::ConnectionResponse { accept } => {
                let os = message(|w| {
                    w.int(1, own_os());
                });
                (
                    offline::CONNECTION_RESPONSE,
                    3,
                    message(|w| {
                        w.int(1, if *accept { 0 } else { 1 })
                            .int(3, if *accept { 1 } else { 2 })
                            .bytes(4, &os);
                    }),
                )
            }
            OfflineFrame::PayloadTransfer(p) => {
                let header = message(|w| {
                    w.int(1, p.id)
                        .int(2, p.payload_type)
                        .int(3, p.total_size)
                        .bool(4, false);
                });
                let chunk = message(|w| {
                    w.int(1, p.flags).int(2, p.offset);
                    if !p.body.is_empty() {
                        w.bytes(3, &p.body);
                    }
                });
                (
                    offline::PAYLOAD_TRANSFER,
                    4,
                    message(|w| {
                        w.int(1, offline::PACKET_DATA)
                            .bytes(2, &header)
                            .bytes(3, &chunk);
                    }),
                )
            }
            OfflineFrame::KeepAlive { ack } => (
                offline::KEEP_ALIVE,
                6,
                message(|w| {
                    w.bool(1, *ack);
                }),
            ),
            OfflineFrame::Disconnection => (offline::DISCONNECTION, 7, Vec::new()),
            OfflineFrame::Other(kind) => (*kind, 0, Vec::new()),
        };
        let v1 = message(|w| {
            w.int(1, kind);
            if field != 0 {
                w.bytes(field, &inner);
            }
        });
        message(|w| {
            w.int(1, 1).bytes(2, &v1);
        })
    }

    pub fn decode(buf: &[u8]) -> Result<Self, Error> {
        let mut v1 = None;
        fields(buf, |f, v| {
            if f == 2 {
                v1 = Some(v.bytes()?);
            }
            Ok(())
        })?;
        let v1 = v1.ok_or(Error::Protocol("offline frame without v1"))?;
        let mut kind = 0;
        let mut parts: [Option<&[u8]>; 8] = [None; 8];
        fields(v1, |f, v| {
            match f {
                1 => kind = v.int()?,
                2..=7 => parts[f as usize] = Some(v.bytes()?),
                _ => {}
            }
            Ok(())
        })?;
        let part = |i: usize| parts[i].unwrap_or(&[]);
        Ok(match kind {
            offline::CONNECTION_REQUEST => {
                let (mut endpoint_id, mut endpoint_name, mut endpoint_info) =
                    (String::new(), String::new(), Vec::new());
                fields(part(2), |f, v| {
                    match f {
                        1 => endpoint_id = v.string()?,
                        2 => endpoint_name = v.string()?,
                        6 => endpoint_info = v.bytes()?.to_vec(),
                        _ => {}
                    }
                    Ok(())
                })?;
                OfflineFrame::ConnectionRequest {
                    endpoint_id,
                    endpoint_name,
                    endpoint_info,
                }
            }
            offline::CONNECTION_RESPONSE => {
                let (mut status, mut response) = (None, None);
                fields(part(3), |f, v| {
                    match f {
                        1 => status = Some(v.int()?),
                        3 => response = Some(v.int()?),
                        _ => {}
                    }
                    Ok(())
                })?;
                // `response` replaced the deprecated `status` (0 = success).
                let accept = match response {
                    Some(r) => r == offline::RESPONSE_ACCEPT,
                    None => status == Some(0),
                };
                OfflineFrame::ConnectionResponse { accept }
            }
            offline::PAYLOAD_TRANSFER => {
                let mut p = PayloadTransfer::default();
                fields(part(4), |f, v| {
                    match f {
                        1 => p.control = v.int()? == 2,
                        2 => fields(v.bytes()?, |f, v| {
                            match f {
                                1 => p.id = v.int()?,
                                2 => p.payload_type = v.int()?,
                                3 => p.total_size = v.int()?,
                                _ => {}
                            }
                            Ok(())
                        })?,
                        3 => fields(v.bytes()?, |f, v| {
                            match f {
                                1 => p.flags = v.int()?,
                                2 => p.offset = v.int()?,
                                3 => p.body = v.bytes()?.to_vec(),
                                _ => {}
                            }
                            Ok(())
                        })?,
                        _ => {}
                    }
                    Ok(())
                })?;
                OfflineFrame::PayloadTransfer(p)
            }
            offline::KEEP_ALIVE => {
                let mut ack = false;
                fields(part(6), |f, v| {
                    if f == 1 {
                        ack = v.int()? != 0;
                    }
                    Ok(())
                })?;
                OfflineFrame::KeepAlive { ack }
            }
            offline::DISCONNECTION => OfflineFrame::Disconnection,
            other => OfflineFrame::Other(other),
        })
    }
}

fn own_os() -> i64 {
    if cfg!(target_os = "macos") {
        offline::OS_APPLE
    } else if cfg!(windows) {
        offline::OS_WINDOWS
    } else {
        offline::OS_LINUX
    }
}

// ----- Nearby Sharing (wire_format.proto) -----------------------------------------------

pub mod sharing {
    pub const INTRODUCTION: i64 = 1;
    pub const RESPONSE: i64 = 2;
    pub const PAIRED_KEY_ENCRYPTION: i64 = 3;
    pub const PAIRED_KEY_RESULT: i64 = 4;
    pub const CANCEL: i64 = 6;
    pub const PAIRED_KEY_RESULT_UNABLE: i64 = 3;
    pub const FILE_UNKNOWN: i64 = 0;
    pub const FILE_IMAGE: i64 = 1;
    pub const FILE_VIDEO: i64 = 2;
    pub const FILE_AUDIO: i64 = 4;
    pub const FILE_DOCUMENT: i64 = 5;
}

/// Response status of the sharing `ConnectionResponseFrame`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    Accept,
    Reject,
    NotEnoughSpace,
    UnsupportedType,
    TimedOut,
    Unknown,
}

impl Consent {
    fn code(self) -> i64 {
        match self {
            Consent::Unknown => 0,
            Consent::Accept => 1,
            Consent::Reject => 2,
            Consent::NotEnoughSpace => 3,
            Consent::UnsupportedType => 4,
            Consent::TimedOut => 5,
        }
    }

    fn from_code(code: i64) -> Self {
        match code {
            1 => Consent::Accept,
            2 => Consent::Reject,
            3 => Consent::NotEnoughSpace,
            4 => Consent::UnsupportedType,
            5 => Consent::TimedOut,
            _ => Consent::Unknown,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct FileMetadata {
    pub name: String,
    pub kind: i64,
    pub payload_id: i64,
    pub size: i64,
    pub mime_type: String,
    pub id: i64,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct TextMetadata {
    pub title: String,
    pub kind: i64,
    pub payload_id: i64,
    pub size: i64,
}

/// The sharing-layer `Frame` kinds Snaptern sends and understands.
#[derive(Debug, Clone, PartialEq)]
pub enum SharingFrame {
    Introduction {
        files: Vec<FileMetadata>,
        texts: Vec<TextMetadata>,
    },
    Response(Consent),
    PairedKeyEncryption {
        secret_id_hash: Vec<u8>,
        signed_data: Vec<u8>,
    },
    PairedKeyResult,
    Cancel,
    Other(i64),
}

impl SharingFrame {
    pub fn encode(&self) -> Vec<u8> {
        let (kind, field, inner) = match self {
            SharingFrame::Introduction { files, texts } => (
                sharing::INTRODUCTION,
                2,
                message(|w| {
                    for f in files {
                        let m = message(|m| {
                            m.string(1, &f.name)
                                .int(2, f.kind)
                                .int(3, f.payload_id)
                                .int(4, f.size)
                                .string(5, &f.mime_type)
                                .int(6, f.id);
                        });
                        w.bytes(1, &m);
                    }
                    for t in texts {
                        let m = message(|m| {
                            m.string(2, &t.title)
                                .int(3, t.kind)
                                .int(4, t.payload_id)
                                .int(5, t.size);
                        });
                        w.bytes(2, &m);
                    }
                }),
            ),
            SharingFrame::Response(consent) => (
                sharing::RESPONSE,
                3,
                message(|w| {
                    w.int(1, consent.code());
                }),
            ),
            SharingFrame::PairedKeyEncryption {
                secret_id_hash,
                signed_data,
            } => (
                sharing::PAIRED_KEY_ENCRYPTION,
                4,
                message(|w| {
                    w.bytes(1, signed_data).bytes(2, secret_id_hash);
                }),
            ),
            SharingFrame::PairedKeyResult => (
                sharing::PAIRED_KEY_RESULT,
                5,
                message(|w| {
                    w.int(1, sharing::PAIRED_KEY_RESULT_UNABLE);
                }),
            ),
            SharingFrame::Cancel => (sharing::CANCEL, 0, Vec::new()),
            SharingFrame::Other(kind) => (*kind, 0, Vec::new()),
        };
        let v1 = message(|w| {
            w.int(1, kind);
            if field != 0 {
                w.bytes(field, &inner);
            }
        });
        message(|w| {
            w.int(1, 1).bytes(2, &v1);
        })
    }

    pub fn decode(buf: &[u8]) -> Result<Self, Error> {
        let mut v1 = None;
        fields(buf, |f, v| {
            if f == 2 {
                v1 = Some(v.bytes()?);
            }
            Ok(())
        })?;
        let v1 = v1.ok_or(Error::Protocol("sharing frame without v1"))?;
        let mut kind = 0;
        let mut parts: [Option<&[u8]>; 6] = [None; 6];
        fields(v1, |f, v| {
            match f {
                1 => kind = v.int()?,
                2..=5 => parts[f as usize] = Some(v.bytes()?),
                _ => {}
            }
            Ok(())
        })?;
        let part = |i: usize| parts[i].unwrap_or(&[]);
        Ok(match kind {
            sharing::INTRODUCTION => {
                let (mut files, mut texts) = (Vec::new(), Vec::new());
                fields(part(2), |f, v| {
                    match f {
                        1 => {
                            let mut m = FileMetadata {
                                mime_type: "application/octet-stream".into(),
                                ..Default::default()
                            };
                            fields(v.bytes()?, |f, v| {
                                match f {
                                    1 => m.name = v.string()?,
                                    2 => m.kind = v.int()?,
                                    3 => m.payload_id = v.int()?,
                                    4 => m.size = v.int()?,
                                    5 => m.mime_type = v.string()?,
                                    6 => m.id = v.int()?,
                                    _ => {}
                                }
                                Ok(())
                            })?;
                            files.push(m);
                        }
                        2 => {
                            let mut m = TextMetadata::default();
                            fields(v.bytes()?, |f, v| {
                                match f {
                                    2 => m.title = v.string()?,
                                    3 => m.kind = v.int()?,
                                    4 => m.payload_id = v.int()?,
                                    5 => m.size = v.int()?,
                                    _ => {}
                                }
                                Ok(())
                            })?;
                            texts.push(m);
                        }
                        _ => {}
                    }
                    Ok(())
                })?;
                SharingFrame::Introduction { files, texts }
            }
            sharing::RESPONSE => {
                let mut status = 0;
                fields(part(3), |f, v| {
                    if f == 1 {
                        status = v.int()?;
                    }
                    Ok(())
                })?;
                SharingFrame::Response(Consent::from_code(status))
            }
            sharing::PAIRED_KEY_ENCRYPTION => {
                let (mut signed_data, mut secret_id_hash) = (Vec::new(), Vec::new());
                fields(part(4), |f, v| {
                    match f {
                        1 => signed_data = v.bytes()?.to_vec(),
                        2 => secret_id_hash = v.bytes()?.to_vec(),
                        _ => {}
                    }
                    Ok(())
                })?;
                SharingFrame::PairedKeyEncryption {
                    secret_id_hash,
                    signed_data,
                }
            }
            sharing::PAIRED_KEY_RESULT => SharingFrame::PairedKeyResult,
            sharing::CANCEL => SharingFrame::Cancel,
            other => SharingFrame::Other(other),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints_match_the_protobuf_spec() {
        // https://protobuf.dev/programming-guides/encoding/#varints: 150 = 96 01.
        let mut w = Writer::default();
        w.int(1, 150);
        assert_eq!(w.0, [0x08, 0x96, 0x01]);
        // Negative int64 values are ten bytes long.
        let mut w = Writer::default();
        w.int(1, -1);
        assert_eq!(w.0.len(), 11);
        let (f, v) = Reader::new(&w.0).next_field().unwrap().unwrap();
        assert_eq!((f, v.int().unwrap()), (1, -1));
        // A string field: field 2, "testing" = 12 07 74 65 73 74 69 6e 67.
        let mut w = Writer::default();
        w.string(2, "testing");
        assert_eq!(w.0, b"\x12\x07testing");
    }

    #[test]
    fn unknown_and_fixed_fields_are_skipped() {
        let mut buf = vec![0x19]; // field 3, fixed64
        buf.extend_from_slice(&[0; 8]);
        buf.extend_from_slice(&[0x25, 0, 0, 0, 0]); // field 4, fixed32
        buf.extend(
            Ukey2Message {
                message_type: 3,
                message_data: vec![1, 2],
            }
            .encode(),
        );
        let m = Ukey2Message::decode(&buf).unwrap();
        assert_eq!(m.message_type, 3);
        assert_eq!(m.message_data, [1, 2]);
    }

    #[test]
    fn truncated_input_is_an_error() {
        assert!(Reader::new(&[0x0a, 0x05, 1]).next_field().is_err());
        assert!(Reader::new(&[0x08, 0x80]).next_field().is_err());
    }

    #[test]
    fn signed_coordinates_round_trip() {
        assert_eq!(signed_be(&[0x80, 1]), [0, 0x80, 1]);
        assert_eq!(signed_be(&[0, 0, 0x7f]), [0x7f]);
        assert_eq!(signed_be(&[0, 0]), [0]);
        let mut x = [0u8; 32];
        x[0] = 0xff;
        x[31] = 1;
        let mut y = [0u8; 32];
        y[5] = 0x12;
        let key = encode_p256_key(&x, &y);
        assert_eq!(decode_p256_key(&key).unwrap(), (x, y));
    }

    #[test]
    fn offline_frames_round_trip() {
        let frames = [
            OfflineFrame::ConnectionRequest {
                endpoint_id: "ab12".into(),
                endpoint_name: "Desk".into(),
                endpoint_info: vec![6, 1, 2, 3],
            },
            OfflineFrame::ConnectionResponse { accept: true },
            OfflineFrame::ConnectionResponse { accept: false },
            OfflineFrame::PayloadTransfer(PayloadTransfer {
                id: -42,
                payload_type: offline::PAYLOAD_FILE,
                total_size: 1 << 33,
                offset: 512,
                flags: 1,
                body: vec![9; 10],
                control: false,
            }),
            OfflineFrame::KeepAlive { ack: true },
            OfflineFrame::Disconnection,
        ];
        for f in frames {
            assert_eq!(OfflineFrame::decode(&f.encode()).unwrap(), f);
        }
    }

    #[test]
    fn sharing_frames_round_trip() {
        let frames = [
            SharingFrame::Introduction {
                files: vec![FileMetadata {
                    name: "a.png".into(),
                    kind: sharing::FILE_IMAGE,
                    payload_id: i64::MIN,
                    size: 3,
                    mime_type: "image/png".into(),
                    id: 7,
                }],
                texts: vec![],
            },
            SharingFrame::Response(Consent::Accept),
            SharingFrame::Response(Consent::NotEnoughSpace),
            SharingFrame::PairedKeyEncryption {
                secret_id_hash: vec![1; 6],
                signed_data: vec![2; 72],
            },
            SharingFrame::PairedKeyResult,
            SharingFrame::Cancel,
        ];
        for f in frames {
            assert_eq!(SharingFrame::decode(&f.encode()).unwrap(), f);
        }
    }

    #[test]
    fn missing_mime_type_takes_the_proto_default() {
        let intro = message(|w| {
            let m = message(|m| {
                m.string(1, "x.bin").int(4, 5);
            });
            w.bytes(1, &m);
        });
        let v1 = message(|w| {
            w.int(1, sharing::INTRODUCTION).bytes(2, &intro);
        });
        let frame = message(|w| {
            w.int(1, 1).bytes(2, &v1);
        });
        let SharingFrame::Introduction { files, .. } = SharingFrame::decode(&frame).unwrap() else {
            panic!("not an introduction");
        };
        assert_eq!(files[0].mime_type, "application/octet-stream");
    }
}
