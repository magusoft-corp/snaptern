//! The exported sound when a project's soundtrack is active: the recording's own sound (the
//! voice, already trimmed, cut and sped up by the caller's graph), background music laid on the
//! output timeline, ducking, noise reduction, a peak limiter and two-pass loudness
//! normalisation. Both export paths append the same graph, so a project sounds the same
//! whichever way it is exported.
//!
//! Ducking follows [`snaptern_core::soundtrack::duck_amount`] exactly when the project knows
//! where speech is: one `volume` expression with the same attack and release ramps, evaluated
//! every [`DUCK_FRAME`] samples. Without speech ranges a compressor keyed by the voice stands in.

use crate::export::run_tail;
use crate::{MediaError, ProgressFn};
use snaptern_core::soundtrack::{DUCK_ATTACK, DUCK_RELEASE, MusicClip, db_to_gain, duck_regions};
use snaptern_core::subtitles::{knows_speech, output_speech};
use snaptern_core::video::{ExportOptions, VideoFormat, VideoProject};
use std::path::PathBuf;

const EPS: f64 = 1e-6;
/// Sample rate of the mix and of the encoded sound.
pub(crate) const RATE: u32 = 48_000;
/// Share of an export's progress spent measuring the loudness first.
pub(crate) const MEASURE_SHARE: f32 = 0.1;
/// Samples per frame while ducking: `volume` evaluates its expression once per frame, and
/// 5.3 ms steps keep a ramp free of zipper noise.
const DUCK_FRAME: u32 = 256;
/// `afftdn` delays its output by 25 ms; the voice is shifted back by as much to stay in sync.
const DENOISE_DELAY: u32 = RATE / 40;
const DENOISE: &str = "afftdn=nr=12:nf=-50:tn=1";
/// Sample-peak ceiling of the mix: -1 dBFS.
const LIMIT: f64 = 0.891_251;
/// Loudness normalisation keeps true peaks below this (dBTP) and the loudness range below
/// [`TARGET_LRA`] (LU).
const TARGET_TP: f64 = -1.5;
const TARGET_LRA: f64 = 11.0;
/// Fallback ducking (no speech ranges): the compressor reacts to the voice above -40 dBFS.
const SIDECHAIN_THRESHOLD: f64 = 0.01;
const SIDECHAIN_ATTACK_MS: f64 = 20.0;

fn s(v: impl ToString) -> String {
    v.to_string()
}

fn t(v: f64) -> String {
    format!("{v:.6}")
}

/// A music clip as the export plays it.
#[derive(Debug, Clone, PartialEq)]
struct Clip {
    path: PathBuf,
    /// Read the file again from its start when it ends.
    looped: bool,
    /// Seconds into the file where playback starts.
    offset: f64,
    /// Output seconds where the clip starts, and how long it plays.
    start: f64,
    len: f64,
    /// Volume in dB, with the factor for fades longer than the clip folded in.
    gain_db: f64,
    /// Fade lengths for `afade`, at most `len`.
    fade_in: f64,
    fade_out: f64,
}

