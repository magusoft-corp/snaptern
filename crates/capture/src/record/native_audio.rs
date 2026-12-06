//! Feeds PCM from the platform's audio capture API to FFmpeg over a loopback connection.

use super::args::{AudioDevice, AudioKind};
use std::io::{self, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
#[path = "macos_audio.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "windows_audio.rs"]
mod platform;

const PACKET_TIME: Duration = Duration::from_millis(20);

pub(super) struct NativeAudio {
    // Dropped after the FFmpeg segment stops. The stream never captures during a pause.
    _capture: platform::Capture,
    stop: Arc<AtomicBool>,
    writer: Option<JoinHandle<io::Result<()>>>,
}

impl NativeAudio {
    pub(super) fn start(kind: AudioKind) -> Result<(Self, AudioDevice), String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let (send, receive) = mpsc::sync_channel(8);
        let (capture, rate, channels) = platform::start(kind, send)?;
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&stop);
        let writer = thread::Builder::new()
            .name(format!("record {}", kind.label()))
            .spawn(move || {
                if let Some(socket) = connect(listener, &cancel)? {
                    // Audio callbacks may have started before FFmpeg connected.
                    while receive.try_recv().is_ok() {}
                    write_pcm(socket, receive, rate, channels, &cancel)?;
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        let audio = Self {
            _capture: capture,
            stop,
            writer: Some(writer),
        };
        Ok((
            audio,
            AudioDevice::Pcm {
                port,
                rate,
                channels,
            },
        ))
    }
}

impl Drop for NativeAudio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(writer) = self.writer.take()
            && let Ok(Err(e)) = writer.join()
        {
            log::debug!("audio pipe closed: {e}");
        }
    }
}

fn connect(listener: TcpListener, stop: &AtomicBool) -> io::Result<Option<TcpStream>> {
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((socket, _)) => {
                socket.set_write_timeout(Some(Duration::from_millis(250)))?;
                return Ok(Some(socket));
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(PACKET_TIME),
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

fn write_pcm(
    mut socket: TcpStream,
    receive: Receiver<Vec<f32>>,
    rate: u32,
    channels: u16,
    stop: &AtomicBool,
) -> io::Result<()> {
    use std::collections::VecDeque;

    let packets_per_second = 1000 / PACKET_TIME.as_millis() as usize;
    let rate = rate as usize;
    let channels = channels as usize;
    let max_samples_per_packet = rate.div_ceil(packets_per_second) * channels;
    let mut samples = VecDeque::new();
    let mut bytes = vec![0; max_samples_per_packet * size_of::<f32>()];
    let mut next = Instant::now() + PACKET_TIME * 2;
    let mut remainder = 0;
    while !stop.load(Ordering::Relaxed) {
        thread::sleep(next.saturating_duration_since(Instant::now()));
        samples.extend(receive.try_iter().take(8).flatten());
        // Keep the live buffer bounded if the device's sample clock runs ahead.
        let max_samples = max_samples_per_packet * 5;
        if samples.len() > max_samples {
            samples.drain(..samples.len() - max_samples);
        }
        let frames = (rate + remainder) / packets_per_second;
        remainder = (rate + remainder) % packets_per_second;
        let packet = &mut bytes[..frames * channels * size_of::<f32>()];
        for bytes in packet.as_chunks_mut::<{ size_of::<f32>() }>().0 {
            *bytes = samples.pop_front().unwrap_or(0.0).to_le_bytes();
        }
        // WASAPI produces no packets when nothing plays. Send silence to keep FFmpeg moving.
        socket.write_all(packet)?;
        next += PACKET_TIME;
    }
    Ok(())
}
