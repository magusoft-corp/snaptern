//! Background music, ducking, loudness and subtitles in both export paths, against the system
//! ffmpeg; each test is skipped when ffmpeg or ffprobe is missing.

use image::RgbaImage;
use snaptern_core::soundtrack::MusicClip;
use snaptern_core::video::{Caption, ExportOptions, VideoFormat, VideoProject};
use snaptern_media::{
    AudioReader, ExportMethod, MediaError, export, export_composed, export_method, probe,
};
use std::path::{Path, PathBuf};
use std::process::Command;

const RATE: u32 = 48_000;
const MUSIC_HZ: f64 = 220.0;
const VOICE_HZ: f64 = 1000.0;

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

/// A 1 kHz "voice" during `speech` (source seconds), silent between, as an `aevalsrc`
/// expression.
fn voice(speech: &[(f64, f64)]) -> String {
    let when = speech
        .iter()
        .map(|(a, b)| format!("between(t\\,{a}\\,{b})"))
        .collect::<Vec<_>>()
        .join("+");
    format!("0.5*sin(2*PI*{VOICE_HZ}*t)*({when})")
}

/// Black 320×240 video with the sound of the `aevalsrc` expression `sound`; without one the
/// clip has no sound track at all.
fn recording(dir: &Path, name: &str, secs: f64, sound: Option<&str>) -> PathBuf {
    let out = dir.join(name);
    let d = secs.to_string();
    let mut args = vec![
        "-f".to_string(),
        "lavfi".into(),
        "-i".into(),
        "color=c=black:s=320x240:r=30".into(),
    ];
    if let Some(sound) = sound {
        args.extend([
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!("aevalsrc='{sound}':s={RATE}"),
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "192k".into(),
        ]);
    }
    args.extend(
        [
            "-t",
            &d,
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "30",
            "-pix_fmt",
            "yuv420p",
        ]
        .map(String::from),
    );
    args.push(out.to_string_lossy().into_owned());
    ffmpeg(&args.iter().map(String::as_str).collect::<Vec<_>>());
    out
}

/// A 220 Hz tone `secs` long; the extension picks the format (FLAC, WAV, Ogg Opus).
fn song(dir: &Path, name: &str, secs: f64) -> PathBuf {
    let out = dir.join(name);
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        &format!("sine=frequency={MUSIC_HZ}:sample_rate=44100:duration={secs}"),
        out.to_str().unwrap(),
    ]);
    out
}

fn project_for(path: &Path) -> VideoProject {
    let i = probe(path).unwrap();
    VideoProject::new(path.to_path_buf(), i.duration, i.width, i.height)
}

fn music(path: &Path, secs: f64) -> MusicClip {
    let mut c = MusicClip::new(1, path.to_path_buf(), secs);
    c.gain_db = 0.0;
    c.fade_in = 0.5;
    c.fade_out = 0.5;
    c
}

fn no_overlay(_: f64) -> RgbaImage {
    RgbaImage::new(1, 1)
}

fn identity(_src: f64, _out: f64, frame: RgbaImage, out: &mut [u8]) {
    out.copy_from_slice(frame.as_raw());
}

/// The left channel of the file's sound at 48 kHz.
fn left_channel(path: &Path) -> Vec<f32> {
    let mut reader = AudioReader::open(path, 0.0, None, RATE, 2).unwrap();
    let mut all = Vec::new();
    let mut buf = vec![0f32; 8192];
    loop {
        let n = reader.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        all.extend_from_slice(&buf[..n]);
    }
    all.as_chunks::<2>().0.iter().map(|f| f[0]).collect()
}

/// Amplitude of the `freq` component over `from..to` seconds (Goertzel). Windows hold whole
/// cycles of both test tones, so neither leaks into the other.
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

fn db(ratio: f64) -> f64 {
    20.0 * ratio.log10()
}

fn ffprobe_json(path: &Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(snaptern_media::ffprobe_path().unwrap())
        .args(["-v", "error", "-of", "json"])
        .args(args)
        .arg(path)
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap()
}

fn audio_stream(path: &Path) -> serde_json::Value {
    let v = ffprobe_json(
        path,
        &[
            "-select_streams",
            "a",
            "-show_entries",
            "stream=codec_name,sample_rate,channels,bit_rate",
        ],
    );
    v["streams"][0].clone()
}

