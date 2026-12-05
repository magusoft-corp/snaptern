//! Captions from speech with a local Whisper model (ONNX, English "tiny.en"/"base.en"
//! exports: `whisper/encoder_model.onnx`, `whisper/decoder_model.onnx`, `whisper/vocab.json`
//! in a models folder). Audio is 16 kHz mono; it is read in 30 s windows, decoded greedily
//! with timestamps, and returned as timed text segments.

use crate::{MlError, runtime};
use ort::value::Tensor;
use snaptern_core::subtitles::Word;
use std::collections::HashMap;
use std::path::PathBuf;

pub const SAMPLE_RATE: u32 = 16_000;
const N_FFT: usize = 400;
const HOP: usize = 160;
const N_MELS: usize = 80;
const WINDOW_SAMPLES: usize = 30 * SAMPLE_RATE as usize;
const FRAMES: usize = 3000;
const MAX_TOKENS: usize = 200;

// Special tokens of the English-only Whisper vocabulary.
const EOT: i64 = 50256;
const SOT: i64 = 50257;
const NO_TIMESTAMPS: i64 = 50362;
const TIMESTAMP_BEGIN: i64 = 50363;
/// Seconds per timestamp token.
const TIMESTAMP_STEP: f64 = 0.02;

/// One caption: `text` spoken from `start` to `end` (seconds from the start of the audio).
#[derive(Debug, Clone, PartialEq)]
pub struct CaptionSegment {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

fn files() -> Option<(PathBuf, PathBuf, PathBuf)> {
    runtime::model_dirs().iter().find_map(|dir| {
        let d = dir.join("whisper");
        let (e, m, v) = (
            d.join("encoder_model.onnx"),
            d.join("decoder_model.onnx"),
            d.join("vocab.json"),
        );
        (e.is_file() && m.is_file() && v.is_file()).then_some((e, m, v))
    })
}

/// Whether a Whisper model is installed (see the module docs for the files).
pub fn captions_available() -> bool {
    files().is_some()
}

/// Transcribes 16 kHz mono `samples`; `progress` gets 0–1 and may return false to stop
/// early (what was transcribed so far is returned).
pub fn transcribe(
    samples: &[f32],
    progress: impl FnMut(f32) -> bool,
) -> Result<Vec<CaptionSegment>, MlError> {
    let mut at = 0;
    let total = samples.len() as f64 / f64::from(SAMPLE_RATE);
    transcribe_stream(
        |buf| {
            let n = buf.len().min(samples.len() - at);
            buf[..n].copy_from_slice(&samples[at..at + n]);
            at += n;
            n
        },
        total,
        progress,
    )
}

/// Like [`transcribe`], reading samples on demand from `read` (fills the buffer, returns how
/// many it wrote, 0 at the end), so at most one 30 s window is in memory. `total_seconds`
/// only scales the progress. Each window after the first starts where the last finished
/// sentence ended, so speech that crosses a window boundary isn't cut.
pub fn transcribe_stream(
    mut read: impl FnMut(&mut [f32]) -> usize,
    total_seconds: f64,
    mut progress: impl FnMut(f32) -> bool,
) -> Result<Vec<CaptionSegment>, MlError> {
    let whisper = Whisper::load()?;
    let rate = f64::from(SAMPLE_RATE);
    let mut out = Vec::new();
    let mut buf: Vec<f32> = Vec::with_capacity(WINDOW_SAMPLES);
    // Absolute sample index of `buf[0]`.
    let mut offset = 0usize;
    let mut ended = false;
    loop {
        while !ended && buf.len() < WINDOW_SAMPLES {
            let have = buf.len();
            buf.resize(WINDOW_SAMPLES, 0.0);
            let n = read(&mut buf[have..]);
            buf.truncate(have + n);
            ended = n == 0;
        }
        if buf.is_empty() {
            break;
        }
        let start = offset as f64 / rate;
        let mut advance = buf.len();
        // Skip near-silent windows (no speech to find, and Whisper tends to invent some).
        if rms(&buf) > 0.002 {
            let window_secs = buf.len() as f64 / rate;
            let found = whisper.window(&buf)?;
            // A full window continues after its last finished sentence (when that's far
            // enough in to make progress); the final, partial one is read to its end.
            if buf.len() == WINDOW_SAMPLES
                && let Some(last) = found.last()
                && last.end > 5.0
                && last.end < window_secs
            {
                advance = ((last.end * rate) as usize).min(buf.len());
            }
            for mut seg in found {
                seg.start = (seg.start + start).min(start + window_secs);
                seg.end = (seg.end + start).min(start + window_secs);
                if seg.end > seg.start {
                    out.push(seg);
                }
            }
        }
        buf.drain(..advance);
        offset += advance;
        let done = if total_seconds > 0.0 {
            (offset as f64 / rate / total_seconds).min(1.0) as f32
        } else {
            0.0
        };
        if !progress(done) {
            break;
        }
        if ended && buf.is_empty() {
            break;
        }
    }
    Ok(out)
}

/// An installed Whisper model: file paths, vocabulary and mel filters. Its sessions come
/// from the shared cache, so they load on first use and are released when idle.
pub(crate) struct Whisper {
    encoder: PathBuf,
    decoder: PathBuf,
    vocab: Vocabulary,
    filters: Vec<f32>,
}

impl Whisper {
    pub(crate) fn load() -> Result<Self, MlError> {
        let (encoder, decoder, vocab) =
            files().ok_or_else(|| MlError::ModelMissing("whisper/encoder_model.onnx".into()))?;
        Ok(Self {
            encoder,
            decoder,
            vocab: Vocabulary::load(&vocab)?,
            filters: mel_filters(N_FFT, N_MELS),
        })
    }

