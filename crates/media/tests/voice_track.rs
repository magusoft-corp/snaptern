//! The voice on a track of its own, pieces cut out for a voice service and the new voice put
//! back and exported, against the system ffmpeg; each test is skipped when ffmpeg or ffprobe
//! is missing.

use image::RgbaImage;
use snaptern_core::video::{ExportOptions, VideoFormat, VideoProject};
use snaptern_core::voice::VoiceReplacement;
use snaptern_media::voice_track::{Assembly, Piece, assemble, extract_piece, mux_sound};
use snaptern_media::{AudioReader, export, probe};
use std::path::{Path, PathBuf};
use std::process::Command;

const RATE: u32 = 48_000;
/// The recorded voice, the computer's sound and the new voice.
const VOICE_HZ: f64 = 1000.0;
const SYSTEM_HZ: f64 = 250.0;
const NEW_HZ: f64 = 500.0;

fn have_ffmpeg() -> bool {
    snaptern_media::ffmpeg_path().is_some() && snaptern_media::ffprobe_path().is_some()
}

fn ffmpeg(args: &[&str]) {
    let st = Command::new(snaptern_media::ffmpeg_path().unwrap())
        .args(["-v", "error", "-y"])
        .args(args)
        .status()
        .unwrap();
    assert!(st.success(), "ffmpeg {args:?}");
}

/// Ten seconds of black video with the tracks the recorder writes: the mix, the microphone
/// (a 1 kHz "voice" from 2 to 5 s) and the computer's sound (250 Hz throughout).
fn recording(dir: &Path) -> PathBuf {
    let out = dir.join("rec.mp4");
    let mic = format!("aevalsrc='0.5*sin(2*PI*{VOICE_HZ}*t)*between(t\\,2\\,5)':s={RATE}:d=10");
    let system = format!("aevalsrc='0.2*sin(2*PI*{SYSTEM_HZ}*t)':s={RATE}:d=10");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=320x240:r=30:d=10",
        "-f",
        "lavfi",
        "-i",
        &mic,
        "-f",
        "lavfi",
        "-i",
        &system,
        "-filter_complex",
        "[1:a][2:a]amix=inputs=2:duration=longest[a]",
        "-map",
        "0:v",
        "-map",
        "[a]",
        "-map",
        "1:a",
        "-map",
        "2:a",
        "-metadata:s:a:0",
        "handler_name=Mix",
        "-metadata:s:a:1",
        "handler_name=Microphone",
        "-metadata:s:a:2",
        "handler_name=System sound",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-c:a",
        "aac",
        "-b:a",
        "192k",
        out.to_str().unwrap(),
    ]);
    out
}

/// What a voice service sends back for the piece: a 500 Hz voice as long as the piece.
fn new_voice(dir: &Path, secs: f64) -> PathBuf {
    let out = dir.join("piece.mp3");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        &format!("aevalsrc='0.5*sin(2*PI*{NEW_HZ}*t)':s=44100:d={secs}"),
        "-ac",
        "1",
        out.to_str().unwrap(),
    ]);
    out
}

fn mono(path: &Path) -> Vec<f32> {
    let mut reader = AudioReader::open(path, 0.0, None, RATE, 1).unwrap();
    let mut all = Vec::new();
    let mut buf = vec![0f32; 8192];
    loop {
        let n = reader.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        all.extend_from_slice(&buf[..n]);
    }
    all
}

/// Amplitude of the `freq` component over `from..to` seconds (Goertzel).
fn tone(samples: &[f32], freq: f64, from: f64, to: f64) -> f64 {
    let window = &samples[(from * f64::from(RATE)) as usize..(to * f64::from(RATE)) as usize];
    let w = 2.0 * std::f64::consts::PI * freq / f64::from(RATE);
    let coeff = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f64, 0.0f64);
    for &x in window {
        let s0 = f64::from(x) + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    2.0 * (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0).sqrt() / window.len() as f64
}

