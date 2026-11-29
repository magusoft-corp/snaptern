//! End to end: Snaptern sends to Snaptern's own receiver over 127.0.0.1 with the full
//! Quick Share protocol (handshake, encryption, payloads) and the files arrive intact.

use snaptern_share::{
    DeviceInfo, DeviceKind, ReceiveEvent, Receiver, ReceiverConfig, SendEvent, send_files,
};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver as Rx, channel};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(20);

fn device(name: &str, kind: DeviceKind) -> DeviceInfo {
    DeviceInfo {
        name: name.into(),
        kind,
    }
}

fn start_receiver(dir: PathBuf) -> (Receiver, Rx<ReceiveEvent>, SocketAddr) {
    let (tx, rx) = channel();
    let mut config = ReceiverConfig::new(device("Desk PC", DeviceKind::Laptop), dir);
    config.advertise = false;
    config.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    config.port = 0;
    let receiver = Receiver::start(config, move |e| {
        let _ = tx.send(e);
    })
    .unwrap();
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), receiver.port());
    (receiver, rx, addr)
}

fn send(addr: SocketAddr, files: Vec<PathBuf>) -> (snaptern_share::Transfer, Rx<SendEvent>) {
    let (tx, rx) = channel();
    let transfer = send_files(
        vec![addr],
        device("Pixel 9", DeviceKind::Phone),
        device("Desk PC", DeviceKind::Laptop),
        files,
        move |e| {
            let _ = tx.send(e);
        },
    );
    (transfer, rx)
}

/// Waits for the first event `pick` accepts, skipping the others.
fn wait_for<E: std::fmt::Debug, T>(rx: &Rx<E>, mut pick: impl FnMut(E) -> Option<T>) -> T {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let event = rx
            .recv_timeout(left)
            .expect("timed out waiting for an event");
        if let Some(t) = pick(event) {
            return t;
        }
    }
}

fn pseudo_random(len: usize, seed: u32) -> Vec<u8> {
    let mut x = seed;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

#[test]
fn files_arrive_bit_identical() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    // Several chunks, an exact chunk multiple, a tiny file and an empty one.
    let contents = [
        ("recording.mp4", pseudo_random(3 * 1024 * 1024 + 12_345, 1)),
        ("block.bin", pseudo_random(512 * 1024, 2)),
        ("shot.png", pseudo_random(321, 3)),
        ("empty.txt", Vec::new()),
    ];
    let mut files = Vec::new();
    for (name, data) in &contents {
        let p = src.path().join(name);
        std::fs::write(&p, data).unwrap();
        files.push(p);
    }
    // A name that is already taken in the destination gets a number.
    std::fs::write(dst.path().join("shot.png"), b"old").unwrap();

    let (receiver, events, addr) = start_receiver(dst.path().to_path_buf());
    let (_transfer, sent) = send(addr, files);

    let request = wait_for(&events, |e| match e {
        ReceiveEvent::Request(r) => Some(r),
        _ => None,
    });
    assert_eq!(request.from.name, "Pixel 9");
    assert_eq!(request.from.kind, DeviceKind::Phone);
    assert_eq!(request.pin.len(), 4);
    let names: Vec<&str> = request.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(
        names,
        ["recording.mp4", "block.bin", "shot.png", "empty.txt"]
    );
    assert_eq!(request.files[0].size, contents[0].1.len() as u64);
    assert_eq!(request.files[0].mime, "video/mp4");
    assert_eq!(request.files[2].mime, "image/png");

    let pin = wait_for(&sent, |e| match e {
        SendEvent::WaitingForAccept { pin } => Some(pin),
        _ => None,
    });
    assert_eq!(pin, request.pin, "both sides must show the same PIN");

    receiver.respond(request.id, true);
    let paths = wait_for(&events, |e| match e {
        ReceiveEvent::Received { paths, .. } => Some(paths),
        ReceiveEvent::Failed { error, .. } => panic!("receive failed: {error}"),
        _ => None,
    });
    let end = wait_for(&sent, |e| match e {
        SendEvent::Sending { .. } | SendEvent::Connecting => None,
        other => Some(other),
    });
    assert_eq!(end, SendEvent::Sent);

    assert_eq!(paths.len(), 4);
    for (path, (name, data)) in paths.iter().zip(&contents) {
        let expected_name = if *name == "shot.png" {
            "shot (2).png"
        } else {
            name
        };
        assert_eq!(path.file_name().unwrap(), expected_name);
        assert_eq!(&std::fs::read(path).unwrap(), data, "{name} differs");
    }
    assert_eq!(std::fs::read(dst.path().join("shot.png")).unwrap(), b"old");
}

