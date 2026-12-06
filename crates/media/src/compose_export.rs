//! Export of styled projects: decoded frames go through a caller-supplied compositor and are
//! piped to the encoder as raw RGBA.
//!
//! Three stages run concurrently with bounded hand-offs, so memory stays at a handful of frames
//! whatever the clip length:
//!
//! * a decoder thread runs one [`FrameReader`] per piece (kept range at one speed) and sends
//!   source frames over a channel holding one frame;
//! * the calling thread runs `compose` into one of [`OUT_BUFFERS`] recycled canvas buffers;
//! * a writer thread owns the encoder process, writes each canvas to its stdin and hands the
//!   buffer back.
//!
//! The output runs on a fixed frame grid: frame `k` is shown at `k / fps`. Each piece covers the
//! output interval `[out_start, out_end)` and owns the grid frames inside it, so video and audio
//! (cut to the same intervals, `atempo` for speed) never drift by more than one frame.

use crate::audio_mix::{AudioMix, Loudness, MEASURE_SHARE};
use crate::encoders::{H264Encoder, h264_encoder, has_encoder, webm_codec_args};
use crate::export::{GIF_DEFAULT_FPS, PartialOutput, partial_path, run, run_frames};
use crate::process::{FfmpegProcess, SpawnOptions};
use crate::subtitle_track::SubtitleTrack;
use crate::{ComposeFn, FrameReader, FrameReaderOptions, MediaError, ProgressFn, probe};
use image::RgbaImage;
use snaptern_core::video::{ExportOptions, VideoFormat, VideoProject};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};

const EPS: f64 = 1e-6;

/// A decoded source frame and its source time, or the error that stopped decoding.
type SourceFrame = Result<(f64, RgbaImage), MediaError>;
/// Canvas buffers in flight between compose and the encoder.
const OUT_BUFFERS: usize = 3;
const MIN_RATE: f64 = 0.25;
const MAX_RATE: f64 = 16.0;

/// A stretch of the source played at one speed, mapped onto the output timeline.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Piece {
    pub src_start: f64,
    pub src_end: f64,
    pub rate: f64,
    pub out_start: f64,
    pub out_end: f64,
    /// Output grid frames `first_frame .. first_frame + frames` belong to this piece.
    pub first_frame: u64,
    pub frames: u64,
}

impl Piece {
    /// Source time shown by output frame `k` (one of this piece's frames).
    pub fn source_time(&self, k: u64, fps: f64) -> f64 {
        self.src_start + (k as f64 / fps - self.out_start) * self.rate
    }
}

fn speed_at(project: &VideoProject, t: f64) -> f64 {
    project
        .speeds
        .iter()
        .find(|s| t >= s.start && t < s.end && s.rate > 0.0)
        .map_or(1.0, |s| (s.rate as f64).clamp(MIN_RATE, MAX_RATE))
}

/// First grid frame at or after output time `t`.
fn grid_index(t: f64, fps: f64) -> u64 {
    (t * fps - EPS).ceil().max(0.0) as u64
}

/// Splits the kept segments at speed-segment boundaries and lays them out on the output grid.
pub(crate) fn plan(project: &VideoProject, fps: f64) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut out = 0.0;
    for (s, e) in project.segments() {
        if e - s <= EPS {
            continue;
        }
        let mut points = vec![s, e];
        for sp in &project.speeds {
            points.extend([sp.start, sp.end].into_iter().filter(|&p| p > s && p < e));
        }
        points.sort_by(f64::total_cmp);
        points.dedup_by(|a, b| (*a - *b).abs() < EPS);
        let mut runs: Vec<(f64, f64, f64)> = Vec::new();
        for w in points.windows(2) {
            let (a, b) = (w[0], w[1]);
            if b - a <= EPS {
                continue;
            }
            let rate = speed_at(project, (a + b) / 2.0);
            match runs.last_mut() {
                Some(last) if last.2 == rate && (last.1 - a).abs() < EPS => last.1 = b,
                _ => runs.push((a, b, rate)),
            }
        }
        for (a, b, rate) in runs {
            let out_end = out + (b - a) / rate;
            let first = grid_index(out, fps);
            let last = grid_index(out_end, fps);
            pieces.push(Piece {
                src_start: a,
                src_end: b,
                rate,
                out_start: out,
                out_end,
                first_frame: first,
                frames: last.saturating_sub(first),
            });
            out = out_end;
        }
    }
    pieces
}

