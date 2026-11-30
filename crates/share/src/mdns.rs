//! Finding Quick Share receivers and announcing this computer, over multicast DNS.
//!
//! `mdns-sd` runs its own daemon thread; one is started per [`Discovery`] or advertising
//! [`crate::Receiver`] and shut down when that is dropped.

use crate::Error;
use crate::endpoint::{self, DeviceInfo, SERVICE_TYPE};
use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::thread::JoinHandle;
use std::time::Duration;

/// A device that accepts files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    /// Endpoint ID (four characters, new each time the device starts). A
    /// [`crate::Receiver`] in this process shows up too; compare with its
    /// [`crate::Receiver::endpoint_id`] to hide it.
    pub id: String,
    pub device: DeviceInfo,
    /// Where it listens, best first (same subnet as this computer, IPv4, then the rest).
    pub addrs: Vec<SocketAddr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveryEvent {
    Found(Peer),
    /// A Quick Share device with this endpoint ID is nearby but hidden: its visibility is
    /// "Contacts" or "Your devices", which need a Google account to send to.
    Hidden(String),
    /// The device with this endpoint ID stopped accepting files (or left, if hidden).
    Lost(String),
}

/// A running search for nearby receivers; stops when dropped.
pub struct Discovery {
    daemon: ServiceDaemon,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// Starts looking for Quick Share receivers on the local network. `on_event` runs on the
/// discovery thread.
pub fn discover(
    mut on_event: impl FnMut(DiscoveryEvent) + Send + 'static,
) -> Result<Discovery, Error> {
    let daemon = new_daemon()?;
    let events = daemon
        .browse(SERVICE_TYPE)
        .map_err(|e| Error::Mdns(e.to_string()))?;
    let stop = Arc::new(AtomicBool::new(false));
    let thread = std::thread::Builder::new()
        .name("nearby-discovery".into())
        .spawn({
            let stop = stop.clone();
            move || {
                let local = local_subnets();
                let mut known: HashMap<String, String> = HashMap::new();
                while !stop.load(Ordering::Relaxed) {
                    let event = match events.recv_timeout(Duration::from_millis(250)) {
                        Ok(e) => e,
                        Err(mdns_sd::RecvTimeoutError::Timeout) => continue,
                        Err(_) => break,
                    };
                    log::debug!("mDNS: {}", describe(&event));
                    match event {
                        ServiceEvent::ServiceResolved(info) => {
                            let txt_n = info.get_property_val_str("n");
                            if let Some(peer) = peer_from(
                                &info.fullname,
                                txt_n,
                                info.addresses.iter().map(|a| a.to_ip_addr()),
                                info.port,
                                &local,
                            ) {
                                known.insert(info.fullname.clone(), peer.id.clone());
                                on_event(DiscoveryEvent::Found(peer));
                            } else if let Some(id) = hidden_id(&info.fullname, txt_n) {
                                known.insert(info.fullname.clone(), id.clone());
                                on_event(DiscoveryEvent::Hidden(id));
                            }
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => {
                            if let Some(id) = known.remove(&fullname) {
                                on_event(DiscoveryEvent::Lost(id));
                            }
                        }
                        _ => {}
                    }
                }
            }
        })?;
    Ok(Discovery {
        daemon,
        stop,
        thread: Some(thread),
    })
}

impl Drop for Discovery {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.daemon.stop_browse(SERVICE_TYPE);
        let _ = self.daemon.shutdown();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// One log line about a discovery event.
fn describe(event: &ServiceEvent) -> String {
    match event {
        ServiceEvent::ServiceResolved(info) => format!(
            "resolved {} host={} port={} addrs={:?} n={:?}",
            info.fullname,
            info.host,
            info.port,
            info.addresses,
            info.get_property_val_str("n")
        ),
        other => format!("{other:?}"),
    }
}

/// Builds a peer from a resolved service: its instance name must be a Quick Share one, its
/// TXT record `n` must name a visible device and it needs a usable address.
fn peer_from(
    fullname: &str,
    txt_n: Option<&str>,
    addresses: impl Iterator<Item = IpAddr>,
    port: u16,
    local: &[(Ipv4Addr, Ipv4Addr)],
) -> Option<Peer> {
    let instance = fullname.split('.').next()?;
    let id = endpoint::endpoint_id_of(instance)?;
    let device = endpoint::decode_info(&endpoint::base64url_decode(txt_n?)?)?;
    let mut addresses: Vec<IpAddr> = addresses.filter(|a| !a.is_unspecified()).collect();
    // A device announces every interface it has (Docker bridges, VPNs…): try the ones on
    // this computer's own subnets first, then IPv4 (link-local IPv6 needs a scope), loopback
    // last.
    addresses.sort_by_key(|a| (!same_subnet(a, local), a.is_loopback(), !a.is_ipv4()));
    addresses.dedup();
    if addresses.is_empty() {
        return None;
    }
    Some(Peer {
        id,
        device,
        addrs: addresses
            .into_iter()
            .map(|ip| SocketAddr::new(ip, port))
            .collect(),
    })
}

/// The endpoint ID of a Quick Share service whose device info is well formed and says it
/// is hidden (missing or broken records are ignored, not treated as hidden).
fn hidden_id(fullname: &str, txt_n: Option<&str>) -> Option<String> {
    let id = endpoint::endpoint_id_of(fullname.split('.').next()?)?;
    let info = endpoint::base64url_decode(txt_n?)?;
    (info.len() >= 17 && info[0] & 0x10 != 0).then_some(id)
}

/// IPv4 address and netmask of each non-virtual interface of this computer.
fn local_subnets() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback() && !is_virtual(&i.name))
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) => Some((v4.ip, v4.netmask)),
            if_addrs::IfAddr::V6(_) => None,
        })
        .collect()
}