impl Clip {
    /// The part of `clip` heard in a video `duration` seconds long, shaped like
    /// [`MusicClip::gain_at`]: linear fades from the clip's edges.
    fn new(clip: &MusicClip, duration: f64) -> Option<Clip> {
        let (start, end) = clip.span(duration)?;
        let len = end - start;
        let mut offset = clip.offset.max(0.0);
        if clip.looped && clip.duration > 0.0 {
            offset %= clip.duration;
        }
        let fits = clip.duration > 0.0 && offset + len <= clip.duration - 1e-3;
        let mut gain_db = f64::from(clip.gain_db);
        // A fade longer than the clip never completes: `afade` over the whole clip, scaled by
        // the share of the fade that is heard.
        let mut fade = |d: f64| {
            let d = if d.is_finite() { d.max(0.0) } else { 0.0 };
            if d > len {
                gain_db += 20.0 * (len / d).log10();
                len
            } else {
                d
            }
        };
        let fade_in = fade(clip.fade_in);
        let fade_out = fade(clip.fade_out);
        Some(Clip {
            path: clip.path.clone(),
            looped: clip.looped && !fits,
            offset,
            start,
            len,
            gain_db,
            fade_in,
            fade_out,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Ducking {
    None,
    /// The core's attack/release curve around these output ranges (from `duck_regions`).
    Speech(Vec<(f64, f64)>),
    /// Speech was never detected: a compressor keyed by the voice.
    Sidechain,
}

/// What the end of the graph does about loudness.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Loudness {
    /// No target, or nothing to normalise: the limiter ends the graph.
    Off,
    /// Measuring pass: `loudnorm` prints the loudness of the mix as JSON.
    Measure,
    /// Final pass: `loudnorm` with the measured values.
    Apply(Measured),
}

/// The loudness of the mix as `loudnorm` measured it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Measured {
    pub i: f64,
    pub tp: f64,
    pub lra: f64,
    pub thresh: f64,
    pub offset: f64,
}

impl Measured {
    /// Silence (or near silence) can't be brought up to a target.
    fn usable(&self) -> bool {
        [self.i, self.tp, self.lra, self.thresh, self.offset]
            .iter()
            .all(|v| v.is_finite())
            && self.i > -70.0
    }
}

/// Reads the JSON block `loudnorm=print_format=json` writes to stderr.
fn parse_loudnorm(stderr: &str) -> Option<Measured> {
    let start = stderr.rfind('{')?;
    let end = start + stderr[start..].find('}')?;
    let json: serde_json::Value = serde_json::from_str(&stderr[start..=end]).ok()?;
    let num = |key: &str| json.get(key)?.as_str()?.trim().parse::<f64>().ok();
    Some(Measured {
        i: num("input_i")?,
        tp: num("input_tp")?,
        lra: num("input_lra")?,
        thresh: num("input_thresh")?,
        offset: num("target_offset")?,
    })
}

/// The sound of an export with an active soundtrack.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AudioMix {
    /// The caller's graph provides the recording's sound.
    voice: bool,
    /// Output length in seconds.
    duration: f64,
    voice_gain_db: f32,
    denoise: bool,
    clips: Vec<Clip>,
    ducking: Ducking,
    ducking_db: f32,
    /// Integrated loudness to normalise to (LUFS).
    target: Option<f64>,
}

impl AudioMix {
    /// The mix for an export `duration` seconds long, or `None` when the soundtrack is
    /// inactive (the recording's sound is then exported as before) or the export has no
    /// sound. `source_audio` says whether the source has a sound track.
    pub(crate) fn plan(
        project: &VideoProject,
        options: &ExportOptions,
        duration: f64,
        source_audio: bool,
    ) -> Result<Option<AudioMix>, MediaError> {
        let st = &project.soundtrack;
        if !st.is_active() || options.mute || options.format == VideoFormat::Gif || duration <= EPS
        {
            return Ok(None);
        }
        let clips: Vec<Clip> = st
            .music
            .iter()
            .filter_map(|c| Clip::new(c, duration))
            .collect();
        if let Some(missing) = clips.iter().find(|c| !c.path.is_file()) {
            return Err(MediaError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("music file not found: {}", missing.path.display()),
            )));
        }
        if !source_audio && clips.is_empty() {
            return Ok(None);
        }
        let ducking = if !st.ducking || clips.is_empty() || st.ducking_db <= 0.01 {
            Ducking::None
        } else if knows_speech(project) {
            Ducking::Speech(duck_regions(&output_speech(project)))
        } else if source_audio {
            Ducking::Sidechain
        } else {
            Ducking::None
        };
        Ok(Some(AudioMix {
            voice: source_audio,
            duration,
            voice_gain_db: st.voice_gain_db,
            denoise: st.denoise,
            clips,
            ducking,
            ducking_db: st.ducking_db,
            target: st.loudness.map(|l| f64::from(l).clamp(-70.0, -5.0)),
        }))
    }

    /// Whether a loudness target needs a measuring pass before the export.
    pub(crate) fn measures(&self) -> bool {
        self.target.is_some()
    }

    /// One ffmpeg input per music clip, to place after the caller's inputs.
    pub(crate) fn input_args(&self) -> Vec<String> {
        let mut a = Vec::new();
        for c in &self.clips {
            if c.looped {
                a.extend([s("-stream_loop"), s("-1")]);
            }
            if c.offset > EPS {
                a.extend([s("-ss"), t(c.offset)]);
            }
            // A looped input with `-ss` gets overlapping timestamps after each loop, so `-t`
            // reads at least `len`; the graph renumbers the samples and cuts exactly.
            a.extend([
                s("-t"),
                t(c.len),
                s("-i"),
                c.path.to_string_lossy().into_owned(),
            ]);
        }
        a
    }

    pub(crate) fn input_count(&self) -> usize {
        self.clips.len()
    }

    /// Filter chains from the label `voice` (the recording's sound; the planned source had
    /// audio) and the music inputs numbered from `first_input`, to `[aout]`: 48 kHz stereo,
    /// exactly as long as the video. Labels it defines start with `vox`, `m` or `duck`.
    pub(crate) fn graph(
        &self,
        voice: Option<&str>,
        first_input: usize,
        loudness: Loudness,
    ) -> String {
        let d = t(self.duration);
        let format = format!("aformat=sample_fmts=fltp:sample_rates={RATE}:channel_layouts=stereo");
        let mut chains: Vec<String> = Vec::new();
        let mut vox = None;
        if let Some(label) = voice.filter(|_| self.voice) {
            let mut c = vec![format!("aresample={RATE}")];
            if self.denoise {
                c.extend([
                    format!("apad=pad_len={DENOISE_DELAY}"),
                    s(DENOISE),
                    format!("atrim=start_sample={DENOISE_DELAY}"),
                    s("asetpts=PTS-STARTPTS"),
                ]);
            }
            c.push(format.clone());
            if self.voice_gain_db.abs() > 0.01 {
                c.push(format!("volume={:.3}dB", self.voice_gain_db));
            }
            c.extend([format!("apad=whole_dur={d}"), format!("atrim=end={d}")]);
            chains.push(format!("[{label}]{}[vox]", c.join(",")));
            vox = Some(s("vox"));
        }

        let mut music = None;
        if !self.clips.is_empty() {
            for (k, clip) in self.clips.iter().enumerate() {
                chains.push(format!(
                    "[{}:a:0]{}[m{k}]",
                    first_input + k,
                    clip_chain(clip, &format, &d).join(",")
                ));
            }
            let bus = if self.clips.len() == 1 {
                s("m0")
            } else {
                let inputs: String = (0..self.clips.len()).map(|k| format!("[m{k}]")).collect();
                chains.push(format!(
                    "{inputs}amix=inputs={}:duration=longest:normalize=0[mbus]",
                    self.clips.len()
                ));
                s("mbus")
            };
            music = Some(match &self.ducking {
                Ducking::Speech(regions) if !regions.is_empty() => {
                    chains.push(format!(
                        "[{bus}]{}[duck]",
                        duck_filter(regions, self.ducking_db)
                    ));
                    s("duck")
                }
                Ducking::Sidechain if vox.is_some() => {
                    // `mix` keeps (1 - mix) of the dry music, so the dip never goes deeper
                    // than `ducking_db` however loud the voice is.
                    let floor = f64::from(db_to_gain(-self.ducking_db));
                    chains.push(s("[vox]asplit=2[voxmix][voxkey]"));
                    chains.push(format!(
                        "[{bus}][voxkey]sidechaincompress=threshold={SIDECHAIN_THRESHOLD}:\
                         ratio=20:attack={SIDECHAIN_ATTACK_MS}:release={}:mix={:.4}[duck]",
                        DUCK_RELEASE * 1000.0,
                        (1.0 - floor).clamp(0.0, 1.0)
                    ));
                    vox = Some(s("voxmix"));
                    s("duck")
                }
                _ => bus,
            });
        }

        let head = match (&vox, &music) {
            (Some(v), Some(m)) => {
                format!("[{v}][{m}]amix=inputs=2:duration=longest:normalize=0,")
            }
            (Some(v), None) => format!("[{v}]"),
            (None, Some(m)) => format!("[{m}]"),
            (None, None) => format!("anullsrc=r={RATE}:cl=stereo,"),
        };
        let mut tail = vec![
            format!("apad=whole_dur={d}"),
            format!("atrim=end={d}"),
            format!("alimiter=limit={LIMIT}:level=0:latency=1"),
        ];
        if let Some(target) = self.target {
            let norm = |lra: f64| format!("loudnorm=I={target}:TP={TARGET_TP}:LRA={lra:.2}");
            match loudness {
                Loudness::Off => {}
                Loudness::Measure => tail.push(format!("{}:print_format=json", norm(TARGET_LRA))),
                Loudness::Apply(m) => {
                    // loudnorm applies one gain (linear mode) only when the mix's loudness
                    // range fits the target range. Widening the range to the mix's keeps the
                    // ducking and the dynamics as they are; it still rides the gain when the
                    // peaks wouldn't fit under the true-peak ceiling.
                    tail.push(format!(
                        "{}:measured_I={:.2}:measured_TP={:.2}:measured_LRA={:.2}:\
                         measured_thresh={:.2}:offset={:.2}:linear=true:print_format=none",
                        norm(m.lra.clamp(TARGET_LRA, 50.0)),
                        m.i.clamp(-99.0, 0.0),
                        m.tp.clamp(-99.0, 99.0),
                        m.lra.clamp(0.0, 99.0),
                        m.thresh.clamp(-99.0, 0.0),
                        m.offset.clamp(-99.0, 99.0),
                    ));
                    // loudnorm works at 192 kHz.
                    tail.push(format!("aresample={RATE}"));
                }
            }
        }
        chains.push(format!("{head}{}[aout]", tail.join(",")));
        chains.join(";")
    }

    /// Runs the measuring pass when the soundtrack has a loudness target and returns what the
    /// final pass does. `voice_inputs` are the inputs `voice_graph` reads (it ends in
    /// `[voice]`; both empty without a voice); progress maps onto `lo..hi` and cancelling
    /// stops ffmpeg.
    pub(crate) fn measure(
        &self,
        voice_inputs: Vec<String>,
        voice_graph: &str,
        voice_input_count: usize,
        progress: ProgressFn,
        (lo, hi): (f32, f32),
    ) -> Result<Loudness, MediaError> {
        if self.target.is_none() {
            return Ok(Loudness::Off);
        }
        let mut a = voice_inputs;
        a.extend(self.input_args());
        let mix = self.graph(
            self.voice.then_some("voice"),
            voice_input_count,
            Loudness::Measure,
        );
        let graph = if voice_graph.is_empty() {
            mix
        } else {
            format!("{voice_graph};{mix}")
        };
        a.extend([
            s("-filter_complex"),
            graph,
            s("-map"),
            s("[aout]"),
            s("-vn"),
            s("-sn"),
            s("-f"),
            s("null"),
            s("-"),
        ]);
        let stderr = run_tail(&a, self.duration, progress, lo, hi)?;
        let measured = parse_loudnorm(&stderr).ok_or_else(|| {
            MediaError::Ffmpeg(format!("could not measure the loudness\n{stderr}"))
        })?;
        Ok(if measured.usable() {
            Loudness::Apply(measured)
        } else {
            Loudness::Off
        })
    }

    /// Encoder arguments for the mixed sound.
    pub(crate) fn codec_args(format: VideoFormat, libopus: bool) -> Vec<String> {
        match format {
            VideoFormat::Webm if libopus => ["-c:a", "libopus", "-b:a", "192k"].map(s).to_vec(),
            VideoFormat::Webm => ["-c:a", "opus", "-strict", "-2", "-b:a", "192k"]
                .map(s)
                .to_vec(),
            _ => ["-c:a", "aac", "-b:a", "256k", "-ar", "48000", "-ac", "2"]
                .map(s)
                .to_vec(),
        }
    }
}