/// `(codec, language, default disposition)` of each subtitle stream.
fn subtitle_streams(path: &Path) -> Vec<(String, String, i64)> {
    let v = ffprobe_json(
        path,
        &[
            "-select_streams",
            "s",
            "-show_entries",
            "stream=codec_name:stream_tags=language:stream_disposition=default",
        ],
    );
    v["streams"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|s| {
            (
                s["codec_name"].as_str().unwrap_or_default().to_string(),
                s["tags"]["language"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                s["disposition"]["default"].as_i64().unwrap_or(-1),
            )
        })
        .collect()
}

/// The embedded subtitle track as SubRip text.
fn embedded_srt(path: &Path) -> String {
    let out = Command::new(snaptern_media::ffmpeg_path().unwrap())
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:s:0", "-f", "srt", "-"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// `(start, end, text)` of each SubRip cue.
fn cues(srt: &str) -> Vec<(f64, f64, String)> {
    let clock = |c: &str| {
        let (hms, ms) = c.trim().split_once(',').unwrap();
        let p: Vec<f64> = hms.split(':').map(|v| v.parse().unwrap()).collect();
        p[0] * 3600.0 + p[1] * 60.0 + p[2] + ms.parse::<f64>().unwrap() / 1000.0
    };
    srt.split("\n\n")
        .filter_map(|block| {
            let mut lines = block.lines().skip(1);
            let (a, b) = lines.next()?.split_once(" --> ")?;
            Some((clock(a), clock(b), lines.collect::<Vec<_>>().join("\n")))
        })
        .collect()
}

/// The embedded cues sit where the sidecar puts them. Muxers may move every stream by a few
/// milliseconds (Opus pre-skip), so times match within 10 ms.
fn assert_embedded_matches(video: &Path, sidecar: &Path) {
    let want = cues(&std::fs::read_to_string(sidecar).unwrap());
    let got = cues(&embedded_srt(video));
    assert_eq!(got.len(), want.len(), "{got:?} vs {want:?}");
    for (g, w) in got.iter().zip(&want) {
        assert!(
            (g.0 - w.0).abs() < 0.01 && (g.1 - w.1).abs() < 0.01 && g.2 == w.2,
            "{got:?} vs {want:?}"
        );
    }
}

/// Integrated loudness (LUFS) and true peak (dBTP) of the file's sound.
fn loudness(path: &Path) -> (f64, f64) {
    let out = Command::new(snaptern_media::ffmpeg_path().unwrap())
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(path)
        .args([
            "-map",
            "0:a:0",
            "-af",
            "ebur128=peak=true:framelog=quiet",
            "-f",
            "null",
            "-",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    let summary = text.rsplit("Summary:").next().unwrap();
    let value = |key: &str| {
        summary
            .lines()
            .map(str::trim)
            .find_map(|l| l.strip_prefix(key))
            .and_then(|r| r.split_whitespace().next())
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or_else(|| panic!("{key} missing in {summary}"))
    };
    (value("I:"), value("Peak:"))
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

const SPEECH: [(f64, f64); 2] = [(3.0, 5.0), (8.0, 10.0)];

#[test]
fn music_ducks_by_the_set_amount_while_someone_speaks() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = recording(dir.path(), "talk.mp4", 12.0, Some(&voice(&SPEECH)));
    let info = probe(&src).unwrap();
    let mut p = project_for(&src);
    let opts = ExportOptions::default();
    assert_eq!(
        export_method(&p, &opts, &info, None),
        ExportMethod::StreamCopy
    );
    p.soundtrack
        .music
        .push(music(&song(dir.path(), "song.flac", 5.0), 5.0));
    p.soundtrack.ducking_db = 12.0;
    p.speech = Some(SPEECH.to_vec());
    assert!(matches!(
        export_method(&p, &opts, &info, None),
        ExportMethod::Reencode { .. }
    ));
    let muted = ExportOptions {
        mute: true,
        ..ExportOptions::default()
    };
    assert_eq!(
        export_method(&p, &muted, &info, None),
        ExportMethod::StreamCopy,
        "a muted export has no sound to mix"
    );

    let out = dir.path().join("out.mp4");
    export(&p, &opts, &no_overlay, &out, &mut |_| true).unwrap();
    let o = probe(&out).unwrap();
    assert!((o.duration - 12.0).abs() < 0.1, "{}", o.duration);
    let a = audio_stream(&out);
    assert_eq!(a["codec_name"], "aac");
    assert_eq!(a["sample_rate"], "48000");
    assert_eq!(a["channels"], 2);
    let samples = left_channel(&out);
    let between = tone(&samples, MUSIC_HZ, 6.0, 7.5);
    let first = tone(&samples, MUSIC_HZ, 3.5, 4.5);
    let second = tone(&samples, MUSIC_HZ, 8.5, 9.5);
    eprintln!(
        "music between {between:.4}, under speech {first:.4} / {second:.4} ({:.2} dB)",
        db(first / between)
    );
    // The 5 s song loops under the whole video.
    assert!(between > 0.05 && tone(&samples, MUSIC_HZ, 1.0, 2.0) > 0.05);
    for under in [first, second] {
        assert!(
            (db(under / between) + 12.0).abs() < 1.0,
            "{under} vs {between}"
        );
    }
    assert!(tone(&samples, VOICE_HZ, 3.5, 4.5) > 0.25, "the voice stays");
    // Fades at both ends of the clip.
    assert!(tone(&samples, MUSIC_HZ, 0.0, 0.25) < between * 0.6);
}

#[test]
fn without_speech_ranges_the_voice_ducks_the_music() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = recording(dir.path(), "talk.mp4", 12.0, Some(&voice(&SPEECH)));
    let mut p = project_for(&src);
    let mut clip = music(&song(dir.path(), "song.wav", 12.0), 12.0);
    // The music stops before the video does; the voice goes on to the end.
    clip.length = Some(10.0);
    p.soundtrack.music.push(clip);
    p.soundtrack.ducking_db = 12.0;
    let out = dir.path().join("out.mp4");
    export(
        &p,
        &ExportOptions::default(),
        &no_overlay,
        &out,
        &mut |_| true,
    )
    .unwrap();
    let samples = left_channel(&out);
    let between = tone(&samples, MUSIC_HZ, 6.0, 7.5);
    let under = tone(&samples, MUSIC_HZ, 3.5, 4.5);
    let dip = db(under / between);
    eprintln!("sidechain dip {dip:.2} dB");
    assert!((-12.5..-6.0).contains(&dip), "{dip}");
    let secs = samples.len() as f64 / f64::from(RATE);
    assert!((secs - 12.0).abs() < 0.05, "{secs} s of sound");
    assert!(
        tone(&samples, MUSIC_HZ, 10.5, 11.5) < 0.005,
        "after the clip"
    );
}

#[test]
fn music_over_a_silent_recording_gives_the_video_sound() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = recording(dir.path(), "silent.mp4", 6.0, None);
    assert!(!probe(&src).unwrap().has_audio);
    let mut p = project_for(&src);
    let mut clip = music(&song(dir.path(), "song.opus", 10.0), 10.0);
    clip.start = 1.0;
    clip.length = Some(3.0);
    clip.fade_in = 0.2;
    clip.fade_out = 0.2;
    // A second clip that ends later than the first, and both before the video does.
    let mut later = clip.clone();
    later.id = 2;
    later.start = 2.0;
    later.length = Some(2.5);
    p.soundtrack.music.extend([clip, later]);

    let plain = dir.path().join("plain.mp4");
    export(
        &p,
        &ExportOptions::default(),
        &no_overlay,
        &plain,
        &mut |_| true,
    )
    .unwrap();
    // Styled: composed frame by frame, music mixed the same way.
    p.backdrop.enabled = true;
    let composed = dir.path().join("composed.webm");
    let webm = ExportOptions {
        format: VideoFormat::Webm,
        ..ExportOptions::default()
    };
    export_composed(&p, &webm, (320, 240), &mut identity, &composed, &mut |_| {
        true
    })
    .unwrap();
    for (out, codec) in [(&plain, "aac"), (&composed, "opus")] {
        let o = probe(out).unwrap();
        assert!(o.has_audio, "{out:?}");
        assert_eq!(o.audio_codec.as_deref(), Some(codec));
        let samples = left_channel(out);
        let secs = samples.len() as f64 / f64::from(RATE);
        assert!((secs - 6.0).abs() < 0.05, "{out:?}: {secs} s of sound");
        assert!(tone(&samples, MUSIC_HZ, 2.0, 3.5) > 0.05, "{out:?}");
        assert!(
            tone(&samples, MUSIC_HZ, 0.0, 0.5) < 0.005,
            "{out:?} before the clip"
        );
        assert!(
            tone(&samples, MUSIC_HZ, 4.5, 5.5) < 0.005,
            "{out:?} after the clip"
        );
    }
}

#[test]
fn loudness_reaches_the_target_after_a_measuring_pass() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = recording(dir.path(), "talk.mp4", 12.0, Some(&voice(&SPEECH)));
    let mut p = project_for(&src);
    let mut clip = music(&song(dir.path(), "song.flac", 12.0), 12.0);
    clip.gain_db = -6.0;
    p.soundtrack.music.push(clip);
    p.speech = Some(SPEECH.to_vec());
    p.soundtrack.loudness = Some(-16.0);

    let out = dir.path().join("out.mp4");
    let mut steps = Vec::new();
    export(&p, &ExportOptions::default(), &no_overlay, &out, &mut |f| {
        steps.push(f);
        true
    })
    .unwrap();
    assert!(steps.windows(2).all(|w| w[0] <= w[1]), "{steps:?}");
    assert!(
        steps.iter().any(|&f| f > 0.0 && f <= 0.1),
        "the measuring pass reports progress: {steps:?}"
    );
    assert_eq!(steps.last(), Some(&1.0));
    let (i, peak) = loudness(&out);
    eprintln!("MP4: {i} LUFS, {peak} dBTP");
    assert!((i + 16.0).abs() <= 1.0, "{i} LUFS");
    assert!(peak <= -0.5, "{peak} dBTP");

    // Composed WebM, quieter target.
    p.soundtrack.loudness = Some(-20.0);
    p.backdrop.enabled = true;
    let out = dir.path().join("out.webm");
    let webm = ExportOptions {
        format: VideoFormat::Webm,
        ..ExportOptions::default()
    };
    export_composed(&p, &webm, (320, 240), &mut identity, &out, &mut |_| true).unwrap();
    let (i, peak) = loudness(&out);
    eprintln!("WebM: {i} LUFS, {peak} dBTP");
    assert!((i + 20.0).abs() <= 1.0, "{i} LUFS");

    // Speech-like peaks that would pass the true-peak ceiling with one gain: loudnorm rides
    // the gain instead and still lands on the target.
    let peaky = recording(
        dir.path(),
        "peaky.mp4",
        12.0,
        Some(
            "0.8*sin(2*PI*1000*t)*pow(abs(sin(2*PI*2.5*t))\\,30)*(between(t\\,1\\,4)+between(t\\,6\\,10))",
        ),
    );
    let mut p = project_for(&peaky);
    p.soundtrack.loudness = Some(-14.0);
    let out = dir.path().join("peaky-out.mp4");
    export(
        &p,
        &ExportOptions::default(),
        &no_overlay,
        &out,
        &mut |_| true,
    )
    .unwrap();
    let (i, peak) = loudness(&out);
    eprintln!("peaky MP4: {i} LUFS, {peak} dBTP");
    assert!((i + 14.0).abs() <= 1.0, "{i} LUFS");
    assert!(peak <= -1.0, "{peak} dBTP");
}

#[test]
fn voice_level_and_noise_reduction_keep_the_voice_in_sync() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = recording(dir.path(), "talk.mp4", 6.0, Some(&voice(&[(2.0, 3.0)])));
    let mut p = project_for(&src);
    let onset = |path: &Path| {
        let s = left_channel(path);
        s.iter().position(|v| v.abs() > 0.2).unwrap() as f64 / f64::from(RATE)
    };
    let plain = dir.path().join("plain.mp4");
    p.add_cut(0.5, 1.0);
    export(
        &p,
        &ExportOptions::default(),
        &no_overlay,
        &plain,
        &mut |_| true,
    )
    .unwrap();
    p.soundtrack.denoise = true;
    let denoised = dir.path().join("denoised.mp4");
    export(
        &p,
        &ExportOptions::default(),
        &no_overlay,
        &denoised,
        &mut |_| true,
    )
    .unwrap();
    p.soundtrack.denoise = false;
    p.soundtrack.voice_gain_db = -6.0;
    let quieter = dir.path().join("quieter.mp4");
    export(
        &p,
        &ExportOptions::default(),
        &no_overlay,
        &quieter,
        &mut |_| true,
    )
    .unwrap();

    let (a, b) = (onset(&plain), onset(&denoised));
    eprintln!("voice starts at {a:.4} s, denoised {b:.4} s");
    assert!((a - 1.5).abs() < 0.01, "{a}");
    assert!(
        (a - b).abs() < 0.002,
        "denoising shifted the voice: {a} vs {b}"
    );
    let level = |path: &Path| tone(&left_channel(path), VOICE_HZ, 1.75, 2.25);
    let (full, low) = (level(&plain), level(&quieter));
    assert!((db(low / full) + 6.0).abs() < 0.5, "{full} vs {low}");
    assert!(
        (db(level(&denoised) / full)).abs() < 1.0,
        "the voice survives denoising"
    );
}

