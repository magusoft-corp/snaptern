//! Snaptern nearby sharing: send screenshots and recordings to Android, ChromeOS and
//! Windows devices with Google's Quick Share protocol, receive files from them, and hand
//! files to AirDrop where the system offers it. Everything stays on the local network.
//!
//! The Quick Share implementation is written from the protocol notes and sources of
//! NearDrop (Unlicense, <https://github.com/grishka/NearDrop>) and rquickshare (GPL-3.0,
//! <https://github.com/Martichou/rquickshare>); see `docs/research/nearby-share.md`.
//!
//! Nothing runs until it is asked for: no thread, socket or mDNS daemon exists while
//! sharing is off. Discovery, a receiver and each transfer own their threads and stop
//! them when dropped.
//!
//! CONTRACT (the app codes against these; add, don't rename):
//!
//! * [`DeviceInfo`] / [`DeviceKind`]: name and class of this or another device.
//! * [`discover`] → [`Discovery`] (drop to stop) emitting [`DiscoveryEvent::Found`] /
//!   [`DiscoveryEvent::Lost`] with [`Peer`]s.
//! * [`send_files`] → [`Transfer`] (`cancel()`), reporting [`SendEvent`]s.
//! * [`Receiver::start`] with [`ReceiverConfig`] → [`Receiver`] (drop to stop):
//!   [`ReceiveEvent::Request`] carries an [`IncomingRequest`] to answer with
//!   [`Receiver::respond`]; files land in `ReceiverConfig::save_dir`.
//!   [`Receiver::retire`] stops announcing and taking new senders while answered
//!   requests finish.
//! * [`wake_nearby_devices`] → [`Wake`] (drop to stop): Bluetooth signal that makes
//!   nearby Android devices visible while this computer wants to send (Linux).
//! * [`serve_files`] → [`WebShare`] (drop to stop): a download page on the local network
//!   for devices without Quick Share; [`WebShare::url`] goes into a QR code.
//! * [`airdrop`]: [`airdrop::availability`] and [`airdrop::send`].

pub mod airdrop;
mod ble;
mod conn;
mod crypto;
mod endpoint;
mod mdns;
mod proto;
mod receive;
mod send;
mod web;

pub use ble::{Wake, wake_nearby_devices};
pub use conn::WIRE;

/// Building blocks for diagnostics tools (`tools/quickshare-lab`) that announce or wake
/// devices in other ways than the app does. Not part of the contract.
#[doc(hidden)]
pub mod lab {
    pub use crate::ble::service_data as wake_service_data;
    pub use crate::endpoint::{
        SERVICE_TYPE, base64url_encode, encode_info, instance_name, new_endpoint_id,
    };
}
pub use endpoint::{DeviceInfo, DeviceKind};
pub use mdns::{Discovery, DiscoveryEvent, Peer, discover, finish_goodbyes};
pub use receive::{
    DEFAULT_PORT, IncomingFile, IncomingRequest, ReceiveEvent, Receiver, ReceiverConfig,
};
pub use send::{SendEvent, Transfer, send_files};
pub use web::{WEB_PORT, WebEvent, WebShare, lan_address, receive_files, serve_files};

/// Why a transfer or the receiver failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("unexpected data from the other device ({0})")]
    Protocol(&'static str),
    #[error("the other device closed the connection")]
    Closed,
    #[error("the other device declined")]
    Declined,
    #[error("cancelled")]
    Cancelled,
    #[error("the other device didn't answer in time")]
    TimedOut,
    #[error("network discovery failed: {0}")]
    Mdns(String),
    #[error("{0}")]
    Bluetooth(String),
}

/// The name other devices see for this computer when none is set: the host name, cleaned
/// up ("michals-thinkpad.local" → "michals-thinkpad").
pub fn default_device_name() -> String {
    let host = host_name();
    let host = host.trim().trim_end_matches(".local").trim();
    if host.is_empty() {
        "Snaptern".into()
    } else {
        host.to_string()
    }
}

fn host_name() -> String {
    for var in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(v) = std::env::var(var)
            && !v.is_empty()
        {
            return v;
        }
    }
    for file in ["/etc/hostname", "/proc/sys/kernel/hostname"] {
        if let Ok(v) = std::fs::read_to_string(file)
            && !v.trim().is_empty()
        {
            return v;
        }
    }
    std::process::Command::new("hostname")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// The device class this computer announces itself as.
pub fn own_kind() -> DeviceKind {
    DeviceKind::Laptop
}

/// The device this computer presents itself as, named `name` or after the host.
pub fn this_device(name: &str) -> DeviceInfo {
    let name = name.trim();
    DeviceInfo {
        name: if name.is_empty() {
            default_device_name()
        } else {
            name.to_string()
        },
        kind: own_kind(),
    }
}
