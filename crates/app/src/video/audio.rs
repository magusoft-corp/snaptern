//! Audio for the video editor's preview.
//!
//! A feeder thread streams decoded PCM from ffmpeg (one subprocess per kept segment, sped up
//! with `atempo`) into a small ring buffer; the output device's callback drains it. Both sides
//! share the playback epoch that the video decoder paces its frames against: the callback
//! drops samples when it falls behind that clock and plays silence when it runs ahead, so sound
//! stays within a frame or two of the picture across cuts, speed changes and slow starts.
//! Nothing but ~half a second of audio is ever held in memory.
//!
//! Background music is mixed in by the feeder from the project's soundtrack (volume, fades,
//! loops and ducking under speech, as the export applies them); the mix is shared with the
//! editor, so slider changes are heard while playing.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use snaptern_core::soundtrack::{Soundtrack, db_to_gain, duck_amount};
use snaptern_media::AudioReader;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Ring buffer size in seconds of audio.
const BUFFER_SECONDS: f64 = 0.5;
/// Drift from the play clock that is tolerated before samples are dropped or delayed.
const TOLERANCE_SECONDS: f64 = 0.04;
/// Samples per read from ffmpeg.
const CHUNK: usize = 4096;

/// Playback timeline shared by the feeder and the output callback.
#[derive(Default)]
struct Timeline {
    /// Incremented by every `start`/`stop`; feeders of older generations quit.
    generation: u64,
    /// When output frame 0 of the current run is due; `None` while stopped.
    epoch: Option<Instant>,
    /// Interleaved samples waiting to be played.
    buffer: VecDeque<f32>,
    /// Output frames already played or skipped since `epoch` (the frame at the buffer front).
    position: u64,
    /// The feeder has delivered everything.
    ended: bool,
}

pub struct Ring {
    state: Mutex<Timeline>,
    space: Condvar,
    muted: AtomicBool,
    rate: u32,
    channels: u16,
}