/// Output frame rate: the requested one, else the source rate snapped to a common value.
fn output_fps(options: &ExportOptions, source_fps: f64) -> f64 {
    if let Some(f) = options.fps.filter(|&f| f > 0) {
        return f as f64;
    }
    if options.format == VideoFormat::Gif {
        return GIF_DEFAULT_FPS as f64;
    }
    if !(source_fps.is_finite() && source_fps > 0.0) {
        return 30.0;
    }
    let ntsc = (source_fps * 1.001).round();
    if (source_fps - ntsc / 1.001).abs() < 0.01 && (source_fps - source_fps.round()).abs() > 0.01 {
        return ntsc * 1000.0 / 1001.0;
    }
    source_fps.round().clamp(1.0, 120.0)
}

fn s(v: impl ToString) -> String {
    v.to_string()
}

fn t(v: f64) -> String {
    format!("{v:.6}")
}

/// Splits `rate` into `atempo` factors each within 0.5..=2 (portable across ffmpeg versions).
fn atempo_chain(rate: f64) -> Vec<String> {
    let mut out = Vec::new();
    let mut r = rate;
    while r > 2.0 + EPS {
        out.push(s("atempo=2"));
        r /= 2.0;
    }
    while r < 0.5 - EPS {
        out.push(s("atempo=0.5"));
        r /= 0.5;
    }
    if (r - 1.0).abs() > EPS {
        out.push(format!("atempo={r:.6}"));
    }
    out
}

#[derive(Clone, Copy)]
enum Target {
    Mp4(H264Encoder),
    Webm,
    /// Lossless intermediate for the GIF palette passes.
    Lossless,
}

struct Job<'a> {
    project: &'a VideoProject,
    canvas: (u32, u32),
    fps: f64,
    pieces: &'a [Piece],
    total_frames: u64,
    /// The source's sound goes into the output (on its own or under the mix).
    voice: bool,
    /// Music, ducking and loudness when the soundtrack is active.
    mix: Option<&'a AudioMix>,
    loudness: Loudness,
    subtitles: Option<&'a SubtitleTrack>,
}