#[test]
fn declining_tells_the_sender_and_writes_nothing() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let file = src.path().join("secret.png");
    std::fs::write(&file, b"pixels").unwrap();
    let (receiver, events, addr) = start_receiver(dst.path().to_path_buf());
    let (_transfer, sent) = send(addr, vec![file]);
    let request = wait_for(&events, |e| match e {
        ReceiveEvent::Request(r) => Some(r),
        _ => None,
    });
    receiver.respond(request.id, false);
    let end = wait_for(&sent, |e| match e {
        SendEvent::Connecting | SendEvent::WaitingForAccept { .. } => None,
        other => Some(other),
    });
    assert!(matches!(end, SendEvent::Declined(_)), "got {end:?}");
    assert_eq!(std::fs::read_dir(dst.path()).unwrap().count(), 0);
}

#[test]
fn sender_cancel_reaches_the_receiver() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let file = src.path().join("clip.mp4");
    std::fs::write(&file, pseudo_random(1000, 9)).unwrap();
    let (_receiver, events, addr) = start_receiver(dst.path().to_path_buf());
    let (transfer, sent) = send(addr, vec![file]);
    wait_for(&events, |e| match e {
        ReceiveEvent::Request(r) => Some(r),
        _ => None,
    });
    transfer.cancel();
    let end = wait_for(&sent, |e| match e {
        SendEvent::Connecting | SendEvent::WaitingForAccept { .. } => None,
        other => Some(other),
    });
    assert_eq!(end, SendEvent::Cancelled);
    let failed = wait_for(&events, |e| match e {
        ReceiveEvent::Failed { error, .. } => Some(error),
        _ => None,
    });
    assert!(!failed.is_empty());
    assert_eq!(std::fs::read_dir(dst.path()).unwrap().count(), 0);
}

#[test]
fn nobody_listening_fails_quickly() {
    // Bind and drop to find a free port nobody listens on.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let src = tempfile::tempdir().unwrap();
    let file = src.path().join("a.png");
    std::fs::write(&file, b"x").unwrap();
    let (_t, sent) = send(SocketAddr::from(([127, 0, 0, 1], port)), vec![file]);
    let end = wait_for(&sent, |e| match e {
        SendEvent::Connecting => None,
        other => Some(other),
    });
    assert!(matches!(end, SendEvent::Failed(_)), "got {end:?}");
}

#[test]
fn garbage_does_not_crash_the_receiver() {
    use std::io::Write;
    let dst = tempfile::tempdir().unwrap();
    let (_receiver, events, addr) = start_receiver(dst.path().to_path_buf());
    for junk in [
        &b"GET / HTTP/1.1\r\n\r\n"[..],
        &[0, 0, 0, 3, 1, 2, 3],
        &[0xff; 8],
    ] {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        let _ = s.write_all(junk);
    }
    // Still serves a real transfer afterwards.
    let src = tempfile::tempdir().unwrap();
    let file = src.path().join("ok.png");
    std::fs::write(&file, b"fine").unwrap();
    let (_t, _sent) = send(addr, vec![file]);
    let request = wait_for(&events, |e| match e {
        ReceiveEvent::Request(r) => Some(r),
        _ => None,
    });
    assert_eq!(request.files[0].name, "ok.png");
}