    /// Caption segments in up to 30 s of audio, in seconds from its start (they may run a
    /// little past its end).
    pub(crate) fn window(&self, samples: &[f32]) -> Result<Vec<CaptionSegment>, MlError> {
        let mel = log_mel(samples, &self.filters);
        let ids = runtime::with_models(|models| {
            let hidden = {
                let session = models.session(&self.encoder)?;
                let input = Tensor::from_array(([1usize, N_MELS, FRAMES], mel))?;
                let outputs = session.run(ort::inputs!["input_features" => input])?;
                let (shape, values) = outputs[0].try_extract_tensor::<f32>()?;
                let dims: Vec<usize> = shape.iter().map(|&d| d as usize).collect();
                (dims, values.to_vec())
            };
            decode(models.session(&self.decoder)?, &hidden)
        })?;
        Ok(segments(&ids, &self.vocab))
    }

    /// Words in up to 30 s of audio, in seconds from its start.
    pub(crate) fn words(&self, samples: &[f32]) -> Result<Vec<Word>, MlError> {
        let seconds = samples.len() as f64 / f64::from(SAMPLE_RATE);
        Ok(spread_words(&self.window(samples)?, seconds))
    }
}

/// Splits caption segments into words. Whisper only times whole segments, so each segment's
/// time is shared among its words in proportion to their letters and digits (punctuation
/// isn't spoken). Times are clamped to `0..=limit` seconds.
pub(crate) fn spread_words(segments: &[CaptionSegment], limit: f64) -> Vec<Word> {
    let mut out = Vec::new();
    for seg in segments {
        let (start, end) = (seg.start.clamp(0.0, limit), seg.end.clamp(0.0, limit));
        let words: Vec<&str> = seg.text.split_whitespace().collect();
        let weight = |w: &str| w.chars().filter(|c| c.is_alphanumeric()).count().max(1);
        let total: usize = words.iter().map(|w| weight(w)).sum();
        let mut done = 0;
        for w in words {
            let at = |n: usize| start + (end - start) * n as f64 / total as f64;
            let from = at(done);
            done += weight(w);
            out.push(Word::new(from, at(done), w));
        }
    }
    out
}

fn rms(s: &[f32]) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt()
}

/// Greedy decoding with Whisper's timestamp rules; returns the generated tokens (no SOT).
fn decode(
    session: &mut ort::session::Session,
    hidden: &(Vec<usize>, Vec<f32>),
) -> Result<Vec<i64>, MlError> {
    let mut tokens: Vec<i64> = vec![SOT];
    for _ in 0..MAX_TOKENS {
        let ids = Tensor::from_array(([1usize, tokens.len()], tokens.clone()))?;
        let states = Tensor::from_array((hidden.0.clone(), hidden.1.clone()))?;
        let outputs = session.run(ort::inputs![
            "input_ids" => ids,
            "encoder_hidden_states" => states,
        ])?;
        let (shape, logits) = outputs[0].try_extract_tensor::<f32>()?;
        let vocab = *shape.last().unwrap_or(&0) as usize;
        let last = &logits[logits.len() - vocab..];
        let next = pick(last, &tokens);
        if next == EOT {
            break;
        }
        tokens.push(next);
    }
    Ok(tokens[1..].to_vec())
}

