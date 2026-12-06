//! A recording's narration in another voice: which parts of the speech were converted, by
//! which voice, and the assembled track that plays instead of the recorded sound.
//!
//! Only speech is converted. Voice detection's ranges (padded a little so no syllable is
//! clipped) are cut to the kept part of the recording and grouped into pieces of at most
//! [`MAX_CHUNK`] seconds; everything between them keeps the recorded sound, so clicks and room
//! tone stay where they were. The new voice keeps the timing of the original, so captions,
//! cuts and speed changes still line up.
//!
//! The assembled track lies on the source timeline next to the recording
//! (`<stem>.voice/`), so preview and export read it in place of the recording's sound and
//! apply cuts, speed, music and loudness exactly as before. The original is never changed:
//! [`VoiceReplacement::enabled`] switches between the two.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Longest piece sent in one request, in seconds (the service takes up to five minutes).
pub const MAX_CHUNK: f64 = 120.0;
/// Shortest piece worth converting, in seconds.
pub const MIN_CHUNK: f64 = 0.3;
/// Silence added around detected speech so no syllable is clipped, in seconds.
pub const CHUNK_PAD: f64 = 0.15;
/// Pauses shorter than this stay inside one piece, in seconds.
pub const JOIN_GAP: f64 = 0.8;
/// Length of the sample played before converting everything, in seconds.
pub const SAMPLE_SECONDS: f64 = 10.0;
/// What ElevenLabs charges for a minute of voice changing, in credits.
pub const CREDITS_PER_MINUTE: f64 = 1000.0;

/// The voice service that made the new voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VoiceProvider {
    #[default]
    ElevenLabs,
}

impl VoiceProvider {
    pub fn label(self) -> &'static str {
        match self {
            VoiceProvider::ElevenLabs => "ElevenLabs",
        }
    }
}

/// One converted piece: source seconds and the file holding its new voice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceChunk {
    pub start: f64,
    pub end: f64,
    pub file: PathBuf,
}

/// The narration in another voice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceReplacement {
    pub provider: VoiceProvider,
    pub voice_id: String,
    pub voice_name: String,
    /// Model that converted the speech (`eleven_multilingual_sts_v2`).
    pub model: String,
    /// Background noise was removed from the speech before converting it.
    pub remove_noise: bool,
    pub chunks: Vec<VoiceChunk>,
    /// The assembled track on the source timeline (`<stem>.voice/…m4a`).
    pub track: PathBuf,
    /// Play the new voice; `false` plays the recording as it was.
    pub enabled: bool,
    /// The account's plan when the voice was made (`free`, `creator`, …); empty when unknown.
    pub plan: String,
}

impl Default for VoiceReplacement {
    fn default() -> Self {
        Self {
            provider: VoiceProvider::ElevenLabs,
            voice_id: String::new(),
            voice_name: String::new(),
            model: String::new(),
            remove_noise: false,
            chunks: Vec::new(),
            track: PathBuf::new(),
            enabled: true,
            plan: String::new(),
        }
    }
}

impl VoiceReplacement {
    /// The new voice plays: enabled and its track is on disk.
    pub fn is_playing(&self) -> bool {
        self.enabled && !self.track.as_os_str().is_empty() && self.track.is_file()
    }

    /// Seconds of speech in the new voice.
    pub fn seconds(&self) -> f64 {
        self.chunks.iter().map(|c| c.end - c.start).sum()
    }

    /// Why the new voice is a problem in a monetized video, if it is. ElevenLabs' free plan
    /// allows no commercial use and asks for a credit to elevenlabs.io; Snaptern doesn't add
    /// that credit for the user.
    pub fn warning(&self) -> Option<String> {
        (self.provider == VoiceProvider::ElevenLabs && self.plan.eq_ignore_ascii_case("free")).then(
            || {
                "New voice: made on the ElevenLabs free plan, which doesn't allow commercial \
                 use and asks you to credit elevenlabs.io."
                    .to_string()
            },
        )
    }
}

/// `<stem>.voice/` next to the source: converted pieces and assembled tracks.
pub fn voice_dir(source: &Path) -> PathBuf {
    source.with_extension("voice")
}

/// Pieces of speech to convert, in source seconds: `speech` padded by [`CHUNK_PAD`], cut to
/// the `keep` ranges (the kept segments), pauses under [`JOIN_GAP`] bridged, at most
/// [`MAX_CHUNK`] long and at least [`MIN_CHUNK`]. Pieces never span a cut.
pub fn plan_chunks(speech: &[(f64, f64)], keep: &[(f64, f64)], duration: f64) -> Vec<(f64, f64)> {
    let mut padded: Vec<(f64, f64)> = speech
        .iter()
        .filter(|(a, b)| b > a)
        .map(|&(a, b)| ((a - CHUNK_PAD).max(0.0), (b + CHUNK_PAD).min(duration)))
        .collect();
    padded.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    for &(ks, ke) in keep {
        let mut current: Option<(f64, f64)> = None;
        for &(a, b) in &padded {
            let (a, b) = (a.max(ks), b.min(ke));
            if b - a <= 1e-6 {
                continue;
            }
            current = match current {
                Some((ca, cb)) if a - cb < JOIN_GAP && b - ca <= MAX_CHUNK => Some((ca, cb.max(b))),
                Some(done) => {
                    push_split(&mut out, done);
                    Some((a.max(done.1), b))
                }
                None => Some((a, b)),
            };
        }
        if let Some(done) = current {
            push_split(&mut out, done);
        }
    }
    out
}

