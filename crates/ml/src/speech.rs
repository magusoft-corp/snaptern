//! Speech in a recording: where someone speaks (voice detection with earshot, no model
//! needed) and what they say (Parakeet TDT when installed, else the English Whisper model).
//!
//! The audio is read once, in 16 ms frames. Each stretch of speech is collected with a little
//! audio either side and transcribed as soon as it ends; stretches that resume within a short
//! pause share a chunk, and a chunk that reaches 25 s is cut at its quietest moment after
//! 15 s. So at most 25 s of audio is held at a time.

use crate::{MlError, captions, captions::Whisper, parakeet, parakeet::Parakeet};
use snaptern_core::subtitles::{Word, guess_language};
use std::{convert::Infallible, path::PathBuf};

pub const SPEECH_SAMPLE_RATE: u32 = 16_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechEngine {
    /// Parakeet TDT 0.6B v3: 25 European languages, with punctuation and capitals.
    Parakeet,
    /// The English Whisper model that captions use.
    Whisper,
}

impl SpeechEngine {
    pub fn label(self) -> &'static str {
        match self {
            SpeechEngine::Parakeet => "Parakeet (25 European languages)",
            SpeechEngine::Whisper => "Whisper (English)",
        }
    }
}

/// Best installed engine: Parakeet, else the existing Whisper files, else None.
pub fn speech_engine() -> Option<SpeechEngine> {
    if parakeet::find().is_some() {
        Some(SpeechEngine::Parakeet)
    } else if captions::captions_available() {
        Some(SpeechEngine::Whisper)
    } else {
        None
    }
}

/// A model file to download: its name in the model's folder, a pinned URL, its SHA-256 and
/// its size in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelFile {
    pub name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

/// The folder, inside a models folder, that holds [`PARAKEET_FILES`].
pub const PARAKEET_DIR: &str = "parakeet-tdt-0.6b-v3";

macro_rules! parakeet_url {
    ($name:literal) => {
        concat!(
            "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/",
            "8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce/",
            $name
        )
    };
}

/// The int8 Parakeet export, about 670 MB. Features are computed in Rust, so the export's
/// `nemo128.onnx` preprocessor and `config.json` aren't needed.
pub const PARAKEET_FILES: [ModelFile; 3] = [
    ModelFile {
        name: "encoder-model.int8.onnx",
        url: parakeet_url!("encoder-model.int8.onnx"),
        sha256: "6139d2fa7e1b086097b277c7149725edbab89cc7c7ae64b23c741be4055aff09",
        size: 652_183_999,
    },
    ModelFile {
        name: "decoder_joint-model.int8.onnx",
        url: parakeet_url!("decoder_joint-model.int8.onnx"),
        sha256: "eea7483ee3d1a30375daedc8ed83e3960c91b098812127a0d99d1c8977667a70",
        size: 18_202_004,
    },
    ModelFile {
        name: "vocab.txt",
        url: parakeet_url!("vocab.txt"),
        sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
        size: 93_939,
    },
];

/// CC BY 4.0 attribution for the model (NVIDIA parakeet-tdt-0.6b-v3, ONNX export by
/// istupakov).
pub const PARAKEET_CREDIT: &str = "Speech recognition uses Parakeet TDT 0.6B v3 by NVIDIA \
     (https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), converted to ONNX by istupakov \
     (https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx), licensed under CC BY 4.0 \
     (https://creativecommons.org/licenses/by/4.0/).";

