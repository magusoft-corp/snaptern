//! Alternative mDNS announcements for Snaptern's receiver (started with `advertise: false`).

use crate::ev;
use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use snaptern_share::DeviceInfo;
use snaptern_share::lab::{SERVICE_TYPE, base64url_encode, encode_info, instance_name};
use std::net::Ipv4Addr;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::OwnedObjectPath;

fn id_bytes(id: &str) -> [u8; 4] {
    let mut b = [b'0'; 4];
    for (i, c) in id.bytes().take(4).enumerate() {
        b[i] = c;
    }
    b
}

/// mdns-sd on the Wi-Fi interface only, IPv4 only; re-announces on a schedule and
/// whenever `kick` receives (a phone's beacon was heard).
pub struct WifiOnly {
    daemon: ServiceDaemon,
    stop: Option<Sender<()>>,
}

pub fn wifi_only(
    endpoint_id: &str,
    device: &DeviceInfo,
    port: u16,
    iface: &str,
    ip: Ipv4Addr,
    kick: Receiver<()>,
) -> Result<WifiOnly, String> {
    let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
    daemon
        .disable_interface(IfKind::All)
        .map_err(|e| e.to_string())?;
    daemon
        .enable_interface(IfKind::Name(iface.to_string()))
        .map_err(|e| e.to_string())?;
    daemon
        .disable_interface(IfKind::IPv6)
        .map_err(|e| e.to_string())?;
    let instance = instance_name(&id_bytes(endpoint_id));
    let host = format!("qslab-{}.local.", endpoint_id.to_ascii_lowercase());
    let n = base64url_encode(&encode_info(device));
    let info = ServiceInfo::new(
        SERVICE_TYPE,
        &instance,
        &host,
        ip.to_string().as_str(),
        port,
        &[("n", n.as_str())][..],
    )
    .map_err(|e| e.to_string())?;
    daemon.register(info.clone()).map_err(|e| e.to_string())?;
    ev!(
        "announce",
        "info",
        "mdns-sd Wi-Fi-only: {instance} on {iface} {ip}:{port}"
    );
    let (stop, stopped) = channel::<()>();
    let d = daemon.clone();
    std::thread::spawn(move || {
        let started = Instant::now();
        loop {
            let every = if started.elapsed() < Duration::from_secs(30) {
                2
            } else {
                5
            };
            match stopped.recv_timeout(Duration::from_secs(every)) {
                Err(RecvTimeoutError::Timeout) => {}
                _ => break,
            }
            let mut kicked = false;
            while kick.try_recv().is_ok() {
                kicked = true;
            }
            if kicked {
                ev!(
                    "announce",
                    "info",
                    "phone beacon heard: announcing again now"
                );
            }
            let _ = d.register(info.clone());
        }
    });
    Ok(WifiOnly {
        daemon,
        stop: Some(stop),
    })
}

impl Drop for WifiOnly {
    fn drop(&mut self) {
        self.stop.take();
        let _ = self.daemon.shutdown();
    }
}

/// An Avahi entry group on the Wi-Fi interface, IPv4.
pub struct Avahi {
    conn: Connection,
    group: OwnedObjectPath,
}

pub fn avahi(
    endpoint_id: &str,
    device: &DeviceInfo,
    port: u16,
    ifindex: u32,
) -> Result<Avahi, String> {
    let conn = Connection::system().map_err(|e| e.to_string())?;
    let server = Proxy::new(
        &conn,
        "org.freedesktop.Avahi",
        "/",
        "org.freedesktop.Avahi.Server",
    )
    .map_err(|e| e.to_string())?;
    let version: String = server
        .call("GetVersionString", &())
        .map_err(|e| format!("Avahi not reachable: {e}"))?;
    let group: OwnedObjectPath = server
        .call("EntryGroupNew", &())
        .map_err(|e| e.to_string())?;
    let g = Proxy::new(
        &conn,
        "org.freedesktop.Avahi",
        group.as_str().to_owned(),
        "org.freedesktop.Avahi.EntryGroup",
    )
    .map_err(|e| e.to_string())?;
    let instance = instance_name(&id_bytes(endpoint_id));
    let n = format!("n={}", base64url_encode(&encode_info(device)));
    let txt: Vec<Vec<u8>> = vec![n.into_bytes()];
    let service_type = SERVICE_TYPE.trim_end_matches(".local.");
    // AddService(iface i, protocol i (0 = IPv4), flags u, name, type, domain, host, port q, txt aay)
    g.call_method(
        "AddService",
        &(
            ifindex as i32,
            0i32,
            0u32,
            instance.as_str(),
            service_type,
            "",
            "",
            port,
            txt,
        ),
    )
    .map_err(|e| format!("AddService: {e}"))?;
    g.call_method("Commit", &()).map_err(|e| e.to_string())?;
    ev!(
        "announce",
        "info",
        "Avahi {version}: {instance} {service_type} ifindex {ifindex} port {port}"
    );
    Ok(Avahi { conn, group })
}

impl Drop for Avahi {
    fn drop(&mut self) {
        if let Ok(g) = Proxy::new(
            &self.conn,
            "org.freedesktop.Avahi",
            self.group.as_str().to_owned(),
            "org.freedesktop.Avahi.EntryGroup",
        ) {
            let _ = g.call_method("Free", &());
        }
    }
}
