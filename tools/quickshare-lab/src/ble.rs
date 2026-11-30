//! Bluetooth LE through BlueZ over D-Bus: a scanner that records Quick Share beacons
//! (FE2C "I want to share", FEF3 Nearby Connections) and wake-up advertisement variants.

use crate::ev;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const FE2C: &str = "0000fe2c-0000-1000-8000-00805f9b34fb";
const FEF3: &str = "0000fef3-0000-1000-8000-00805f9b34fb";

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The endpoint ID inside a Nearby Connections BLE advertisement (`.. 23 <4 ASCII> ..`),
/// the same ID the device uses in its mDNS name.
fn fef3_endpoint(d: &[u8]) -> String {
    d.windows(5)
        .find(|w| w[0] == 0x23 && w[1..].iter().all(|c| c.is_ascii_alphanumeric()))
        .map(|w| String::from_utf8_lossy(&w[1..]).into_owned())
        .unwrap_or_else(|| "?".into())
}

type Managed = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

pub fn adapter(
    conn: &Connection,
) -> Result<(OwnedObjectPath, HashMap<String, OwnedValue>), String> {
    let root = Proxy::new(conn, "org.bluez", "/", "org.freedesktop.DBus.ObjectManager")
        .map_err(|e| e.to_string())?;
    let objects: Managed = root
        .call("GetManagedObjects", &())
        .map_err(|e| e.to_string())?;
    let mut list: Vec<_> = objects
        .into_iter()
        .filter_map(|(p, mut i)| i.remove("org.bluez.Adapter1").map(|a| (p, a)))
        .collect();
    list.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    list.into_iter()
        .next()
        .ok_or_else(|| "no Bluetooth adapter".into())
}

#[derive(Default, Debug, Clone, serde::Serialize)]
pub struct Stats {
    /// FE2C beacons ("a device wants to share") per address.
    pub fe2c: HashMap<String, u32>,
    /// FEF3 Nearby Connections advertisements per address.
    pub fef3: HashMap<String, u32>,
    pub devices_seen: u32,
}

pub struct Scanner {
    stop: Arc<AtomicBool>,
    conn: Connection,
    adapter: OwnedObjectPath,
    pub stats: Arc<Mutex<Stats>>,
}

impl Drop for Scanner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(p) = Proxy::new(
            &self.conn,
            "org.bluez",
            self.adapter.as_str().to_owned(),
            "org.bluez.Adapter1",
        ) {
            let _ = p.call_method("StopDiscovery", &());
        }
    }
}

struct DeviceState {
    name: String,
    rssi: i16,
    last_fe2c: Option<Instant>,
    last_fef3: Option<Instant>,
    logged: bool,
}