fn captioned(p: &mut VideoProject, language: &str) {
    p.captions.push(Caption::speech(
        2.0,
        3.0,
        "Ask not what your country can do",
    ));
    p.captions.push(Caption::note(4.0, 4.5, "Click Save"));
    p.caption_style.enabled = false;
    p.language = Some(language.into());
}

#[test]
fn subtitles_go_next_to_the_video_and_into_it() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = recording(dir.path(), "talk.mp4", 6.0, Some(&voice(&[(2.0, 3.0)])));
    let info = probe(&src).unwrap();
    let mut p = project_for(&src);
    captioned(&mut p, "en");
    p.set_trim(1.0, 5.5);
    let opts = ExportOptions {
        subtitles: true,
        ..ExportOptions::default()
    };

    // Stream copy keeps the subtitles in sync with the trimmed picture.
    assert_eq!(
        export_method(&p, &opts, &info, None),
        ExportMethod::StreamCopy
    );
    let copy = dir.path().join("copy.mp4");
    export(&p, &opts, &no_overlay, &copy, &mut |_| true).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("copy.srt")).unwrap(),
        "1\n00:00:01,000 --> 00:00:02,000\nAsk not what your country can do\n\n\
         2\n00:00:03,000 --> 00:00:03,500\nClick Save\n\n"
    );
    let vtt = std::fs::read_to_string(dir.path().join("copy.vtt")).unwrap();
    assert!(
        vtt.contains("00:00:03.000 --> 00:00:03.500 line:0\nClick Save"),
        "{vtt}"
    );
    // MP4 always enables its first subtitle track (read back as default); WebM honours the
    // disposition.
    assert_eq!(
        subtitle_streams(&copy),
        [("mov_text".into(), "eng".into(), 1)]
    );
    assert_embedded_matches(&copy, &dir.path().join("copy.srt"));

    // One filter graph (a cut), with music: WebM gets a WebVTT track.
    p.set_trim(0.0, 6.0);
    p.add_cut(0.5, 1.5);
    p.language = Some("sk".into());
    p.soundtrack
        .music
        .push(music(&song(dir.path(), "song.flac", 4.0), 4.0));
    let webm = dir.path().join("cut.webm");
    let webm_opts = ExportOptions {
        format: VideoFormat::Webm,
        ..opts.clone()
    };
    export(&p, &webm_opts, &no_overlay, &webm, &mut |_| true).unwrap();
    assert!(probe(&webm).unwrap().has_audio);
    assert_eq!(
        subtitle_streams(&webm),
        [("webvtt".into(), "slk".into(), 0)]
    );
    let sidecar = dir.path().join("cut.srt");
    assert_eq!(cues(&std::fs::read_to_string(&sidecar).unwrap())[0].0, 1.0);
    assert_embedded_matches(&webm, &sidecar);
    assert!(dir.path().join("cut.vtt").is_file());

    // Composed (styled) MP4.
    p.backdrop.enabled = true;
    p.language = Some("cs".into());
    let composed = dir.path().join("styled.mp4");
    export_composed(&p, &opts, (320, 240), &mut identity, &composed, &mut |_| {
        true
    })
    .unwrap();
    assert_eq!(
        subtitle_streams(&composed),
        [("mov_text".into(), "ces".into(), 1)]
    );
    assert_embedded_matches(&composed, &dir.path().join("styled.srt"));

    // GIF: files next to it only.
    let gif = dir.path().join("anim.gif");
    let gif_opts = ExportOptions {
        format: VideoFormat::Gif,
        ..opts.clone()
    };
    export_composed(&p, &gif_opts, (320, 240), &mut identity, &gif, &mut |_| {
        true
    })
    .unwrap();
    assert!(dir.path().join("anim.srt").is_file() && dir.path().join("anim.vtt").is_file());
    assert!(subtitle_streams(&gif).is_empty());
}

