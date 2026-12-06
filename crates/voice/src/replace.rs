//! Replacing a recording's narration: plan the pieces of speech, convert those not converted
//! before, line each new piece up with the original and match its level, and assemble the
//! track the project plays instead of the recorded sound.
//!
//! Converted pieces are kept in `<stem>.voice/pieces/`, named after the recording, the piece
//! and the voice, so running again (another cut, a crash, a cancelled run) only pays for the
//! pieces that are missing, and exports never need the network.

use crate::elevenlabs::{ApiError, Client, Convert, OutputFormat, Subscription};
use snaptern_core::video::VideoProject;
use snaptern_core::voice::{
    VoiceChunk, VoiceProvider, VoiceReplacement, estimate_credits, plan_chunks, sample_span,
    voice_dir,
};
use snaptern_media::voice_track::{Assembly, Piece, assemble, extract_piece};
use snaptern_media::{AudioReader, MediaError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// What to convert the speech into.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub voice_id: String,
    pub voice_name: String,
    pub model: String,
    pub remove_noise: bool,
}

/// Where the voice is in the recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tracks {
    /// Sound track with the voice (the microphone's own, else the mix).
    pub voice: usize,
    /// The computer's sound on a track of its own.
    pub other: Option<usize>,
}

impl Tracks {
    pub fn of(info: &snaptern_media::MediaInfo) -> Tracks {
        match info.separate_tracks() {
            Some((voice, other)) => Tracks {
                voice,
                other: Some(other),
            },
            None => Tracks::default(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum VoiceError {
    #[error("no speech was found in the kept part of the recording")]
    NoSpeech,
    #[error("{0}")]
    Api(#[from] ApiError),
    #[error("{0}")]
    Media(#[from] MediaError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("cancelled")]
    Cancelled,
}

/// What converting the speech would upload and cost.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// Pieces in source seconds.
    pub chunks: Vec<(f64, f64)>,
    /// Pieces converted before (for this voice), which cost nothing.
    pub cached: usize,
    /// Seconds of speech still to upload.
    pub upload_seconds: f64,
    /// Credits that costs.
    pub credits: u64,
}

/// Progress of [`replace`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    /// Piece `done` of `total` (`done` already converted or found).
    Converting { done: usize, total: usize },
    /// Putting the track together, 0–1.
    Assembling(f32),
}

/// The pieces the project's speech makes: speech ranges from voice detection, kept segments.
fn chunks(project: &VideoProject) -> Result<Vec<(f64, f64)>, VoiceError> {
    let speech = project.speech.as_deref().unwrap_or_default();
    let chunks = plan_chunks(speech, &project.segments(), project.duration);
    if chunks.is_empty() {
        return Err(VoiceError::NoSpeech);
    }
    Ok(chunks)
}

/// The cost of converting the project's speech into `request`'s voice.
pub fn plan(project: &VideoProject, tracks: Tracks, request: &Request) -> Result<Plan, VoiceError> {
    let chunks = chunks(project)?;
    let identity = identity(&project.source);
    let mut cached = 0;
    let mut upload = 0.0;
    for &(a, b) in &chunks {
        let key = piece_key(&identity, tracks.voice, a, b, request);
        if find_piece(&project.source, &key).is_some() {
            cached += 1;
        } else {
            upload += b - a;
        }
    }
    Ok(Plan {
        chunks,
        cached,
        upload_seconds: upload,
        credits: estimate_credits(upload),
    })
}

/// Converts the first seconds of speech ([`sample_span`]) to hear the voice before paying for
/// all of it. Returns the converted sound (the voice alone).
pub fn sample(
    project: &VideoProject,
    tracks: Tracks,
    request: &Request,
    client: &Client,
    subscription: Option<&Subscription>,
    cancel: &AtomicBool,
) -> Result<PathBuf, VoiceError> {
    let span = sample_span(&chunks(project)?).ok_or(VoiceError::NoSpeech)?;
    let mut format = subscription
        .map(Subscription::output_format)
        .unwrap_or_default();
    convert_piece(
        &project.source,
        tracks.voice,
        span,
        request,
        client,
        &mut format,
        cancel,
    )
}

/// Converts every piece of speech that isn't converted yet and assembles the new voice.
pub fn replace(
    project: &VideoProject,
    tracks: Tracks,
    request: &Request,
    client: &Client,
    subscription: Option<&Subscription>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<VoiceReplacement, VoiceError> {
    let chunks = chunks(project)?;
    let mut format = subscription
        .map(Subscription::output_format)
        .unwrap_or_default();
    let total = chunks.len();
    let mut files = Vec::with_capacity(total);
    for (i, &span) in chunks.iter().enumerate() {
        progress(Progress::Converting { done: i, total });
        let file = convert_piece(
            &project.source,
            tracks.voice,
            span,
            request,
            client,
            &mut format,
            cancel,
        )?;
        files.push(file);
    }
    progress(Progress::Converting { done: total, total });
    let pieces: Vec<VoiceChunk> = chunks
        .iter()
        .zip(&files)
        .map(|(&(start, end), file)| VoiceChunk {
            start,
            end,
            file: file.clone(),
        })
        .collect();
    let track = assemble_track(
        project,
        tracks,
        &pieces,
        &request.voice_name,
        cancel,
        progress,
    )?;
    Ok(VoiceReplacement {
        provider: VoiceProvider::ElevenLabs,
        voice_id: request.voice_id.clone(),
        voice_name: request.voice_name.clone(),
        model: request.model.clone(),
        remove_noise: request.remove_noise,
        chunks: pieces,
        track,
        enabled: true,
        plan: subscription.map(|s| s.tier.clone()).unwrap_or_default(),
    })
}

/// Builds (or finds) the track for `chunks`: each piece lined up with the recorded voice and
/// brought to its level, the recorded sound everywhere else.
pub fn assemble_track(
    project: &VideoProject,
    tracks: Tracks,
    chunks: &[VoiceChunk],
    voice_name: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<PathBuf, VoiceError> {
    let dir = voice_dir(&project.source);
    std::fs::create_dir_all(&dir)?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    hash.update(format!("{}:{:?}", identity(&project.source), tracks).as_bytes());
    for c in chunks {
        hash.update(format!("{:.3}-{:.3}:{}\n", c.start, c.end, c.file.display()).as_bytes());
    }
    let name = format!(
        "{}-{}.m4a",
        slug(voice_name),
        &hex(hash.finish().as_ref())[..12]
    );
    let track = dir.join(name);
    if track.is_file() {
        return Ok(track);
    }
    let mut placed = Vec::with_capacity(chunks.len());
    for c in chunks {
        if cancel.load(Ordering::Relaxed) {
            return Err(VoiceError::Cancelled);
        }
        let (offset, gain_db) = line_up(&project.source, tracks.voice, c)?;
        placed.push((c, offset, gain_db));
    }
    let pieces: Vec<Piece> = placed
        .iter()
        .map(|(c, offset, gain_db)| Piece {
            start: c.start,
            end: c.end,
            file: &c.file,
            offset: *offset,
            gain_db: *gain_db,
        })
        .collect();
    let part = track.with_extension("m4a.part");
    let result = assemble(
        &Assembly {
            source: &project.source,
            duration: project.duration,
            voice_track: tracks.voice,
            other_track: tracks.other,
            pieces: &pieces,
            output: &part,
        },
        &mut |f| {
            progress(Progress::Assembling(f));
            !cancel.load(Ordering::Relaxed)
        },
    );
    match result {
        Ok(()) => {
            std::fs::rename(&part, &track)?;
            Ok(track)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(match e {
                MediaError::Cancelled => VoiceError::Cancelled,
                e => e.into(),
            })
        }
    }
}

/// The converted piece for `span`: from the cache, else uploaded now and kept.
fn convert_piece(
    source: &Path,
    track: usize,
    (start, end): (f64, f64),
    request: &Request,
    client: &Client,
    format: &mut OutputFormat,
    cancel: &AtomicBool,
) -> Result<PathBuf, VoiceError> {
    let key = piece_key(&identity(source), track, start, end, request);
    if let Some(found) = find_piece(source, &key) {
        return Ok(found);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(VoiceError::Cancelled);
    }
    let dir = pieces_dir(source);
    std::fs::create_dir_all(&dir)?;
    let wav = tempfile::Builder::new()
        .prefix("upload-")
        .suffix(".wav")
        .tempfile_in(&dir)?
        .into_temp_path();
    extract_piece(source, track, start, end, &wav)?;
    let audio = std::fs::read(&wav)?;
    let convert = |format: OutputFormat| {
        client.convert(
            &Convert {
                voice_id: &request.voice_id,
                model: &request.model,
                remove_noise: request.remove_noise,
                format,
                audio: &audio,
            },
            cancel,
        )
    };
    let bytes = match convert(*format) {
        // The plan may not allow the better format after all: fall back to 128 kbps MP3.
        Err(ApiError::Forbidden(_) | ApiError::Rejected(_)) if *format != OutputFormat::Mp3 => {
            *format = OutputFormat::Mp3;
            convert(*format)?
        }
        r => r?,
    };
    let out = dir.join(format!("{key}.{}", format.extension()));
    let part = out.with_extension("part");
    std::fs::write(&part, &bytes)?;
    std::fs::rename(&part, &out)?;
    Ok(out)
}

fn pieces_dir(source: &Path) -> PathBuf {
    voice_dir(source).join("pieces")
}

fn find_piece(source: &Path, key: &str) -> Option<PathBuf> {
    ["mp3", "wav"]
        .iter()
        .map(|ext| pieces_dir(source).join(format!("{key}.{ext}")))
        .find(|p| p.is_file())
}

/// The recording as it is on disk: its size and modification time.
fn identity(source: &Path) -> String {
    std::fs::metadata(source)
        .map(|m| {
            let modified = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            format!("{}:{modified}", m.len())
        })
        .unwrap_or_default()
}

/// Name of a converted piece: the recording, the track and span, the voice and its settings.
fn piece_key(identity: &str, track: usize, start: f64, end: f64, r: &Request) -> String {
    let text = format!(
        "{identity}|{track}|{start:.3}|{end:.3}|{}|{}|{}",
        r.voice_id, r.model, r.remove_noise
    );
    hex(ring::digest::digest(&ring::digest::SHA256, text.as_bytes()).as_ref())[..32].to_string()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A file-name-safe version of a voice name: `rachel`, `my-voice`.
fn slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() {
        "voice".into()
    } else {
        s.chars().take(32).collect()
    }
}

/// Rate the level and timing are compared at.
const ANALYSIS_RATE: u32 = 16_000;
/// One level value per 10 ms.
const FRAME: usize = 160;
/// How far the new voice may run early or late, in frames (±250 ms).
const MAX_LAG: i64 = 25;

/// How late the new voice runs in its file (seconds; negative when early) and the volume
/// change that brings it to the recorded voice's level.
fn line_up(source: &Path, track: usize, chunk: &VoiceChunk) -> Result<(f64, f32), VoiceError> {
    let original = read_all(AudioReader::open_track(
        source,
        track,
        chunk.start,
        Some(chunk.end),
        ANALYSIS_RATE,
        1,
    )?)?;
    let converted = read_all(AudioReader::open(&chunk.file, 0.0, None, ANALYSIS_RATE, 1)?)?;
    Ok(match_pieces(&original, &converted))
}

fn read_all(mut reader: AudioReader) -> Result<Vec<f32>, VoiceError> {
    let mut all = Vec::new();
    let mut buf = vec![0f32; 8192];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        all.extend_from_slice(&buf[..n]);
    }
    Ok(all)
}

fn envelope(samples: &[f32]) -> Vec<f64> {
    samples
        .chunks(FRAME)
        .map(|f| {
            (f.iter().map(|&x| f64::from(x) * f64::from(x)).sum::<f64>() / f.len() as f64).sqrt()
        })
        .collect()
}

/// `(offset seconds, gain dB)` of `converted` against `original` (both at
/// [`ANALYSIS_RATE`], mono): the lag that best matches their loudness over time, and the level
/// difference where someone speaks.
fn match_pieces(original: &[f32], converted: &[f32]) -> (f64, f32) {
    let a = envelope(original);
    let b = envelope(converted);
    if a.len() < 10 || b.len() < 10 {
        return (0.0, 0.0);
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let (ma, mb) = (mean(&a), mean(&b));
    let mut best = (0i64, f64::MIN);
    for lag in -MAX_LAG..=MAX_LAG {
        let (mut num, mut da, mut db) = (0.0, 0.0, 0.0);
        for (i, &x) in a.iter().enumerate() {
            let j = i as i64 + lag;
            if j < 0 || j as usize >= b.len() {
                continue;
            }
            let (x, y) = (x - ma, b[j as usize] - mb);
            num += x * y;
            da += x * x;
            db += y * y;
        }
        let r = if da > 0.0 && db > 0.0 {
            num / (da * db).sqrt()
        } else {
            0.0
        };
        if r > best.1 {
            best = (lag, r);
        }
    }
    // A weak match (music, noise, a very different delivery) keeps the piece where it is.
    let lag = if best.1 >= 0.3 { best.0 } else { 0 };
    let offset = lag as f64 * FRAME as f64 / f64::from(ANALYSIS_RATE);

    // Level where the original speaks (above a tenth of its loudest frames).
    let peak = a.iter().cloned().fold(0.0, f64::max);
    let (mut ea, mut eb, mut n) = (0.0, 0.0, 0);
    for (i, &x) in a.iter().enumerate() {
        let j = i as i64 + lag;
        if x < peak * 0.1 || j < 0 || j as usize >= b.len() {
            continue;
        }
        ea += x * x;
        eb += b[j as usize] * b[j as usize];
        n += 1;
    }
    let gain = if n > 0 && ea > 1e-10 && eb > 1e-10 {
        (10.0 * (ea / eb).log10()).clamp(-12.0, 12.0) as f32
    } else {
        0.0
    };
    (offset, gain)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speech(len: usize, delay: usize, amp: f32) -> Vec<f32> {
        // Syllables: bursts of noise-like tone with pauses, so the level changes over time.
        (0..len)
            .map(|i| {
                let t = i as f32 / ANALYSIS_RATE as f32;
                let k = i.saturating_sub(delay) as f32 / ANALYSIS_RATE as f32;
                let on = i >= delay && ((k * 3.1).sin() > 0.2 || (k * 7.3).sin() > 0.7);
                if on { amp * (t * 2400.0).sin() } else { 0.0 }
            })
            .collect()
    }

    #[test]
    fn late_quieter_pieces_are_moved_and_brought_up() {
        let original = speech(48_000, 0, 0.5);
        // 40 ms late and half as loud.
        let converted = speech(48_000, 640, 0.25);
        let (offset, gain) = match_pieces(&original, &converted);
        assert!((offset - 0.04).abs() < 0.011, "{offset}");
        assert!((gain - 6.0).abs() < 1.0, "{gain}");
        assert_eq!(match_pieces(&[0.0; 100], &[0.0; 100]), (0.0, 0.0));
    }

    #[test]
    fn piece_names_depend_on_the_voice_and_span() {
        let r = Request {
            voice_id: "abc".into(),
            voice_name: "Rachel".into(),
            model: "m".into(),
            remove_noise: false,
        };
        let k = piece_key("10:1", 1, 2.0, 4.0, &r);
        assert_eq!(k.len(), 32);
        assert_eq!(k, piece_key("10:1", 1, 2.0, 4.0, &r));
        assert_ne!(k, piece_key("10:1", 1, 2.0, 4.1, &r));
        let other = Request {
            voice_id: "xyz".into(),
            ..r.clone()
        };
        assert_ne!(k, piece_key("10:1", 1, 2.0, 4.0, &other));
        assert_eq!(slug("Rachel (US) ✓"), "rachel--us");
        assert_eq!(slug("✓"), "voice");
    }

    #[test]
    fn plans_count_what_is_left_to_pay_for() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("rec.mp4");
        std::fs::write(&source, b"video").unwrap();
        let mut p = VideoProject::new(source.clone(), 60.0, 1920, 1080);
        let r = Request {
            voice_id: "abc".into(),
            voice_name: "Rachel".into(),
            model: "m".into(),
            remove_noise: false,
        };
        assert!(matches!(
            plan(&p, Tracks::default(), &r),
            Err(VoiceError::NoSpeech)
        ));
        p.speech = Some(vec![(1.0, 7.0), (20.0, 29.7)]);
        let first = plan(&p, Tracks::default(), &r).unwrap();
        assert_eq!(first.chunks.len(), 2);
        assert_eq!(first.cached, 0);
        let total: f64 = first.chunks.iter().map(|(a, b)| b - a).sum();
        assert!((first.upload_seconds - total).abs() < 1e-9);
        assert_eq!(first.credits, estimate_credits(total));
        // The first piece was converted before.
        let (a, b) = first.chunks[0];
        let key = piece_key(&identity(&source), 0, a, b, &r);
        std::fs::create_dir_all(pieces_dir(&source)).unwrap();
        std::fs::write(pieces_dir(&source).join(format!("{key}.mp3")), b"x").unwrap();
        let again = plan(&p, Tracks::default(), &r).unwrap();
        assert_eq!(again.cached, 1);
        let (c, d) = first.chunks[1];
        assert!((again.upload_seconds - (d - c)).abs() < 1e-9);
    }
}
