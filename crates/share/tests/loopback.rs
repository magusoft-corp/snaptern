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