#[test]
fn webm_stream_copy_shifts_subtitles_with_the_trim() {
    // The source clip is VP9; builds without libvpx (e.g. Windows ARM64) export AV1 instead.
    if !have_ffmpeg() || snaptern_media::webm_encoder() != "libvpx-vp9" {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src.webm");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=320x240:rate=30",
        "-f",
        "lavfi",
        "-i",
        "sine",
        "-t",
        "4",
        "-c:v",
        "libvpx-vp9",
        "-deadline",
        "realtime",
        "-cpu-used",
        "8",
        "-g",
        "30",
        "-keyint_min",
        "30",
        "-c:a",
        "libopus",
        src.to_str().unwrap(),
    ]);
    let info = probe(&src).unwrap();
    let k = snaptern_media::keyframes(&src).unwrap();
    let mut p = project_for(&src);
    p.set_trim(k[1], 3.8);
    // One cue before the trimmed start would be lost to ffmpeg's output seek.
    p.captions
        .push(Caption::speech(k[1] + 0.3, k[1] + 0.8, "Early"));
    p.captions
        .push(Caption::speech(k[1] + 1.0, k[1] + 2.0, "Hello"));
    p.caption_style.enabled = false;
    let opts = ExportOptions {
        format: VideoFormat::Webm,
        subtitles: true,
        ..ExportOptions::default()
    };
    assert_eq!(
        export_method(&p, &opts, &info, Some(&k)),
        ExportMethod::StreamCopy
    );
    let out = dir.path().join("copy.webm");
    export(&p, &opts, &no_overlay, &out, &mut |_| true).unwrap();
    // Matroska leaves "und" out of the metadata it reads back.
    assert_eq!(
        subtitle_streams(&out),
        [("webvtt".into(), String::new(), 0)]
    );
    let sidecar = dir.path().join("copy.srt");
    assert_eq!(cues(&std::fs::read_to_string(&sidecar).unwrap()).len(), 2);
    assert_embedded_matches(&out, &sidecar);
    assert_eq!(
        files_in(dir.path()),
        ["copy.srt", "copy.vtt", "copy.webm", "src.webm"]
    );
}

