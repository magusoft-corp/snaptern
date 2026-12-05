//! Voice detection and speech recognition on a real speech sample (the 11 s JFK clip). Needs a
//! 16 kHz mono WAV and, to transcribe, Parakeet or Whisper and ONNX Runtime:
//! `SNAPTERN_MODELS=<models dir> SNAPTERN_SPEECH_WAV=<file> cargo test -p snaptern-ml
//! --test speech -- --ignored`.

use snaptern_ml::{
    SPEECH_SAMPLE_RATE, SpeechEngine, Transcript, detect_speech, speech_engine, transcribe_speech,
};

fn sample() -> Option<Vec<f32>> {
    let wav = std::env::var_os("SNAPTERN_SPEECH_WAV")?;
    let data = std::fs::read(wav).unwrap();
    // 16-bit PCM after the "data" chunk header.
    let at = data.windows(4).position(|w| w == b"data").unwrap() + 8;
    let samples = data[at..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect();
    Some(samples)
}

/// Hands `samples` out the way `transcribe_speech` asks for them, 0 at the end.
fn reader(samples: &[f32]) -> impl FnMut(&mut [f32]) -> usize + '_ {
    let mut at = 0;
    move |buf: &mut [f32]| {
        let n = buf.len().min(samples.len() - at);
        buf[..n].copy_from_slice(&samples[at..at + n]);
        at += n;
        n
    }
}

fn seconds(samples: &[f32]) -> f64 {
    samples.len() as f64 / f64::from(SPEECH_SAMPLE_RATE)
}

fn text(transcript: &Transcript) -> String {
    let words: Vec<&str> = transcript.words.iter().map(|w| w.text.as_str()).collect();
    words.join(" ").to_lowercase()
}

fn assert_ordered(transcript: &Transcript, total: f64) {
    let words = &transcript.words;
    assert!(
        words
            .iter()
            .all(|w| 0.0 <= w.start && w.start < w.end && w.end <= total)
    );
    assert!(
        words.windows(2).all(|w| w[0].start <= w[1].start),
        "{words:?}"
    );
    let speech = &transcript.speech;
    assert!(speech.windows(2).all(|r| r[0].1 < r[1].0), "{speech:?}");
}

#[test]
#[ignore = "needs a speech sample"]
fn detects_speech_and_the_pause_after_ask_not() {
    let Some(samples) = sample() else {
        return;
    };
    let total = seconds(&samples);
    let mut reported = Vec::new();
    let regions = detect_speech(reader(&samples), total, |p| {
        reported.push(p);
        true
    });
    eprintln!("{regions:?}");
    assert!(regions.windows(2).all(|r| r[0].1 < r[1].0), "{regions:?}");
    assert!(
        regions
            .iter()
            .all(|&(s, e)| 0.0 <= s && s < e && e <= total)
    );
    let voiced: f64 = regions.iter().map(|(s, e)| e - s).sum();
    assert!(voiced > 0.6 * total, "{regions:?}");
    // The speaker stops for about a second between "ask not" (4.2 s) and "what" (5.1 s).
    let pause = |r: &[(f64, f64)]| r[0].1 > 4.1 && r[1].0 < 5.6 && r[1].0 - r[0].1 >= 0.5;
    assert!(regions.windows(2).any(pause), "{regions:?}");
    assert!(reported.windows(2).all(|p| p[0] <= p[1]));
    assert!(reported.last().is_some_and(|&p| p > 0.9 && p <= 1.0));
}

#[test]
#[ignore = "needs Parakeet or Whisper, ONNX Runtime and a speech sample"]
fn transcribes_words_with_times() {
    let Some(samples) = sample() else {
        return;
    };
    let total = seconds(&samples);
    let started = std::time::Instant::now();
    let transcript = transcribe_speech(reader(&samples), total, |_| true).unwrap();
    eprintln!("{transcript:?} in {:?}", started.elapsed());
    let text = text(&transcript);
    assert!(
        text.contains("ask not what your country can do for you"),
        "{text}"
    );
    assert_eq!(transcript.engine, speech_engine());
    assert_eq!(transcript.language.as_deref(), Some("en"));
    assert_ordered(&transcript, total);
    // Parakeet times each word (Whisper spreads a sentence's time over its words): every
    // word lies in detected speech.
    if transcript.engine == Some(SpeechEngine::Parakeet) {
        for w in &transcript.words {
            let inside = |&(s, e): &(f64, f64)| s - 0.25 <= w.start && w.end <= e + 0.25;
            assert!(transcript.speech.iter().any(inside), "{w:?}");
        }
    }
}

/// Four copies of the sample back to back (44 s), longer than one 30 s chunk.
#[test]
#[ignore = "needs Parakeet or Whisper, ONNX Runtime and a speech sample"]
fn long_speech_keeps_every_sentence() {
    let Some(one) = sample() else {
        return;
    };
    let samples: Vec<f32> = (0..4).flat_map(|_| one.iter().copied()).collect();
    let total = seconds(&samples);
    let transcript = transcribe_speech(reader(&samples), total, |_| true).unwrap();
    let text = text(&transcript);
    eprintln!("{text}");
    assert_eq!(text.matches("your country").count(), 8, "{text}");
    assert_ordered(&transcript, total);
    let last = transcript.words.last().unwrap();
    assert!(last.end > total - 1.5, "{last:?}");
}

#[test]
#[ignore = "needs Parakeet or Whisper, ONNX Runtime and a speech sample"]
fn cancelling_keeps_what_was_done() {
    let Some(one) = sample() else {
        return;
    };
    let samples: Vec<f32> = (0..4).flat_map(|_| one.iter().copied()).collect();
    let total = seconds(&samples);
    let transcript = transcribe_speech(reader(&samples), total, |p| p < 0.5).unwrap();
    let text = text(&transcript);
    eprintln!("{text}");
    assert!(text.contains("your country"), "{text}");
    assert!(text.matches("your country").count() < 8, "{text}");
    assert_ordered(&transcript, total);
}
