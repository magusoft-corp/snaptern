//! Feeds PCM from the platform's audio capture API to FFmpeg over a loopback connection.

#[cfg(any(target_os = "macos", target_os = "windows"))]
use super::args::{AudioDevice, AudioKind};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, OnceLock};
use std::thread;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[path = "cpal_audio.rs"]
mod cpal_audio;
#[cfg(target_os = "macos")]
#[path = "macos_audio.rs"]
mod macos_audio;

const PACKET_TIME: Duration = Duration::from_millis(20);
// Allow the PCM timeline to catch up after a stall without dumping overdue silence at once.
const MIN_PACKET_SPACING: Duration = Duration::from_millis(10);
// Give the capture callbacks time to deliver samples before filling gaps with silence.
const PACKET_DELAY: Duration = Duration::from_millis(100);
// Bound memory even if FFmpeg is stuck opening an earlier input.
const MAX_BACKLOG: Duration = Duration::from_secs(5);
// Buffers whose timestamps are this close to where the previous one ended continue it exactly.
// A real gap, such as a lost buffer, is longer.
const SEAM_TOLERANCE: Duration = Duration::from_millis(5);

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
struct TrackWarnings {
    kind: AudioKind,
    finishing: AtomicBool,
    pending: Mutex<Vec<String>>,
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
impl TrackWarnings {
    fn report(&self, detail: std::fmt::Arguments<'_>) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if !self.finishing.load(Ordering::Relaxed) {
            let warning = format!("{} {detail}", self.kind.label());
            log::warn!("{warning}");
            pending.push(warning);
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[expect(dead_code, reason = "only held so dropping it stops the capture")]
enum Capture {
    Device(cpal_audio::Capture),
    #[cfg(target_os = "macos")]
    Screen(macos_audio::Capture),
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(super) struct NativeAudio {
    // Dropped after the FFmpeg segment stops. The stream never captures during a pause.
    _capture: Capture,
    stop: Arc<AtomicBool>,
    writer: Option<JoinHandle<()>>,
    warnings: Arc<TrackWarnings>,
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
        let warnings = Arc::new(TrackWarnings {
            kind,
            finishing: AtomicBool::new(false),
            pending: Mutex::new(Vec::new()),
        });
        let (capture, rate, channels) = start_capture(kind, send, Arc::clone(&warnings))?;
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&stop);
        let writer_warnings = Arc::clone(&warnings);
        let writer = thread::Builder::new()
            .name(format!("record {}", kind.label()))
            .spawn(move || {
                if let Err(e) = write_pcm(listener, receive, rate, channels, &origin, &cancel) {
                    writer_warnings.report(format_args!("track ended: {e}"));
                }
            })
            .map_err(|e| e.to_string())?;
        let audio = Self {
            _capture: capture,
            stop,
            writer: Some(writer),
            warnings,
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

    pub(super) fn begin_shutdown(&self) {
        self.warnings.finishing.store(true, Ordering::Relaxed);
    }

    pub(super) fn drain_warnings(&self) -> Vec<String> {
        std::mem::take(
            &mut *self
                .warnings
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        )
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn start_capture(
    kind: AudioKind,
    send: mpsc::SyncSender<PcmPacket>,
    warnings: Arc<TrackWarnings>,
) -> Result<(Capture, u32, u16), String> {
    // ScreenCaptureKit hands over the computer's sound without a virtual output device.
    #[cfg(target_os = "macos")]
    if kind == AudioKind::System {
        let (capture, rate, channels) = macos_audio::start(kind, send, warnings);
        return Ok((Capture::Screen(capture), rate, channels));
    }
    let (capture, rate, channels) = cpal_audio::start(kind, send, warnings)?;
    Ok((Capture::Device(capture), rate, channels))
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
impl Drop for NativeAudio {
    fn drop(&mut self) {
        self.begin_shutdown();
        self.stop.store(true, Ordering::Relaxed);
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

fn connect(listener: &TcpListener) -> io::Result<Option<TcpStream>> {
    match listener.accept() {
        Ok((socket, _)) => {
            socket.set_nonblocking(false)?;
            socket.set_write_timeout(Some(PACKET_TIME))?;
            Ok(Some(socket))
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(None)
        }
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
    let mut seams = Seams::new(rate, channels);
    let mut socket = None;
    let mut position = Duration::ZERO;
    let mut next_write = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        collect_packets(&receive, &mut pending, &mut seams, now);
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
            let wait = deadline.max(next_write).saturating_duration_since(now);
            if wait.is_zero() {
                let first = frame_at(origin + position, origin, rate);
                let packet = &mut bytes[..(last - first) as usize * channels * size_of::<f32>()];
                fill_packet(packet, &mut pending, first, origin, rate, channels);
                write_packet(socket, packet, stop, || {
                    collect_packets(&receive, &mut pending, &mut seams, Instant::now());
                })?;
                next_write = Instant::now() + MIN_PACKET_SPACING;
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

fn collect_packets(
    receive: &Receiver<PcmPacket>,
    pending: &mut VecDeque<PcmPacket>,
    seams: &mut Seams,
    now: Instant,
) {
    pending.extend(receive.try_iter().take(8).map(|packet| seams.place(packet)));
    while pending
        .front()
        .is_some_and(|p| now.saturating_duration_since(p.start) > MAX_BACKLOG)
    {
        pending.pop_front();
    }
}

fn write_packet(
    socket: &mut impl Write,
    mut packet: &[u8],
    stop: &AtomicBool,
    mut on_timeout: impl FnMut(),
) -> io::Result<()> {
    while !packet.is_empty() && !stop.load(Ordering::Relaxed) {
        match socket.write(packet) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(written) => packet = &packet[written..],
            Err(e) => match e.kind() {
                io::ErrorKind::Interrupted => {}
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => on_timeout(),
                _ => return Err(e),
            },
        }
    }
    Ok(())
}

/// Places each buffer right after the previous one when their timestamps nearly agree.
/// Timestamps carry some jitter, and placing each buffer by its own would drop or insert a
/// few samples at every seam.
struct Seams {
    rate: f64,
    channels: usize,
    anchor: Option<Instant>,
    frames: u64,
}

impl Seams {
    fn new(rate: u32, channels: usize) -> Self {
        Self {
            rate: f64::from(rate),
            channels,
            anchor: None,
            frames: 0,
        }
    }

    fn place(&mut self, mut packet: PcmPacket) -> PcmPacket {
        let frames = packet.frames(self.channels) as u64;
        let seam = self
            .anchor
            .map(|anchor| anchor + Duration::from_secs_f64(self.frames as f64 / self.rate))
            .filter(|&seam| packet.start.max(seam) - packet.start.min(seam) < SEAM_TOLERANCE);
        match seam {
            Some(seam) => {
                packet.start = seam;
                self.frames += frames;
            }
            None => {
                self.anchor = Some(packet.start);
                self.frames = frames;
            }
        }
        packet
    }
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

    struct TestWriter<F>(F);

    impl<F: FnMut(&[u8]) -> io::Result<usize>> Write for TestWriter<F> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            (self.0)(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn pcm_write_preserves_partial_frames_across_timeouts() {
        let mut written = Vec::new();
        let mut writes = [
            Ok(3),
            Err(io::ErrorKind::WouldBlock),
            Ok(2),
            Err(io::ErrorKind::TimedOut),
            Err(io::ErrorKind::Interrupted),
            Ok(3),
        ]
        .into_iter();
        let mut writer = TestWriter(|buf: &[u8]| {
            let count = writes.next().unwrap()?;
            written.extend_from_slice(&buf[..count]);
            Ok(count)
        });
        let packet = [1, 2, 3, 4, 5, 6, 7, 8];
        let mut timeouts = 0;
        write_packet(&mut writer, &packet, &AtomicBool::new(false), || {
            timeouts += 1;
        })
        .unwrap();
        assert_eq!(written, packet);
        assert_eq!(timeouts, 2);
    }

    #[test]
    fn pcm_write_stops_retrying_when_cancelled() {
        let stop = AtomicBool::new(false);
        let mut writes = 0;
        let mut writer = TestWriter(|_: &[u8]| {
            writes += 1;
            Err(io::ErrorKind::TimedOut.into())
        });
        write_packet(&mut writer, &[0; 8], &stop, || {
            stop.store(true, Ordering::Relaxed);
        })
        .unwrap();
        assert_eq!(writes, 1);
    }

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

    /// Lays out `buffers` (start in ms after the origin, frame count) through `Seams` the way
    /// the writer does and returns the resulting first 100 ms at 48 kHz. Sample values count
    /// up from 1 across all buffers, so any dropped or repeated sample shows.
    fn laid_out(buffers: &[(f64, usize)]) -> Vec<f32> {
        let rate = 48_000;
        let origin = Instant::now();
        let mut seams = Seams::new(rate, 1);
        let mut value = 0.0;
        let mut pending: VecDeque<PcmPacket> = buffers
            .iter()
            .map(|&(ms, frames)| {
                let samples = (0..frames)
                    .map(|_| {
                        value += 1.0;
                        value
                    })
                    .collect();
                let start = origin + Duration::from_secs_f64(ms / 1000.0);
                seams.place(PcmPacket { start, samples })
            })
            .collect();
        let mut bytes = vec![0; 4800 * size_of::<f32>()];
        fill_packet(&mut bytes, &mut pending, 0, origin, rate, 1);
        bytes
            .as_chunks()
            .0
            .iter()
            .map(|&b| f32::from_le_bytes(b))
            .collect()
    }

    #[test]
    fn jittered_buffers_join_without_dropping_or_adding_samples() {
        let jitter = [0.0, 0.31, -0.27, 0.12, -0.4, 0.22, -0.05, 0.38, -0.33];
        let buffers: Vec<_> = jitter
            .iter()
            .enumerate()
            .map(|(i, j)| (i as f64 * 10.0 + j, 480))
            .collect();
        let samples = laid_out(&buffers);
        let expected: Vec<f32> = (1..=9 * 480).map(|v| v as f32).collect();
        assert_eq!(samples[..9 * 480], expected[..]);
    }

    #[test]
    fn a_lost_buffer_still_leaves_its_gap() {
        let samples = laid_out(&[(0.0, 480), (10.0, 480), (30.0, 480)]);
        let expected: Vec<f32> = (1..=960)
            .map(|v| v as f32)
            .chain(std::iter::repeat_n(0.0, 480))
            .chain((961..=1440).map(|v| v as f32))
            .collect();
        assert_eq!(samples[..1440 + 480], expected[..]);
    }
}