#[test]
fn cancelled_exports_leave_no_sidecars() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = recording(dir.path(), "talk.mp4", 12.0, Some(&voice(&SPEECH)));
    let song = song(dir.path(), "song.flac", 12.0);
    let before = files_in(dir.path());
    let mut p = project_for(&src);
    captioned(&mut p, "en");
    p.soundtrack.music.push(music(&song, 12.0));
    p.soundtrack.loudness = Some(-14.0);
    p.add_cut(1.0, 2.0);
    let opts = ExportOptions {
        subtitles: true,
        ..ExportOptions::default()
    };
    let out = dir.path().join("out.mp4");
    // At the first report of the measuring pass (the first 10 %), then of the encode. A fast
    // encode may report only once, so the test doesn't wait for a later fraction.
    for after in [0.0f32, 0.1] {
        let r = export(&p, &opts, &no_overlay, &out, &mut |f| f <= after);
        assert!(matches!(r, Err(MediaError::Cancelled)), "{r:?}");
        assert_eq!(files_in(dir.path()), before, "stopped after {after}");
    }
    p.backdrop.enabled = true;
    let r = export_composed(&p, &opts, (320, 240), &mut identity, &out, &mut |f| f < 0.5);
    assert!(matches!(r, Err(MediaError::Cancelled)), "{r:?}");
    assert_eq!(files_in(dir.path()), before);
}
