//! Passive mDNS listener: joins 224.0.0.251 / ff02::fb next to the other responders and
//! records every packet about Quick Share, or from the phone, in readable form.

use crate::ev;
use socket2::{Domain, Protocol, Socket, Type};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum Rdata {
    Ptr(String),
    Srv { port: u16, target: String },
    Txt(Vec<String>),
    A(Ipv4Addr),
    Aaaa(Ipv6Addr),
    Other(u16),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub name: String,
    pub qtype: u16,
    pub unicast: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub name: String,
    pub ttl: u32,
    pub data: Rdata,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Packet {
    pub response: bool,
    pub questions: Vec<Question>,
    pub records: Vec<Record>,
}

fn read_name(buf: &[u8], mut pos: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut end = None;
    for _ in 0..64 {
        let len = *buf.get(pos)? as usize;
        if len == 0 {
            pos += 1;
            break;
        }
        if len & 0xC0 == 0xC0 {
            let ptr = ((len & 0x3F) << 8) | *buf.get(pos + 1)? as usize;
            if end.is_none() {
                end = Some(pos + 2);
            }
            pos = ptr;
            continue;
        }
        let label = buf.get(pos + 1..pos + 1 + len)?;
        labels.push(String::from_utf8_lossy(label).into_owned());
        pos += 1 + len;
    }
    Some((labels.join("."), end.unwrap_or(pos)))
}

fn u16_at(buf: &[u8], pos: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*buf.get(pos)?, *buf.get(pos + 1)?]))
}

pub fn parse(buf: &[u8]) -> Option<Packet> {
    let flags = u16_at(buf, 2)?;
    let counts: Vec<u16> = (0..4)
        .map(|i| u16_at(buf, 4 + i * 2))
        .collect::<Option<_>>()?;
    let mut pos = 12;
    let mut packet = Packet {
        response: flags & 0x8000 != 0,
        ..Default::default()
    };
    for _ in 0..counts[0] {
        let (name, p) = read_name(buf, pos)?;
        let qtype = u16_at(buf, p)?;
        let class = u16_at(buf, p + 2)?;
        packet.questions.push(Question {
            name,
            qtype,
            unicast: class & 0x8000 != 0,
        });
        pos = p + 4;
    }
    let total = counts[1] as usize + counts[2] as usize + counts[3] as usize;
    for _ in 0..total {
        let (name, p) = read_name(buf, pos)?;
        let rtype = u16_at(buf, p)?;
        let ttl = u32::from_be_bytes(buf.get(p + 4..p + 8)?.try_into().ok()?);
        let len = u16_at(buf, p + 8)? as usize;
        let start = p + 10;
        let rdata = buf.get(start..start + len)?;
        let data = match rtype {
            12 => Rdata::Ptr(read_name(buf, start)?.0),
            33 => Rdata::Srv {
                port: u16_at(buf, start + 4)?,
                target: read_name(buf, start + 6)?.0,
            },
            16 => {
                let mut strings = Vec::new();
                let mut i = 0;
                while i < rdata.len() {
                    let l = rdata[i] as usize;
                    strings.push(
                        String::from_utf8_lossy(rdata.get(i + 1..i + 1 + l).unwrap_or(&[]))
                            .into_owned(),
                    );
                    i += 1 + l;
                }
                Rdata::Txt(strings)
            }
            1 if len == 4 => Rdata::A(Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3])),
            28 if len == 16 => Rdata::Aaaa(Ipv6Addr::from(<[u8; 16]>::try_from(rdata).ok()?)),
            other => Rdata::Other(other),
        };
        packet.records.push(Record { name, ttl, data });
        pos = start + len;
    }
    Some(packet)
}

fn qtype_name(t: u16) -> String {
    match t {
        1 => "A".into(),
        12 => "PTR".into(),
        16 => "TXT".into(),
        28 => "AAAA".into(),
        33 => "SRV".into(),
        255 => "ANY".into(),
        n => format!("type{n}"),
    }
}

pub fn describe(p: &Packet) -> String {
    let mut parts = Vec::new();
    for q in &p.questions {
        parts.push(format!(
            "Q {}? {}{}",
            qtype_name(q.qtype),
            q.name,
            if q.unicast { " (QU)" } else { "" }
        ));
    }
    for r in &p.records {
        let d = match &r.data {
            Rdata::Ptr(n) => format!("PTR {n}"),
            Rdata::Srv { port, target } => format!("SRV {target}:{port}"),
            Rdata::Txt(t) => format!("TXT {t:?}"),
            Rdata::A(a) => format!("A {a}"),
            Rdata::Aaaa(a) => format!("AAAA {a}"),
            Rdata::Other(t) => format!("type{t}"),
        };
        parts.push(format!("{} ttl={} {}", r.name, r.ttl, d));
    }
    parts.join(" | ")
}

pub fn is_quick_share(p: &Packet) -> bool {
    let hit = |s: &str| s.to_ascii_lowercase().contains("fc9f5ed42c8a");
    p.questions.iter().any(|q| hit(&q.name))
        || p.records
            .iter()
            .any(|r| hit(&r.name) || matches!(&r.data, Rdata::Ptr(n) if hit(n)))
}