fn same_subnet(ip: &IpAddr, local: &[(Ipv4Addr, Ipv4Addr)]) -> bool {
    let IpAddr::V4(ip) = ip else { return false };
    local.iter().any(|(own, mask)| {
        let m = u32::from(*mask);
        m != 0 && u32::from(*own) & m == u32::from(*ip) & m
    })
}

/// Container bridges, VM networks and VPN tunnels: other devices can't reach them.
pub(crate) fn is_virtual(name: &str) -> bool {
    const PREFIXES: [&str; 17] = [
        "docker",
        "br-",
        "veth",
        "virbr",
        "vmnet",
        "vboxnet",
        "podman",
        "cni",
        "flannel",
        "lxc",
        "lxd",
        "tailscale",
        "zt",
        "wg",
        "tun",
        "tap",
        "utun",
    ];
    PREFIXES.iter().any(|p| name.starts_with(p))
}

/// An mDNS daemon that stays off virtual interfaces.
fn new_daemon() -> Result<ServiceDaemon, Error> {
    let daemon = ServiceDaemon::new().map_err(|e| Error::Mdns(e.to_string()))?;
    let virtual_ifs: Vec<IfKind> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| is_virtual(&i.name))
        .map(|i| IfKind::Name(i.name))
        .collect();
    if !virtual_ifs.is_empty()
        && let Err(e) = daemon.disable_interface(virtual_ifs)
    {
        log::debug!("mDNS: can't skip virtual interfaces: {e}");
    }
    Ok(daemon)
}