/// Best next token after `so_far` under the timestamp rules.
fn pick(logits: &[f32], so_far: &[i64]) -> i64 {
    let generated = &so_far[1..];
    let last_ts = generated.last().is_some_and(|&t| t >= TIMESTAMP_BEGIN);
    let prev_ts = generated.len() < 2 || generated[generated.len() - 2] >= TIMESTAMP_BEGIN;
    // Timestamps come in pairs around text and never go back.
    let (allow_text, allow_ts) = if generated.is_empty() {
        (false, true)
    } else if last_ts && prev_ts {
        (true, false)
    } else if last_ts {
        (false, true)
    } else {
        (true, true)
    };
    let floor = generated
        .iter()
        .rev()
        .find(|&&t| t >= TIMESTAMP_BEGIN)
        .copied()
        .unwrap_or(TIMESTAMP_BEGIN);
    let mut best = (EOT, f32::NEG_INFINITY);
    for (i, &v) in logits.iter().enumerate() {
        let id = i as i64;
        let ok = if id == EOT {
            !generated.is_empty() && !(last_ts && !prev_ts)
        } else if id >= TIMESTAMP_BEGIN {
            allow_ts && id >= floor
        } else if id >= SOT {
            // Other special tokens (SOT … NO_TIMESTAMPS) are never generated.
            let _ = NO_TIMESTAMPS;
            false
        } else {
            allow_text
        };
        if ok && v > best.1 {
            best = (id, v);
        }
    }
    best.0
}

/// Timestamp-delimited segments of the generated tokens.
fn segments(ids: &[i64], vocab: &Vocabulary) -> Vec<CaptionSegment> {
    let mut out = Vec::new();
    let mut start: Option<f64> = None;
    let mut text: Vec<i64> = Vec::new();
    for &id in ids {
        if id >= TIMESTAMP_BEGIN {
            let t = (id - TIMESTAMP_BEGIN) as f64 * TIMESTAMP_STEP;
            match start {
                Some(s) if !text.is_empty() => {
                    let words = vocab.decode(&text);
                    let words = words.trim();
                    // "[BLANK_AUDIO]", "(music)": sounds, not speech.
                    let marker = (words.starts_with('[') && words.ends_with(']'))
                        || (words.starts_with('(') && words.ends_with(')'));
                    if !words.is_empty() && !marker {
                        out.push(CaptionSegment {
                            start: s,
                            end: t,
                            text: words.to_string(),
                        });
                    }
                    text.clear();
                    start = None;
                }
                _ => start = Some(t),
            }
        } else if id < EOT {
            text.push(id);
        }
    }
    out
}

/// Byte-level BPE vocabulary (GPT-2 style) for turning token ids back into text.
struct Vocabulary {
    tokens: HashMap<i64, String>,
    bytes: HashMap<char, u8>,
}

impl Vocabulary {
    fn load(path: &std::path::Path) -> Result<Vocabulary, MlError> {
        let data = std::fs::read_to_string(path).map_err(|e| MlError::Other(e.to_string()))?;
        let map = parse_vocab(&data)
            .ok_or_else(|| MlError::Other(format!("{}: not a vocabulary", path.display())))?;
        Ok(Vocabulary {
            tokens: map.into_iter().map(|(k, v)| (v, k)).collect(),
            bytes: byte_decoder(),
        })
    }

