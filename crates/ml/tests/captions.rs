//! Whisper captions on a real speech sample. Needs the model and a 16 kHz mono WAV:
//! `SNAPTERN_MODELS=<dir with whisper/> SNAPTERN_SPEECH_WAV=<file> cargo test -p snaptern-ml
//! --test captions -- --ignored`.

#[test]
#[ignore = "needs a Whisper model and a speech sample"]
fn transcribes_speech_with_timestamps() {
    let Some(wav) = std::env::var_os("SNAPTERN_SPEECH_WAV") else {
        return;
    };
    let data = std::fs::read(wav).unwrap();
    // 16-bit PCM after the "data" chunk header.
    let at = data.windows(4).position(|w| w == b"data").unwrap() + 8;
    let samples: Vec<f32> = data[at..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect();
    let started = std::time::Instant::now();
    let segments = snaptern_ml::transcribe(&samples, |_| true).unwrap();
    eprintln!("{:?} in {:?}", segments, started.elapsed());
    let text: String = segments
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let lower = text.to_lowercase();
    assert!(
        lower.contains("ask not what your country can do for you"),
        "{text}"
    );
    assert!(segments.windows(2).all(|w| w[0].start <= w[1].start));
    assert!(segments.iter().all(|s| s.end > s.start && s.end <= 11.5));
}

/// Speech longer than one 30 s window: the sentence crossing the boundary is kept whole.
#[test]
#[ignore = "needs a Whisper model and a speech sample"]
fn long_speech_crosses_windows() {
    let Some(wav) = std::env::var_os("SNAPTERN_SPEECH_WAV") else {
        return;
    };
    let data = std::fs::read(wav).unwrap();
    let at = data.windows(4).position(|w| w == b"data").unwrap() + 8;
    let one: Vec<f32> = data[at..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect();
    // Four times the 11 s sample: the third copy straddles the 30 s mark.
    let samples: Vec<f32> = (0..4).flat_map(|_| one.iter().copied()).collect();
    let segments = snaptern_ml::transcribe(&samples, |_| true).unwrap();
    let text: String = segments
        .iter()
        .map(|s| s.text.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    eprintln!("{segments:#?}");
    assert_eq!(text.matches("your country").count(), 8, "{text}");
    assert!(segments.windows(2).all(|w| w[0].start <= w[1].start + 0.01));
}
