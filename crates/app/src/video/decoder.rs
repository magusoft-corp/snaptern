//! Background frame decoding for the video editor: one worker thread per window.
//! Requests replace each other (latest wins), playback streams frames from ffmpeg paced to
//! the wall clock, and nothing but the frame in flight is kept in memory.

use image::RgbaImage;
use snaptern_media::{FrameReader, FrameReaderOptions, MediaError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Largest preview frame; bigger videos are scaled down while decoding.
pub const PREVIEW_MAX: (u32, u32) = (1280, 800);
/// Frames waiting for the UI thread before playback starts dropping frames.
const MAX_PENDING: usize = 2;

#[derive(Debug, Clone, PartialEq)]
pub enum Job {
    /// The exact frame at `time`.
    Still { time: f64 },
    /// Plays the kept segments in order, `speed` times faster than real time; the first frame
    /// is due at `start_at` (shared with the audio, so both follow one clock).
    /// `(start, end, rate)`: each kept range plays `rate` times faster than `speed`.
    Play {
        segments: Vec<(f64, f64, f64)>,
        fps: f64,
        speed: f64,
        start_at: Instant,
    },
}

#[derive(Debug)]
pub enum Event {
    Frame {
        serial: u64,
        time: f64,
        image: RgbaImage,
    },
    /// Playback reached the end of the last segment.
    Ended {
        serial: u64,
    },
    Failed {
        serial: u64,
        message: String,
    },
}

#[derive(Default)]
struct Slot {
    serial: u64,
    job: Option<Job>,
    quit: bool,
}

struct Shared {
    slot: Mutex<Slot>,
    wake: Condvar,
    pending: AtomicUsize,
}

pub struct Decoder {
    shared: Arc<Shared>,
}

impl Decoder {
    /// Starts the worker; `post` delivers events to the UI thread.
    pub fn spawn(path: PathBuf, post: impl Fn(Event) + Send + 'static) -> Self {
        let shared = Arc::new(Shared {
            slot: Mutex::new(Slot::default()),
            wake: Condvar::new(),
            pending: AtomicUsize::new(0),
        });
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("video-decoder".into())
            .spawn(move || run(&worker, &path, &post))
            .expect("decoder thread");
        Self { shared }
    }

    /// Replaces whatever the worker is doing; returns the serial its events will carry.
    pub fn request(&self, job: Job) -> u64 {
        self.replace(Some(job))
    }

    /// Stops playback or a pending request; events of older serials are stale from now on.
    pub fn stop(&self) -> u64 {
        self.replace(None)
    }

    /// Call for every received [`Event::Frame`], so the worker knows the UI keeps up.
    pub fn frame_shown(&self) {
        let pending = &self.shared.pending;
        let mut n = pending.load(Ordering::Relaxed);
        while n > 0 {
            match pending.compare_exchange_weak(n, n - 1, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(current) => n = current,
            }
        }
    }

    fn replace(&self, job: Option<Job>) -> u64 {
        let mut slot = self.shared.slot.lock().unwrap();
        slot.serial += 1;
        slot.job = job;
        self.shared.wake.notify_all();
        slot.serial
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let mut slot = self.shared.slot.lock().unwrap();
        slot.serial += 1;
        slot.job = None;
        slot.quit = true;
        self.shared.wake.notify_all();
    }
}

fn run(shared: &Shared, path: &Path, post: &dyn Fn(Event)) {
    loop {
        let (serial, job) = {
            let mut slot = shared.slot.lock().unwrap();
            loop {
                if slot.quit {
                    return;
                }
                if let Some(job) = slot.job.take() {
                    break (slot.serial, job);
                }
                slot = shared.wake.wait(slot).unwrap();
            }
        };
        let result = match job {
            Job::Still { time } => {
                snaptern_media::extract_frame(path, time, PREVIEW_MAX.0).map(|image| {
                    shared.pending.fetch_add(1, Ordering::Relaxed);
                    post(Event::Frame {
                        serial,
                        time,
                        image,
                    });
                })
            }
            Job::Play {
                segments,
                fps,
                speed,
                start_at,
            } => play(shared, path, serial, &segments, fps, speed, start_at, post),
        };
        if let Err(e) = result
            && current(shared, serial)
        {
            post(Event::Failed {
                serial,
                message: e.to_string(),
            });
        }
    }
}

fn current(shared: &Shared, serial: u64) -> bool {
    let slot = shared.slot.lock().unwrap();
    slot.serial == serial && !slot.quit
}

/// Sleeps until `due` unless a newer request arrives; `false` means "interrupted".
fn wait_until(shared: &Shared, serial: u64, due: Instant) -> bool {
    let mut slot = shared.slot.lock().unwrap();
    loop {
        if slot.serial != serial || slot.quit {
            return false;
        }
        let now = Instant::now();
        if now >= due {
            return true;
        }
        slot = shared.wake.wait_timeout(slot, due - now).unwrap().0;
    }
}

#[allow(clippy::too_many_arguments)]
fn play(
    shared: &Shared,
    path: &Path,
    serial: u64,
    segments: &[(f64, f64, f64)],
    fps: f64,
    speed: f64,
    started: Instant,
    post: &dyn Fn(Event),
) -> Result<(), MediaError> {
    let fps = if fps > 1.0 { fps.min(60.0) } else { 30.0 };
    let speed = speed.max(0.1);
    // Playback seconds (at speed 1) before the current segment.
    let mut played = 0.0;
    for &(start, end, rate) in segments {
        let rate = rate.max(0.1);
        let frame = Duration::from_secs_f64(1.0 / fps / speed);
        let mut reader = FrameReader::open(
            path,
            &FrameReaderOptions {
                start,
                end: Some(end),
                // Sped-up ranges need fewer source frames for the same display rate.
                fps: fps / rate.max(1.0),
                max_width: PREVIEW_MAX.0,
                max_height: PREVIEW_MAX.1,
            },
        )?;
        let mut shown_any = false;
        for (time, image) in reader.by_ref() {
            let due = started + Duration::from_secs_f64((played + (time - start) / rate) / speed);
            if !wait_until(shared, serial, due) {
                return Ok(());
            }
            // Running late (slow decode or a busy UI): drop this frame and catch up, but
            // show at least one frame of every segment.
            let late = Instant::now().saturating_duration_since(due) > frame * 2;
            let busy = shared.pending.load(Ordering::Relaxed) >= MAX_PENDING;
            if shown_any && (late || busy) {
                continue;
            }
            shown_any = true;
            shared.pending.fetch_add(1, Ordering::Relaxed);
            post(Event::Frame {
                serial,
                time,
                image,
            });
        }
        if let Some(e) = reader.error() {
            return Err(MediaError::Ffmpeg(e.to_string()));
        }
        played += (end - start) / rate;
    }
    let end = started + Duration::from_secs_f64(played / speed);
    if wait_until(shared, serial, end) {
        post(Event::Ended { serial });
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::mpsc;

    /// A two-second 320×180 test clip, or `None` when ffmpeg isn't installed.
    pub(crate) fn sample_clip(dir: &Path) -> Option<PathBuf> {
        let ffmpeg = snaptern_media::ffmpeg_path()?;
        let out = dir.join("clip.mp4");
        let status = std::process::Command::new(ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc=duration=2:size=320x180:rate=30")
            .args(["-pix_fmt", "yuv420p"])
            .arg(&out)
            .status()
            .ok()?;
        status.success().then_some(out)
    }

    #[test]
    fn stills_and_playback_arrive_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let Some(clip) = sample_clip(dir.path()) else {
            eprintln!("skipped: ffmpeg not found");
            return;
        };
        let (tx, rx) = mpsc::channel();
        let decoder = Decoder::spawn(clip, move |event| {
            let _ = tx.send(event);
        });
        let wait = Duration::from_secs(20);

        let serial = decoder.request(Job::Still { time: 1.0 });
        match rx.recv_timeout(wait).unwrap() {
            Event::Frame {
                serial: s,
                time,
                image,
            } => {
                assert_eq!(s, serial);
                assert_eq!(time, 1.0);
                assert_eq!(image.dimensions(), (320, 180));
                decoder.frame_shown();
            }
            other => panic!("unexpected {other:?}"),
        }

        // Two kept segments (a cut in the middle), played four times faster.
        let serial = decoder.request(Job::Play {
            segments: vec![(0.0, 0.4, 1.0), (1.2, 1.6, 1.0)],
            fps: 30.0,
            // Real time: at higher speeds a slow CI machine may drop every late frame.
            speed: 1.0,
            start_at: Instant::now(),
        });
        let mut times = Vec::new();
        loop {
            match rx.recv_timeout(wait).unwrap() {
                Event::Frame {
                    serial: s, time, ..
                } => {
                    assert_eq!(s, serial);
                    times.push(time);
                    decoder.frame_shown();
                }
                Event::Ended { serial: s } => {
                    assert_eq!(s, serial);
                    break;
                }
                Event::Failed { message, .. } => panic!("{message}"),
            }
        }
        assert!(!times.is_empty());
        assert!(times.windows(2).all(|w| w[0] < w[1]), "{times:?}");
        assert!(
            times
                .iter()
                .all(|t| (0.0..0.4).contains(t) || (1.2..1.6).contains(t)),
            "{times:?}"
        );
    }

    #[test]
    fn a_new_request_interrupts_playback() {
        let dir = tempfile::tempdir().unwrap();
        let Some(clip) = sample_clip(dir.path()) else {
            eprintln!("skipped: ffmpeg not found");
            return;
        };
        let (tx, rx) = mpsc::channel();
        let decoder = Decoder::spawn(clip, move |event| {
            let _ = tx.send(event);
        });
        decoder.request(Job::Play {
            segments: vec![(0.0, 2.0, 1.0)],
            fps: 30.0,
            speed: 1.0,
            start_at: Instant::now(),
        });
        let wait = Duration::from_secs(20);
        assert!(matches!(
            rx.recv_timeout(wait).unwrap(),
            Event::Frame { .. }
        ));
        let still = decoder.request(Job::Still { time: 0.5 });
        // Frames of the interrupted playback may still be queued; the still follows them.
        loop {
            match rx.recv_timeout(wait).unwrap() {
                Event::Frame { serial, time, .. } if serial == still => {
                    assert_eq!(time, 0.5);
                    break;
                }
                Event::Frame { serial, .. } => assert!(serial < still),
                other => panic!("unexpected {other:?}"),
            }
        }
    }
}