/// Announces a receiver over mDNS and finds it again. Needs multicast on a network
/// interface, which CI containers often lack: run with `cargo test -- --ignored`.
#[test]
#[ignore]
fn discovery_finds_an_advertised_receiver() {
    let dst = tempfile::tempdir().unwrap();
    let (tx, rx) = channel();
    let config = ReceiverConfig::new(
        device("Snaptern mDNS test", DeviceKind::Laptop),
        dst.path().to_path_buf(),
    );
    let receiver = Receiver::start(config, |_| {}).unwrap();
    let own = receiver.endpoint_id();
    let _discovery = snaptern_share::discover(move |e| {
        let _ = tx.send(e);
    })
    .unwrap();
    let peer = wait_for(&rx, |e| match e {
        snaptern_share::DiscoveryEvent::Found(p) if p.id == own => Some(p),
        _ => None,
    });
    assert_eq!(peer.device.name, "Snaptern mDNS test");
    assert_eq!(peer.addrs[0].port(), receiver.port());
}

/// Accepts one transfer of `name` into `receiver` and waits until both sides finish.
fn transfer_once(receiver: &Receiver, events: &Rx<ReceiveEvent>, addr: SocketAddr, name: &str) {
    let src = tempfile::tempdir().unwrap();
    let file = src.path().join(name);
    std::fs::write(&file, name.as_bytes()).unwrap();
    let (_t, sent) = send(addr, vec![file]);
    let request = wait_for(events, |e| match e {
        ReceiveEvent::Request(r) => Some(r),
        _ => None,
    });
    receiver.respond(request.id, true);
    let paths = wait_for(events, |e| match e {
        ReceiveEvent::Received { paths, .. } => Some(paths),
        ReceiveEvent::Failed { error, .. } => panic!("receive failed: {error}"),
        _ => None,
    });
    assert_eq!(std::fs::read(&paths[0]).unwrap(), name.as_bytes());
    let end = wait_for(&sent, |e| match e {
        SendEvent::Sending { .. } | SendEvent::Connecting | SendEvent::WaitingForAccept { .. } => {
            None
        }
        other => Some(other),
    });
    assert_eq!(end, SendEvent::Sent);
}

