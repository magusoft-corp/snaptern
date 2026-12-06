//! Feeds PCM from the platform's audio capture API to FFmpeg over a loopback connection.

#[cfg(any(target_os = "macos", target_os = "windows"))]
use super::args::{AudioDevice, AudioKind};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, OnceLock};
use std::thread;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
#[path = "macos_audio.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "windows_audio.rs"]
mod platform;

const PACKET_TIME: Duration = Duration::from_millis(20);
// Give the capture callbacks time to deliver samples before filling gaps with silence.
const PACKET_DELAY: Duration = Duration::from_millis(100);
// Bound memory even if FFmpeg is stuck opening an earlier input.
const MAX_BACKLOG: Duration = Duration::from_secs(5);

struct PcmPacket {
    start: Instant,
    samples: Vec<f32>,
}

impl PcmPacket {
    fn frames(&self, channels: usize) -> i64 {
        (self.samples.len() / channels) as i64
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
impl PcmPacket {
    fn captured(
        now: Instant,
        age: Option<Duration>,
        samples: Vec<f32>,
        rate: u32,
        channels: u16,
    ) -> Self {
        let age = age.filter(|age| *age < MAX_BACKLOG).unwrap_or_else(|| {
            Duration::from_secs_f64(samples.len() as f64 / (f64::from(rate) * f64::from(channels)))
        });
        Self {
            start: now - age,
            samples,
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(super) struct NativeAudio {
    // Dropped after the FFmpeg segment stops. The stream never captures during a pause.
    _capture: platform::Capture,
    stop: Arc<AtomicBool>,
    writer: Option<JoinHandle<io::Result<()>>>,
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
impl NativeAudio {
    pub(super) fn start(
        kind: AudioKind,
        origin: Arc<OnceLock<Instant>>,
    ) -> Result<(Self, AudioDevice), String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let (send, receive) = mpsc::sync_channel(8);
        let (capture, rate, channels) = platform::start(kind, send)?;
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&stop);
        let writer = thread::Builder::new()
            .name(format!("record {}", kind.label()))
            .spawn(move || write_pcm(listener, receive, rate, channels, &origin, &cancel))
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

#[cfg(any(target_os = "macos", target_os = "windows"))]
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

fn connect(listener: &TcpListener) -> io::Result<Option<TcpStream>> {
    match listener.accept() {
        Ok((socket, _)) => {
            socket.set_nonblocking(false)?;
            socket.set_write_timeout(Some(Duration::from_millis(250)))?;
            Ok(Some(socket))
        }
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
        Err(e) => Err(e),
    }
}

fn write_pcm(
    listener: TcpListener,
    receive: Receiver<PcmPacket>,
    rate: u32,
    channels: u16,
    origin: &OnceLock<Instant>,
    stop: &AtomicBool,
) -> io::Result<()> {
    let channels = channels as usize;
    let packets_per_second = 1000 / PACKET_TIME.as_millis() as u32;
    let mut bytes =
        vec![0; rate.div_ceil(packets_per_second) as usize * channels * size_of::<f32>()];
    let mut pending = VecDeque::new();
    let mut socket = None;
    let mut position = Duration::ZERO;
    while !stop.load(Ordering::Relaxed) {
        pending.extend(receive.try_iter().take(8));
        let now = Instant::now();
        while pending
            .front()
            .is_some_and(|p| now.saturating_duration_since(p.start) > MAX_BACKLOG)
        {
            pending.pop_front();
        }
        if socket.is_none() {
            socket = connect(&listener)?;
        }
        if let (Some(socket), Some(&origin)) = (&mut socket, origin.get()) {
            let end = position + PACKET_TIME;
            let last = frame_at(origin + end, origin, rate);
            let captured = pending
                .back()
                .is_some_and(|p| frame_at(p.start, origin, rate) + p.frames(channels) >= last);
            let deadline = origin
                + end
                + if captured {
                    Duration::ZERO
                } else {
                    PACKET_DELAY
                };
            let wait = deadline.saturating_duration_since(now);
            if wait.is_zero() {
                let first = frame_at(origin + position, origin, rate);
                let packet = &mut bytes[..(last - first) as usize * channels * size_of::<f32>()];
                fill_packet(packet, &mut pending, first, origin, rate, channels);
                socket.write_all(packet)?;
                position = end;
                continue;
            }
            thread::sleep(wait.min(PACKET_TIME));
        } else {
            thread::sleep(PACKET_TIME);
        }
    }
    Ok(())
}

fn frame_at(time: Instant, origin: Instant, rate: u32) -> i64 {
    let (offset, sign) = match time.checked_duration_since(origin) {
        Some(offset) => (offset, 1),
        None => (origin.duration_since(time), -1),
    };
    sign * (offset.as_secs_f64() * f64::from(rate)).round() as i64
}

fn fill_packet(
    bytes: &mut [u8],
    pending: &mut VecDeque<PcmPacket>,
    first_frame: i64,
    origin: Instant,
    rate: u32,
    channels: usize,
) {
    let frames = bytes.as_chunks_mut::<{ size_of::<f32>() }>().0;
    frames.fill([0; size_of::<f32>()]);
    let end = first_frame + (frames.len() / channels) as i64;
    let mut next = first_frame;
    while let Some(packet) = pending.front() {
        let start = frame_at(packet.start, origin, rate);
        if start >= end {
            break;
        }
        let stop = start + packet.frames(channels);
        let from = next.max(start);
        let to = end.min(stop);
        if from < to {
            let dst = (from - first_frame) as usize * channels;
            let src = (from - start) as usize * channels;
            let count = (to - from) as usize * channels;
            for (bytes, sample) in frames[dst..dst + count]
                .iter_mut()
                .zip(&packet.samples[src..src + count])
            {
                *bytes = sample.to_le_bytes();
            }
            next = to;
        }
        if stop > end {
            break;
        }
        pending.pop_front();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn late_pcm_connection_preserves_segment_timing() {
        let origin = Instant::now();
        let segment_origin = Arc::new(OnceLock::from(origin));
        let stop = Arc::new(AtomicBool::new(false));
        let start_writer = |rate| {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            listener.set_nonblocking(true).unwrap();
            let address = listener.local_addr().unwrap();
            let (send, receive) = mpsc::sync_channel(8);
            send.send(PcmPacket {
                start: origin - Duration::from_millis(10),
                samples: vec![1.0; rate as usize / 50],
            })
            .unwrap();
            send.send(PcmPacket {
                start: origin + Duration::from_millis(30),
                samples: vec![2.0; rate as usize / 100],
            })
            .unwrap();
            let origin = Arc::clone(&segment_origin);
            let stop = Arc::clone(&stop);
            let writer =
                thread::spawn(move || write_pcm(listener, receive, rate, 1, &origin, &stop));
            (address, writer)
        };
        let (mic, mic_writer) = start_writer(1000);
        let (system, system_writer) = start_writer(2000);
        let read = |address, rate: usize| -> io::Result<_> {
            let mut socket = TcpStream::connect(address)?;
            socket.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut bytes = vec![0; rate * 160 / 1000 * size_of::<f32>()];
            socket.read_exact(&mut bytes)?;
            Ok(bytes
                .as_chunks::<{ size_of::<f32>() }>()
                .0
                .iter()
                .copied()
                .map(f32::from_le_bytes)
                .collect::<Vec<_>>())
        };
        let mic = read(mic, 1000);
        // Opening this input after reading the first reproduces FFmpeg's sequential probing.
        let system = read(system, 2000);
        stop.store(true, Ordering::Relaxed);
        let _ = mic_writer.join().unwrap();
        let _ = system_writer.join().unwrap();
        for (samples, frames_per_ms) in [(mic.unwrap(), 1), (system.unwrap(), 2)] {
            assert_eq!(samples[..10 * frames_per_ms], vec![1.0; 10 * frames_per_ms]);
            assert_eq!(
                samples[10 * frames_per_ms..30 * frames_per_ms],
                vec![0.0; 20 * frames_per_ms]
            );
            assert_eq!(
                samples[30 * frames_per_ms..40 * frames_per_ms],
                vec![2.0; 10 * frames_per_ms]
            );
            assert!(samples[40 * frames_per_ms..].iter().all(|&s| s == 0.0));
        }
    }
}
