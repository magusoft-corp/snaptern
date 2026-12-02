//! A thin command line around rquickshare's `rqs_lib`, so the lab can compare Snaptern's
//! Quick Share engine with an independent one. Logs go to stderr (tracing, TRACE level),
//! events to stdout as JSON lines. Stops when stdin closes.
//!
//!   rqs-driver receive --dir DIR [--port N] [--accept-delay SECS]
//!   rqs-driver send --file FILE [--target NAME-PART] [--port N]

use rqs_lib::channel::{ChannelAction, ChannelDirection, ChannelMessage, TransferType};
use rqs_lib::{EndpointInfo, OutboundPayload, SendInfo, State, Visibility, RQS};
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::sync::broadcast;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn emit(v: serde_json::Value) {
    println!("{v}");
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| {
        "TRACE,mdns_sd=DEBUG,polling=ERROR,neli=ERROR,bluez_async=ERROR,btleplug=DEBUG".into()
    });
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(std::io::stderr)
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args.first().cloned().unwrap_or_default();
    let port = arg(&args, "--port").and_then(|p| p.parse().ok());
    let dir = arg(&args, "--dir").map(PathBuf::from);
    let accept_delay: u64 = arg(&args, "--accept-delay")
        .and_then(|d| d.parse().ok())
        .unwrap_or(0);
    let file = arg(&args, "--file");
    let target = arg(&args, "--target").unwrap_or_default().to_lowercase();

    let mut rqs = RQS::new(Visibility::Visible, port, dir);
    let (sender, mut ble) = rqs.run().await?;
    emit(json!({"event": "started", "mode": mode}));
    let to_lib = rqs.message_sender.clone();
    let mut messages = rqs.message_sender.subscribe();

    let (disc_tx, mut disc_rx) = broadcast::channel::<EndpointInfo>(32);
    if mode == "send" {
        rqs.discovery(disc_tx)?;
        emit(json!({"event": "discovery_started"}));
    }

    let mut stdin = tokio::io::stdin();
    let mut buf = [0u8; 64];
    let mut sent_to: Option<String> = None;
    loop {
        tokio::select! {
            n = stdin.read(&mut buf) => {
                if matches!(n, Ok(0) | Err(_)) { break; }
            }
            _ = tokio::signal::ctrl_c() => break,
            b = ble.recv() => {
                if b.is_ok() { emit(json!({"event": "ble_nearby_sharing"})); }
            }
            ep = disc_rx.recv() => {
                let Ok(ep) = ep else { continue };
                emit(json!({"event": "endpoint", "id": ep.id, "name": ep.name, "ip": ep.ip,
                    "port": ep.port, "present": ep.present, "fullname": ep.fullname}));
                let name = ep.name.clone().unwrap_or_default();
                if sent_to.is_none() && ep.present != Some(false)
                    && (target.is_empty() || name.to_lowercase().contains(&target))
                {
                    if let (Some(ip), Some(p), Some(f)) = (&ep.ip, &ep.port, &file) {
                        let addr = format!("{ip}:{p}");
                        emit(json!({"event": "send_start", "to": name, "addr": addr}));
                        sender.send(SendInfo {
                            id: ep.id.clone(),
                            name: name.clone(),
                            addr,
                            ob: OutboundPayload::Files(vec![f.clone()]),
                        }).await?;
                        sent_to = Some(ep.id.clone());
                    }
                }
            }
            m = messages.recv() => {
                let Ok(m) = m else { continue };
                if m.direction != ChannelDirection::LibToFront { continue; }
                let meta = m.meta.as_ref();
                emit(json!({
                    "event": "state", "id": m.id,
                    "rtype": format!("{:?}", m.rtype), "state": format!("{:?}", m.state),
                    "pin": meta.and_then(|x| x.pin_code.clone()),
                    "files": meta.and_then(|x| x.files.clone()),
                    "source": meta.and_then(|x| x.source.as_ref().map(|s| format!("{s:?}"))),
                    "total": meta.map(|x| x.total_bytes), "acked": meta.map(|x| x.ack_bytes),
                }));
                if m.rtype == Some(TransferType::Inbound) && m.state == Some(State::WaitingForUserConsent) {
                    let to_lib = to_lib.clone();
                    let id = m.id.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(accept_delay)).await;
                        emit(json!({"event": "accepting", "id": id}));
                        let _ = to_lib.send(ChannelMessage {
                            id,
                            direction: ChannelDirection::FrontToLib,
                            action: Some(ChannelAction::AcceptTransfer),
                            ..Default::default()
                        });
                    });
                }
            }
        }
    }
    emit(json!({"event": "stopping"}));
    rqs.stop().await;
    Ok(())
}