#[test]
fn one_receiver_takes_transfer_after_transfer() {
    let dst = tempfile::tempdir().unwrap();
    let (receiver, events, addr) = start_receiver(dst.path().to_path_buf());
    for name in ["first.png", "second.png", "third.png"] {
        transfer_once(&receiver, &events, addr, name);
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn quiet_config(dir: &std::path::Path) -> ReceiverConfig {
    let mut config = ReceiverConfig::new(device("Desk PC", DeviceKind::Laptop), dir.into());
    config.advertise = false;
    config
}

#[test]
fn default_listener_takes_ipv4_and_ipv6() {
    let dst = tempfile::tempdir().unwrap();
    let mut config = quiet_config(dst.path());
    config.port = 0;
    let receiver = Receiver::start(config, |_| {}).unwrap();
    let port = receiver.port();
    std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("IPv4");
    // mDNS announces IPv6 addresses too, so they must reach the listener.
    if std::net::TcpListener::bind("[::1]:0").is_ok() {
        std::net::TcpStream::connect((std::net::Ipv6Addr::LOCALHOST, port)).expect("IPv6");
    }
}

#[test]
fn restarting_keeps_port_and_identity() {
    let dst = tempfile::tempdir().unwrap();
    let port = free_port();
    let mut config = quiet_config(dst.path());
    config.port = port;
    let first = Receiver::start(config.clone(), |_| {}).unwrap();
    let id = first.endpoint_id();
    assert_eq!(first.port(), port);
    drop(first);
    // Turned off and on again: a firewall rule for the port and devices that saw this
    // computer before still match.
    let second = Receiver::start(config.clone(), |_| {}).unwrap();
    assert_eq!(second.port(), port);
    assert_eq!(second.endpoint_id(), id);
    // A taken port is not fatal: another one is picked.
    let third = Receiver::start(config, |_| {}).unwrap();
    assert_ne!(third.port(), port);
}

#[test]
fn retired_receiver_refuses_new_senders_but_finishes_answered_ones() {
    let dst = tempfile::tempdir().unwrap();
    let (receiver, events, addr) = start_receiver(dst.path().to_path_buf());
    let src = tempfile::tempdir().unwrap();
    let file = src.path().join("late.png");
    std::fs::write(&file, b"late").unwrap();
    let (_t, sent) = send(addr, vec![file]);
    let request = wait_for(&events, |e| match e {
        ReceiveEvent::Request(r) => Some(r),
        _ => None,
    });
    receiver.retire();
    assert!(std::net::TcpStream::connect(addr).is_err());
    receiver.respond(request.id, true);
    wait_for(&events, |e| match e {
        ReceiveEvent::Received { .. } => Some(()),
        ReceiveEvent::Failed { error, .. } => panic!("receive failed: {error}"),
        _ => None,
    });
    let end = wait_for(&sent, |e| match e {
        SendEvent::Sending { .. } | SendEvent::Connecting | SendEvent::WaitingForAccept { .. } => {
            None
        }
        other => Some(other),
    });
    assert_eq!(end, SendEvent::Sent);
}

/// A receiver keeps announcing itself instead of once, and a fresh search still finds it
/// after transfers. Needs multicast: run with `cargo test -- --ignored`.
#[test]
#[ignore]
fn advertised_receiver_stays_discoverable() {
    use socket2::{Domain, Protocol, Socket, Type};
    let group = Ipv4Addr::new(224, 0, 0, 251);
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).unwrap();
    socket.set_reuse_address(true).unwrap();
    #[cfg(unix)]
    socket.set_reuse_port(true).unwrap();
    socket
        .bind(&SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 5353).into())
        .unwrap();
    socket
        .join_multicast_v4(&group, &Ipv4Addr::UNSPECIFIED)
        .unwrap();
    let socket: std::net::UdpSocket = socket.into();
    socket
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();

    let dst = tempfile::tempdir().unwrap();
    let (tx, events) = channel();
    let mut config = ReceiverConfig::new(
        device("Snaptern mDNS test", DeviceKind::Laptop),
        dst.path().to_path_buf(),
    );
    config.port = 0;
    let receiver = Receiver::start(config, move |e| {
        let _ = tx.send(e);
    })
    .unwrap();
    let host = format!("snaptern-{}", receiver.endpoint_id().to_ascii_lowercase());
    let started = std::time::Instant::now();
    let mut announcements = 0;
    let mut buf = [0u8; 9000];
    while started.elapsed() < Duration::from_secs(7) {
        let Ok(n) = socket.recv(&mut buf) else {
            continue;
        };
        let packet = &buf[..n];
        let response = n > 2 && packet[2] & 0x80 != 0;
        if response && packet.windows(host.len()).any(|w| w == host.as_bytes()) {
            announcements += 1;
        }
    }
    assert!(announcements >= 3, "only {announcements} announcements");

    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), receiver.port());
    for name in ["one.png", "two.png"] {
        transfer_once(&receiver, &events, addr, name);
        let (found_tx, found) = channel();
        let own = receiver.endpoint_id();
        let _discovery = snaptern_share::discover(move |e| {
            let _ = found_tx.send(e);
        })
        .unwrap();
        wait_for(&found, |e| match e {
            snaptern_share::DiscoveryEvent::Found(p) if p.id == own => Some(()),
            _ => None,
        });
    }
}

#[test]
fn request_ids_differ_between_receivers() {
    let a_dir = tempfile::tempdir().unwrap();
    let b_dir = tempfile::tempdir().unwrap();
    let (_a, a_events, a_addr) = start_receiver(a_dir.path().to_path_buf());
    let (_b, b_events, b_addr) = start_receiver(b_dir.path().to_path_buf());
    let src = tempfile::tempdir().unwrap();
    let file = src.path().join("x.png");
    std::fs::write(&file, b"x").unwrap();
    let (_ta, _) = send(a_addr, vec![file.clone()]);
    let (_tb, _) = send(b_addr, vec![file]);
    let id = |rx: &Rx<ReceiveEvent>| {
        wait_for(rx, |e| match e {
            ReceiveEvent::Request(r) => Some(r.id),
            _ => None,
        })
    };
    // The app tells panels apart by ID, also across receivers turned off and on.
    assert_ne!(id(&a_events), id(&b_events));
}