#[derive(Default, Debug, Clone, serde::Serialize)]
pub struct Stats {
    pub qs_queries_from_others: u32,
    pub qs_queries_unicast: u32,
    pub qs_answers_from_us: u32,
    pub qs_answers_from_others: u32,
    pub phone_packets: u32,
    /// IPs (not this computer's) that asked for Quick Share services.
    pub askers: Vec<String>,
}

pub struct Sniffer {
    stop: Arc<AtomicBool>,
    pub stats: Arc<Mutex<Stats>>,
}

impl Drop for Sniffer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn v4_socket(ifaces: &[Ipv4Addr]) -> std::io::Result<Socket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    s.set_reuse_port(true)?;
    s.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, 5353)).into())?;
    for ip in ifaces {
        if let Err(e) = s.join_multicast_v4(&Ipv4Addr::new(224, 0, 0, 251), ip) {
            ev!("mdns", "debug", "can't join 224.0.0.251 on {ip}: {e}");
        }
    }
    s.set_read_timeout(Some(Duration::from_millis(300)))?;
    Ok(s)
}

fn v6_socket(ifindexes: &[u32]) -> std::io::Result<Socket> {
    let s = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_only_v6(true)?;
    s.set_reuse_address(true)?;
    s.set_reuse_port(true)?;
    s.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, 5353)).into())?;
    let group: Ipv6Addr = "ff02::fb".parse().unwrap();
    for i in ifindexes {
        let _ = s.join_multicast_v6(&group, *i);
    }
    s.set_read_timeout(Some(Duration::from_millis(300)))?;
    Ok(s)
}

/// Starts listening on the given interfaces. `phone` is the phone's IP when known;
/// `on_qs_query` runs when another device asks for Quick Share services.
pub fn start(
    v4: Vec<Ipv4Addr>,
    v6_ifindexes: Vec<u32>,
    own: Vec<IpAddr>,
    phone: Arc<Mutex<Option<IpAddr>>>,
    on_qs_query: Arc<dyn Fn(IpAddr) + Send + Sync>,
) -> Sniffer {
    let stop = Arc::new(AtomicBool::new(false));
    let stats = Arc::new(Mutex::new(Stats::default()));
    let sockets: Vec<(&str, std::io::Result<Socket>)> =
        vec![("v4", v4_socket(&v4)), ("v6", v6_socket(&v6_ifindexes))];
    for (label, sock) in sockets {
        let sock = match sock {
            Ok(s) => s,
            Err(e) => {
                ev!("mdns", "warn", "mDNS listener {label} unavailable: {e}");
                continue;
            }
        };
        let (stop, stats, own, phone, on_qs_query) = (
            stop.clone(),
            stats.clone(),
            own.clone(),
            phone.clone(),
            on_qs_query.clone(),
        );
        std::thread::spawn(move || {
            let sock: std::net::UdpSocket = sock.into();
            let mut buf = [0u8; 9000];
            while !stop.load(Ordering::Relaxed) {
                let (n, from) = match sock.recv_from(&mut buf) {
                    Ok(x) => x,
                    Err(_) => continue,
                };
                let Some(p) = parse(&buf[..n]) else { continue };
                let ip = match from.ip() {
                    IpAddr::V6(v6) => v6
                        .to_ipv4_mapped()
                        .map(IpAddr::V4)
                        .unwrap_or(IpAddr::V6(v6)),
                    v4 => v4,
                };
                let ours = own.contains(&ip);
                let from_phone = phone.lock().unwrap().is_some_and(|p| p == ip);
                let qs = is_quick_share(&p);
                if !qs && !from_phone {
                    continue;
                }
                let mut s = stats.lock().unwrap();
                if from_phone {
                    s.phone_packets += 1;
                }
                if qs {
                    if !p.response && !p.questions.is_empty() && !ours {
                        s.qs_queries_from_others += 1;
                        if p.questions.iter().any(|q| q.unicast) {
                            s.qs_queries_unicast += 1;
                        }
                        if !s.askers.contains(&ip.to_string()) {
                            s.askers.push(ip.to_string());
                        }
                        drop(s);
                        on_qs_query(ip);
                    } else if p.response && ours {
                        s.qs_answers_from_us += 1;
                    } else if p.response {
                        s.qs_answers_from_others += 1;
                    }
                }
                let who = if ours {
                    "this computer".to_string()
                } else if from_phone {
                    format!("PHONE {ip}")
                } else {
                    ip.to_string()
                };
                let kind = if p.response { "answer" } else { "query" };
                ev!(
                    "mdns",
                    if ours { "debug" } else { "info" },
                    "{kind} from {who} → {from}: {}",
                    describe(&p)
                );
            }
        });
    }
    Sniffer { stop, stats }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_ptr_query_with_qu() {
        let mut pkt = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in ["_FC9F5ED42C8A", "_tcp", "local"] {
            pkt.push(label.len() as u8);
            pkt.extend_from_slice(label.as_bytes());
        }
        pkt.extend_from_slice(&[0, 0, 12, 0x80, 1]);
        let p = parse(&pkt).unwrap();
        assert!(!p.response);
        assert!(p.questions[0].unicast);
        assert!(is_quick_share(&p));
        assert_eq!(describe(&p), "Q PTR? _FC9F5ED42C8A._tcp.local (QU)");
    }
}