#[test]
fn the_new_voice_replaces_only_the_speech_and_exports() {
    if !have_ffmpeg() {
        eprintln!("skipped: ffmpeg not found");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let rec = recording(dir.path());
    let info = probe(&rec).unwrap();
    assert_eq!(info.audio_tracks, ["Mix", "Microphone", "System sound"]);
    assert_eq!(info.separate_tracks(), Some((1, 2)));
    assert_eq!(info.voice_track(), 1);

    // The microphone alone goes to the voice service.
    let wav = dir.path().join("up.wav");
    extract_piece(&rec, 1, 1.8, 5.2, &wav).unwrap();
    let up = mono(&wav);
    assert!((up.len() as f64 / f64::from(RATE) - 3.4).abs() < 0.05);
    assert!(tone(&up, VOICE_HZ, 1.0, 2.0) > 0.3);
    assert!(
        tone(&up, SYSTEM_HZ, 1.0, 2.0) < 0.01,
        "no computer sound in it"
    );

    let piece = new_voice(dir.path(), 3.4);
    let track = dir.path().join("voice.m4a");
    let pieces = [Piece {
        start: 1.8,
        end: 5.2,
        file: &piece,
        offset: 0.0,
        gain_db: 0.0,
    }];
    assemble(
        &Assembly {
            source: &rec,
            duration: info.duration,
            voice_track: 1,
            other_track: Some(2),
            pieces: &pieces,
            output: &track,
        },
        &mut |_| true,
    )
    .unwrap();
    let out = mono(&track);
    assert!((out.len() as f64 / f64::from(RATE) - info.duration).abs() < 0.05);
    // The recorder's amix halves each source: the new voice keeps the voice's place in it.
    assert!(tone(&out, NEW_HZ, 2.5, 4.5) > 0.15, "the new voice plays");
    assert!(
        tone(&out, VOICE_HZ, 2.5, 4.5) < 0.01,
        "the old voice is gone"
    );
    assert!(
        tone(&out, SYSTEM_HZ, 2.5, 4.5) > 0.05,
        "the computer's sound stays"
    );
    assert!(tone(&out, SYSTEM_HZ, 7.0, 9.0) > 0.05);
    assert!(tone(&out, NEW_HZ, 7.0, 9.0) < 0.01);

    // Export with a cut reads the new voice in place of the recorded sound.
    let mut project = VideoProject::new(rec.clone(), info.duration, info.width, info.height);
    project.add_cut(0.0, 1.0);
    project.soundtrack.voice = Some(VoiceReplacement {
        track: track.clone(),
        ..VoiceReplacement::default()
    });
    assert_eq!(project.sound_path(), track.as_path());
    let exported = dir.path().join("out.mp4");
    let options = ExportOptions {
        format: VideoFormat::Mp4,
        ..ExportOptions::default()
    };
    export(
        &project,
        &options,
        &|_| RgbaImage::new(1, 1),
        &exported,
        &mut |_| true,
    )
    .unwrap();
    let sound = mono(&exported);
    // Source 2.5–4.5 s plays at 1.5–3.5 s after the 1 s cut.
    assert!(tone(&sound, NEW_HZ, 1.5, 3.5) > 0.1);
    assert!(tone(&sound, VOICE_HZ, 1.5, 3.5) < 0.01);

    // Switched off, the recording sounds as it was.
    project.soundtrack.voice.as_mut().unwrap().enabled = false;
    assert_eq!(project.sound_path(), rec.as_path());

    // The new voice under the original picture.
    let muxed = dir.path().join("muxed.mp4");
    mux_sound(&rec, &track, info.duration, &muxed, &mut |_| true).unwrap();
    let m = probe(&muxed).unwrap();
    assert_eq!(m.audio_tracks.len(), 1);
    assert!(tone(&mono(&muxed), NEW_HZ, 2.5, 4.5) > 0.15);
}