impl Job<'_> {
    fn duration(&self) -> f64 {
        self.total_frames as f64 / self.fps
    }

    fn encoder_args(&self, target: Target, output: &Path) -> Vec<String> {
        let (w, h) = self.canvas;
        let mut a = match target {
            Target::Mp4(e) => e.global_args(),
            _ => Vec::new(),
        };
        a.extend([
            s("-f"),
            s("rawvideo"),
            s("-pix_fmt"),
            s("rgba"),
            s("-video_size"),
            format!("{w}x{h}"),
            s("-framerate"),
            format!("{}", self.fps),
            s("-i"),
            s("pipe:0"),
        ]);
        let lossless = matches!(target, Target::Lossless);
        let voice = self.voice && !lossless;
        let mix = self.mix.filter(|_| !lossless);
        let mut next_input = 1;
        if voice {
            a.extend(self.voice_inputs());
            next_input += self.pieces.len();
        }
        let music = next_input;
        if let Some(mix) = mix {
            a.extend(mix.input_args());
            next_input += mix.input_count();
        }
        let subtitles = self.subtitles.filter(|_| !lossless);
        if let Some(subs) = subtitles {
            a.extend(subs.input_args());
        }
        let mut vchain = Vec::new();
        let (ew, eh) = match target {
            Target::Lossless => (w, h),
            _ => (w & !1, h & !1),
        };
        if (ew, eh) != (w, h) {
            vchain.push(format!("crop={ew}:{eh}:0:0"));
        }
        vchain.push(s(match target {
            Target::Mp4(e) => e.upload_filter(),
            Target::Webm => "format=yuv420p",
            Target::Lossless => "format=rgb24",
        }));
        let mut graph = format!("[0:v]{}[vout]", vchain.join(","));
        match mix {
            Some(mix) => {
                if voice {
                    graph.push(';');
                    graph.push_str(&self.audio_graph(1, "voice"));
                }
                graph.push(';');
                graph.push_str(&mix.graph(voice.then_some("voice"), music, self.loudness));
            }
            None if voice => {
                graph.push(';');
                graph.push_str(&self.audio_graph(1, "aout"));
            }
            None => {}
        }
        let audio = voice || mix.is_some();
        a.extend([s("-filter_complex"), graph, s("-map"), s("[vout]")]);
        if audio {
            a.extend([s("-map"), s("[aout]")]);
        }
        let format = match target {
            Target::Webm => VideoFormat::Webm,
            _ => VideoFormat::Mp4,
        };
        if let Some(subs) = subtitles {
            a.extend(subs.output_args(next_input, format));
        }
        if mix.is_some() {
            a.extend(AudioMix::codec_args(format, has_encoder("libopus")));
        }
        let plain_audio = voice && mix.is_none();
        match target {
            Target::Mp4(e) => {
                a.extend(e.codec_args(ew, eh, self.fps));
                if !e.is_hardware() {
                    a.extend([s("-pix_fmt"), s("yuv420p")]);
                }
                if plain_audio {
                    a.extend([s("-c:a"), s("aac"), s("-b:a"), s("160k")]);
                }
                a.extend([s("-movflags"), s("+faststart"), s("-f"), s("mp4")]);
            }
            Target::Webm => {
                a.extend(webm_codec_args());
                a.extend([s("-pix_fmt"), s("yuv420p")]);
                if plain_audio {
                    if has_encoder("libopus") {
                        a.extend([s("-c:a"), s("libopus")]);
                    } else {
                        a.extend([s("-c:a"), s("opus"), s("-strict"), s("-2")]);
                    }
                    a.extend([s("-b:a"), s("128k")]);
                }
                a.extend([s("-f"), s("webm")]);
            }
            Target::Lossless => {
                if has_encoder("libx264rgb") {
                    a.extend(["-c:v", "libx264rgb", "-preset", "ultrafast", "-qp", "0"].map(s));
                } else {
                    a.extend(["-c:v", "ffv1"].map(s));
                }
                a.extend([s("-f"), s("matroska")]);
            }
        }
        a.extend([s("-y"), output.to_string_lossy().into_owned()]);
        a
    }

    /// One input per piece reading the source's sound (see [`Job::audio_graph`]).
    fn voice_inputs(&self) -> Vec<String> {
        let mut a = Vec::new();
        for p in self.pieces {
            if p.src_start > EPS {
                a.extend([s("-ss"), t(p.src_start)]);
            }
            a.extend([
                s("-t"),
                t(p.src_end - p.src_start),
                s("-i"),
                self.project.sound_path().to_string_lossy().into_owned(),
            ]);
        }
        a
    }

    /// The pieces' sound from inputs `first..`: rebased, sped up, padded/trimmed to each
    /// piece's exact output length, concatenated and cut to the video length, as `[label]`.
    fn audio_graph(&self, first: usize, label: &str) -> String {
        let mut g = String::new();
        for (i, p) in self.pieces.iter().enumerate() {
            let len = p.out_end - p.out_start;
            let mut chain = vec![s("asetpts=PTS-STARTPTS")];
            chain.extend(atempo_chain(p.rate));
            chain.push(format!("apad=whole_dur={}", t(len)));
            chain.push(format!("atrim=end={}", t(len)));
            g.push_str(&format!("[{}:a:0]{}[a{i}];", first + i, chain.join(",")));
        }
        for i in 0..self.pieces.len() {
            g.push_str(&format!("[a{i}]"));
        }
        g.push_str(&format!(
            "concat=n={}:v=0:a=1,apad=whole_dur={d},atrim=end={d}[{label}]",
            self.pieces.len(),
            d = t(self.duration())
        ));
        g
    }

    /// Loudness measuring pass over the same sound the export will mix.
    fn measure(&self, mix: &AudioMix, progress: ProgressFn) -> Result<Loudness, MediaError> {
        let range = (0.0, MEASURE_SHARE);
        if self.voice {
            let graph = self.audio_graph(0, "voice");
            mix.measure(
                self.voice_inputs(),
                &graph,
                self.pieces.len(),
                progress,
                range,
            )
        } else {
            mix.measure(Vec::new(), "", 0, progress, range)
        }
    }

    /// Decodes, composes and encodes every output frame; progress maps onto `lo..hi`.
    fn encode(
        &self,
        target: Target,
        compose: ComposeFn,
        output: &Path,
        progress: ProgressFn,
        (lo, hi): (f32, f32),
    ) -> Result<(), MediaError> {
        let args = self.encoder_args(target, output);
        let process = FfmpegProcess::spawn_with(
            &args,
            SpawnOptions {
                pipe_stdin: true,
                pipe_stdout: false,
                ..Default::default()
            },
        )?;
        let frame_len = self.canvas.0 as usize * self.canvas.1 as usize * 4;
        let cancelled = AtomicBool::new(false);
        let (src_tx, src_rx) = sync_channel::<SourceFrame>(1);
        let (out_tx, out_rx) = channel::<Vec<u8>>();
        let (free_tx, free_rx) = channel::<Vec<u8>>();
        for _ in 0..OUT_BUFFERS {
            let _ = free_tx.send(vec![0u8; frame_len]);
        }
        let source = self.project.source.clone();
        let pieces = self.pieces.to_vec();
        let fps = self.fps;
        std::thread::scope(|scope| {
            scope.spawn(move || decode(&source, &pieces, fps, &src_tx));
            let stop = &cancelled;
            let writer = scope.spawn(move || write(process, out_rx, free_tx, stop));
            let composed =
                self.compose_frames(compose, progress, (lo, hi), src_rx, &free_rx, &out_tx);
            if composed.is_err() {
                // Before `out_tx` drops, so the writer kills the encoder instead of finishing it.
                cancelled.store(true, Ordering::SeqCst);
            }
            drop(out_tx);
            drop(free_rx);
            let written = writer.join().unwrap_or_else(|_| {
                Err(MediaError::Ffmpeg("encoder writer thread panicked".into()))
            });
            match composed {
                // The encoder failing makes the compose loop stop early: report its error.
                Err(MediaError::Io(_)) if written.is_err() => written,
                Err(e) => Err(e),
                Ok(()) => written,
            }
        })
    }

    fn compose_frames(
        &self,
        compose: ComposeFn,
        progress: ProgressFn,
        (lo, hi): (f32, f32),
        src_rx: Receiver<SourceFrame>,
        free_rx: &Receiver<Vec<u8>>,
        out_tx: &Sender<Vec<u8>>,
    ) -> Result<(), MediaError> {
        let broken = || MediaError::Io(std::io::ErrorKind::BrokenPipe.into());
        let total = self.total_frames.max(1) as f32;
        for k in 0..self.total_frames {
            let (src_t, frame) = match src_rx.recv() {
                Ok(r) => r?,
                Err(_) => return Err(MediaError::Ffmpeg("decoder stopped early".into())),
            };
            let mut buf = free_rx.recv().map_err(|_| broken())?;
            compose(src_t, k as f64 / self.fps, frame, &mut buf);
            out_tx.send(buf).map_err(|_| broken())?;
            if !progress(lo + (hi - lo) * (k + 1) as f32 / total) {
                return Err(MediaError::Cancelled);
            }
        }
        Ok(())
    }
}

