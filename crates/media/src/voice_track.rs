//! The voice of a recording, piece by piece, for a voice service, and the new voice put
//! back together on the source timeline.
//!
//! [`extract_piece`] writes one piece of the voice track as a small WAV file to upload.
//! [`assemble`] builds the track that plays instead of the recording's sound: the recorded
//! voice with each converted piece faded out under its new voice, mixed with the computer's
//! sound when the recording kept it on a track of its own (as the recorder mixed them), as
//! long as the recording. [`mux_sound`] puts such a track under the recording's picture.

use crate::export::run;
use crate::{MediaError, ProgressFn};
use std::path::Path;

/// Pieces are uploaded as 16-bit mono WAV at this rate.
pub const UPLOAD_RATE: u32 = 44_100;
/// Rate of the assembled track.
const RATE: u32 = 48_000;
/// Length of the fades where the new voice takes over and hands back, in seconds.
const RAMP: f64 = 0.03;
/// Samples per frame of the expression that fades the recorded voice out.
const FRAME: u32 = 256;

fn s(v: impl ToString) -> String {
    v.to_string()
}

fn t(v: f64) -> String {
    format!("{v:.6}")
}

/// Writes sound track `track` of `source` from `start` to `end` (seconds) to `out` as WAV
/// ([`UPLOAD_RATE`], mono, 16-bit).
pub fn extract_piece(
    source: &Path,
    track: usize,
    start: f64,
    end: f64,
    out: &Path,
) -> Result<(), MediaError> {
    let mut a = Vec::new();
    if start > 0.0 {
        a.extend([s("-ss"), t(start)]);
    }
    a.extend([
        s("-t"),
        t((end - start).max(0.0)),
        s("-i"),
        source.to_string_lossy().into_owned(),
        s("-map"),
        format!("0:a:{track}"),
        s("-vn"),
        s("-sn"),
        s("-dn"),
        s("-ac"),
        s(1),
        s("-ar"),
        s(UPLOAD_RATE),
        s("-c:a"),
        s("pcm_s16le"),
        s("-f"),
        s("wav"),
        s("-y"),
        out.to_string_lossy().into_owned(),
    ]);
    run(&a, end - start, &mut |_| true, 0.0, 1.0)
}

/// One converted piece placed on the source timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece<'a> {
    /// Source seconds the piece replaces.
    pub start: f64,
    pub end: f64,
    /// The new voice for it (any format ffmpeg reads).
    pub file: &'a Path,
    /// Seconds the new voice runs late in its file (negative: early), so it lines up.
    pub offset: f64,
    /// Volume change that matches the recorded voice's level.
    pub gain_db: f32,
}

/// What [`assemble`] builds.
#[derive(Debug, Clone, PartialEq)]
pub struct Assembly<'a> {
    pub source: &'a Path,
    /// Length of the recording, in seconds.
    pub duration: f64,
    /// Sound track holding the voice.
    pub voice_track: usize,
    /// The computer's sound on a track of its own, mixed back in under the voice.
    pub other_track: Option<usize>,
    pub pieces: &'a [Piece<'a>],
    /// AAC in an `.m4a`.
    pub output: &'a Path,
}

impl Assembly<'_> {
    /// ffmpeg arguments: the recording (sound only), then one input per piece.
    fn args(&self) -> Vec<String> {
        let mut a = vec![s("-i"), self.source.to_string_lossy().into_owned()];
        for p in self.pieces {
            a.extend([s("-i"), p.file.to_string_lossy().into_owned()]);
        }
        a.extend([s("-filter_complex"), self.graph(), s("-map"), s("[out]")]);
        a.extend([
            s("-vn"),
            s("-sn"),
            s("-dn"),
            s("-c:a"),
            s("aac"),
            s("-b:a"),
            s("256k"),
            s("-ar"),
            s(RATE),
            s("-ac"),
            s(2),
            s("-movflags"),
            s("+faststart"),
            s("-f"),
            s("mp4"),
            s("-y"),
            self.output.to_string_lossy().into_owned(),
        ]);
        a
    }

    fn graph(&self) -> String {
        let d = t(self.duration);
        let format = format!("aformat=sample_fmts=fltp:sample_rates={RATE}:channel_layouts=stereo");
        let mut chains = Vec::new();
        let spans: Vec<(f64, f64)> = self.pieces.iter().map(|p| (p.start, p.end)).collect();
        let mut voice = vec![format!("aresample={RATE}"), format.clone()];
        if !spans.is_empty() {
            voice.push(format!("asetnsamples=n={FRAME}:p=0"));
            voice.push(format!(
                "volume='1-min(1\\,{})':eval=frame",
                span_sum(&spans)
            ));
        }
        voice.extend([format!("apad=whole_dur={d}"), format!("atrim=end={d}")]);
        chains.push(format!(
            "[0:a:{}]{}[rec]",
            self.voice_track,
            voice.join(",")
        ));
        for (k, p) in self.pieces.iter().enumerate() {
            let len = p.end - p.start;
            // Where the file's first sample lands on the timeline, and what to skip of it.
            let place = p.start - p.offset;
            let skip = (-place).max(0.0);
            // The new voice plays until the recorded one is back in full.
            let keep = (p.end + RAMP - place.max(0.0)).max(0.0);
            let mut c = vec![
                format!("aresample={RATE}"),
                format.clone(),
                format!("atrim=start={}", t(skip)),
                s("asetpts=PTS-STARTPTS"),
                format!("atrim=end={}", t(keep)),
            ];
            if p.gain_db.abs() > 0.01 {
                c.push(format!("volume={:.3}dB", p.gain_db));
            }
            // Fade where the piece starts and ends on the timeline.
            let into = (p.start - place.max(0.0)).max(0.0);
            c.push(format!(
                "afade=t=in:st={}:d={RAMP}:curve=tri",
                t((into - RAMP).max(0.0))
            ));
            c.push(format!(
                "afade=t=out:st={}:d={RAMP}:curve=tri",
                t(into + len)
            ));
            let delay = (place.max(0.0) * f64::from(RATE)).round() as u64;
            if delay > 0 {
                c.push(format!("adelay=delays={delay}S:all=1"));
            }
            c.extend([format!("apad=whole_dur={d}"), format!("atrim=end={d}")]);
            chains.push(format!("[{}:a:0]{}[p{k}]", k + 1, c.join(",")));
        }
        let voice_bus = if self.pieces.is_empty() {
            s("rec")
        } else {
            let ins: String = std::iter::once(s("[rec]"))
                .chain((0..self.pieces.len()).map(|k| format!("[p{k}]")))
                .collect();
            chains.push(format!(
                "{ins}amix=inputs={}:duration=first:normalize=0[voice]",
                self.pieces.len() + 1
            ));
            s("voice")
        };
        let tail = format!("apad=whole_dur={d},atrim=end={d}[out]");
        match self.other_track {
            // The recorder mixes the microphone and the computer's sound with amix's default
            // weights; doing the same keeps the levels the original mix has.
            Some(other) => {
                chains.push(format!(
                    "[0:a:{other}]aresample={RATE},{format},apad=whole_dur={d},atrim=end={d}[other]"
                ));
                chains.push(format!(
                    "[{voice_bus}][other]amix=inputs=2:duration=longest,{tail}"
                ));
            }
            None => chains.push(format!("[{voice_bus}]{tail}")),
        }
        chains.join(";")
    }
}