impl Ring {
    pub fn new(rate: u32, channels: u16) -> Arc<Ring> {
        Arc::new(Ring {
            state: Mutex::new(Timeline::default()),
            space: Condvar::new(),
            muted: AtomicBool::new(false),
            rate: rate.max(1),
            channels: channels.max(1),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Timeline> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn capacity(&self) -> usize {
        (self.rate as f64 * BUFFER_SECONDS) as usize * self.channels as usize
    }

    /// Begins a run whose first sample is due at `epoch`; returns its generation.
    pub fn start(&self, epoch: Instant) -> u64 {
        let mut st = self.lock();
        st.generation += 1;
        st.epoch = Some(epoch);
        st.buffer.clear();
        st.position = 0;
        st.ended = false;
        self.space.notify_all();
        st.generation
    }

    pub fn stop(&self) {
        let mut st = self.lock();
        st.generation += 1;
        st.epoch = None;
        st.buffer.clear();
        self.space.notify_all();
    }

    /// A run is in progress (started and not stopped).
    pub fn is_running(&self) -> bool {
        self.lock().epoch.is_some()
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    /// Appends samples, waiting while the buffer is full; `false` once the run is replaced.
    fn push(&self, generation: u64, samples: &[f32]) -> bool {
        let mut st = self.lock();
        loop {
            if st.generation != generation {
                return false;
            }
            if st.buffer.len() + samples.len() <= self.capacity() || st.buffer.is_empty() {
                st.buffer.extend(samples);
                return true;
            }
            st = self
                .space
                .wait_timeout(st, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    fn finish(&self, generation: u64) {
        let mut st = self.lock();
        if st.generation == generation {
            st.ended = true;
        }
    }

    /// Fills `out` (interleaved) with what should be heard at `now`.
    pub fn render(&self, out: &mut [f32], now: Instant) {
        out.fill(0.0);
        let channels = self.channels as usize;
        let mut st = self.lock();
        let Some(epoch) = st.epoch else { return };
        let expected = if now > epoch {
            ((now - epoch).as_secs_f64() * self.rate as f64) as i64
        } else {
            -(((epoch - now).as_secs_f64() * self.rate as f64) as i64)
        };
        let tolerance = (TOLERANCE_SECONDS * self.rate as f64) as i64;
        let frames = out.len() / channels;
        let mut start = 0usize;
        let drift = st.position as i64 - expected;
        if drift < -tolerance {
            // Behind the picture (slow start, a hiccup): skip ahead.
            let skip = ((-drift) as usize).min(st.buffer.len() / channels);
            st.buffer.drain(..skip * channels);
            st.position += skip as u64;
        } else if drift > tolerance {
            // Ahead (the run hasn't begun yet): wait in silence.
            start = (drift as usize).min(frames);
        }
        let available = (st.buffer.len() / channels).min(frames - start);
        let muted = self.muted.load(Ordering::Relaxed);
        for (o, s) in out[start * channels..(start + available) * channels]
            .iter_mut()
            .zip(st.buffer.drain(..available * channels))
        {
            if !muted {
                *o = s;
            }
        }
        st.position += available as u64;
        drop(st);
        self.space.notify_all();
    }
}

/// What the preview mixes with the recording's sound.
#[derive(Debug, Clone, Default)]
pub struct Mix {
    pub soundtrack: Soundtrack,
    /// Output length of the video.
    pub video_len: f64,
    /// Speech on the output timeline that lowers the music (`subtitles::output_speech`).
    pub duck: Vec<(f64, f64)>,
}

/// The editor's current mix, read by the feeder for every block it delivers.
pub type SharedMix = Arc<Mutex<Mix>>;

/// Music for one run: the shared mix and the output time of the run's first sample.
pub struct MusicFeed {
    pub mix: SharedMix,
    pub out_start: f64,
}

/// Streams `segments` (source seconds) at `speed` into `ring` for the run `generation`:
/// the recording's sound (`voice`, `None` when it has none) with the soundtrack (`music`)
/// mixed under it.
pub fn feed_mixed(
    ring: Arc<Ring>,
    generation: u64,
    voice: Option<PathBuf>,
    segments: Vec<(f64, f64, f64)>,
    speed: f64,
    music: Option<MusicFeed>,
) {
    let spawned = std::thread::Builder::new()
        .name("video-audio".into())
        .spawn(move || {
            let mut chunk = vec![0f32; CHUNK * ring.channels as usize];
            let mut mixer = music.map(|m| Mixer::new(m, ring.rate, ring.channels, speed));
            // Frames delivered in this run, for the music's output time.
            let mut delivered_total = 0u64;
            let frame = ring.channels as usize;
            let mut push = |samples: &mut [f32], total: &mut u64| -> bool {
                if let Some(m) = mixer.as_mut() {
                    m.mix_into(samples, *total);
                }
                *total += (samples.len() / frame) as u64;
                ring.push(generation, samples)
            };
            for (start, end, rate) in segments {
                // ffmpeg's atempo keeps up to 4×; faster ranges play as silence.
                let speed = speed * rate.max(0.1);
                let silent = speed > 4.0 || voice.is_none();
                // Whole frames only, so channels never swap.
                let mut carry: Vec<f32> = Vec::new();
                let mut delivered = 0usize;
                if let (false, Some(path)) = (silent, voice.as_ref()) {
                    let mut reader = match AudioReader::open_at_speed(
                        path,
                        start,
                        Some(end),
                        ring.rate,
                        ring.channels,
                        speed,
                    ) {
                        Ok(r) => r,
                        Err(e) => {
                            log::warn!("preview audio: {e}");
                            return;
                        }
                    };
                    loop {
                        let n = match reader.read(&mut chunk) {
                            Ok(0) => break,
                            Ok(n) => n,
                            Err(e) => {
                                log::warn!("preview audio: {e}");
                                break;
                            }
                        };
                        carry.extend_from_slice(&chunk[..n]);
                        let whole = carry.len() / frame * frame;
                        if !push(&mut carry[..whole], &mut delivered_total) {
                            return;
                        }
                        delivered += whole / frame;
                        carry.drain(..whole);
                    }
                }
                // A segment with less audio than video (or none) is padded with silence, so
                // the next segment still starts with its picture.
                let expected = ((end - start) / speed * ring.rate as f64).round() as usize;
                let mut missing = expected.saturating_sub(delivered);
                while missing > 0 {
                    let n = missing.min(CHUNK);
                    chunk[..n * frame].fill(0.0);
                    if !push(&mut chunk[..n * frame], &mut delivered_total) {
                        return;
                    }
                    missing -= n;
                }
            }
            ring.finish(generation);
        });
    if let Err(e) = spawned {
        log::warn!("preview audio thread: {e}");
    }
}

/// A music file being read for the preview.
struct ClipReader {
    id: u64,
    path: PathBuf,
    reader: Option<AudioReader>,
    /// File seconds of the next frame the reader returns.
    pos: f64,
}

/// Mixes the soundtrack into blocks of the run, in output time.
struct Mixer {
    feed: MusicFeed,
    rate: u32,
    channels: usize,
    speed: f64,
    readers: Vec<ClipReader>,
    scratch: Vec<f32>,
}

impl Mixer {
    fn new(feed: MusicFeed, rate: u32, channels: u16, speed: f64) -> Self {
        Self {
            feed,
            rate: rate.max(1),
            channels: channels.max(1) as usize,
            speed,
            readers: Vec::new(),
            scratch: Vec::new(),
        }
    }

    /// Applies the voice level to `block` (interleaved, starting `first_frame` frames into
    /// the run) and adds every music clip playing in it.
    fn mix_into(&mut self, block: &mut [f32], first_frame: u64) {
        let mix = self
            .feed
            .mix
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let ch = self.channels;
        let frames = block.len() / ch;
        let dt = self.speed / f64::from(self.rate);
        let t0 = self.feed.out_start + first_frame as f64 * dt;
        let voice = db_to_gain(mix.soundtrack.voice_gain_db);
        if (voice - 1.0).abs() > 1e-4 {
            block.iter_mut().for_each(|s| *s *= voice);
        }
        if self.speed > 4.0 {
            return;
        }
        self.readers.retain(|r| {
            mix.soundtrack
                .music
                .iter()
                .any(|c| c.id == r.id && c.path == r.path)
        });
        for clip in &mix.soundtrack.music {
            let Some((s, e)) = clip.span(mix.video_len) else {
                continue;
            };
            let first = (((s - t0) / dt).ceil().max(0.0) as usize).min(frames);
            let last = (((e - t0) / dt).ceil().max(0.0) as usize).min(frames);
            if first >= last {
                continue;
            }
            let t_first = t0 + first as f64 * dt;
            let Some(want) = clip.file_time(t_first, mix.video_len) else {
                continue;
            };
            let n = last - first;
            self.scratch.clear();
            self.scratch.resize(n * ch, 0.0);
            let r = match self.readers.iter().position(|r| r.id == clip.id) {
                Some(i) => i,
                None => {
                    self.readers.push(ClipReader {
                        id: clip.id,
                        path: clip.path.clone(),
                        reader: None,
                        pos: f64::NAN,
                    });
                    self.readers.len() - 1
                }
            };
            let reader = &mut self.readers[r];
            let mut filled = 0;
            let mut pos = want;
            let mut reopened = 0;
            while filled < n * ch && reopened < 3 {
                if reader.reader.is_none() || (reader.pos - pos).abs() > 0.08 {
                    reader.reader = AudioReader::open_at_speed(
                        &clip.path,
                        pos,
                        None,
                        self.rate,
                        self.channels as u16,
                        self.speed,
                    )
                    .map_err(|e| log::warn!("preview music: {e}"))
                    .ok();
                    reader.pos = pos;
                    reopened += 1;
                }
                let Some(open) = reader.reader.as_mut() else {
                    break;
                };
                let got = open.read(&mut self.scratch[filled..]).unwrap_or(0) / ch * ch;
                filled += got;
                reader.pos += (got / ch) as f64 * dt;
                if got == 0 {
                    // The file ended: loop from its start, or stay silent.
                    reader.reader = None;
                    if !clip.looped {
                        break;
                    }
                    pos = 0.0;
                    reader.pos = f64::NAN;
                } else {
                    pos = reader.pos;
                }
            }
            for k in 0..n {
                let t = t_first + k as f64 * dt;
                let mut g = clip.gain_at(t, mix.video_len);
                if mix.soundtrack.ducking && !mix.duck.is_empty() {
                    let amount = duck_amount(&mix.duck, t) as f32;
                    g *= db_to_gain(-mix.soundtrack.ducking_db * amount);
                }
                for c in 0..ch {
                    block[(first + k) * ch + c] += self.scratch[k * ch + c] * g;
                }
            }
        }
        block.iter_mut().for_each(|s| *s = s.clamp(-1.0, 1.0));
    }
}

/// The output device, opened on first use and kept for the editor window's lifetime.
pub struct Output {
    stream: cpal::Stream,
    pub ring: Arc<Ring>,
}

impl Output {
    pub fn open() -> Option<Output> {
        let device = cpal::default_host().default_output_device()?;
        let supported = match device.default_output_config() {
            Ok(c) => c,
            Err(e) => {
                log::warn!("no audio output: {e}");
                return None;
            }
        };
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let ring = Ring::new(config.sample_rate, config.channels);
        let stream = match format {
            cpal::SampleFormat::F32 => build::<f32>(&device, &config, &ring),
            cpal::SampleFormat::I16 => build::<i16>(&device, &config, &ring),
            cpal::SampleFormat::U16 => build::<u16>(&device, &config, &ring),
            cpal::SampleFormat::I32 => build::<i32>(&device, &config, &ring),
            other => {
                log::warn!("unsupported audio sample format {other:?}");
                return None;
            }
        };
        match stream {
            Ok(stream) => Some(Output { stream, ring }),
            Err(e) => {
                log::warn!("audio output: {e}");
                None
            }
        }
    }

    pub fn resume(&self) {
        if let Err(e) = self.stream.play() {
            log::warn!("audio output: {e}");
        }
    }

    pub fn pause(&self) {
        self.ring.stop();
        // Not every backend can pause; the ring plays silence either way.
        let _ = self.stream.pause();
    }
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    ring: &Arc<Ring>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let ring = Arc::clone(ring);
    let mut scratch: Vec<f32> = Vec::new();
    device.build_output_stream(
        *config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            scratch.resize(data.len(), 0.0);
            ring.render(&mut scratch, Instant::now());
            for (o, s) in data.iter_mut().zip(&scratch) {
                *o = T::from_sample(*s);
            }
        },
        |e| log::warn!("audio output: {e}"),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring() -> Arc<Ring> {
        Ring::new(1000, 1)
    }

    /// Real ffmpeg: two kept segments at 2× fill exactly half their length with sound.
    #[test]
    fn feeder_streams_segments_at_speed() {
        let Some(ffmpeg) = snaptern_media::ffmpeg_path() else {
            eprintln!("skipped: ffmpeg not found");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("tone.mp4");
        let ok = std::process::Command::new(ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("sine=frequency=440:sample_rate=48000:duration=2")
            .args(["-c:a", "aac"])
            .arg(&clip)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let r = Ring::new(8000, 1);
        let epoch = Instant::now();
        let g = r.start(epoch);
        feed_mixed(
            Arc::clone(&r),
            g,
            Some(clip),
            vec![(0.0, 0.5, 1.0), (1.0, 1.5, 1.0)],
            2.0,
            None,
        );
        // Drain in 50 ms steps of simulated time until the feeder is done.
        let mut out = vec![0f32; 400];
        let (mut loud, mut step) = (0usize, 0u64);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let done = {
                let st = r.lock();
                st.ended && st.buffer.is_empty()
            };
            if done || Instant::now() > deadline {
                break;
            }
            let before = r.lock().position;
            r.render(&mut out, epoch + Duration::from_millis(step * 50));
            if r.lock().position > before {
                step += 1;
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
            loud += out.iter().filter(|s| s.abs() > 0.05).count();
        }
        let played = r.lock().position;
        assert!((3900..=4100).contains(&played), "{played} frames");
        assert!(loud > 2000, "{loud} audible samples");
    }

    /// Real ffmpeg: music is mixed at its volume and ducked by the set amount under speech.
    #[test]
    fn music_is_mixed_and_ducked() {
        let Some(ffmpeg) = snaptern_media::ffmpeg_path() else {
            eprintln!("skipped: ffmpeg not found");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let tone = dir.path().join("tone.wav");
        let ok = std::process::Command::new(ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("aevalsrc=0.9*sin(2*PI*100*t):s=8000:d=4")
            .arg(&tone)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let mut clip = snaptern_core::soundtrack::MusicClip::new(1, tone, 4.0);
        clip.gain_db = 0.0;
        clip.fade_in = 0.0;
        clip.fade_out = 0.0;
        let mut soundtrack = Soundtrack::default();
        soundtrack.music.push(clip);
        soundtrack.ducking_db = 12.0;
        let mix = Arc::new(Mutex::new(Mix {
            soundtrack,
            video_len: 4.0,
            duck: vec![(1.0, 2.5)],
        }));
        let mut mixer = Mixer::new(
            MusicFeed {
                mix: Arc::clone(&mix),
                out_start: 0.0,
            },
            1000,
            1,
            1.0,
        );
        let rms = |b: &[f32]| (b.iter().map(|s| s * s).sum::<f32>() / b.len() as f32).sqrt();
        let mut open = vec![0f32; 500];
        mixer.mix_into(&mut open, 100);
        let mut ducked = vec![0f32; 500];
        mixer.mix_into(&mut ducked, 1300);
        let (a, b) = (rms(&open), rms(&ducked));
        assert!(a > 0.5, "music at full volume: {a}");
        let ratio = b / a;
        assert!(
            (ratio - db_to_gain(-12.0)).abs() < 0.03,
            "ducked by 12 dB: {ratio}"
        );
        mix.lock().unwrap().soundtrack.music[0].gain_db = -6.0;
        let mut quieter = vec![0f32; 500];
        mixer.mix_into(&mut quieter, 3000);
        assert!(
            (rms(&quieter) / a - db_to_gain(-6.0)).abs() < 0.03,
            "volume changes apply live"
        );
    }

    #[test]
    fn silent_until_started() {
        let r = ring();
        let mut out = [1.0f32; 8];
        r.render(&mut out, Instant::now());
        assert_eq!(out, [0.0; 8]);
    }

    #[test]
    fn plays_in_order_on_time() {
        let r = ring();
        let epoch = Instant::now();
        let g = r.start(epoch);
        assert!(r.push(g, &[1.0, 2.0, 3.0, 4.0]));
        let mut out = [0.0f32; 3];
        r.render(&mut out, epoch);
        assert_eq!(out, [1.0, 2.0, 3.0]);
        r.render(&mut out, epoch + Duration::from_millis(3));
        assert_eq!(out, [4.0, 0.0, 0.0]);
    }

    #[test]
    fn late_audio_skips_to_the_picture() {
        let r = ring();
        let epoch = Instant::now();
        let g = r.start(epoch);
        let samples: Vec<f32> = (0..400).map(|i| i as f32).collect();
        assert!(r.push(g, &samples));
        let mut out = [0.0f32; 2];
        // 200 ms in, nothing played yet: the callback jumps to sample 200.
        r.render(&mut out, epoch + Duration::from_millis(200));
        assert_eq!(out, [200.0, 201.0]);
    }

    #[test]
    fn early_audio_waits_for_the_epoch() {
        let r = ring();
        let now = Instant::now();
        let g = r.start(now + Duration::from_millis(100));
        assert!(r.push(g, &[5.0; 10]));
        let mut out = [9.0f32; 50];
        r.render(&mut out, now);
        assert!(out.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn mute_consumes_silently_and_stop_ends_the_run() {
        let r = ring();
        let epoch = Instant::now();
        let g = r.start(epoch);
        assert!(r.push(g, &[1.0, 1.0]));
        r.set_muted(true);
        let mut out = [7.0f32; 2];
        r.render(&mut out, epoch);
        assert_eq!(out, [0.0, 0.0]);
        r.stop();
        assert!(!r.push(g, &[1.0]));
    }
}