/// Decoder thread: one reader per piece, exactly `piece.frames` frames each. The reader runs one
/// frame ahead so a source that ends early repeats its last frame without copying every frame.
fn decode(source: &Path, pieces: &[Piece], fps: f64, tx: &SyncSender<SourceFrame>) {
    let fail = |e: MediaError| {
        let _ = tx.send(Err(e));
    };
    // Last frame of the previous piece, for a piece that starts past the end of the video.
    let mut previous: Option<RgbaImage> = None;
    for p in pieces.iter().filter(|p| p.frames > 0) {
        let start = p.source_time(p.first_frame, fps);
        let step = p.rate / fps;
        let opts = FrameReaderOptions {
            start,
            end: Some(p.src_end + step),
            fps: fps / p.rate,
            max_width: 0,
            max_height: 0,
            preview: false,
        };
        let mut reader = match FrameReader::open(source, &opts) {
            Ok(r) => r,
            Err(e) => return fail(e),
        };
        let next = |reader: &mut FrameReader| match reader.next() {
            Some((_, img)) => Ok(Some(img)),
            None => match reader.error() {
                Some(e) => Err(MediaError::Ffmpeg(e.to_string())),
                None => Ok(None),
            },
        };
        let mut cur = match next(&mut reader) {
            Ok(Some(img)) => img,
            Ok(None) => match &previous {
                Some(img) => img.clone(),
                None => return fail(MediaError::Ffmpeg(format!("no video frame at {start:.3}s"))),
            },
            Err(e) => return fail(e),
        };
        let mut ended = false;
        for j in 0..p.frames {
            let src_t = start + j as f64 * step;
            if j + 1 == p.frames {
                previous = Some(cur.clone());
                if tx.send(Ok((src_t, cur))).is_err() {
                    return;
                }
                break;
            }
            let ahead = if ended {
                None
            } else {
                match next(&mut reader) {
                    Ok(f) => f,
                    Err(e) => return fail(e),
                }
            };
            let frame = match ahead {
                Some(img) => std::mem::replace(&mut cur, img),
                None => {
                    ended = true;
                    cur.clone()
                }
            };
            if tx.send(Ok((src_t, frame))).is_err() {
                return;
            }
        }
    }
}

