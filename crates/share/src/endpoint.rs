//! Who a device is: endpoint IDs, the "endpoint info" blob and the mDNS service name.

use crate::crypto::random_bytes;

/// mDNS service type: the first six bytes of `SHA256("NearbySharing")`.
pub const SERVICE_TYPE: &str = "_FC9F5ED42C8A._tcp.local.";
/// Three-byte service ID inside the mDNS instance name.
const SERVICE_ID: [u8; 3] = [0xFC, 0x9F, 0x5E];
/// "PCP" marker that starts the instance name.
const PCP: u8 = 0x23;

/// Device class shown with an icon on the other side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeviceKind {
    #[default]
    Unknown,
    Phone,
    Tablet,
    Laptop,
}

impl DeviceKind {
    fn code(self) -> u8 {
        match self {
            DeviceKind::Unknown => 0,
            DeviceKind::Phone => 1,
            DeviceKind::Tablet => 2,
            DeviceKind::Laptop => 3,
        }
    }

    fn from_code(code: u8) -> Self {
        match code {
            1 | 5 => DeviceKind::Phone,
            2 => DeviceKind::Tablet,
            3 => DeviceKind::Laptop,
            _ => DeviceKind::Unknown,
        }
    }
}

/// Name and class of a device, as carried in the endpoint info.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub name: String,
    pub kind: DeviceKind,
}

/// Four random alphanumeric characters identifying this device for one session.
pub fn new_endpoint_id() -> [u8; 4] {
    const ALPHABET: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    random_bytes::<4>().map(|b| ALPHABET[usize::from(b) % ALPHABET.len()])
}

/// This process's endpoint ID: a receiver turned off and on again keeps its identity, so
/// devices that saw it before recognize it.
pub fn session_endpoint_id() -> [u8; 4] {
    static ID: std::sync::OnceLock<[u8; 4]> = std::sync::OnceLock::new();
    *ID.get_or_init(new_endpoint_id)
}

/// Endpoint info: a bit field (version 0, visible, device type), 16 random bytes standing
/// in for Google's encrypted certificate metadata, then the name with a length byte.
pub fn encode_info(info: &DeviceInfo) -> Vec<u8> {
    let name = truncate_utf8(&info.name, 255);
    let mut out = Vec::with_capacity(18 + name.len());
    out.push(info.kind.code() << 1);
    out.extend_from_slice(&random_bytes::<16>());
    out.push(name.len() as u8);
    out.extend_from_slice(name.as_bytes());
    out
}

/// Parses endpoint info; hidden devices (no name) yield `None`.
pub fn decode_info(data: &[u8]) -> Option<DeviceInfo> {
    if data.len() < 18 || data[0] & 0x10 != 0 {
        return None;
    }
    let len = usize::from(data[17]);
    let name = std::str::from_utf8(data.get(18..18 + len)?).ok()?;
    Some(DeviceInfo {
        name: name.to_string(),
        kind: DeviceKind::from_code((data[0] >> 1) & 7),
    })
}

/// mDNS instance name: URL-safe base64 of `0x23, endpoint id, service id, 0, 0`.
pub fn instance_name(endpoint_id: &[u8; 4]) -> String {
    let mut raw = [0u8; 10];
    raw[0] = PCP;
    raw[1..5].copy_from_slice(endpoint_id);
    raw[5..8].copy_from_slice(&SERVICE_ID);
    base64url_encode(&raw)
}

/// The endpoint ID inside an mDNS instance name, if it is a Quick Share one.
pub fn endpoint_id_of(instance: &str) -> Option<String> {
    let raw = base64url_decode(instance)?;
    if raw.len() < 8 || raw[0] != PCP || raw[5..8] != SERVICE_ID {
        return None;
    }
    String::from_utf8(raw[1..5].to_vec()).ok()
}

fn truncate_utf8(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// URL-safe base64 without padding.
pub fn base64url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// Decodes URL-safe or standard base64, with or without padding.
pub fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes().filter(|&c| c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        acc = acc << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        let cases = [
            ("", ""),
            ("f", "Zg"),
            ("fo", "Zm8"),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg"),
            ("fooba", "Zm9vYmE"),
            ("foobar", "Zm9vYmFy"),
        ];
        for (plain, encoded) in cases {
            assert_eq!(base64url_encode(plain.as_bytes()), encoded);
            assert_eq!(base64url_decode(encoded).unwrap(), plain.as_bytes());
        }
        assert_eq!(base64url_encode(&[0xfb, 0xff]), "-_8");
        assert_eq!(base64url_decode("+/8=").unwrap(), [0xfb, 0xff]);
        assert!(base64url_decode("a*b").is_none());
    }

    #[test]
    fn instance_names_round_trip() {
        let id = *b"Ab3z";
        let name = instance_name(&id);
        // 10 bytes → 14 base64 characters, starting with 0x23 = "I".
        assert_eq!(name.len(), 14);
        assert!(name.starts_with('I'));
        assert_eq!(endpoint_id_of(&name).as_deref(), Some("Ab3z"));
        assert_eq!(endpoint_id_of("Zm9vYmFy"), None);
    }

    #[test]
    fn endpoint_info_round_trips() {
        let info = DeviceInfo {
            name: "Michal’s ThinkPad".into(),
            kind: DeviceKind::Laptop,
        };
        let raw = encode_info(&info);
        assert_eq!(raw[0], 6);
        assert_eq!(usize::from(raw[17]), info.name.len());
        assert_eq!(decode_info(&raw), Some(info));
        // Hidden devices carry no name.
        let mut hidden = raw.clone();
        hidden[0] |= 0x10;
        assert_eq!(decode_info(&hidden), None);
        assert_eq!(decode_info(&raw[..20]), None);
    }

    #[test]
    fn long_names_are_cut_on_a_character_boundary() {
        let info = DeviceInfo {
            name: "é".repeat(200),
            kind: DeviceKind::Phone,
        };
        let raw = encode_info(&info);
        assert_eq!(raw[17], 254);
        assert_eq!(decode_info(&raw).unwrap().name.chars().count(), 127);
    }

    #[test]
    fn endpoint_ids_are_alphanumeric() {
        for _ in 0..20 {
            assert!(new_endpoint_id().iter().all(u8::is_ascii_alphanumeric));
        }
    }
}