/// Starts an LE scan. `on_fe2c` runs (at most every 2 s per device) when a device sends
/// the Quick Share "I want to share" beacon.
pub fn scan(on_fe2c: Arc<dyn Fn(&str) + Send + Sync>) -> Result<Scanner, String> {
    let conn = Connection::system().map_err(|e| e.to_string())?;
    let (adapter, props) = adapter(&conn)?;
    let powered = props
        .get("Powered")
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false);
    if !powered {
        return Err("Bluetooth is off".into());
    }
    let a = Proxy::new(
        &conn,
        "org.bluez",
        adapter.as_str().to_owned(),
        "org.bluez.Adapter1",
    )
    .map_err(|e| e.to_string())?;
    let filter: HashMap<&str, Value> = HashMap::from([
        ("Transport", Value::from("le")),
        ("DuplicateData", Value::from(true)),
    ]);
    if let Err(e) = a.call_method("SetDiscoveryFilter", &(filter,)) {
        ev!("ble", "warn", "SetDiscoveryFilter failed: {e}");
    }
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.bluez")
        .map_err(|e| e.to_string())?
        .build();
    let iter =
        MessageIterator::for_match_rule(rule, &conn, Some(1024)).map_err(|e| e.to_string())?;
    a.call_method("StartDiscovery", &())
        .map_err(|e| format!("StartDiscovery: {e}"))?;
    ev!("ble", "info", "LE scan started on {}", adapter.as_str());

    let stop = Arc::new(AtomicBool::new(false));
    let stats = Arc::new(Mutex::new(Stats::default()));
    {
        let (stop, stats) = (stop.clone(), stats.clone());
        std::thread::spawn(move || {
            let mut devices: HashMap<String, DeviceState> = HashMap::new();
            for msg in iter {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(msg) = msg else { continue };
                let header = msg.header();
                let member = header.member().map(|m| m.to_string()).unwrap_or_default();
                let (path, props): (String, HashMap<String, OwnedValue>) = match member.as_str() {
                    "InterfacesAdded" => {
                        let Ok((p, mut ifs)) = msg.body().deserialize::<(
                            OwnedObjectPath,
                            HashMap<String, HashMap<String, OwnedValue>>,
                        )>() else {
                            continue;
                        };
                        let Some(d) = ifs.remove("org.bluez.Device1") else {
                            continue;
                        };
                        (p.to_string(), d)
                    }
                    "PropertiesChanged" => {
                        let Ok((iface, changed, _)) =
                            msg.body()
                                .deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>(
                                )
                        else {
                            continue;
                        };
                        if iface != "org.bluez.Device1" {
                            continue;
                        }
                        let Some(p) = header.path() else { continue };
                        (p.to_string(), changed)
                    }
                    _ => continue,
                };
                let addr = path
                    .rsplit('/')
                    .next()
                    .unwrap_or("")
                    .trim_start_matches("dev_")
                    .replace('_', ":");
                let state = devices.entry(addr.clone()).or_insert_with(|| {
                    stats.lock().unwrap().devices_seen += 1;
                    DeviceState {
                        name: String::new(),
                        rssi: 0,
                        last_fe2c: None,
                        last_fef3: None,
                        logged: false,
                    }
                });
                for key in ["Name", "Alias"] {
                    if let Some(n) = props
                        .get(key)
                        .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
                        && state.name.is_empty()
                    {
                        state.name = n;
                    }
                }
                if let Some(r) = props.get("RSSI").and_then(|v| i16::try_from(v).ok()) {
                    state.rssi = r;
                }
                let service: HashMap<String, Vec<u8>> = props
                    .get("ServiceData")
                    .and_then(|v| v.try_clone().ok())
                    .and_then(|v| HashMap::<String, OwnedValue>::try_from(v).ok())
                    .map(|m| {
                        m.into_iter()
                            .filter_map(|(k, v)| Some((k, Vec::<u8>::try_from(v).ok()?)))
                            .collect()
                    })
                    .unwrap_or_default();
                let manuf: HashMap<u16, Vec<u8>> = props
                    .get("ManufacturerData")
                    .and_then(|v| v.try_clone().ok())
                    .and_then(|v| HashMap::<u16, OwnedValue>::try_from(v).ok())
                    .map(|m| {
                        m.into_iter()
                            .filter_map(|(k, v)| Some((k, Vec::<u8>::try_from(v).ok()?)))
                            .collect()
                    })
                    .unwrap_or_default();
                let now = Instant::now();
                let due = |t: &Option<Instant>| {
                    t.is_none_or(|t| now.duration_since(t) > Duration::from_secs(2))
                };
                // FE2C is Google Fast Pair's UUID too (headphones); Quick Share's "I want to
                // share" beacon is the one with model ID FC 12 8E.
                if let Some(d) = service
                    .get(FE2C)
                    .filter(|d| d.starts_with(&[0xFC, 0x12, 0x8E]))
                {
                    *stats.lock().unwrap().fe2c.entry(addr.clone()).or_default() += 1;
                    if due(&state.last_fe2c) {
                        state.last_fe2c = Some(now);
                        ev!(
                            "ble",
                            "info",
                            "FE2C share beacon from {addr} '{}' rssi {}: {}",
                            state.name,
                            state.rssi,
                            hex(d)
                        );
                        on_fe2c(&addr);
                    }
                }
                if let Some(d) = service.get(FEF3) {
                    *stats.lock().unwrap().fef3.entry(addr.clone()).or_default() += 1;
                    if due(&state.last_fef3) {
                        state.last_fef3 = Some(now);
                        ev!(
                            "ble",
                            "info",
                            "FEF3 Nearby Connections advert from {addr} rssi {}: endpoint {} data {}",
                            state.rssi,
                            fef3_endpoint(d),
                            hex(d)
                        );
                    }
                }
                if !state.logged
                    && (!service.is_empty() || !manuf.is_empty() || !state.name.is_empty())
                {
                    state.logged = true;
                    let s: Vec<String> = service
                        .iter()
                        .map(|(k, v)| format!("{}={}", &k[4..8], hex(v)))
                        .collect();
                    let m: Vec<String> = manuf
                        .iter()
                        .map(|(k, v)| format!("{k:04x}={}", hex(v)))
                        .collect();
                    ev!(
                        "ble",
                        "debug",
                        "device {addr} '{}' rssi {} service[{}] manuf[{}]",
                        state.name,
                        state.rssi,
                        s.join(","),
                        m.join(",")
                    );
                }
            }
        });
    }
    Ok(Scanner {
        stop,
        conn,
        adapter,
        stats,
    })
}

const ADV_PATH: &str = "/org/snaptern/qslab/advertisement0";

struct AdvObject {
    kind: String,
    data: Vec<u8>,
    uuids: Vec<String>,
    interval_ms: u32,
}

#[zbus::interface(name = "org.bluez.LEAdvertisement1")]
impl AdvObject {
    fn release(&self) {
        ev!("ble", "warn", "BlueZ released the lab advertisement");
    }

    #[zbus(property, name = "Type")]
    fn kind(&self) -> String {
        self.kind.clone()
    }