/// Filters for one music clip: renumbered samples (exact after a loop), cut to the clip,
/// 48 kHz stereo, volume, linear fades and the delay to its start.
/// One clip, placed at its start and padded with silence to the video's length `d`: a mix
/// whose inputs end at different times sometimes ends at the first one's end when the
/// output also has video (seen with FFmpeg 8.0).
fn clip_chain(clip: &Clip, format: &str, d: &str) -> Vec<String> {
    let mut c = vec![
        s("asetpts=N/SR/TB"),
        format!("atrim=end={}", t(clip.len)),
        format!("aresample={RATE}"),
        s(format),
    ];
    if clip.gain_db.abs() > 1e-3 {
        c.push(format!("volume={:.3}dB", clip.gain_db));
    }
    if clip.fade_in > EPS {
        c.push(format!("afade=t=in:st=0:d={}:curve=tri", t(clip.fade_in)));
    }
    if clip.fade_out > EPS {
        c.push(format!(
            "afade=t=out:st={}:d={}:curve=tri",
            t((clip.len - clip.fade_out).max(0.0)),
            t(clip.fade_out)
        ));
    }
    let delay = (clip.start * f64::from(RATE)).round() as u64;
    if delay > 0 {
        c.push(format!("adelay=delays={delay}S:all=1"));
    }
    c.extend([format!("apad=whole_dur={d}"), format!("atrim=end={d}")]);
    c
}

