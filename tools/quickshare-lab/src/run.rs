//! One attempt of a scenario: starts the monitors and the engine, collects milestones and
//! writes `summary.json` when stopped.

use crate::announce;
use crate::ble;
use crate::dns;
use crate::env;
use crate::ev;
use crate::events::{now_ms, rec};
use crate::scenarios::{Announce, Direction, Engine, Payload, Scenario, Wake};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use snaptern_share::{
    DeviceInfo, DeviceKind, DiscoveryEvent, ReceiveEvent, Receiver, ReceiverConfig, SendEvent,
    Transfer,
};
use std::any::Any;
use std::io::{BufRead, BufReader, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Setup {
    pub phone_model: String,
    pub android: String,
    pub phone_ip: String,
    /// Part of the phone's Quick Share name, to pick it when sending.
    pub phone_name: String,
    pub notes: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Milestones {
    pub ready_ms: Option<u64>,
    pub phone_beacon_ms: Option<u64>,
    pub phone_query_ms: Option<u64>,
    pub discovered_ms: Option<u64>,
    pub discovered: Vec<String>,
    pub hidden: Vec<String>,
    pub request_ms: Option<u64>,
    pub pin: Option<String>,
    pub files: Vec<String>,
    pub accepted_ms: Option<u64>,
    pub done_ms: Option<u64>,
    pub bytes: u64,
    pub total: u64,
    pub outcome: String,
    pub error: Option<String>,
    pub phone_ip: Option<String>,
}

type Shared = Arc<Mutex<Milestones>>;

fn t() -> u64 {
    rec().elapsed_ms()
}

fn set_once(slot: &mut Option<u64>) {
    if slot.is_none() {
        *slot = Some(t());
    }
}

pub struct Run {
    pub scenario: &'static Scenario,
    pub attempt: u32,
    pub dir: PathBuf,
    pub device_name: String,
    pub started_wall: u64,
    pub ms: Shared,
    stop: Arc<AtomicBool>,
    wifi_drops: Arc<AtomicU32>,
    transfer: Arc<Mutex<Option<Transfer>>>,
    guards: Vec<Box<dyn Any + Send>>,
    sniffer: Option<dns::Sniffer>,
    scanner: Option<ble::Scanner>,
    child: Option<Child>,
    started: Instant,
}

struct Kick(Mutex<Option<Sender<()>>>);

pub fn rqs_driver() -> PathBuf {
    if let Some(p) = std::env::var_os("QS_LAB_RQS") {
        return p.into();
    }
    let next_to_exe = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("rqs-driver")));
    match next_to_exe {
        Some(p) if p.exists() => p,
        _ => PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/rqs-driver/target/release/rqs-driver"
        )),
    }
}

/// A test file: a small PNG drawn here, or 150 MB of pseudo-random data.
pub fn test_file(root: &Path, payload: Payload) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(root)?;
    match payload {
        Payload::Large => {
            let p = root.join("qslab-150MB.bin");
            if p.metadata().map(|m| m.len()).unwrap_or(0) != 150 * 1024 * 1024 {
                let mut f = std::io::BufWriter::new(std::fs::File::create(&p)?);
                let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
                let mut buf = vec![0u8; 1 << 20];
                for _ in 0..150 {
                    for c in buf.chunks_mut(8) {
                        x ^= x << 13;
                        x ^= x >> 7;
                        x ^= x << 17;
                        c.copy_from_slice(&x.to_le_bytes()[..c.len()]);
                    }
                    f.write_all(&buf)?;
                }
            }
            Ok(p)
        }
        _ => {
            let p = root.join("qslab-test.png");
            if !p.exists() {
                std::fs::write(&p, crate::png::gradient(400, 260))?;
            }
            Ok(p)
        }
    }
}