/// `<snaptern_core::settings::data_dir()>/models/parakeet-tdt-0.6b-v3` (where the app
/// downloads it).
pub fn parakeet_install_dir() -> PathBuf {
    snaptern_core::settings::data_dir()
        .join("models")
        .join(PARAKEET_DIR)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Transcript {
    /// Absolute seconds from the stream start, punctuation attached, no spaces.
    pub words: Vec<Word>,
    /// Voice-detection regions, seconds, sorted.
    pub speech: Vec<(f64, f64)>,
    pub engine: Option<SpeechEngine>,
    /// ISO 639-1 via `snaptern_core::subtitles::guess_language`.
    pub language: Option<String>,
}

/// Voice detection only (no model needed), one streaming pass. `read` fills the buffer with
/// 16 kHz mono samples and returns how many it wrote, 0 at the end; `total_seconds` only
/// scales `progress` (0–1), which may return false to stop early with what was found so far.
pub fn detect_speech(
    read: impl FnMut(&mut [f32]) -> usize,
    total_seconds: f64,
    progress: impl FnMut(f32) -> bool,
) -> Vec<(f64, f64)> {
    let Ok(regions) = listen::<Infallible>(read, total_seconds, progress, false, |_| Ok(()));
    regions
}

/// Voice detection, then transcription of the speech with the best installed engine, in one
/// streaming pass (same `read` and `progress` as [`detect_speech`]). Stopping early returns
/// what was transcribed so far. No engine installed: [`MlError::ModelMissing`].
pub fn transcribe_speech(
    read: impl FnMut(&mut [f32]) -> usize,
    total_seconds: f64,
    progress: impl FnMut(f32) -> bool,
) -> Result<Transcript, MlError> {
    let recognizer = Recognizer::load()?;
    let mut words: Vec<Word> = Vec::new();
    let speech = listen::<MlError>(read, total_seconds, progress, true, |chunk| {
        let offset = chunk.start as f64 * FRAME_SECONDS;
        let limit = offset + chunk.audio.len() as f64 / f64::from(SPEECH_SAMPLE_RATE);
        for word in recognizer.transcribe(&chunk.audio)? {
            let start = (word.start + offset).min(limit);
            let end = (word.end + offset).clamp(start, limit);
            words.push(Word::new(start, end, word.text));
        }
        Ok(())
    })?;
    let text = words
        .iter()
        .map(|w| w.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    Ok(Transcript {
        language: guess_language(&text).map(str::to_owned),
        words,
        speech,
        engine: Some(recognizer.engine()),
    })
}

enum Recognizer {
    Parakeet(Parakeet),
    Whisper(Whisper),
}

impl Recognizer {
    fn load() -> Result<Self, MlError> {
        match speech_engine() {
            Some(SpeechEngine::Parakeet) => Parakeet::load().map(Self::Parakeet),
            Some(SpeechEngine::Whisper) => Whisper::load().map(Self::Whisper),
            None => Err(MlError::ModelMissing(PARAKEET_DIR.into())),
        }
    }

    fn engine(&self) -> SpeechEngine {
        match self {
            Self::Parakeet(_) => SpeechEngine::Parakeet,
            Self::Whisper(_) => SpeechEngine::Whisper,
        }
    }

    /// Words in up to 30 s of audio, in seconds from its start.
    fn transcribe(&self, audio: &[f32]) -> Result<Vec<Word>, MlError> {
        match self {
            Self::Parakeet(model) => model.transcribe(audio),
            Self::Whisper(model) => model.words(audio),
        }
    }
}

const FRAME: usize = earshot::FRAME_SIZE;
const FRAME_SECONDS: f64 = FRAME as f64 / SPEECH_SAMPLE_RATE as f64;
/// Samples read per call.
const BLOCK: usize = SPEECH_SAMPLE_RATE as usize;

/// Frames in `seconds`, rounded.
const fn frames(seconds: f64) -> usize {
    (seconds / FRAME_SECONDS + 0.5) as usize
}

/// Reads the audio once through voice detection. With `collect`, each stretch of speech
/// goes to `chunk` as soon as it's complete. Returns the speech regions in seconds.
fn listen<E>(
    mut read: impl FnMut(&mut [f32]) -> usize,
    total_seconds: f64,
    mut progress: impl FnMut(f32) -> bool,
    collect: bool,
    mut chunk: impl FnMut(Chunk) -> Result<(), E>,
) -> Result<Vec<(f64, f64)>, E> {
    let mut listener = Listener {
        detector: earshot::Detector::default_boxed(),
        segmenter: Segmenter::default(),
        chunker: collect.then(Chunker::default),
        regions: Vec::new(),
    };
    let mut block = vec![0f32; BLOCK];
    let mut partial: Vec<f32> = Vec::with_capacity(FRAME);
    let mut read_samples = 0usize;
    let mut reported = 0f32;
    loop {
        let n = read(&mut block);
        if n == 0 {
            break;
        }
        read_samples += n;
        let mut data = &block[..n];
        if !partial.is_empty() {
            let take = (FRAME - partial.len()).min(data.len());
            partial.extend_from_slice(&data[..take]);
            data = &data[take..];
            if partial.len() == FRAME {
                if let Some(found) = listener.frame(&partial) {
                    chunk(found)?;
                }
                partial.clear();
            }
        }
        let (frames, rest) = data.as_chunks::<FRAME>();
        for frame in frames {
            if let Some(found) = listener.frame(frame) {
                chunk(found)?;
            }
        }
        partial.extend_from_slice(rest);
        // Everything before the open chunk is done.
        let done = listener.pending_from().unwrap_or(read_samples);
        if total_seconds > 0.0 {
            let seconds = done as f64 / f64::from(SPEECH_SAMPLE_RATE);
            reported = reported.max((seconds / total_seconds).min(1.0) as f32);
        }
        if !progress(reported) {
            listener.chunker = None;
            listener.finish();
            return Ok(listener.regions(read_samples));
        }
    }
    if !partial.is_empty()
        && let Some(found) = listener.frame(&partial)
    {
        chunk(found)?;
    }
    if let Some(found) = listener.finish() {
        chunk(found)?;
    }
    Ok(listener.regions(read_samples))
}

struct Listener {
    detector: Box<earshot::Detector>,
    segmenter: Segmenter,
    chunker: Option<Chunker>,
    /// Speech regions in frames, end exclusive.
    regions: Vec<(usize, usize)>,
}

impl Listener {
    /// Takes the next frame (short only at the end of the audio).
    fn frame(&mut self, samples: &[f32]) -> Option<Chunk> {
        let score = if samples.len() == FRAME {
            self.detector.predict(samples)
        } else {
            let mut padded = [0f32; FRAME];
            padded[..samples.len()].copy_from_slice(samples);
            self.detector.predict(&padded[..])
        };
        self.step(samples, score.as_f32())
    }

    fn step(&mut self, samples: &[f32], score: f32) -> Option<Chunk> {
        let event = self.segmenter.push(score);
        if let Some(Event::End(start, end)) = event {
            self.regions.push((start, end));
        }
        self.chunker.as_mut()?.push(samples, score, event)
    }

    fn finish(&mut self) -> Option<Chunk> {
        let event = self.segmenter.finish();
        if let Some(Event::End(start, end)) = event {
            self.regions.push((start, end));
        }
        self.chunker.as_mut()?.finish(event)
    }

    /// First sample of the chunk being collected.
    fn pending_from(&self) -> Option<usize> {
        let chunker = self.chunker.as_ref()?;
        Some(chunker.open?.start * FRAME)
    }

    fn regions(&self, samples: usize) -> Vec<(f64, f64)> {
        let end = samples as f64 / f64::from(SPEECH_SAMPLE_RATE);
        self.regions
            .iter()
            .map(|&(a, b)| {
                let at = |f: usize| (f as f64 * FRAME_SECONDS).min(end);
                (at(a), at(b))
            })
            .filter(|(a, b)| b > a)
            .collect()
    }
}

// Voice detection: earshot's segmenter defaults, made streaming, with a longer pause ending
// a region so regions follow phrases rather than single words.
const SMOOTHING: f32 = 0.4;
const ATTACK: f32 = 0.6;
const DECAY: f32 = 0.5;
/// Voiced frames in a row that open a region.
const START_FRAMES: usize = 2;
/// A region starts this many frames before its first voiced one (the score lags the voice).
const PREROLL: usize = 5;
/// Quiet frames in a row that close a region.
const END_FRAMES: usize = frames(0.3);

/// A region boundary, in frames: it opened at `Start(start)`, or it was `End(start, end)`
/// (end exclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    Start(usize),
    End(usize, usize),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Region {
    #[default]
    Silence,
    /// Voiced frames in a row so far.
    Pending(usize),
    /// `end` is the frame after the last voiced one; `quiet` counts frames since.
    Voice {
        start: usize,
        end: usize,
        quiet: usize,
    },
}

/// Hysteresis over smoothed voice scores.
#[derive(Default)]
struct Segmenter {
    frame: usize,
    smoothed: f32,
    state: Region,
}

impl Segmenter {
    fn push(&mut self, score: f32) -> Option<Event> {
        let n = self.frame;
        self.frame += 1;
        self.smoothed = SMOOTHING * self.smoothed + (1.0 - SMOOTHING) * score;
        match self.state {
            Region::Silence | Region::Pending(_) => {
                if self.smoothed < ATTACK {
                    self.state = Region::Silence;
                    return None;
                }
                let voiced = match self.state {
                    Region::Pending(v) => v + 1,
                    _ => 1,
                };
                if voiced < START_FRAMES {
                    self.state = Region::Pending(voiced);
                    return None;
                }
                let start = (n + 1 - voiced).saturating_sub(PREROLL);
                self.state = Region::Voice {
                    start,
                    end: n + 1,
                    quiet: 0,
                };
                Some(Event::Start(start))
            }
            Region::Voice { start, end, quiet } => {
                if self.smoothed >= DECAY {
                    self.state = Region::Voice {
                        start,
                        end: n + 1,
                        quiet: 0,
                    };
                    None
                } else if quiet + 1 >= END_FRAMES {
                    self.state = Region::Silence;
                    Some(Event::End(start, end))
                } else {
                    self.state = Region::Voice {
                        start,
                        end,
                        quiet: quiet + 1,
                    };
                    None
                }
            }
        }
    }

    /// Closes a region still open at the end of the audio.
    fn finish(&mut self) -> Option<Event> {
        match std::mem::take(&mut self.state) {
            Region::Voice { start, end, .. } => Some(Event::End(start, end)),
            _ => None,
        }
    }
}

// Transcription chunks, in frames.
/// Audio kept either side of the speech.
const PAD: usize = frames(0.2);
/// Speech that resumes within this pause joins the same chunk.
const JOIN: usize = frames(1.5);
/// A chunk that reaches `MAX_CHUNK` is cut at its quietest moment after `MIN_CHUNK`.
const MIN_CHUNK: usize = frames(15.0);
const MAX_CHUNK: usize = frames(25.0);
/// Audio kept while nobody speaks, for the padding before the next region.
const LOOKBACK: usize = PAD + PREROLL + START_FRAMES + 16;
/// Frames either side averaged when looking for the quietest moment (±32 ms).
const QUIET_RADIUS: usize = 2;

/// Speech audio to transcribe, starting `start` frames into the stream.
struct Chunk {
    start: usize,
    audio: Vec<f32>,
}

#[derive(Debug, Clone, Copy)]
struct Open {
    start: usize,
    speaking: bool,
    /// The frame after the last region that ended.
    end: usize,
}

/// Collects the audio around speech regions into chunks to transcribe.
#[derive(Default)]
struct Chunker {
    /// Frame index of `audio[0]` and `scores[0]`.
    first: usize,
    audio: Vec<f32>,
    scores: Vec<f32>,
    open: Option<Open>,
}

impl Chunker {
    /// Takes the next frame (`samples` is short only at the end of the audio), its voice
    /// score and the region boundary it confirmed; returns a chunk when one is complete.
    fn push(&mut self, samples: &[f32], score: f32, event: Option<Event>) -> Option<Chunk> {
        self.audio.extend_from_slice(samples);
        self.scores.push(score);
        let now = self.first + self.scores.len();
        match (event, self.open.as_mut()) {
            (Some(Event::Start(start)), None) => {
                let start = start.saturating_sub(PAD).max(self.first);
                self.drop_before(start);
                self.open = Some(Open {
                    start,
                    speaking: true,
                    end: now,
                });
            }
            (Some(Event::Start(_)), Some(open)) => open.speaking = true,
            (Some(Event::End(_, end)), Some(open)) => {
                open.speaking = false;
                open.end = end;
            }
            _ => {}
        }
        let Some(open) = self.open else {
            if self.scores.len() > 2 * LOOKBACK {
                self.drop_before(now - LOOKBACK);
            }
            return None;
        };
        if !open.speaking && now >= open.end + JOIN {
            return self.take((open.end + PAD).min(now), false);
        }
        if now - open.start >= MAX_CHUNK {
            let cut = self.quietest(open.start + MIN_CHUNK, now);
            return self.take(cut, true);
        }
        None
    }

    /// The chunk still open at the end of the audio; `event` closes the last region.
    fn finish(&mut self, event: Option<Event>) -> Option<Chunk> {
        let now = self.first + self.scores.len();
        let open = self.open?;
        let end = match event {
            Some(Event::End(_, end)) => end,
            _ => open.end,
        };
        self.take((end + PAD).min(now), false)
    }

    /// Cuts the open chunk at frame `end`; with `more` the chunk goes on from there.
    fn take(&mut self, end: usize, more: bool) -> Option<Chunk> {
        let open = self.open.as_mut()?;
        let start = open.start;
        if more {
            open.start = end;
        } else {
            self.open = None;
        }
        let chunk = (end > start).then(|| {
            let from = (start - self.first) * FRAME;
            let to = ((end - self.first) * FRAME).min(self.audio.len());
            Chunk {
                start,
                audio: self.audio[from..to].to_vec(),
            }
        });
        self.drop_before(end);
        chunk
    }

    /// The frame in `from..to` with the lowest voice score averaged over a few frames; among
    /// equal averages, the frame that is quietest itself.
    fn quietest(&self, from: usize, to: usize) -> usize {
        let key = |frame: usize| {
            let i = frame - self.first;
            let window = &self.scores
                [i.saturating_sub(QUIET_RADIUS)..(i + QUIET_RADIUS + 1).min(self.scores.len())];
            // Exact for earshot's scores (multiples of 2⁻¹⁵), so equal windows tie.
            let sum: f64 = window.iter().map(|&s| f64::from(s)).sum();
            (sum / window.len() as f64, self.scores[i])
        };
        (from..to)
            .min_by(|&a, &b| {
                let (a, b) = (key(a), key(b));
                a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
            })
            .unwrap_or(to)
    }

    fn drop_before(&mut self, frame: usize) {
        let n = frame.saturating_sub(self.first).min(self.scores.len());
        self.scores.drain(..n);
        self.audio.drain(..(n * FRAME).min(self.audio.len()));
        self.first += n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regions found in per-frame scores.
    fn segment(scores: &[f32]) -> Vec<(usize, usize)> {
        let mut segmenter = Segmenter::default();
        let mut out = Vec::new();
        for &score in scores {
            if let Some(Event::End(a, b)) = segmenter.push(score) {
                out.push((a, b));
            }
        }
        if let Some(Event::End(a, b)) = segmenter.finish() {
            out.push((a, b));
        }
        out
    }

    /// Scores of `frames` frames, voiced (0.9) inside `voiced` and quiet (0.05) elsewhere.
    fn scores(frames: usize, voiced: &[(usize, usize)]) -> Vec<f32> {
        (0..frames)
            .map(|f| {
                if voiced.iter().any(|&(a, b)| (a..b).contains(&f)) {
                    0.9
                } else {
                    0.05
                }
            })
            .collect()
    }

    /// Runs a listener without the detector; each frame's samples hold its frame index.
    fn chunks(scores: &[f32]) -> (Vec<Chunk>, Vec<(usize, usize)>, usize) {
        let mut listener = Listener {
            detector: earshot::Detector::default_boxed(),
            segmenter: Segmenter::default(),
            chunker: Some(Chunker::default()),
            regions: Vec::new(),
        };
        let mut out = Vec::new();
        let mut held = 0;
        for (f, &score) in scores.iter().enumerate() {
            out.extend(listener.step(&[f as f32; FRAME], score));
            held = held.max(listener.chunker.as_ref().unwrap().audio.len());
        }
        out.extend(listener.finish());
        (out, listener.regions, held)
    }

    /// The frames a chunk covers, checking its audio is exactly those frames.
    fn span(chunk: &Chunk) -> (usize, usize) {
        assert_eq!(chunk.audio.len() % FRAME, 0);
        for (i, frame) in chunk.audio.as_chunks::<FRAME>().0.iter().enumerate() {
            assert!(frame.iter().all(|&v| v == (chunk.start + i) as f32));
        }
        (chunk.start, chunk.start + chunk.audio.len() / FRAME)
    }

    #[test]
    fn regions_follow_speech_and_bridge_short_pauses() {
        // Speech 1–3 s, a 0.16 s pause, 3.16–4 s, then a 1 s pause and 5–6 s.
        let s = scores(400, &[(62, 188), (198, 250), (312, 375)]);
        let regions = segment(&s);
        assert_eq!(regions.len(), 2, "{regions:?}");
        let (a, b) = regions[0];
        assert!(
            (55..62).contains(&a) && (250..253).contains(&b),
            "{regions:?}"
        );
        let (a, b) = regions[1];
        assert!(
            (305..312).contains(&a) && (375..378).contains(&b),
            "{regions:?}"
        );
    }

    #[test]
    fn a_click_is_not_speech() {
        let mut s = scores(100, &[]);
        s[50] = 1.0;
        assert!(segment(&s).is_empty());
        // Speech still open at the end is closed there.
        assert_eq!(segment(&scores(100, &[(80, 100)])).len(), 1);
    }

    #[test]
    fn nearby_speech_shares_a_padded_chunk() {
        // Two phrases 1 s apart, then a pause longer than JOIN and a third phrase.
        let s = scores(800, &[(100, 200), (262, 350), (600, 700)]);
        let (found, regions, _) = chunks(&s);
        assert_eq!(regions.len(), 3, "{regions:?}");
        assert_eq!(found.len(), 2);
        let (a, b) = span(&found[0]);
        assert_eq!((a, b), (regions[0].0 - PAD, regions[1].1 + PAD));
        let (a, b) = span(&found[1]);
        assert_eq!((a, b), (regions[2].0 - PAD, regions[2].1 + PAD));
    }

    #[test]
    fn padding_stops_at_the_ends_of_the_audio() {
        let s = scores(300, &[(2, 300)]);
        let (found, _, _) = chunks(&s);
        assert_eq!(found.len(), 1);
        assert_eq!(span(&found[0]), (0, 300));
    }

    #[test]
    fn long_speech_is_cut_at_its_quietest_moment() {
        // 60 s of speech with short dips (still speech) at 8 s, 20 s, 31 s and 48 s; the one
        // at 20 s is the quietest within 15–25 s of the start.
        let total = frames(60.0);
        let mut s = scores(total, &[(0, total)]);
        for (at, depth) in [(8.0, 0.0), (20.0, 0.3), (31.0, 0.5), (48.0, 0.4)] {
            s[frames(at)] = depth;
        }
        let (found, regions, held) = chunks(&s);
        assert_eq!(regions.len(), 1, "speech never stopped: {regions:?}");
        let spans: Vec<(usize, usize)> = found.iter().map(span).collect();
        assert_eq!(spans[0], (0, frames(20.0)));
        // Chunks follow each other without gaps or overlap.
        assert!(spans.windows(2).all(|w| w[0].1 == w[1].0), "{spans:?}");
        assert_eq!(spans.last().unwrap().1, total);
        assert!(spans.iter().all(|(a, b)| b - a <= MAX_CHUNK), "{spans:?}");
        assert!(held <= MAX_CHUNK * FRAME, "{held}");
        assert!(MAX_CHUNK as f64 * FRAME_SECONDS + 2.0 * PAD as f64 * FRAME_SECONDS <= 30.0);
    }

    #[test]
    fn silence_keeps_only_a_little_audio() {
        let (found, regions, held) = chunks(&scores(frames(30.0), &[]));
        assert!(found.is_empty() && regions.is_empty());
        assert!(held <= 2 * LOOKBACK * FRAME + FRAME, "{held}");
    }

    #[test]
    fn detection_reads_once_and_reports_progress() {
        // 2.5 s of silence, read in uneven pieces.
        let total = 40_000;
        let mut at = 0;
        let mut calls = Vec::new();
        let regions = detect_speech(
            |buf| {
                let n = buf.len().min(7_001).min(total - at);
                buf[..n].fill(0.0);
                at += n;
                n
            },
            2.5,
            |p| {
                calls.push(p);
                true
            },
        );
        assert!(regions.is_empty());
        assert_eq!(at, total);
        assert!(calls.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(calls.last().copied(), Some(1.0));
    }

    #[test]
    fn detection_stops_when_cancelled() {
        let mut reads = 0;
        detect_speech(
            |buf| {
                reads += 1;
                buf.fill(0.0);
                buf.len()
            },
            100.0,
            |_| false,
        );
        assert_eq!(reads, 1);
    }

    #[test]
    fn engine_labels() {
        assert_eq!(
            SpeechEngine::Parakeet.label(),
            "Parakeet (25 European languages)"
        );
        assert_eq!(SpeechEngine::Whisper.label(), "Whisper (English)");
        assert_eq!(
            PARAKEET_FILES.iter().map(|f| f.size).sum::<u64>(),
            670_479_942
        );
        assert!(PARAKEET_FILES.iter().all(|f| f.url.ends_with(f.name)));
    }
}