#[test]
fn port_taken_on_ipv6_is_not_shared_on_ipv4() {
    use socket2::{Domain, Protocol, Socket, Type};
    let other = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP)).unwrap();
    other.set_only_v6(true).unwrap();
    if other
        .bind(&SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED), 0).into())
        .is_err()
    {
        return; // No IPv6 here.
    }
    other.listen(1).unwrap();
    let port = other.local_addr().unwrap().as_socket().unwrap().port();
    let dst = tempfile::tempdir().unwrap();
    let mut config = quiet_config(dst.path());
    config.port = port;
    let receiver = Receiver::start(config, |_| {}).unwrap();
    assert_ne!(receiver.port(), port);
}

/// Splits a page address into (host, path) for raw requests.
fn split_url(url: &str) -> (String, String) {
    let rest = url.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    (host.to_string(), format!("/{path}"))
}

/// Sends `head` (request line and headers, without the blank line) and `body`; returns the
/// response head and body.
fn http(host: &str, head: &str, body: &[u8]) -> (String, Vec<u8>) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(host).unwrap();
    let _ = s.write_all(format!("{head}\r\n\r\n").as_bytes());
    let _ = s.write_all(body);
    // Done sending, like a browser that was closed mid-upload.
    let _ = s.shutdown(std::net::Shutdown::Write);
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let split = out
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(out.len());
    let head = String::from_utf8_lossy(&out[..split]).into_owned();
    (head, out.get(split + 4..).unwrap_or_default().to_vec())
}

fn http_get(host: &str, path: &str, extra: &str) -> (String, Vec<u8>) {
    http(
        host,
        &format!("GET {path} HTTP/1.1\r\nHost: {host}{extra}"),
        b"",
    )
}

#[test]
fn browsers_can_download_shared_files() {
    if snaptern_share::lan_address().is_none() {
        return; // No network here.
    }
    let src = tempfile::tempdir().unwrap();
    let file = src.path().join("Screenshot 1.png");
    let data = pseudo_random(200_000, 9);
    std::fs::write(&file, &data).unwrap();
    let (tx, events) = channel();
    let web = snaptern_share::serve_files(vec![file], move |e| {
        let _ = tx.send(e);
    })
    .unwrap();
    let (host, base) = split_url(web.url());
    assert!(!web.host().contains(&base[1..]), "logs never see the token");

    let (head, page) = http_get(&host, &base, "");
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(head.contains("Referrer-Policy: no-referrer"));
    let page = String::from_utf8(page).unwrap();
    assert!(page.contains("Screenshot 1.png"));
    assert!(page.contains("f/0/Screenshot%201.png"));

    // A partial download isn't reported as downloaded.
    let (head, body) = http_get(&host, &format!("{base}f/0/x"), "\r\nRange: bytes=-10");
    assert!(head.starts_with("HTTP/1.1 206"), "{head}");
    assert_eq!(body, &data[data.len() - 10..]);
    let (head, body) = http_get(&host, &format!("{base}f/0/x"), "\r\nRange: bytes=10-19");
    assert!(head.contains("Content-Range: bytes 10-19/200000"), "{head}");
    assert_eq!(body, &data[10..20]);
    // Unknown units are ignored.
    let (head, body) = http_get(&host, &format!("{base}f/0/x"), "\r\nRange: items=1-2");
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(body.len(), data.len());
    let name = wait_for(&events, |e| match e {
        snaptern_share::WebEvent::Downloaded { name, .. } => Some(name),
        _ => None,
    });
    assert_eq!(name, "Screenshot 1.png");
    assert!(
        events
            .try_iter()
            .all(|e| !matches!(e, snaptern_share::WebEvent::Downloaded { .. })),
        "only the full download counts"
    );

    // Nothing without the token, or for another host name (DNS rebinding).
    let (head, _) = http_get(&host, "/f/0/x", "");
    assert!(head.starts_with("HTTP/1.1 404"), "{head}");
    let (head, _) = http_get(&host, &format!("{base}f/7/x"), "");
    assert!(head.starts_with("HTTP/1.1 404"), "{head}");
    let (head, _) = http(
        &host,
        &format!("GET {base} HTTP/1.1\r\nHost: evil.example:47824"),
        b"",
    );
    assert!(head.starts_with("HTTP/1.1 400"), "{head}");

    // Endless headers are cut off.
    let junk = format!(
        "GET {base} HTTP/1.1\r\nHost: {host}\r\nX: {}",
        "a".repeat(40_000)
    );
    let (head, _) = http(&host, &junk, b"");
    assert!(!head.starts_with("HTTP/1.1 200"), "{head}");
}

