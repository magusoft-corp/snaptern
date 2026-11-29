//! Bluetooth LE wake-up: the signal Android sends when it wants to share. Nearby Android
//! devices with Quick Share set to be visible answer it by announcing themselves on the
//! Wi-Fi network, so they show up without anyone opening Quick Share on them.
//!
//! Linux only, through BlueZ over D-Bus (`org.bluez.LEAdvertisingManager1`). macOS has no
//! public API for advertising service data; Windows would need WinRT (not built).

use crate::Error;

/// Quick Share's 16-bit service UUID, `FE2C`, in BlueZ's 128-bit form.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const SERVICE_UUID: &str = "0000fe2c-0000-1000-8000-00805f9b34fb";

/// The 24 service-data bytes: a fixed "someone is sharing" header, then ten random bytes.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn service_data() -> Vec<u8> {
    let mut data = vec![0xFC, 0x12, 0x8E, 0x01, 0x42, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    data.extend_from_slice(&crate::crypto::random_bytes::<10>());
    data
}

/// A running wake-up advertisement; stops when dropped.
pub struct Wake {
    #[cfg(target_os = "linux")]
    inner: linux::Advertisement,
}

/// Starts advertising that this computer wants to share. Fails when there is no Bluetooth
/// adapter, it is off, or the platform has no way to advertise.
pub fn wake_nearby_devices() -> Result<Wake, Error> {
    #[cfg(target_os = "linux")]
    {
        Ok(Wake {
            inner: linux::Advertisement::start(service_data())?,
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(Error::Bluetooth(
            "waking devices over Bluetooth isn't supported here".into(),
        ))
    }
}

impl Wake {
    /// The Bluetooth adapter advertising (for logs).
    pub fn adapter(&self) -> String {
        #[cfg(target_os = "linux")]
        {
            self.inner.adapter.to_string()
        }
        #[cfg(not(target_os = "linux"))]
        {
            String::new()
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::SERVICE_UUID;
    use crate::Error;
    use std::collections::HashMap;
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

    const PATH: &str = "/org/snaptern/nearby/advertisement0";

    fn err(e: impl std::fmt::Display) -> Error {
        Error::Bluetooth(e.to_string())
    }

    struct Object {
        data: Vec<u8>,
    }

    #[zbus::interface(name = "org.bluez.LEAdvertisement1")]
    impl Object {
        /// BlueZ dropped the advertisement (adapter gone or turned off).
        fn release(&self) {
            log::info!("nearby: Bluetooth stopped the wake-up advertisement");
        }

        #[zbus(property, name = "Type")]
        fn kind(&self) -> String {
            "broadcast".into()
        }

        #[zbus(property)]
        fn service_data(&self) -> HashMap<String, OwnedValue> {
            let value = OwnedValue::try_from(Value::from(self.data.clone()))
                .expect("byte arrays hold no file descriptors");
            HashMap::from([(SERVICE_UUID.to_string(), value)])
        }
    }

    pub struct Advertisement {
        conn: Connection,
        pub adapter: OwnedObjectPath,
    }

    impl Advertisement {
        pub fn start(data: Vec<u8>) -> Result<Self, Error> {
            // A stuck BlueZ must not hang whoever starts or stops the signal.
            let conn = zbus::blocking::connection::Builder::system()
                .map_err(err)?
                .method_timeout(std::time::Duration::from_secs(3))
                .build()
                .map_err(err)?;
            let adapter = powered_adapter(&conn)?;
            conn.object_server()
                .at(PATH, Object { data })
                .map_err(err)?;
            let manager = Proxy::new(
                &conn,
                "org.bluez",
                adapter.as_str().to_owned(),
                "org.bluez.LEAdvertisingManager1",
            )
            .map_err(err)?;
            let options: HashMap<&str, Value> = HashMap::new();
            if let Err(e) = manager.call_method(
                "RegisterAdvertisement",
                &(ObjectPath::from_static_str_unchecked(PATH), options),
            ) {
                let _ = conn.object_server().remove::<Object, _>(PATH);
                return Err(err(e));
            }
            drop(manager);
            Ok(Self { conn, adapter })
        }
    }

    impl Drop for Advertisement {
        fn drop(&mut self) {
            if let Ok(manager) = Proxy::new(
                &self.conn,
                "org.bluez",
                self.adapter.as_str().to_owned(),
                "org.bluez.LEAdvertisingManager1",
            ) {
                let _ = manager.call_method(
                    "UnregisterAdvertisement",
                    &(ObjectPath::from_static_str_unchecked(PATH),),
                );
            }
            let _ = self.conn.object_server().remove::<Object, _>(PATH);
        }
    }

    type Managed = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

    /// The first adapter that is powered on and can advertise.
    fn powered_adapter(conn: &Connection) -> Result<OwnedObjectPath, Error> {
        let root = Proxy::new(conn, "org.bluez", "/", "org.freedesktop.DBus.ObjectManager")
            .map_err(|_| Error::Bluetooth("Bluetooth isn't available".into()))?;
        let objects: Managed = root
            .call("GetManagedObjects", &())
            .map_err(|_| Error::Bluetooth("Bluetooth isn't available".into()))?;
        let mut found_off = false;
        let mut paths: Vec<_> = objects.into_iter().collect();
        paths.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
        for (path, interfaces) in paths {
            if !interfaces.contains_key("org.bluez.LEAdvertisingManager1") {
                continue;
            }
            let powered = interfaces
                .get("org.bluez.Adapter1")
                .and_then(|a| a.get("Powered"))
                .and_then(|v| bool::try_from(v).ok())
                .unwrap_or(false);
            if powered {
                return Ok(path);
            }
            found_off = true;
        }
        Err(Error::Bluetooth(if found_off {
            "Bluetooth is turned off".into()
        } else {
            "no Bluetooth adapter can advertise".into()
        }))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn service_data_is_the_sharing_signal() {
        let a = super::service_data();
        let b = super::service_data();
        assert_eq!(a.len(), 24);
        assert_eq!(&a[..5], &[0xFC, 0x12, 0x8E, 0x01, 0x42]);
        assert!(a[5..14].iter().all(|&x| x == 0));
        assert_ne!(a[14..], b[14..], "the tail is random");
    }
}