/// `Σ` of one trapezoid per span: 1 inside it, ramping over [`RAMP`] at either side, as a
/// binary search of `if(lt(t,…))` so each frame evaluates one term.
fn span_sum(spans: &[(f64, f64)]) -> String {
    match spans {
        [] => s("0"),
        [(a, b)] => format!(
            "clip((t-{})/{RAMP}\\,0\\,1)*clip(({}-t)/{RAMP}\\,0\\,1)",
            t(a - RAMP),
            t(b + RAMP)
        ),
        _ => {
            let mid = spans.len() / 2;
            let split = (spans[mid - 1].1 + spans[mid].0) / 2.0;
            format!(
                "if(lt(t\\,{})\\,{}\\,{})",
                t(split),
                span_sum(&spans[..mid]),
                span_sum(&spans[mid..])
            )
        }
    }
}

/// Builds the assembled track; progress runs over the recording's length.
pub fn assemble(assembly: &Assembly, progress: ProgressFn) -> Result<(), MediaError> {
    run(&assembly.args(), assembly.duration, progress, 0.0, 1.0)
}

/// `video`'s picture (copied) with `sound`'s first track as its only sound, to `output` (MP4).
pub fn mux_sound(
    video: &Path,
    sound: &Path,
    duration: f64,
    output: &Path,
    progress: ProgressFn,
) -> Result<(), MediaError> {
    let a = vec![
        s("-i"),
        video.to_string_lossy().into_owned(),
        s("-i"),
        sound.to_string_lossy().into_owned(),
        s("-map"),
        s("0:v:0"),
        s("-map"),
        s("1:a:0"),
        s("-c:v"),
        s("copy"),
        s("-c:a"),
        s("aac"),
        s("-b:a"),
        s("256k"),
        s("-shortest"),
        s("-movflags"),
        s("+faststart"),
        s("-f"),
        s("mp4"),
        s("-y"),
        output.to_string_lossy().into_owned(),
    ];
    run(&a, duration, progress, 0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn pieces_replace_the_voice_and_the_other_sound_stays() {
        let a = PathBuf::from("a.mp3");
        let b = PathBuf::from("b.wav");
        let pieces = [
            Piece {
                start: 1.0,
                end: 3.0,
                file: &a,
                offset: 0.025,
                gain_db: 2.0,
            },
            Piece {
                start: 10.0,
                end: 12.0,
                file: &b,
                offset: -0.01,
                gain_db: 0.0,
            },
        ];
        let asm = Assembly {
            source: Path::new("rec.mp4"),
            duration: 20.0,
            voice_track: 1,
            other_track: Some(2),
            pieces: &pieces,
            output: Path::new("out.m4a"),
        };
        let g = asm.graph();
        assert!(g.starts_with("[0:a:1]aresample=48000"));
        assert!(g.contains("volume='1-min(1\\,if(lt(t\\,6.500000)"));
        assert!(g.contains("[1:a:0]"));
        assert!(g.contains("volume=2.000dB"));
        assert!(g.contains("adelay=delays=46800S:all=1"), "{g}");
        assert!(g.contains("adelay=delays=480480S:all=1"), "{g}");
        assert!(g.contains("[rec][p0][p1]amix=inputs=3:duration=first:normalize=0[voice]"));
        assert!(g.contains("[0:a:2]"));
        assert!(g.contains("[voice][other]amix=inputs=2:duration=longest,"));
        assert!(g.ends_with("atrim=end=20.000000[out]"));
        let args = asm.args();
        assert_eq!(args.iter().filter(|a| *a == "-i").count(), 3);

        let single = Assembly {
            other_track: None,
            voice_track: 0,
            pieces: &[],
            ..asm
        };
        assert_eq!(
            single.graph(),
            "[0:a:0]aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:\
             channel_layouts=stereo,apad=whole_dur=20.000000,atrim=end=20.000000[rec];\
             [rec]apad=whole_dur=20.000000,atrim=end=20.000000[out]"
        );
    }
}