#[test]
fn browsers_can_upload_files() {
    if snaptern_share::lan_address().is_none() {
        return;
    }
    let dst = tempfile::tempdir().unwrap();
    std::fs::write(dst.path().join("IMG 0001.HEIC"), b"old").unwrap();
    let (tx, events) = channel();
    let web = snaptern_share::receive_files(dst.path().to_path_buf(), move |e| {
        let _ = tx.send(e);
    })
    .unwrap();
    let (host, base) = split_url(web.url());

    let (head, page) = http_get(&host, &base, "");
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(String::from_utf8_lossy(&page).contains("Choose Files"));

    let data = pseudo_random(300_000, 4);
    let up = |extra: &str, body: &[u8]| {
        http(
            &host,
            &format!(
                "POST {base}up?name=..%2F..%2FIMG%200001.HEIC HTTP/1.1\r\nHost: {host}{extra}"
            ),
            body,
        )
        .0
    };
    let len = format!("\r\nContent-Length: {}", data.len());
    // A form on another website can't add the page's header.
    assert!(up(&len, &data).starts_with("HTTP/1.1 403"));
    let ok = up(&format!("{len}\r\nX-Snaptern-Upload: 1"), &data);
    assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
    let saved = wait_for(&events, |e| match e {
        snaptern_share::WebEvent::Received { path, .. } => Some(path),
        _ => None,
    });
    // Folders in the name are dropped and a taken name gets a number.
    assert_eq!(saved, dst.path().join("IMG 0001 (2).HEIC"));
    assert_eq!(std::fs::read(&saved).unwrap(), data);

    // Ambiguous or unsupported bodies are refused before anything is written.
    let two = up(
        "\r\nX-Snaptern-Upload: 1\r\nContent-Length: 1\r\nContent-Length: 2",
        b"xx",
    );
    assert!(two.starts_with("HTTP/1.1 411"), "{two}");
    let chunked = up(
        "\r\nX-Snaptern-Upload: 1\r\nTransfer-Encoding: chunked",
        b"0\r\n\r\n",
    );
    assert!(chunked.starts_with("HTTP/1.1 501"), "{chunked}");
    // An upload cut short leaves nothing behind.
    let short = up(
        "\r\nX-Snaptern-Upload: 1\r\nContent-Length: 1000",
        b"only a bit",
    );
    assert!(!short.starts_with("HTTP/1.1 200"), "{short}");
    let mut names: Vec<_> = std::fs::read_dir(dst.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["IMG 0001 (2).HEIC", "IMG 0001.HEIC"]);

    // A download page doesn't take uploads.
    let web2 = snaptern_share::serve_files(Vec::new(), |_| {}).unwrap();
    let (host2, base2) = split_url(web2.url());
    let (head, _) = http(
        &host2,
        &format!(
            "POST {base2}up?name=a HTTP/1.1\r\nHost: {host2}\r\nX-Snaptern-Upload: 1\r\nContent-Length: 1"
        ),
        b"x",
    );
    assert!(head.starts_with("HTTP/1.1 404"), "{head}");
}