/// Writer thread: owns the encoder. Ends it cleanly when the frame channel closes normally,
/// kills it when `cancelled` is set.
fn write(
    mut process: FfmpegProcess,
    rx: Receiver<Vec<u8>>,
    free: Sender<Vec<u8>>,
    cancelled: &AtomicBool,
) -> Result<(), MediaError> {
    let mut failed = None;
    for buf in rx {
        let stdin = process.stdin().expect("stdin piped");
        if let Err(e) = stdin.write_all(&buf) {
            // Dropping the receivers makes the compose loop stop.
            failed = Some(e);
            break;
        }
        // The compose loop may already be done; queued frames must still be written.
        let _ = free.send(buf);
    }
    drop(free);
    if failed.is_none() && cancelled.load(Ordering::SeqCst) {
        process.kill();
        return Err(MediaError::Cancelled);
    }
    match (process.finish(), failed) {
        (Err(e), _) => Err(e),
        (Ok(()), Some(e)) => Err(MediaError::Io(e)),
        (Ok(()), None) => Ok(()),
    }
}

pub(crate) fn export_composed(
    project: &VideoProject,
    options: &ExportOptions,
    canvas: (u32, u32),
    compose: ComposeFn,
    output: &Path,
    progress: ProgressFn,
) -> Result<(), MediaError> {
    if canvas.0 == 0 || canvas.1 == 0 {
        return Err(MediaError::Ffmpeg("canvas has no pixels".into()));
    }
    if options.format != VideoFormat::Gif && (canvas.0 < 2 || canvas.1 < 2) {
        return Err(MediaError::Ffmpeg("canvas is smaller than 2x2".into()));
    }
    let info = probe(&project.source)?;
    if info.width == 0 || info.height == 0 {
        return Err(MediaError::Ffmpeg("source has no video stream".into()));
    }
    let fps = output_fps(options, info.fps);
    let pieces = plan(project, fps);
    let total_frames = pieces.iter().map(|p| p.frames).sum::<u64>();
    if total_frames == 0 {
        return Err(MediaError::Ffmpeg(
            "nothing to export: the trimmed clip is empty".into(),
        ));
    }
    if !progress(0.0) {
        return Err(MediaError::Cancelled);
    }
    let duration = total_frames as f64 / fps;
    let mix = AudioMix::plan(project, options, duration, info.has_audio)?;
    let subtitles = SubtitleTrack::prepare(project, options)?;
    let mut job = Job {
        project,
        canvas,
        fps,
        pieces: &pieces,
        total_frames,
        voice: info.has_audio && !options.mute && options.format != VideoFormat::Gif,
        mix: mix.as_ref(),
        loudness: Loudness::Off,
        subtitles: subtitles.as_ref(),
    };
    let mut range = (0.0, 1.0);
    if let Some(mix) = &mix
        && mix.measures()
    {
        job.loudness = job.measure(mix, progress)?;
        range.0 = MEASURE_SHARE;
    }
    let mut part = PartialOutput {
        path: partial_path(output),
        keep: false,
    };
    match options.format {
        VideoFormat::Mp4 => {
            let enc = h264_encoder();
            match job.encode(Target::Mp4(enc), compose, &part.path, progress, range) {
                Err(MediaError::Ffmpeg(_) | MediaError::Io(_)) if enc.is_hardware() => job.encode(
                    Target::Mp4(H264Encoder::SOFTWARE),
                    compose,
                    &part.path,
                    progress,
                    range,
                )?,
                r => r?,
            }
        }
        VideoFormat::Webm => job.encode(Target::Webm, compose, &part.path, progress, range)?,
        VideoFormat::Gif => {
            let dir = tempfile::Builder::new()
                .prefix("snaptern-export-")
                .tempdir()?;
            let lossless = dir.path().join("composed.mkv");
            job.encode(Target::Lossless, compose, &lossless, progress, (0.0, 0.7))?;
            gif_passes(
                &lossless,
                dir.path(),
                options.gif_high_quality,
                job.duration(),
                &part.path,
                progress,
            )?;
        }
    }
    if output.exists() {
        std::fs::remove_file(output)?;
    }
    std::fs::rename(&part.path, output)?;
    part.keep = true;
    if let Some(subtitles) = &subtitles {
        subtitles.write_sidecars(output)?;
    }
    progress(1.0);
    Ok(())
}

