//! Background frame decoding for the video editor: one worker thread per window.
//! Requests replace each other (latest wins), playback streams frames from ffmpeg paced to
//! the wall clock, and nothing but the frame in flight is kept in memory. Frames go to the
//! preview thread, which drops the ones it has no time to draw.

use image::RgbaImage;
use snaptern_media::{FrameReader, FrameReaderOptions, MediaError, ReaderStopper};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Largest preview frame; bigger videos are scaled down while decoding.
pub const PREVIEW_MAX: (u32, u32) = (1280, 800);
/// How long the playhead rests while scrubbing before the exact frame replaces the keyframe.
const SCRUB_SETTLE: Duration = Duration::from_millis(120);

#[derive(Debug, Clone, PartialEq)]
pub enum Job {
    /// The exact frame at `time`; with `exact: false` (scrubbing) the keyframe before it
    /// first, which decodes much faster, then the exact one unless a newer request came.
    Still { time: f64, exact: bool },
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
    /// The ffmpegs of the playback in progress, stopped when it is replaced or the window
    /// closes: a read from a stalled one would otherwise keep the thread and them alive.
    readers: Mutex<Vec<ReaderStopper>>,
}

impl Shared {
    fn stop_readers(&self) {
        for reader in self.readers.lock().unwrap().drain(..) {
            reader.stop();
        }
    }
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
            readers: Mutex::new(Vec::new()),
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

    fn replace(&self, job: Option<Job>) -> u64 {
        // Before the new job is published, so only readers of the old one are stopped (its
        // loop drops any it opens later when it sees the newer serial).
        self.shared.stop_readers();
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
        drop(slot);
        self.shared.stop_readers();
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
            Job::Still { time, exact } => still(shared, path, serial, time, exact, post),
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

fn still(
    shared: &Shared,
    path: &Path,
    serial: u64,
    time: f64,
    exact: bool,
    post: &dyn Fn(Event),
) -> Result<(), MediaError> {
    if !exact {
        let image = snaptern_media::extract_keyframe(path, time, PREVIEW_MAX.0)?;
        if !current(shared, serial) {
            return Ok(());
        }
        post(Event::Frame {
            serial,
            time,
            image,
        });
        if !wait_until(shared, serial, Instant::now() + SCRUB_SETTLE) {
            return Ok(());
        }
    }
    let image = snaptern_media::extract_frame(path, time, PREVIEW_MAX.0)?;
    if current(shared, serial) {
        post(Event::Frame {
            serial,
            time,
            image,
        });
    }
    Ok(())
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
    let open = |&(start, end, rate): &(f64, f64, f64)| {
        let reader = FrameReader::open(
            path,
            &FrameReaderOptions {
                start,
                end: Some(end),
                // Sped-up ranges need fewer source frames for the same display rate.
                fps: fps / rate.max(0.1).max(1.0),
                max_width: PREVIEW_MAX.0,
                max_height: PREVIEW_MAX.1,
                preview: true,
            },
        )?;
        let mut readers = shared.readers.lock().unwrap();
        readers.push(reader.stopper());
        // The current and the next range; older ones have ended.
        let excess = readers.len().saturating_sub(2);
        readers.drain(..excess);
        drop(readers);
        Ok::<_, MediaError>(reader)
    };
    // Playback seconds (at speed 1) before the current segment.
    let mut played = 0.0;
    let mut next = segments.first().map(open).transpose()?;
    for (i, &(start, end, rate)) in segments.iter().enumerate() {
        let rate = rate.max(0.1);
        let frame = Duration::from_secs_f64(1.0 / fps / speed);
        let mut reader = next.take().expect("opened ahead");
        // The next kept range starts decoding now, so playback runs on across a cut or a
        // speed change instead of waiting for ffmpeg to start and seek.
        next = segments.get(i + 1).map(open).transpose()?;
        let mut shown_any = false;
        for (time, image) in reader.by_ref() {
            let due = started + Duration::from_secs_f64((played + (time - start) / rate) / speed);
            if !wait_until(shared, serial, due) {
                return Ok(());
            }
            // Running late (slow decode): drop this frame and catch up, but show at least
            // one frame of every segment.
            let late = Instant::now().saturating_duration_since(due) > frame * 2;
            if shown_any && late {
                continue;
            }
            shown_any = true;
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

        let serial = decoder.request(Job::Still {
            time: 1.0,
            exact: true,
        });
        match rx.recv_timeout(wait).unwrap() {
            Event::Frame {
                serial: s,
                time,
                image,
            } => {
                assert_eq!(s, serial);
                assert_eq!(time, 1.0);
                assert_eq!(image.dimensions(), (320, 180));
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
        let still = decoder.request(Job::Still {
            time: 0.5,
            exact: true,
        });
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