    #[zbus(property)]
    fn service_data(&self) -> HashMap<String, OwnedValue> {
        let v = OwnedValue::try_from(Value::from(self.data.clone())).unwrap();
        HashMap::from([(FE2C.to_string(), v)])
    }

    #[zbus(property, name = "ServiceUUIDs")]
    fn service_uuids(&self) -> Vec<String> {
        self.uuids.clone()
    }

    #[zbus(property)]
    fn min_interval(&self) -> u32 {
        self.interval_ms
    }

    #[zbus(property)]
    fn max_interval(&self) -> u32 {
        self.interval_ms
    }
}

const SLOW_PATH: &str = "/org/snaptern/qslab/advertisement1";

/// What Snaptern sent before round 2: a broadcast with BlueZ's default interval (1.28 s).
struct SlowAdv {
    data: Vec<u8>,
}

#[zbus::interface(name = "org.bluez.LEAdvertisement1")]
impl SlowAdv {
    fn release(&self) {}

    #[zbus(property, name = "Type")]
    fn kind(&self) -> String {
        "broadcast".into()
    }

    #[zbus(property)]
    fn service_data(&self) -> HashMap<String, OwnedValue> {
        let v = OwnedValue::try_from(Value::from(self.data.clone())).unwrap();
        HashMap::from([(FE2C.to_string(), v)])
    }
}

/// The wake-up as Snaptern sent it before round 2 (no interval set: 1.28 s).
pub fn advertise_slow() -> Result<Advertisement, String> {
    let data = snaptern_share::lab::wake_service_data();
    let conn = zbus::blocking::connection::Builder::system()
        .map_err(|e| e.to_string())?
        .method_timeout(Duration::from_secs(3))
        .build()
        .map_err(|e| e.to_string())?;
    let (adapter, _) = adapter(&conn)?;
    conn.object_server()
        .at(SLOW_PATH, SlowAdv { data: data.clone() })
        .map_err(|e| e.to_string())?;
    let m = Proxy::new(
        &conn,
        "org.bluez",
        adapter.as_str().to_owned(),
        "org.bluez.LEAdvertisingManager1",
    )
    .map_err(|e| e.to_string())?;
    let options: HashMap<&str, Value> = HashMap::new();
    m.call_method(
        "RegisterAdvertisement",
        &(ObjectPath::from_static_str_unchecked(SLOW_PATH), options),
    )
    .map_err(|e| e.to_string())?;
    ev!(
        "ble",
        "info",
        "old-style wake-up advertising: broadcast, default interval, {}",
        hex(&data)
    );
    Ok(Advertisement {
        conn,
        adapter,
        path: SLOW_PATH,
    })
}

/// The "aggressive" wake-up: rquickshare's fixed bytes, connectable, UUID listed, 100 ms.
pub struct Advertisement {
    path: &'static str,
    conn: Connection,
    adapter: OwnedObjectPath,
}

pub fn advertise_aggressive() -> Result<Advertisement, String> {
    let data = vec![
        252, 18, 142, 1, 66, 0, 0, 0, 0, 0, 0, 0, 0, 0, 191, 45, 91, 160, 225, 216, 117, 36, 202, 0,
    ];
    let conn = zbus::blocking::connection::Builder::system()
        .map_err(|e| e.to_string())?
        .method_timeout(Duration::from_secs(3))
        .build()
        .map_err(|e| e.to_string())?;
    let (adapter, _) = adapter(&conn)?;
    conn.object_server()
        .at(
            ADV_PATH,
            AdvObject {
                kind: "peripheral".into(),
                data: data.clone(),
                uuids: vec![FE2C.into()],
                interval_ms: 100,
            },
        )
        .map_err(|e| e.to_string())?;
    let m = Proxy::new(
        &conn,
        "org.bluez",
        adapter.as_str().to_owned(),
        "org.bluez.LEAdvertisingManager1",
    )
    .map_err(|e| e.to_string())?;
    let options: HashMap<&str, Value> = HashMap::new();
    m.call_method(
        "RegisterAdvertisement",
        &(ObjectPath::from_static_str_unchecked(ADV_PATH), options),
    )
    .map_err(|e| e.to_string())?;
    ev!(
        "ble",
        "info",
        "aggressive wake-up advertising: peripheral, UUID FE2C, 100 ms, {}",
        hex(&data)
    );
    Ok(Advertisement {
        conn,
        adapter,
        path: ADV_PATH,
    })
}

impl Drop for Advertisement {
    fn drop(&mut self) {
        if let Ok(m) = Proxy::new(
            &self.conn,
            "org.bluez",
            self.adapter.as_str().to_owned(),
            "org.bluez.LEAdvertisingManager1",
        ) {
            let _ = m.call_method(
                "UnregisterAdvertisement",
                &(ObjectPath::from_static_str_unchecked(self.path),),
            );
        }
        let _ = self.conn.object_server().remove::<AdvObject, _>(self.path);
        let _ = self.conn.object_server().remove::<SlowAdv, _>(self.path);
    }
}