    fn decode(&self, ids: &[i64]) -> String {
        let mut bytes = Vec::new();
        for id in ids {
            if let Some(t) = self.tokens.get(id) {
                bytes.extend(t.chars().filter_map(|c| self.bytes.get(&c)));
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// `{"token": id, …}` without a JSON dependency (the file is flat string → integer).
fn parse_vocab(data: &str) -> Option<Vec<(String, i64)>> {
    let mut out = Vec::new();
    let mut chars = data.trim().strip_prefix('{')?.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace() || *c == ',') {
            chars.next();
        }
        match chars.next()? {
            '}' => break,
            '"' => {}
            _ => return None,
        }
        let mut key = String::new();
        loop {
            match chars.next()? {
                '"' => break,
                '\\' => match chars.next()? {
                    'n' => key.push('\n'),
                    't' => key.push('\t'),
                    'r' => key.push('\r'),
                    'u' => {
                        let hex: String = (0..4).filter_map(|_| chars.next()).collect();
                        let code = u32::from_str_radix(&hex, 16).ok()?;
                        key.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    }
                    other => key.push(other),
                },
                c => key.push(c),
            }
        }
        while chars.peek().is_some_and(|c| c.is_whitespace() || *c == ':') {
            chars.next();
        }
        let mut num = String::new();
        while chars
            .peek()
            .is_some_and(|c| c.is_ascii_digit() || *c == '-')
        {
            num.push(chars.next()?);
        }
        out.push((key, num.parse().ok()?));
    }
    Some(out)
}

/// GPT-2's printable-character stand-ins for bytes, reversed.
fn byte_decoder() -> HashMap<char, u8> {
    let mut bs: Vec<u32> = (u32::from(b'!')..=u32::from(b'~'))
        .chain(0xA1..=0xAC)
        .chain(0xAE..=0xFF)
        .collect();
    let mut cs = bs.clone();
    let mut n = 0;
    for b in 0..256u32 {
        if !bs.contains(&b) {
            bs.push(b);
            cs.push(256 + n);
            n += 1;
        }
    }
    bs.into_iter()
        .zip(cs)
        .filter_map(|(b, c)| Some((char::from_u32(c)?, b as u8)))
        .collect()
}

/// Slaney-style mel filter bank (as librosa, Whisper and NeMo) for 16 kHz audio,
/// `n_mels × (n_fft/2 + 1)`.
pub(crate) fn mel_filters(n_fft: usize, n_mels: usize) -> Vec<f32> {
    let hz_to_mel = |f: f64| {
        if f < 1000.0 {
            f / (200.0 / 3.0)
        } else {
            15.0 + (f / 1000.0).ln() / (6.4f64.ln() / 27.0)
        }
    };
    let mel_to_hz = |m: f64| {
        if m < 15.0 {
            m * (200.0 / 3.0)
        } else {
            1000.0 * ((m - 15.0) * (6.4f64.ln() / 27.0)).exp()
        }
    };
    let bins = n_fft / 2 + 1;
    let fft_freqs: Vec<f64> = (0..bins)
        .map(|k| k as f64 * f64::from(SAMPLE_RATE) / n_fft as f64)
        .collect();
    let (lo, hi) = (hz_to_mel(0.0), hz_to_mel(f64::from(SAMPLE_RATE) / 2.0));
    let points: Vec<f64> = (0..n_mels + 2)
        .map(|i| mel_to_hz(lo + (hi - lo) * i as f64 / (n_mels + 1) as f64))
        .collect();
    let mut out = vec![0f32; n_mels * bins];
    for m in 0..n_mels {
        let (f0, f1, f2) = (points[m], points[m + 1], points[m + 2]);
        let norm = 2.0 / (f2 - f0);
        for (k, &f) in fft_freqs.iter().enumerate() {
            let w = ((f - f0) / (f1 - f0)).min((f2 - f) / (f2 - f1)).max(0.0);
            out[m * bins + k] = (w * norm) as f32;
        }
    }
    out
}

/// Whisper's log-mel spectrogram of up to 30 s of audio (zero-padded), `N_MELS × FRAMES`.
fn log_mel(samples: &[f32], filters: &[f32]) -> Vec<f32> {
    let mut audio = vec![0f32; WINDOW_SAMPLES];
    audio[..samples.len().min(WINDOW_SAMPLES)]
        .copy_from_slice(&samples[..samples.len().min(WINDOW_SAMPLES)]);
    // Centered frames: reflect-pad by half a window.
    let pad = N_FFT / 2;
    let mut padded = Vec::with_capacity(audio.len() + 2 * pad);
    padded.extend((1..=pad).rev().map(|i| audio[i]));
    padded.extend_from_slice(&audio);
    padded.extend((0..pad).map(|i| audio[audio.len() - 2 - i]));
    let window: Vec<f32> = (0..N_FFT)
        .map(|n| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * n as f32 / N_FFT as f32).cos())
        .collect();
    let bins = N_FFT / 2 + 1;
    let (cos, sin): (Vec<f32>, Vec<f32>) = (0..bins * N_FFT)
        .map(|i| {
            let (k, n) = (i / N_FFT, i % N_FFT);
            let a = -2.0 * std::f64::consts::PI * (k * n) as f64 / N_FFT as f64;
            (a.cos() as f32, a.sin() as f32)
        })
        .unzip();
    let mut mel = vec![0f32; N_MELS * FRAMES];
    let mut frame = vec![0f32; N_FFT];
    let mut power = vec![0f32; bins];
    for t in 0..FRAMES {
        let at = t * HOP;
        for n in 0..N_FFT {
            frame[n] = padded[at + n] * window[n];
        }
        for k in 0..bins {
            let (c, s) = (&cos[k * N_FFT..][..N_FFT], &sin[k * N_FFT..][..N_FFT]);
            let (mut re, mut im) = (0f32, 0f32);
            for n in 0..N_FFT {
                re += frame[n] * c[n];
                im += frame[n] * s[n];
            }
            power[k] = re * re + im * im;
        }
        for m in 0..N_MELS {
            let f = &filters[m * bins..][..bins];
            let e: f32 = f.iter().zip(&power).map(|(a, b)| a * b).sum();
            mel[m * FRAMES + t] = e.max(1e-10).log10();
        }
    }
    let max = mel.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    for v in &mut mel {
        *v = (v.max(max - 8.0) + 4.0) / 4.0;
    }
    mel
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_round_trip_through_the_gpt2_alphabet() {
        let d = byte_decoder();
        assert_eq!(d.len(), 256);
        assert_eq!(d.get(&'Ġ'), Some(&b' '));
        assert_eq!(d.get(&'a'), Some(&b'a'));
    }

    #[test]
    fn parses_a_flat_vocabulary() {
        let v = parse_vocab(r#"{"!": 0, "Ġthe": 262, "a\"b": 7}"#).unwrap();
        assert_eq!(v[1], ("Ġthe".to_string(), 262));
        assert_eq!(v[2], ("a\"b".to_string(), 7));
    }

    #[test]
    fn segments_between_timestamp_pairs() {
        let vocab = Vocabulary {
            tokens: [(1, "Hello".to_string()), (2, "Ġworld".to_string())].into(),
            bytes: byte_decoder(),
        };
        let ids = [
            TIMESTAMP_BEGIN,
            1,
            2,
            TIMESTAMP_BEGIN + 50,
            TIMESTAMP_BEGIN + 60,
            1,
        ];
        let s = segments(&ids, &vocab);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].text, "Hello world");
        assert!((s[0].end - 1.0).abs() < 1e-9);
    }