/// This computer's mDNS announcement; withdrawn when dropped.
///
/// The service is announced again on a schedule ([`reannounce_delay`]), not only once:
/// phones cache answers briefly and often miss a single announcement (and `mdns-sd` 0.22
/// skips its own second announcement for mixed-case names such as Quick Share's), so
/// without this a computer that was found once can stay invisible to the next search.
pub struct Advertiser {
    daemon: ServiceDaemon,
    fullname: String,
    stop: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Advertiser {
    /// Announces `port`; `ipv6` says whether the listener takes IPv6 connections (if not,
    /// only IPv4 addresses are announced).
    pub fn start(
        endpoint_id: [u8; 4],
        device: &DeviceInfo,
        port: u16,
        ipv6: bool,
    ) -> Result<Self, Error> {
        // The same name may still be saying goodbye from the last time.
        wait_for_teardowns(Duration::from_secs(3));
        let daemon = new_daemon()?;
        if !ipv6 && let Err(e) = daemon.disable_interface(IfKind::IPv6) {
            log::debug!("mDNS: can't skip IPv6: {e}");
        }
        let id = String::from_utf8_lossy(&endpoint_id).into_owned();
        let instance = endpoint::instance_name(&endpoint_id);
        let host = format!("snaptern-{}.local.", id.to_ascii_lowercase());
        let info = endpoint::base64url_encode(&endpoint::encode_info(device));
        let service = match ServiceInfo::new(
            SERVICE_TYPE,
            &instance,
            &host,
            "",
            port,
            &[("n", info.as_str())][..],
        ) {
            Ok(s) => s.enable_addr_auto(),
            Err(e) => {
                let _ = daemon.shutdown();
                return Err(Error::Mdns(e.to_string()));
            }
        };
        let mut advertiser = Self {
            daemon: daemon.clone(),
            fullname: service.get_fullname().to_string(),
            stop: None,
            thread: None,
        };
        // From here on, dropping `advertiser` on an error withdraws the service.
        daemon
            .register(service.clone())
            .map_err(|e| Error::Mdns(e.to_string()))?;
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        // A name taken by another responder gets renamed to "… (2)", which phones don't
        // read as a Quick Share endpoint; say so in the log instead of failing silently.
        let monitor = daemon.monitor().ok();
        let thread = std::thread::Builder::new()
            .name("nearby-announce".into())
            .spawn(move || {
                let started = std::time::Instant::now();
                let delay = || reannounce_delay(started.elapsed());
                while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(delay()) {
                    for event in monitor.iter().flat_map(|m| m.try_iter()) {
                        if let mdns_sd::DaemonEvent::NameChange(c) = event {
                            log::warn!(
                                "mDNS: {} was renamed to {} because the name is taken",
                                c.original,
                                c.new_name
                            );
                        }
                    }
                    // Registering the same service again announces it right away.
                    if let Err(e) = daemon.register(service.clone()) {
                        log::debug!("mDNS: announcing again failed: {e}");
                    }
                }
            })?;
        advertiser.stop = Some(stop);
        advertiser.thread = Some(thread);
        Ok(advertiser)
    }
}

/// How long to wait before announcing again, `elapsed` after the first announcement:
/// often while a phone that just opened its share sheet is most likely searching, then at
/// a steady pace well inside the records' lifetime.
fn reannounce_delay(elapsed: Duration) -> Duration {
    if elapsed < Duration::from_secs(30) {
        Duration::from_secs(2)
    } else {
        Duration::from_secs(5)
    }
}

/// Advertisers still withdrawing on a background thread.
static TEARDOWNS: (std::sync::Mutex<usize>, std::sync::Condvar) =
    (std::sync::Mutex::new(0), std::sync::Condvar::new());

/// Waits (up to a second) for withdrawn receivers to finish saying goodbye; call before
/// the process exits.
pub fn finish_goodbyes() {
    wait_for_teardowns(Duration::from_secs(1));
}

fn wait_for_teardowns(limit: Duration) {
    let (count, done) = &TEARDOWNS;
    let guard = count.lock().unwrap_or_else(|e| e.into_inner());
    let _ = done.wait_timeout_while(guard, limit, |n| *n > 0);
}

impl Drop for Advertiser {
    /// Stops announcing at once and says goodbye on a background thread (about a third of
    /// a second), so turning receiving off never blocks the caller. Starting again waits
    /// for it.
    fn drop(&mut self) {
        self.stop.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let daemon = self.daemon.clone();
        let fullname = std::mem::take(&mut self.fullname);
        let (count, done) = &TEARDOWNS;
        *count.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        let goodbye = move || {
            if let Ok(acked) = daemon.unregister(&fullname) {
                // Let the goodbye packets go out before the daemon stops.
                let _ = acked.recv_timeout(Duration::from_secs(1));
                // mdns-sd sends the goodbye twice; the second one is scheduled 120 ms
                // after the acknowledgment.
                std::thread::sleep(Duration::from_millis(250));
            }
            if let Ok(stopped) = daemon.shutdown() {
                let _ = stopped.recv_timeout(Duration::from_secs(1));
            }
            *count.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
            done.notify_all();
        };
        if let Err(e) = std::thread::Builder::new()
            .name("nearby-goodbye".into())
            .spawn(goodbye)
        {
            log::debug!("mDNS: no goodbye thread ({e})");
            *count.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
            done.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint::DeviceKind;

    #[test]
    fn resolved_services_become_peers() {
        let instance = endpoint::instance_name(b"Zx91");
        let fullname = format!("{instance}.{SERVICE_TYPE}");
        let device = DeviceInfo {
            name: "Pixel 9".into(),
            kind: DeviceKind::Phone,
        };
        let n = endpoint::base64url_encode(&endpoint::encode_info(&device));
        let v6: IpAddr = "fe80::1".parse().unwrap();
        let v4 = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20));
        let bridge = IpAddr::V4(Ipv4Addr::new(172, 17, 0, 1));
        let lan = [(
            Ipv4Addr::new(192, 168, 1, 7),
            Ipv4Addr::new(255, 255, 255, 0),
        )];
        let peer = peer_from(
            &fullname,
            Some(&n),
            [v6, bridge, v4].into_iter(),
            4242,
            &lan,
        )
        .unwrap();
        assert_eq!(peer.id, "Zx91");
        assert_eq!(peer.device, device);
        assert_eq!(
            peer.addrs,
            [
                SocketAddr::new(v4, 4242),
                SocketAddr::new(bridge, 4242),
                SocketAddr::new(v6, 4242)
            ]
        );
        // Other services, hidden devices and address-less records are skipped.
        let one = || [v4].into_iter();
        assert!(peer_from("printer._ipp._tcp.local.", Some(&n), one(), 1, &lan).is_none());
        assert!(peer_from(&fullname, None, one(), 1, &lan).is_none());
        // A phone set to "Contacts" announces itself without a name.
        let hidden = endpoint::base64url_encode(&[0x32; 17]);
        assert!(peer_from(&fullname, Some(&hidden), one(), 1, &lan).is_none());
        assert_eq!(hidden_id(&fullname, Some(&hidden)).as_deref(), Some("Zx91"));
        assert_eq!(hidden_id(&fullname, Some(&n)), None);
        assert_eq!(hidden_id("printer._ipp._tcp.local.", None), None);
        assert_eq!(hidden_id(&fullname, None), None);
        assert_eq!(hidden_id(&fullname, Some("AA")), None);
        assert!(peer_from(&fullname, Some(&n), std::iter::empty(), 1, &lan).is_none());
    }

    #[test]
    fn virtual_interfaces_are_recognized() {
        assert!(is_virtual("docker0"));
        assert!(is_virtual("br-3f2a"));
        assert!(!is_virtual("wlp0s20f3"));
        assert!(!is_virtual("en0"));
    }
}
