//! The computer's network and Bluetooth state, and optional packet captures.

use crate::ev;
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Net {
    /// Interface of the default route with the lowest metric (Wi-Fi in practice).
    pub iface: Option<String>,
    pub ip: Option<Ipv4Addr>,
    pub ifindex: u32,
    /// IPv4 addresses of real (non-virtual) interfaces.
    pub v4: Vec<Ipv4Addr>,
    pub v6_ifindexes: Vec<u32>,
    /// Every address of this computer.
    pub own: Vec<IpAddr>,
}

fn is_virtual(name: &str) -> bool {
    [
        "docker",
        "br-",
        "veth",
        "virbr",
        "vmnet",
        "vboxnet",
        "tun",
        "tap",
        "wg",
        "tailscale",
        "zt",
        "lo",
    ]
    .iter()
    .any(|p| name.starts_with(p))
}

fn run(cmd: &str, args: &[&str]) -> String {
    match Command::new(cmd).args(args).stdin(Stdio::null()).output() {
        Ok(o) => {
            let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
            let e = String::from_utf8_lossy(&o.stderr);
            if !e.trim().is_empty() {
                s.push_str("\n[stderr] ");
                s.push_str(e.trim());
            }
            s
        }
        Err(e) => format!("[not run: {e}]"),
    }
}