/// Adds `(a, b)`, split into equal parts when it is longer than [`MAX_CHUNK`].
fn push_split(out: &mut Vec<(f64, f64)>, (a, b): (f64, f64)) {
    let len = b - a;
    if len < MIN_CHUNK {
        return;
    }
    let parts = (len / MAX_CHUNK).ceil().max(1.0);
    let step = len / parts;
    for i in 0..parts as usize {
        let start = a + step * i as f64;
        let end = if i + 1 == parts as usize {
            b
        } else {
            start + step
        };
        out.push((start, end));
    }
}

/// The part converted for the sample: the start of the first piece, at most
/// [`SAMPLE_SECONDS`] long. Prefers a piece of at least three seconds.
pub fn sample_span(chunks: &[(f64, f64)]) -> Option<(f64, f64)> {
    let pick = chunks
        .iter()
        .find(|(a, b)| b - a >= 3.0)
        .or_else(|| chunks.first())?;
    Some((pick.0, pick.1.min(pick.0 + SAMPLE_SECONDS)))
}

/// Credits ElevenLabs charges for converting `seconds` of speech (whole seconds, rounded up).
pub fn estimate_credits(seconds: f64) -> u64 {
    (seconds.max(0.0).ceil() * CREDITS_PER_MINUTE / 60.0).ceil() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_is_padded_joined_and_kept_within_cuts() {
        let speech = [(1.0, 2.0), (2.5, 4.0), (10.0, 12.0), (20.0, 21.0)];
        let chunks = plan_chunks(&speech, &[(0.0, 15.0), (19.0, 30.0)], 30.0);
        assert_eq!(chunks.len(), 3);
        assert!((chunks[0].0 - 0.85).abs() < 1e-9 && (chunks[0].1 - 4.15).abs() < 1e-9);
        assert!((chunks[1].0 - 9.85).abs() < 1e-9 && (chunks[1].1 - 12.15).abs() < 1e-9);
        assert!((chunks[2].0 - 19.85).abs() < 1e-9);

        let cut = plan_chunks(&[(4.0, 8.0)], &[(0.0, 5.0), (7.0, 10.0)], 10.0);
        assert_eq!(cut.len(), 2, "a piece never spans a cut");
        assert!((cut[0].1 - 5.0).abs() < 1e-9 && (cut[1].0 - 7.0).abs() < 1e-9);

        assert!(plan_chunks(&[(1.0, 1.05)], &[(1.1, 9.0)], 10.0).is_empty());
        assert!(plan_chunks(&speech, &[], 30.0).is_empty());
    }

    #[test]
    fn long_speech_is_split_into_requests_the_service_takes() {
        let talk: Vec<(f64, f64)> = (0..100)
            .map(|i| (i as f64 * 3.0, i as f64 * 3.0 + 2.8))
            .collect();
        let chunks = plan_chunks(&talk, &[(0.0, 400.0)], 400.0);
        assert!(chunks.len() >= 3);
        for w in chunks.windows(2) {
            assert!(w[0].1 <= w[1].0 + 1e-9, "pieces don't overlap");
        }
        assert!(chunks.iter().all(|(a, b)| b - a <= MAX_CHUNK + 1e-9));

        let monologue = plan_chunks(&[(0.0, 300.0)], &[(0.0, 300.0)], 300.0);
        assert_eq!(monologue.len(), 3);
        assert!(monologue.iter().all(|(a, b)| (b - a - 100.0).abs() < 1e-6));
    }

    #[test]
    fn sample_and_estimate() {
        assert_eq!(sample_span(&[]), None);
        assert_eq!(sample_span(&[(1.0, 2.0), (5.0, 30.0)]), Some((5.0, 15.0)));
        assert_eq!(sample_span(&[(1.0, 2.0)]), Some((1.0, 2.0)));
        assert_eq!(estimate_credits(60.0), 1000);
        assert_eq!(estimate_credits(0.2), 17);
        assert_eq!(estimate_credits(0.0), 0);
    }

    #[test]
    fn free_plan_warns_and_old_projects_load() {
        let mut v = VoiceReplacement {
            plan: "free".into(),
            ..VoiceReplacement::default()
        };
        assert!(v.warning().unwrap().contains("elevenlabs.io"));
        v.plan = "creator".into();
        assert_eq!(v.warning(), None);
        assert!(!v.is_playing(), "no track yet");
        let loaded: VoiceReplacement = serde_json::from_str("{}").unwrap();
        assert!(loaded.enabled);
        assert_eq!(
            voice_dir(Path::new("/r/a.mp4")),
            PathBuf::from("/r/a.voice")
        );
    }
}