/// Palette, then palette-mapped frames, both reading the lossless intermediate.
fn gif_passes(
    input: &Path,
    dir: &Path,
    hq: bool,
    duration: f64,
    output: &Path,
    progress: ProgressFn,
) -> Result<(), MediaError> {
    let palette = dir.join("palette.png");
    let input = input.to_string_lossy().into_owned();
    let palettegen = if hq {
        "palettegen=max_colors=256:stats_mode=diff"
    } else {
        "palettegen=max_colors=64:stats_mode=full"
    };
    let a = vec![
        s("-i"),
        input.clone(),
        s("-vf"),
        format!("showinfo=checksum=0,{palettegen}"),
        s("-update"),
        s("1"),
        s("-frames:v"),
        s("1"),
        s("-y"),
        palette.to_string_lossy().into_owned(),
    ];
    run_frames(&a, duration, progress, 0.7, 0.8)?;
    let paletteuse = if hq {
        "paletteuse=dither=sierra2_4a:diff_mode=rectangle"
    } else {
        "paletteuse=dither=bayer:bayer_scale=3:diff_mode=rectangle"
    };
    let a = vec![
        s("-i"),
        input,
        s("-i"),
        palette.to_string_lossy().into_owned(),
        s("-filter_complex"),
        format!("[0:v][1:v]{paletteuse}[vout]"),
        s("-map"),
        s("[vout]"),
        s("-loop"),
        s("0"),
        s("-f"),
        s("gif"),
        s("-y"),
        output.to_string_lossy().into_owned(),
    ];
    run(&a, duration, progress, 0.8, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use snaptern_core::video::SpeedSegment;

    fn project() -> VideoProject {
        VideoProject::new("a.mp4".into(), 60.0, 1920, 1080)
    }

    #[test]
    fn plan_without_cuts_is_one_piece() {
        let mut p = project();
        p.set_trim(1.0, 11.0);
        let pieces = plan(&p, 30.0);
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0].frames, 300);
        assert_eq!(pieces[0].first_frame, 0);
        assert!((pieces[0].source_time(0, 30.0) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn plan_with_cuts_and_speed_tiles_the_grid() {
        let mut p = project();
        p.set_trim(0.0, 20.0);
        p.add_cut(2.5, 3.7);
        p.add_cut(6.2, 7.4);
        p.speeds.push(SpeedSegment {
            start: 10.0,
            end: 14.0,
            rate: 2.0,
        });
        let fps = 30.0;
        let pieces = plan(&p, fps);
        let src: Vec<_> = pieces
            .iter()
            .map(|x| (x.src_start, x.src_end, x.rate))
            .collect();
        assert_eq!(
            src,
            vec![
                (0.0, 2.5, 1.0),
                (3.7, 6.2, 1.0),
                (7.4, 10.0, 1.0),
                (10.0, 14.0, 2.0),
                (14.0, 20.0, 1.0)
            ]
        );
        // Contiguous output, every grid frame owned by exactly one piece.
        let mut next = 0;
        for x in &pieces {
            assert_eq!(x.first_frame, next);
            next += x.frames;
            for k in x.first_frame..x.first_frame + x.frames {
                let ot = k as f64 / fps;
                assert!(ot >= x.out_start - EPS && ot < x.out_end);
                let st = x.source_time(k, fps);
                assert!(st >= x.src_start - EPS && st < x.src_end);
            }
        }
        let total = 2.5 + 2.5 + 2.6 + 2.0 + 6.0;
        assert_eq!(next, (total * fps).round() as u64);
        assert!((pieces.last().unwrap().out_end - total).abs() < 1e-9);
    }

    #[test]
    fn atempo_chains_stay_in_range() {
        assert!(atempo_chain(1.0).is_empty());
        assert_eq!(atempo_chain(2.0), vec!["atempo=2.000000"]);
        assert_eq!(atempo_chain(16.0).len(), 4);
        assert_eq!(atempo_chain(0.25), vec!["atempo=0.5", "atempo=0.500000"]);
        assert_eq!(atempo_chain(3.0), vec!["atempo=2", "atempo=1.500000"]);
    }

    #[test]
    fn fps_snapping() {
        let o = ExportOptions::default();
        assert_eq!(output_fps(&o, 30.0), 30.0);
        assert_eq!(output_fps(&o, 29.4), 29.0);
        assert!((output_fps(&o, 29.97) - 30000.0 / 1001.0).abs() < 1e-9);
        assert_eq!(output_fps(&o, 0.0), 30.0);
        let gif = ExportOptions {
            format: VideoFormat::Gif,
            ..Default::default()
        };
        assert_eq!(output_fps(&gif, 60.0), GIF_DEFAULT_FPS as f64);
    }
}