fn ifindex(name: &str) -> u32 {
    std::fs::read_to_string(format!("/sys/class/net/{name}/ifindex"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

pub fn net() -> Net {
    let mut n = Net::default();
    let routes: Value = serde_json::from_str(&run("ip", &["-j", "route", "show", "default"]))
        .unwrap_or(Value::Null);
    if let Some(list) = routes.as_array() {
        let best = list
            .iter()
            .min_by_key(|r| r.get("metric").and_then(|m| m.as_u64()).unwrap_or(0));
        n.iface = best
            .and_then(|r| r.get("dev"))
            .and_then(|d| d.as_str())
            .map(String::from);
    }
    for i in if_addrs::get_if_addrs().unwrap_or_default() {
        n.own.push(i.ip());
        if is_virtual(&i.name) {
            continue;
        }
        match i.ip() {
            IpAddr::V4(v4) => {
                n.v4.push(v4);
                if Some(&i.name) == n.iface.as_ref() {
                    n.ip = Some(v4);
                }
            }
            IpAddr::V6(_) => {
                let idx = ifindex(&i.name);
                if !n.v6_ifindexes.contains(&idx) {
                    n.v6_ifindexes.push(idx);
                }
            }
        }
    }
    if let Some(i) = &n.iface {
        n.ifindex = ifindex(i);
    }
    n
}

pub fn snapshot() -> Value {
    let n = net();
    let wifi = n.iface.clone().unwrap_or_default();
    json!({
        "net": n,
        "ip_addr": run("ip", &["-br", "addr"]),
        "ip_route": run("ip", &["route"]),
        "wifi_link": run("iw", &["dev", &wifi, "link"]),
        "nmcli_wifi": run("nmcli", &["-t", "-f", "ACTIVE,SSID,CHAN,FREQ,RATE,SIGNAL,SECURITY", "dev", "wifi"]),
        "nmcli_dev": run("nmcli", &["-t", "dev"]),
        "bluetooth": run("bluetoothctl", &["show"]),
        "bluez_version": run("bluetoothctl", &["--version"]),
        "rfkill": run("rfkill", &["list"]),
        "avahi": run("systemctl", &["is-active", "avahi-daemon"]),
        "kernel": run("uname", &["-a"]),
        "os": run("sh", &["-c", "grep PRETTY_NAME /etc/os-release"]),
        "lspci_net": run("sh", &["-c", "lspci -nn | grep -iE 'network|wireless|bluetooth'"]),
        "lsusb_bt": run("sh", &["-c", "lsusb | grep -i bluetooth"]),
    })
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
        });
    base.join("snaptern-qs-lab")
}

fn bin(name: &str) -> PathBuf {
    data_dir().join("bin").join(name)
}

/// Whether the private copies of tcpdump and btmon may capture.
pub fn capture_ready() -> bool {
    ["tcpdump", "btmon"].iter().all(|b| {
        let p = bin(b);
        p.exists() && run("getcap", &[p.to_str().unwrap_or("")]).contains("cap_net_raw")
    })
}

/// Copies tcpdump and btmon next to the lab's data and lets them capture without root.
/// Asks for the password through polkit.
pub fn enable_capture() -> Result<(), String> {
    let dir = data_dir().join("bin");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let script = format!(
        "install -m 755 \"$(command -v tcpdump)\" '{d}/tcpdump' && install -m 755 \"$(command -v btmon)\" '{d}/btmon' && setcap cap_net_raw,cap_net_admin+eip '{d}/tcpdump' '{d}/btmon' && chown {u} '{d}/tcpdump' '{d}/btmon'",
        d = dir.display(),
        u = run("id", &["-u"]).trim()
    );
    let out = Command::new("pkexec")
        .args(["sh", "-c", &script])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() && capture_ready() {
        Ok(())
    } else {
        Err(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// tcpdump (mDNS + TCP headers on the Wi-Fi interface) and btmon (HCI) writing into `dir`.
pub struct Capture(Vec<(String, Child)>);

pub fn start_capture(dir: &Path, iface: &str) -> Capture {
    let mut children = Vec::new();
    if !capture_ready() {
        ev!("capture", "info", "packet capture not enabled (optional)");
        return Capture(children);
    }
    let pcap = dir.join("wifi.pcap");
    match Command::new(bin("tcpdump"))
        .args(["-i", iface, "-U", "-s", "300", "-n", "-w"])
        .arg(&pcap)
        .arg("udp port 5353 or tcp or icmp")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => children.push(("tcpdump".into(), c)),
        Err(e) => ev!("capture", "warn", "tcpdump: {e}"),
    }
    match Command::new(bin("btmon"))
        .arg("-w")
        .arg(dir.join("hci.btsnoop"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => children.push(("btmon".into(), c)),
        Err(e) => ev!("capture", "warn", "btmon: {e}"),
    }
    ev!(
        "capture",
        "info",
        "capturing: {}",
        children
            .iter()
            .map(|c| c.0.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    Capture(children)
}

impl Drop for Capture {
    fn drop(&mut self) {
        for (_, c) in &self.0 {
            let _ = Command::new("kill")
                .args(["-INT", &c.id().to_string()])
                .status();
        }
        let until = Instant::now() + Duration::from_secs(3);
        for (name, c) in &mut self.0 {
            while Instant::now() < until {
                if let Ok(Some(_)) = c.try_wait() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if c.try_wait().ok().flatten().is_none() {
                ev!("capture", "debug", "{name} did not stop; killing");
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
}

/// Pings the phone every second and records when it stops or starts answering on Wi-Fi.
pub fn ping_watch(
    ip: IpAddr,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    lost: std::sync::Arc<std::sync::atomic::AtomicU32>,
) {
    std::thread::spawn(move || {
        let mut up: Option<bool> = None;
        let mut since = Instant::now();
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let started = Instant::now();
            let ok = Command::new("ping")
                .args(["-n", "-c", "1", "-W", "1", &ip.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if up != Some(ok) {
                let after = since.elapsed().as_secs();
                if ok {
                    ev!(
                        "ping",
                        "info",
                        "phone {ip} answers on Wi-Fi (was silent {after} s)"
                    );
                } else {
                    if up == Some(true) {
                        lost.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    ev!("ping", "info", "phone {ip} NOT answering on Wi-Fi");
                }
                up = Some(ok);
                since = Instant::now();
            }
            if let Some(rest) = Duration::from_secs(1).checked_sub(started.elapsed()) {
                std::thread::sleep(rest);
            }
        }
    });
}