impl Run {
    pub fn start(
        scenario: &'static Scenario,
        attempt: u32,
        session: &Path,
        setup: &Setup,
    ) -> Result<Run, String> {
        let dir = session.join(format!("{}-a{}", scenario.id, attempt));
        std::fs::create_dir_all(dir.join("received")).map_err(|e| e.to_string())?;
        rec()
            .begin(&dir.join("events.jsonl"))
            .map_err(|e| e.to_string())?;
        let device_name = format!("QS Lab {}", scenario.id);
        ev!(
            "lab",
            "milestone",
            "start {} attempt {} - '{}' - this computer appears as '{}'",
            scenario.id,
            attempt,
            scenario.title,
            device_name
        );
        {
            let path = dir.join("env.json");
            std::thread::spawn(move || {
                let _ = std::fs::write(
                    path,
                    serde_json::to_vec_pretty(&env::snapshot()).unwrap_or_default(),
                );
            });
        }
        let net = env::net();
        ev!(
            "lab",
            "info",
            "network: default interface {:?} {:?}, real IPv4 {:?}",
            net.iface,
            net.ip,
            net.v4
        );

        let ms: Shared = Arc::new(Mutex::new(Milestones {
            outcome: "running".into(),
            ..Default::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let wifi_drops = Arc::new(AtomicU32::new(0));
        let mut guards: Vec<Box<dyn Any + Send>> = Vec::new();

        if let Some(iface) = &net.iface {
            guards.push(Box::new(env::start_capture(&dir, iface)));
        }

        // Phone IP: given, or learned from the first device asking for Quick Share.
        let phone: Arc<Mutex<Option<IpAddr>>> =
            Arc::new(Mutex::new(setup.phone_ip.trim().parse().ok()));
        if let Some(ip) = *phone.lock().unwrap() {
            ms.lock().unwrap().phone_ip = Some(ip.to_string());
            env::ping_watch(ip, stop.clone(), wifi_drops.clone());
        }
        let on_query: Arc<dyn Fn(IpAddr) + Send + Sync> = {
            let (phone, ms, stop, drops) =
                (phone.clone(), ms.clone(), stop.clone(), wifi_drops.clone());
            Arc::new(move |ip| {
                set_once(&mut ms.lock().unwrap().phone_query_ms);
                let mut p = phone.lock().unwrap();
                if p.is_none() {
                    *p = Some(ip);
                    ms.lock().unwrap().phone_ip = Some(ip.to_string());
                    ev!(
                        "lab",
                        "milestone",
                        "phone IP learned from its mDNS query: {ip}"
                    );
                    env::ping_watch(ip, stop.clone(), drops.clone());
                }
            })
        };
        let sniffer = dns::start(
            net.v4.clone(),
            net.v6_ifindexes.clone(),
            net.own.clone(),
            phone,
            on_query,
        );

        let kick = Arc::new(Kick(Mutex::new(None)));
        let on_beacon: Arc<dyn Fn(&str) + Send + Sync> = {
            let (ms, kick) = (ms.clone(), kick.clone());
            Arc::new(move |_addr| {
                set_once(&mut ms.lock().unwrap().phone_beacon_ms);
                if let Some(k) = kick.0.lock().unwrap().as_ref() {
                    let _ = k.send(());
                }
            })
        };
        let scanner = match ble::scan(on_beacon) {
            Ok(s) => Some(s),
            Err(e) => {
                ev!("ble", "warn", "no Bluetooth scan: {e}");
                None
            }
        };

        let device = DeviceInfo {
            name: device_name.clone(),
            kind: DeviceKind::Laptop,
        };
        let transfer: Arc<Mutex<Option<Transfer>>> = Arc::new(Mutex::new(None));
        let mut child = None;

        match (scenario.direction, scenario.engine) {
            (Direction::Receive, Engine::Snaptern) => {
                let mut cfg = ReceiverConfig::new(device.clone(), dir.join("received"));
                cfg.advertise = scenario.announce == Announce::Builtin;
                // Weak: the receiver owns this callback, so a strong reference would keep it (and its
                // announcement) alive after the attempt stops.
                let cell: Arc<OnceLock<Weak<Receiver>>> = Arc::new(OnceLock::new());
                let (c, m, delay) = (cell.clone(), ms.clone(), scenario.accept_delay);
                let receiver = Receiver::start(cfg, move |e| on_receive(e, &c, &m, delay))
                    .map_err(|e| e.to_string())?;
                let receiver = Arc::new(receiver);
                let _ = cell.set(Arc::downgrade(&receiver));
                ev!(
                    "lab",
                    "info",
                    "Snaptern receiver on port {} endpoint {}",
                    receiver.port(),
                    receiver.endpoint_id()
                );
                match scenario.announce {
                    Announce::WifiOnly => {
                        let (Some(iface), Some(ip)) = (&net.iface, net.ip) else {
                            return Err("no Wi-Fi IPv4 address".into());
                        };
                        let (tx, rx) = std::sync::mpsc::channel();
                        *kick.0.lock().unwrap() = Some(tx);
                        guards.push(Box::new(announce::wifi_only(
                            &receiver.endpoint_id(),
                            &device,
                            receiver.port(),
                            iface,
                            ip,
                            rx,
                        )?));
                    }
                    Announce::Avahi => {
                        guards.push(Box::new(announce::avahi(
                            &receiver.endpoint_id(),
                            &device,
                            receiver.port(),
                            net.ifindex,
                        )?));
                    }
                    _ => {}
                }
                guards.push(Box::new(receiver));
            }
            (Direction::Send, Engine::Snaptern) => {
                let file = test_file(&session.join("files"), scenario.payload)
                    .map_err(|e| e.to_string())?;
                match scenario.wake {
                    Wake::Snaptern => match snaptern_share::wake_nearby_devices() {
                        Ok(w) => {
                            ev!(
                                "ble",
                                "info",
                                "Snaptern wake-up advertising on {}",
                                w.adapter()
                            );
                            guards.push(Box::new(w));
                        }
                        Err(e) => ev!("ble", "warn", "Snaptern wake-up failed: {e}"),
                    },
                    Wake::Slow => match ble::advertise_slow() {
                        Ok(a) => guards.push(Box::new(a)),
                        Err(e) => ev!("ble", "warn", "old-style wake-up failed: {e}"),
                    },
                    Wake::Aggressive => match ble::advertise_aggressive() {
                        Ok(a) => guards.push(Box::new(a)),
                        Err(e) => ev!("ble", "warn", "aggressive wake-up failed: {e}"),
                    },
                    _ => {}
                }
                let target = setup.phone_name.trim().to_lowercase();
                let (m, tr) = (ms.clone(), transfer.clone());
                let me = device.clone();
                let own = net.own.clone();
                let discovery = snaptern_share::discover(move |e| {
                    on_discovery(e, &m, &tr, &target, &me, &file, &own);
                })
                .map_err(|e| e.to_string())?;
                guards.push(Box::new(discovery));
            }
            (dir_, Engine::Rquickshare) => {
                let mut cmd = Command::new(rqs_driver());
                if dir_ == Direction::Receive {
                    cmd.args([
                        "receive",
                        "--port",
                        "47824",
                        "--accept-delay",
                        &scenario.accept_delay.to_string(),
                        "--dir",
                    ])
                    .arg(dir.join("received"));
                } else {
                    let file = test_file(&session.join("files"), scenario.payload)
                        .map_err(|e| e.to_string())?;
                    cmd.args(["send", "--target", setup.phone_name.trim(), "--file"])
                        .arg(file);
                }
                cmd.env("RUST_LOG", "TRACE,mdns_sd=INFO,polling=ERROR,neli=ERROR,bluez_async=ERROR,btleplug=INFO,zbus=INFO,tracing=INFO");
                let mut c = cmd
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| format!("rqs-driver ({}): {e}", rqs_driver().display()))?;
                let out = c.stdout.take().unwrap();
                let err = c.stderr.take().unwrap();
                let m = ms.clone();
                std::thread::spawn(move || {
                    for line in BufReader::new(out).lines().map_while(Result::ok) {
                        on_rqs(&line, &m);
                    }
                });
                std::thread::spawn(move || {
                    for line in BufReader::new(err).lines().map_while(Result::ok) {
                        let level = ["ERROR", "WARN", "INFO", "DEBUG", "TRACE"]
                            .iter()
                            .find(|l| line.contains(&format!(" {l} ")))
                            .map(|l| l.to_ascii_lowercase())
                            .unwrap_or_else(|| "debug".into());
                        let level = if level == "info" {
                            "debug".to_string()
                        } else {
                            level
                        };
                        rec().push("rqs-log", &level, line);
                    }
                });
                ev!(
                    "lab",
                    "info",
                    "rquickshare engine started (its own name is this computer's host name)"
                );
                child = Some(c);
            }
            _ => {}
        }
        ms.lock().unwrap().ready_ms = Some(t());
        ev!("lab", "milestone", "ready - do the steps on the phone now");
        Ok(Run {
            scenario,
            attempt,
            dir,
            device_name,
            started_wall: now_ms(),
            ms,
            stop,
            wifi_drops,
            transfer,
            guards,
            sniffer: Some(sniffer),
            scanner,
            child,
            started: Instant::now(),
        })
    }

    pub fn elapsed(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    /// Stops everything and writes `summary.json`.
    pub fn stop(mut self, setup: &Setup) -> Value {
        ev!("lab", "milestone", "stop requested");
        if let Some(t) = self.transfer.lock().unwrap().as_ref() {
            let done = self.ms.lock().unwrap().done_ms.is_some();
            if !done {
                t.cancel();
            }
        }
        if let Some(mut c) = self.child.take() {
            drop(c.stdin.take());
            let until = Instant::now() + Duration::from_secs(4);
            while Instant::now() < until && c.try_wait().ok().flatten().is_none() {
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = c.kill();
            let _ = c.wait();
        }
        while let Some(g) = self.guards.pop() {
            drop(g);
        }
        std::thread::sleep(Duration::from_millis(500));
        self.stop.store(true, Ordering::Relaxed);
        let mdns = self.sniffer.take().map(|s| s.stats.lock().unwrap().clone());
        let ble = self.scanner.take().map(|s| s.stats.lock().unwrap().clone());
        let mut ms = self.ms.lock().unwrap().clone();
        if ms.outcome == "running" {
            ms.outcome = if ms.request_ms.is_some() {
                "incomplete".into()
            } else if ms.discovered_ms.is_some() {
                "no_connection".into()
            } else {
                "no_contact".into()
            };
        }
        ev!("lab", "milestone", "stopped: outcome {}", ms.outcome);
        rec().end();
        let derived = derive(&self.dir.join("events.jsonl"));
        let summary = json!({
            "scenario": self.scenario,
            "attempt": self.attempt,
            "device_name": self.device_name,
            "started_wall": self.started_wall,
            "duration_s": self.started.elapsed().as_secs(),
            "setup": setup,
            "milestones": ms,
            "phone_wifi_drops": self.wifi_drops.load(Ordering::Relaxed),
            "mdns": mdns,
            "ble": ble,
            "derived": derived,
        });
        let _ = std::fs::write(
            self.dir.join("summary.json"),
            serde_json::to_vec_pretty(&summary).unwrap_or_default(),
        );
        summary
    }
}

/// Counts from the event log: connections, frame kinds, warnings.
fn derive(path: &Path) -> Value {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Value::Null;
    };
    let mut first_connection = None;
    let (mut sent, mut recv, mut keepalive_in, mut keepalive_out, mut other_frames) =
        (0, 0, 0, 0, Vec::new());
    let mut problems = Vec::new();
    for line in text.lines() {
        let Ok(e) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let msg = e["msg"].as_str().unwrap_or("");
        let level = e["level"].as_str().unwrap_or("");
        let tm = e["t"].as_u64();
        if msg.starts_with("nearby: connection ") || msg.starts_with("nearby: connected to") {
            first_connection = first_connection.or(tm);
        }
        if e["src"] == "wire" {
            if msg.starts_with("send") {
                sent += 1;
                if msg.contains("KeepAlive") {
                    keepalive_out += 1;
                }
            } else if msg.starts_with("recv") {
                recv += 1;
                if msg.contains("KeepAlive") {
                    keepalive_in += 1;
                }
                if msg.contains("Other(") && other_frames.len() < 20 {
                    other_frames.push(msg.to_string());
                }
            }
        }
        if matches!(level, "warn" | "error") && problems.len() < 30 {
            problems.push(format!(
                "{} [{}] {}",
                tm.unwrap_or(0),
                e["src"].as_str().unwrap_or(""),
                msg
            ));
        }
    }
    json!({
        "first_connection_ms": first_connection,
        "frames_sent": sent, "frames_received": recv,
        "keepalives_in": keepalive_in, "keepalives_out": keepalive_out,
        "unknown_frames": other_frames,
        "problems": problems,
    })
}

fn on_receive(e: ReceiveEvent, cell: &Arc<OnceLock<Weak<Receiver>>>, ms: &Shared, delay: u64) {
    match e {
        ReceiveEvent::Request(r) => {
            {
                let mut m = ms.lock().unwrap();
                set_once(&mut m.request_ms);
                m.pin = Some(r.pin.clone());
                m.files = r
                    .files
                    .iter()
                    .map(|f| format!("{} ({} B, {})", f.name, f.size, f.mime))
                    .collect();
                m.total = r.total_size();
            }
            ev!(
                "engine",
                "milestone",
                "REQUEST from '{}' PIN {} files {:?}",
                r.from.name,
                r.pin,
                r.files.iter().map(|f| &f.name).collect::<Vec<_>>()
            );
            let (cell, ms) = (cell.clone(), ms.clone());
            std::thread::spawn(move || {
                if delay > 0 {
                    ev!("engine", "info", "waiting {delay} s before accepting");
                    std::thread::sleep(Duration::from_secs(delay));
                }
                set_once(&mut ms.lock().unwrap().accepted_ms);
                ev!("engine", "milestone", "accepting request {}", r.id);
                if let Some(rx) = cell.get().and_then(Weak::upgrade) {
                    rx.respond(r.id, true);
                }
            });
        }
        ReceiveEvent::Progress {
            received, total, ..
        } => {
            let mut m = ms.lock().unwrap();
            m.bytes = received;
            m.total = total;
        }
        ReceiveEvent::Received { paths, .. } => {
            let mut m = ms.lock().unwrap();
            set_once(&mut m.done_ms);
            m.outcome = "success".into();
            ev!("engine", "milestone", "RECEIVED {:?}", paths);
        }
        ReceiveEvent::Failed { error, .. } => {
            let mut m = ms.lock().unwrap();
            if m.outcome != "success" {
                m.outcome = "failed".into();
                m.error = Some(error.clone());
            }
            ev!("engine", "milestone", "FAILED: {error}");
        }
    }
}

fn on_discovery(
    e: DiscoveryEvent,
    ms: &Shared,
    transfer: &Arc<Mutex<Option<Transfer>>>,
    target: &str,
    me: &DeviceInfo,
    file: &Path,
    own: &[IpAddr],
) {
    match e {
        DiscoveryEvent::Found(peer) if peer.addrs.iter().all(|a| own.contains(&a.ip())) => {
            ev!(
                "engine",
                "info",
                "skipping '{}' [{}]: a receiver on this computer",
                peer.device.name,
                peer.id
            );
        }
        DiscoveryEvent::Found(peer) => {
            {
                let mut m = ms.lock().unwrap();
                set_once(&mut m.discovered_ms);
                m.discovered.push(format!(
                    "{} [{}] {:?}",
                    peer.device.name, peer.id, peer.addrs
                ));
            }
            ev!(
                "engine",
                "milestone",
                "FOUND '{}' ({:?}) id {} at {:?}",
                peer.device.name,
                peer.device.kind,
                peer.id,
                peer.addrs
            );
            let wanted = target.is_empty() || peer.device.name.to_lowercase().contains(target);
            let mut slot = transfer.lock().unwrap();
            if !wanted || slot.is_some() {
                if !wanted {
                    ev!("engine", "info", "not the phone named in setup; ignoring");
                }
                return;
            }
            ev!(
                "engine",
                "milestone",
                "sending {} to '{}'",
                file.display(),
                peer.device.name
            );
            let m = ms.clone();
            *slot = Some(snaptern_share::send_files(
                peer.addrs.clone(),
                me.clone(),
                peer.device.clone(),
                vec![file.to_path_buf()],
                move |e| on_send(e, &m),
            ));
        }
        DiscoveryEvent::Hidden(id) => {
            ms.lock().unwrap().hidden.push(id.clone());
            ev!(
                "engine",
                "milestone",
                "HIDDEN device {id} (visibility Contacts / Your devices - set Everyone)"
            );
        }
        DiscoveryEvent::Lost(id) => ev!("engine", "info", "lost {id}"),
    }
}

fn on_send(e: SendEvent, ms: &Shared) {
    let mut m = ms.lock().unwrap();
    match &e {
        SendEvent::Connecting => {}
        SendEvent::WaitingForAccept { pin } => {
            set_once(&mut m.request_ms);
            m.pin = Some(pin.clone());
            ev!(
                "engine",
                "milestone",
                "CONNECTED - waiting for the phone to accept, PIN {pin}"
            );
        }
        SendEvent::Sending { sent, total } => {
            if m.accepted_ms.is_none() {
                m.accepted_ms = Some(t());
                ev!("engine", "milestone", "phone ACCEPTED - sending");
            }
            m.bytes = *sent;
            m.total = *total;
        }
        SendEvent::Sent => {
            set_once(&mut m.done_ms);
            m.outcome = "success".into();
            ev!("engine", "milestone", "SENT");
        }
        SendEvent::Declined(why) => {
            m.outcome = "declined".into();
            m.error = Some(why.clone());
            ev!("engine", "milestone", "DECLINED: {why}");
        }
        SendEvent::Cancelled => {
            if m.outcome == "running" {
                m.outcome = "cancelled".into();
            }
        }
        SendEvent::Failed(why) => {
            m.outcome = "failed".into();
            m.error = Some(why.clone());
            ev!("engine", "milestone", "FAILED: {why}");
        }
    }
}

fn on_rqs(line: &str, ms: &Shared) {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        rec().push("rqs", "info", line.to_string());
        return;
    };
    let event = v["event"].as_str().unwrap_or("");
    let state = v["state"].as_str().unwrap_or("");
    let mut m = ms.lock().unwrap();
    let mut level = "info";
    match event {
        "endpoint" => {
            set_once(&mut m.discovered_ms);
            m.discovered.push(format!(
                "{} {} {}:{}",
                v["name"], v["id"], v["ip"], v["port"]
            ));
            level = "milestone";
        }
        "state" => {
            if let Some(p) = v["pin"].as_str() {
                m.pin = Some(p.to_string());
            }
            if let (Some(a), Some(tot)) = (v["acked"].as_u64(), v["total"].as_u64()) {
                m.bytes = a;
                m.total = tot;
            }
            match state {
                "Some(WaitingForUserConsent)" | "Some(SentIntroduction)" => {
                    set_once(&mut m.request_ms);
                    level = "milestone";
                }
                "Some(ReceivingFiles)" | "Some(SendingFiles)" => {
                    set_once(&mut m.accepted_ms);
                    level = if m.bytes == 0 { "milestone" } else { "debug" };
                }
                "Some(Finished)" => {
                    set_once(&mut m.done_ms);
                    m.outcome = "success".into();
                    level = "milestone";
                }
                "Some(Rejected)" => {
                    if m.outcome == "running" {
                        m.outcome = "declined".into();
                    }
                    level = "milestone";
                }
                "Some(Cancelled)" | "Some(Disconnected)" => {
                    if m.outcome == "running" {
                        m.outcome = "failed".into();
                        m.error = Some(state.to_string());
                    }
                    level = "milestone";
                }
                _ => {}
            }
        }
        _ => {}
    }
    drop(m);
    rec().push("rqs", level, line.to_string());
}