    #[test]
    fn timestamps_open_and_close_text() {
        let mut logits = vec![0f32; 51864];
        logits[5] = 3.0; // text
        logits[TIMESTAMP_BEGIN as usize] = 1.0;
        // First token is a timestamp.
        assert_eq!(pick(&logits, &[SOT]), TIMESTAMP_BEGIN);
        // After an opening timestamp, text.
        assert_eq!(pick(&logits, &[SOT, TIMESTAMP_BEGIN]), 5);
    }

    #[test]
    fn segment_time_is_spread_over_words_by_length() {
        let segment = |start, end, text: &str| CaptionSegment {
            start,
            end,
            text: text.into(),
        };
        let segs = [
            segment(1.0, 2.0, " Hi, everyone."),
            segment(29.0, 31.0, "Last"),
        ];
        let words = spread_words(&segs, 30.0);
        let text: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(text, ["Hi,", "everyone.", "Last"]);
        // Two letters and eight: a fifth of the second, then the rest.
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(words[0].start, 1.0) && near(words[0].end, 1.2));
        assert!(near(words[1].start, 1.2) && near(words[1].end, 2.0));
        // Clamped to the audio.
        assert!(near(words[2].start, 29.0) && near(words[2].end, 30.0));
    }

    #[test]
    fn mel_filters_cover_the_spectrum() {
        let f = mel_filters(N_FFT, N_MELS);
        let bins = N_FFT / 2 + 1;
        assert!((0..N_MELS).all(|m| f[m * bins..][..bins].iter().any(|&w| w > 0.0)));
    }
}