/// Filters that lower the music by `depth_db` around `regions` (output seconds), following
/// [`snaptern_core::soundtrack::duck_amount`].
fn duck_filter(regions: &[(f64, f64)], depth_db: f32) -> String {
    format!(
        "asetnsamples=n={DUCK_FRAME}:p=0,volume='{}':eval=frame",
        duck_expr(regions, depth_db)
    )
}

/// `pow(10, -depth*min(1, Σ ramps)/20)` with one attack/release trapezoid per region. After
/// [`duck_regions`] no two trapezoids overlap, so a binary search of `if(lt(t,…))` picks the
/// only term that can be non-zero instead of summing all of them every frame.
fn duck_expr(regions: &[(f64, f64)], depth_db: f32) -> String {
    format!(
        "pow(10\\,-{depth_db}*min(1\\,{})/20)",
        duck_sum(&duck_regions(regions))
    )
}

fn duck_sum(regions: &[(f64, f64)]) -> String {
    match regions {
        [] => s("0"),
        [(a, b)] => format!(
            "clip((t-{})/{DUCK_ATTACK}\\,0\\,1)*clip(({}-t)/{DUCK_RELEASE}\\,0\\,1)",
            t(a - DUCK_ATTACK),
            t(b + DUCK_RELEASE)
        ),
        _ => {
            let mid = regions.len() / 2;
            // Between the release of one region and the attack of the next every term is 0.
            let split = (regions[mid - 1].1 + DUCK_RELEASE + regions[mid].0 - DUCK_ATTACK) / 2.0;
            format!(
                "if(lt(t\\,{})\\,{}\\,{})",
                t(split),
                duck_sum(&regions[..mid]),
                duck_sum(&regions[mid..])
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use snaptern_core::soundtrack::{Soundtrack, duck_amount};
    use std::io::Read;

    fn project() -> VideoProject {
        VideoProject::new("a.mp4".into(), 60.0, 1920, 1080)
    }

    fn music(dir: &std::path::Path) -> MusicClip {
        let path = dir.join("song.wav");
        std::fs::write(&path, b"").unwrap();
        MusicClip::new(1, path, 30.0)
    }

    #[test]
    fn inactive_soundtracks_keep_the_recorded_sound() {
        let p = project();
        let o = ExportOptions::default();
        assert_eq!(AudioMix::plan(&p, &o, 10.0, true).unwrap(), None);
        let mut p = project();
        p.soundtrack.voice_gain_db = 3.0;
        assert!(AudioMix::plan(&p, &o, 10.0, true).unwrap().is_some());
        assert_eq!(
            AudioMix::plan(&p, &o, 10.0, false).unwrap(),
            None,
            "no sound"
        );
        let muted = ExportOptions {
            mute: true,
            ..ExportOptions::default()
        };
        assert_eq!(AudioMix::plan(&p, &muted, 10.0, true).unwrap(), None);
        let gif = ExportOptions {
            format: VideoFormat::Gif,
            ..ExportOptions::default()
        };
        assert_eq!(AudioMix::plan(&p, &gif, 10.0, true).unwrap(), None);
    }

    #[test]
    fn music_needs_its_file() {
        let mut p = project();
        p.soundtrack
            .music
            .push(MusicClip::new(1, "/no/such/song.mp3".into(), 30.0));
        let r = AudioMix::plan(&p, &ExportOptions::default(), 10.0, false);
        let Err(MediaError::Io(e)) = r else {
            panic!("{r:?}");
        };
        assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
        assert!(e.to_string().contains("song.mp3"), "{e}");
    }

    #[test]
    fn ducking_follows_speech_or_falls_back_to_the_voice() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = project();
        p.soundtrack.music.push(music(dir.path()));
        let o = ExportOptions::default();
        let mix = AudioMix::plan(&p, &o, 20.0, true).unwrap().unwrap();
        assert_eq!(mix.ducking, Ducking::Sidechain);
        assert!(
            mix.graph(Some("abase"), 3, Loudness::Off)
                .contains("sidechaincompress")
        );
        let silent = AudioMix::plan(&p, &o, 20.0, false).unwrap().unwrap();
        assert_eq!(silent.ducking, Ducking::None, "nothing to key on");
        p.speech = Some(vec![(2.0, 4.0), (4.3, 6.0)]);
        let mix = AudioMix::plan(&p, &o, 20.0, true).unwrap().unwrap();
        assert_eq!(mix.ducking, Ducking::Speech(vec![(2.0, 6.0)]));
        p.soundtrack.ducking = false;
        let mix = AudioMix::plan(&p, &o, 20.0, true).unwrap().unwrap();
        assert_eq!(mix.ducking, Ducking::None);
    }

    #[test]
    fn clips_play_their_span_with_fades_shaped_like_the_preview() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = music(dir.path());
        c.start = 2.0;
        c.offset = 75.0;
        c.length = Some(1.5);
        c.fade_in = 1.0;
        c.fade_out = 3.0;
        let clip = Clip::new(&c, 20.0).unwrap();
        assert_eq!((clip.start, clip.len), (2.0, 1.5));
        assert!(
            (clip.offset - 15.0).abs() < 1e-9,
            "offset wraps around the file"
        );
        assert!(!clip.looped, "the clip fits in the file");
        assert_eq!((clip.fade_in, clip.fade_out), (1.0, 1.5));
        // A 3 s fade-out over 1.5 s starts at half volume.
        let want = f64::from(c.gain_db) + 20.0 * 0.5f64.log10();
        assert!((clip.gain_db - want).abs() < 1e-9);
        c.length = None;
        let clip = Clip::new(&c, 60.0).unwrap();
        assert!(clip.looped && (clip.len - 58.0).abs() < 1e-9);
        c.start = 70.0;
        assert_eq!(Clip::new(&c, 60.0), None);
    }

    #[test]
    fn graph_mixes_voice_and_music_into_aout() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = project();
        p.soundtrack.music.push(music(dir.path()));
        p.soundtrack.music.push(music(dir.path()));
        p.soundtrack.denoise = true;
        p.soundtrack.loudness = Some(-14.0);
        p.speech = Some(vec![(1.0, 2.0)]);
        let mix = AudioMix::plan(&p, &ExportOptions::default(), 8.0, true)
            .unwrap()
            .unwrap();
        let g = mix.graph(Some("abase"), 4, Loudness::Measure);
        for part in [
            "[abase]aresample=48000,apad=pad_len=1200,afftdn",
            "[4:a:0]asetpts=N/SR/TB",
            "[5:a:0]",
            "[m0][m1]amix=inputs=2",
            "[mbus]asetnsamples=n=256:p=0,volume=",
            "[vox][duck]amix=inputs=2:duration=longest:normalize=0",
            "alimiter=limit=0.891251:level=0:latency=1",
            "loudnorm=I=-14:TP=-1.5:LRA=11.00:print_format=json[aout]",
        ] {
            assert!(g.contains(part), "{part} missing in {g}");
        }
        let m = Measured {
            i: -23.5,
            tp: -4.0,
            lra: 6.0,
            thresh: -34.0,
            offset: 0.4,
        };
        let g = mix.graph(Some("abase"), 4, Loudness::Apply(m));
        assert!(g.contains(
            "loudnorm=I=-14:TP=-1.5:LRA=11.00:measured_I=-23.50:measured_TP=-4.00:\
             measured_LRA=6.00:measured_thresh=-34.00:offset=0.40:linear=true:\
             print_format=none,aresample=48000[aout]"
        ));
        let wide = Measured { lra: 17.6, ..m };
        assert!(
            mix.graph(Some("abase"), 4, Loudness::Apply(wide))
                .contains("LRA=17.60:measured_I=-23.50:measured_TP=-4.00:measured_LRA=17.60"),
            "a mix wider than 11 LU keeps its range"
        );
        assert!(
            !mix.input_args().contains(&s("-stream_loop")),
            "8 s of each 30 s song: no loop needed"
        );
    }

    #[test]
    fn parses_loudnorm_json() {
        let tail = "[Parsed_loudnorm_3 @ 0x1]\n{\n\t\"input_i\" : \"-27.61\",\n\t\"input_tp\" : \
                    \"-4.47\",\n\t\"input_lra\" : \"18.06\",\n\t\"input_thresh\" : \"-39.20\",\n\t\
                    \"output_i\" : \"-16.58\",\n\t\"normalization_type\" : \"dynamic\",\n\t\
                    \"target_offset\" : \"0.58\"\n}\n[out#0/null @ 0x2] video:0KiB audio:1KiB";
        let m = parse_loudnorm(tail).unwrap();
        assert_eq!(
            (m.i, m.tp, m.lra, m.thresh, m.offset),
            (-27.61, -4.47, 18.06, -39.2, 0.58)
        );
        assert!(m.usable());
        let silence = tail.replace("\"-27.61\"", "\"-inf\"");
        assert!(!parse_loudnorm(&silence).unwrap().usable());
        assert_eq!(parse_loudnorm("no json here"), None);
    }

    fn render(ffmpeg: &std::path::Path, args: &[String]) -> Vec<f32> {
        let mut child = std::process::Command::new(ffmpeg)
            .args(["-v", "error", "-nostdin"])
            .args(args)
            .args(["-f", "f32le", "-"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert!(child.wait().unwrap().success(), "ffmpeg {args:?}");
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect()
    }

    /// A looped clip that starts into its file plays what `MusicClip::file_time` says, sample
    /// for sample, from its start on the output timeline.
    #[test]
    fn looped_music_follows_the_file_time() {
        let Some(ffmpeg) = crate::ffmpeg_path() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let ramp = dir.path().join("ramp.wav");
        // Each sample holds its own file time / 4.
        let st = std::process::Command::new(&ffmpeg)
            .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i"])
            .arg(format!("aevalsrc=t/4:s={RATE}:d=2"))
            .args(["-c:a", "pcm_f32le"])
            .arg(&ramp)
            .status()
            .unwrap();
        assert!(st.success());
        let mut c = MusicClip::new(1, ramp, 2.0);
        c.start = 1.0;
        c.offset = 0.5;
        c.gain_db = 0.0;
        c.fade_in = 0.0;
        c.fade_out = 0.0;
        let mut p = project();
        p.soundtrack.music.push(c.clone());
        let secs = 6.0;
        let mix = AudioMix::plan(&p, &ExportOptions::default(), secs, false)
            .unwrap()
            .unwrap();
        let mut args = mix.input_args();
        args.extend([
            s("-filter_complex"),
            mix.graph(None, 0, Loudness::Off),
            s("-map"),
            s("[aout]"),
        ]);
        let stereo = render(&ffmpeg, &args);
        assert_eq!(stereo.len(), 2 * (secs * f64::from(RATE)) as usize);
        for (i, frame) in stereo.as_chunks::<2>().0.iter().enumerate() {
            let t = i as f64 / f64::from(RATE);
            // Mono music sits in the middle of the stereo mix (-3 dB per side).
            let want =
                c.file_time(t, secs).map_or(0.0, |ft| ft / 4.0) * std::f64::consts::FRAC_1_SQRT_2;
            assert!(
                (f64::from(frame[0]) - want).abs() < 1e-4,
                "{t}: {} vs {want}",
                frame[0]
            );
        }
    }

    /// The ducking expression, run by ffmpeg over a constant signal, gives exactly the gain the
    /// preview computes with `duck_amount`.
    #[test]
    fn ducking_expression_matches_the_core_curve() {
        let Some(ffmpeg) = crate::ffmpeg_path() else {
            return;
        };
        let speech = [(1.0, 1.6), (1.9, 2.4), (3.5, 4.0), (5.2, 5.25), (6.4, 7.0)];
        let regions = duck_regions(&speech);
        let depth = Soundtrack::default().ducking_db;
        let secs = 8.0;
        let samples = render(
            &ffmpeg,
            &[
                s("-f"),
                s("lavfi"),
                s("-i"),
                format!("aevalsrc=1:s={RATE}:d={secs}"),
                s("-af"),
                duck_filter(&regions, depth),
            ],
        );
        assert_eq!(samples.len(), (secs * f64::from(RATE)) as usize);
        let mut ducked = 0;
        for (i, &v) in samples.iter().enumerate() {
            let frame_start = (i / DUCK_FRAME as usize * DUCK_FRAME as usize) as f64;
            let want =
                db_to_gain(-depth * duck_amount(&regions, frame_start / f64::from(RATE)) as f32);
            assert!((v - want).abs() < 1e-5, "sample {i}: {v} vs {want}");
            ducked += usize::from(want < 0.99);
        }
        assert!(ducked > samples.len() / 4, "the curve was exercised");
    }
}
