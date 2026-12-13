//! Export: stream-copied trims, or one ffmpeg filter graph for cuts, markups, resizing and format changes.

use crate::audio_mix::{AudioMix, Loudness, MEASURE_SHARE};
use crate::encoders::{H264Encoder, h264_encoder, has_encoder, webm_codec_args, webm_encoder};
use crate::process::{FfmpegProcess, SpawnOptions};
use crate::subtitle_track::SubtitleTrack;
use crate::{MediaError, MediaInfo, OverlayFn, ProgressFn, probe};
use image::RgbaImage;
use snaptern_core::cursor::{RIPPLE_SECONDS, RIPPLE_STEPS, ripple, ripple_radius};
use snaptern_core::video::{ExportOptions, VideoFormat, VideoProject};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

const EPS: f64 = 1e-6;
/// Default GIF frame rate and maximum width when the options leave them open.
pub const GIF_DEFAULT_FPS: u32 = 15;
pub const GIF_DEFAULT_MAX_WIDTH: u32 = 960;

/// How [`export`] will produce the file; lets the UI label an export as lossless and instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportMethod {
    /// Packets are copied without re-encoding.
    StreamCopy,
    /// Frames are decoded, filtered and encoded with this video encoder.
    Reencode { encoder: &'static str },
}

/// Chooses the export method for `project` with `options`, given the probed source.
///
/// Styled projects (`VideoProject::is_styled`) always re-encode through [`crate::export_composed`].
/// A trim is stream-copied when there are no cuts, no visible markups inside the kept range,
/// no resize or frame-rate change, no soundtrack processing (music, voice level, noise
/// reduction or loudness, unless the export is muted), and the source codecs fit the target
/// container. Subtitles don't prevent a stream copy.
/// MP4 trims are frame-accurate even when the start is not on a keyframe: the preceding GOP
/// is copied and an edit list hides it (honoured by browsers, QuickTime, VLC, ffmpeg).
/// WebM has no edit lists, so a WebM trim is copied only when it starts on a keyframe.
pub fn export_method(
    project: &VideoProject,
    options: &ExportOptions,
    info: &MediaInfo,
    keyframes: Option<&[f64]>,
) -> ExportMethod {
    if can_stream_copy(project, options, info, keyframes) {
        ExportMethod::StreamCopy
    } else {
        ExportMethod::Reencode {
            encoder: match options.format {
                VideoFormat::Mp4 => h264_encoder().name,
                VideoFormat::Webm => webm_encoder(),
                VideoFormat::Gif => "gif",
            },
        }
    }
}

fn can_stream_copy(
    project: &VideoProject,
    options: &ExportOptions,
    info: &MediaInfo,
    keyframes: Option<&[f64]>,
) -> bool {
    if project.is_styled() || (project.soundtrack.is_active() && !options.mute) {
        return false;
    }
    let segments = project.segments();
    if segments.len() != 1 || !visible_markups(project, &segments).is_empty() {
        return false;
    }
    if !visible_clicks(project).is_empty() {
        return false;
    }
    if options.height.is_some_and(|h| h != info.height) {
        return false;
    }
    if options
        .fps
        .is_some_and(|f| (f as f64 - info.fps).abs() > 0.01)
    {
        return false;
    }
    let audio_ok = |allowed: &[&str]| {
        options.mute
            || info
                .audio_codec
                .as_deref()
                .is_none_or(|a| allowed.contains(&a))
    };
    let start = segments[0].0;
    match options.format {
        VideoFormat::Mp4 => {
            ["h264", "hevc", "av1"].contains(&info.video_codec.as_str())
                && audio_ok(&["aac", "mp3", "opus", "alac", "ac3"])
        }
        VideoFormat::Webm => {
            ["vp8", "vp9", "av1"].contains(&info.video_codec.as_str())
                && audio_ok(&["opus", "vorbis"])
                && (start < EPS
                    || keyframes.is_some_and(|k| {
                        let tol = 0.5 / info.fps.max(1.0);
                        k.iter().any(|&t| (t - start).abs() <= tol)
                    }))
        }
        VideoFormat::Gif => false,
    }
}

/// Indices of markups that are shown somewhere inside the kept segments.
fn visible_markups(project: &VideoProject, segments: &[(f64, f64)]) -> Vec<usize> {
    project
        .markups
        .iter()
        .enumerate()
        .filter(|(_, m)| !m.hidden)
        .filter(|(_, m)| {
            let (a, b) = m
                .time
                .map_or((f64::NEG_INFINITY, f64::INFINITY), |t| (t.start, t.end));
            segments.iter().any(|&(s, e)| a < e && b > s)
        })
        .map(|(i, _)| i)
        .collect()
}

/// Clicks that land inside the kept segments: (output time, output end of that segment, x, y).
fn visible_clicks(project: &VideoProject) -> Vec<(f64, f64, f32, f32)> {
    if !project.shows_clicks() {
        return Vec::new();
    }
    let mut segment_ends = Vec::new();
    let mut offset = 0.0;
    for (s, e) in project.segments() {
        offset += e - s;
        segment_ends.push(offset);
    }
    let mut out: Vec<(f64, f64, f32, f32)> = project
        .clicks
        .iter()
        .filter_map(|c| {
            let o = project.output_time(c.t)?;
            let end = *segment_ends.iter().find(|&&end| end > o)?;
            Some((o, end, c.x, c.y))
        })
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

/// One frame of the click ripple, centered in a square image, for a video `video_height` px tall.
/// Straight alpha: a translucent dark disc inside a white ring with a thin dark edge, so it reads
/// on light and dark content alike.
pub fn click_ripple(progress: f64, video_height: u32) -> RgbaImage {
    let max = ripple_radius(video_height);
    let stroke = (max * 0.1).max(2.0);
    let size = (2.0 * (max + stroke + 3.0)).ceil() as u32;
    let (fraction, alpha) = ripple(progress);
    let radius = max * fraction;
    let c = size as f32 / 2.0;
    let mut img = RgbaImage::new(size, size);
    let cover = |v: f32| v.clamp(0.0, 1.0);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
        let layers = [
            ([0.0, 0.0, 0.0], 0.2 * cover(radius - d + 0.5)),
            (
                [0.0, 0.0, 0.0],
                0.35 * cover(stroke / 2.0 + 1.0 - (d - radius).abs() + 0.5),
            ),
            (
                [1.0, 1.0, 1.0],
                0.95 * cover(stroke / 2.0 - (d - radius).abs() + 0.5),
            ),
        ];
        let (mut rgb, mut a) = ([0.0f32; 3], 0.0f32);
        for (color, la) in layers {
            let la = la * alpha;
            let out = la + a * (1.0 - la);
            if out > 0.0 {
                for i in 0..3 {
                    rgb[i] = (color[i] * la + rgb[i] * a * (1.0 - la)) / out;
                }
            }
            a = out;
        }
        *p = image::Rgba([
            (rgb[0] * 255.0).round() as u8,
            (rgb[1] * 255.0).round() as u8,
            (rgb[2] * 255.0).round() as u8,
            (a * 255.0).round() as u8,
        ]);
    }
    img
}

/// One ripple step drawn wherever a click is at that step: (start, end, x, y) in output time
/// and top-left pixel position.
struct ClickLayer {
    path: PathBuf,
    spans: Vec<(f64, f64, i64, i64)>,
}

/// Writes one PNG per ripple step and lists when and where each step shows.
fn build_click_layers(
    project: &VideoProject,
    height: u32,
    dir: &Path,
) -> Result<Vec<ClickLayer>, MediaError> {
    let clicks = visible_clicks(project);
    if clicks.is_empty() {
        return Ok(Vec::new());
    }
    let step = RIPPLE_SECONDS / RIPPLE_STEPS as f64;
    let mut layers = Vec::new();
    for k in 0..RIPPLE_STEPS {
        let img = click_ripple((k as f64 + 0.5) / RIPPLE_STEPS as f64, height);
        let half = i64::from(img.width() / 2);
        let mut spans: Vec<(f64, f64, i64, i64)> = Vec::new();
        for &(o, end, x, y) in &clicks {
            let a = o + k as f64 * step;
            let b = (a + step).min(end);
            if b - a < EPS {
                continue;
            }
            // One overlay shows one position at a time: an earlier span yields to a later one.
            if let Some(last) = spans.last_mut()
                && last.1 > a
            {
                last.1 = a;
            }
            spans.push((a, b, x.round() as i64 - half, y.round() as i64 - half));
        }
        spans.retain(|s| s.1 - s.0 > EPS);
        if spans.is_empty() {
            continue;
        }
        let path = dir.join(format!("click-{k}.png"));
        write_png(&img, &path)?;
        layers.push(ClickLayer { path, spans });
    }
    Ok(layers)
}

/// A rendered markup layer and the output-time intervals where it is shown.
struct OverlayLayer {
    path: PathBuf,
    x: u32,
    y: u32,
    intervals: Vec<(f64, f64)>,
}

/// Source time to render at, and the output intervals sharing one set of visible markups.
type Group = (f64, Vec<(f64, f64)>);

/// Splits the output timeline at every markup start/end and segment boundary, renders one image
/// per distinct set of visible markups, crops it to its visible pixels and writes it as PNG.
fn build_overlays(
    project: &VideoProject,
    segments: &[(f64, f64)],
    overlay: OverlayFn,
    size: (u32, u32),
    dir: &Path,
) -> Result<Vec<OverlayLayer>, MediaError> {
    let visible = visible_markups(project, segments);
    if visible.is_empty() {
        return Ok(Vec::new());
    }
    let range = |i: usize| {
        project.markups[i]
            .time
            .map_or((f64::NEG_INFINITY, f64::INFINITY), |t| (t.start, t.end))
    };
    // Distinct set of visible markups -> (source time to render at, output intervals).
    let mut groups: BTreeMap<Vec<usize>, Group> = BTreeMap::new();
    let mut out_offset = 0.0;
    for &(s, e) in segments {
        let mut points = vec![s, e];
        for &i in &visible {
            let (a, b) = range(i);
            points.extend([a, b].into_iter().filter(|&p| p > s && p < e));
        }
        points.sort_by(f64::total_cmp);
        points.dedup_by(|a, b| (*a - *b).abs() < EPS);
        for w in points.windows(2) {
            let (p, q) = (w[0], w[1]);
            if q - p < EPS {
                continue;
            }
            let mid = (p + q) / 2.0;
            let set: Vec<usize> = visible
                .iter()
                .copied()
                .filter(|&i| {
                    let (a, b) = range(i);
                    mid >= a && mid <= b
                })
                .collect();
            if set.is_empty() {
                continue;
            }
            let interval = (out_offset + p - s, out_offset + q - s);
            let entry = groups.entry(set).or_insert((mid, Vec::new()));
            match entry.1.last_mut() {
                Some(last) if (last.1 - interval.0).abs() < EPS => last.1 = interval.1,
                _ => entry.1.push(interval),
            }
        }
        out_offset += e - s;
    }
    let mut layers = Vec::new();
    for (k, (_, (time, intervals))) in groups.into_iter().enumerate() {
        let mut img = overlay(time);
        if img.dimensions() != size {
            img = image::imageops::resize(&img, size.0, size.1, image::imageops::Triangle);
        }
        let Some((x, y, w, h)) = alpha_bbox(&img) else {
            continue;
        };
        let cropped = image::imageops::crop_imm(&img, x, y, w, h).to_image();
        let path = dir.join(format!("overlay-{k}.png"));
        write_png(&cropped, &path)?;
        layers.push(OverlayLayer {
            path,
            x,
            y,
            intervals,
        });
    }
    Ok(layers)
}

fn alpha_bbox(img: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = img.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (y, row) in img.rows().enumerate() {
        for (x, p) in row.enumerate() {
            if p.0[3] != 0 {
                let (x, y) = (x as u32, y as u32);
                x0 = x0.min(x);
                x1 = x1.max(x);
                y0 = y0.min(y);
                y1 = y1.max(y);
            }
        }
    }
    (x0 <= x1 && y0 <= y1).then(|| (x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

fn write_png(img: &RgbaImage, path: &Path) -> Result<(), MediaError> {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    PngEncoder::new_with_quality(file, CompressionType::Fast, FilterType::Adaptive)
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| MediaError::Io(std::io::Error::other(e)))
}

fn s(v: impl ToString) -> String {
    v.to_string()
}

fn t(v: f64) -> String {
    format!("{v:.6}")
}

/// Output size for a re-encode: `height` (never upscaled) keeping the aspect ratio, even dimensions.
fn output_size(info: &MediaInfo, options: &ExportOptions) -> (u32, u32) {
    let (w, h) = (info.width.max(2), info.height.max(2));
    let gif = options.format == VideoFormat::Gif;
    // GIF takes any size; H.264/VP9 in 4:2:0 need even dimensions.
    let fit = |x: f64| {
        if gif {
            (x.round() as u32).max(1)
        } else {
            ((x / 2.0).round() as u32 * 2).max(2)
        }
    };
    match (options.height, options.format) {
        (Some(th), _) if th < h => (fit(w as f64 * th as f64 / h as f64), fit(th as f64)),
        (None, VideoFormat::Gif) if w > GIF_DEFAULT_MAX_WIDTH => {
            let tw = GIF_DEFAULT_MAX_WIDTH;
            (tw, fit(h as f64 * tw as f64 / w as f64))
        }
        _ if gif => (w, h),
        // Unscaled: drop an odd last row/column instead of resampling.
        _ => (w & !1, h & !1),
    }
}

/// Holds the temporary output file and deletes it unless the export succeeded.
pub(crate) struct PartialOutput {
    pub path: PathBuf,
    pub keep: bool,
}

impl Drop for PartialOutput {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub(crate) fn partial_path(output: &Path) -> PathBuf {
    let name = output
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "export".into());
    output.with_file_name(format!(".{name}.{}.part", std::process::id()))
}

/// Exports the project. Plain trims are stream-copied; markups are burned in.
pub fn export(
    project: &VideoProject,
    options: &ExportOptions,
    overlay: OverlayFn,
    output: &Path,
    progress: ProgressFn,
) -> Result<(), MediaError> {
    let info = probe(&project.source)?;
    if info.width == 0 || info.height == 0 {
        return Err(MediaError::Ffmpeg("source has no video stream".into()));
    }
    let segments: Vec<(f64, f64)> = project
        .segments()
        .into_iter()
        .filter(|(s, e)| e - s > EPS)
        .collect();
    if segments.is_empty() {
        return Err(MediaError::Ffmpeg(
            "nothing to export: the trimmed clip is empty".into(),
        ));
    }
    if !progress(0.0) {
        return Err(MediaError::Cancelled);
    }
    let keyframes = if options.format == VideoFormat::Webm && segments.len() == 1 {
        crate::keyframes(&project.source).ok()
    } else {
        None
    };
    let mut part = PartialOutput {
        path: partial_path(output),
        keep: false,
    };
    let total: f64 = segments.iter().map(|(s, e)| e - s).sum();
    let subtitles = SubtitleTrack::prepare(project, options)?;
    match export_method(project, options, &info, keyframes.as_deref()) {
        ExportMethod::StreamCopy => {
            // ffmpeg's output seek (WebM) drops subtitle cues before it without moving the
            // others, so such a trim gets its subtitle track in a second copying pass.
            let out_seek = options.format == VideoFormat::Webm && segments[0].0 > EPS;
            let (now, later) = match subtitles.as_ref() {
                Some(subs) if out_seek => (None, Some(subs)),
                subs => (subs, None),
            };
            let args = stream_copy_args(&project.source, segments[0], options, now, &part.path);
            let copied = if later.is_some() { 0.9 } else { 1.0 };
            run(&args, total, progress, 0.0, copied)?;
            if let Some(subs) = later {
                let with_subs = PartialOutput {
                    path: part.path.with_extension("subtitles.part"),
                    keep: false,
                };
                let mut a = vec![s("-i"), part.path.to_string_lossy().into_owned()];
                a.extend(subs.input_args());
                a.extend([s("-map"), s("0"), s("-c"), s("copy")]);
                a.extend(subs.output_args(1, options.format));
                a.extend([s("-f"), s("webm"), s("-y")]);
                a.push(with_subs.path.to_string_lossy().into_owned());
                run(&a, total, progress, copied, 1.0)?;
                std::fs::rename(&with_subs.path, &part.path)?;
            }
        }
        ExportMethod::Reencode { .. } => {
            let mix = AudioMix::plan(project, options, total, info.has_audio)?;
            let dir = tempfile::Builder::new()
                .prefix("snaptern-export-")
                .tempdir()?;
            let layers = build_overlays(
                project,
                &segments,
                overlay,
                (info.width, info.height),
                dir.path(),
            )?;
            let clicks = build_click_layers(project, info.height, dir.path())?;
            let mut job = Job {
                source: &project.source,
                sound: project.sound_path(),
                info: &info,
                options,
                segments: &segments,
                layers: &layers,
                clicks: &clicks,
                mix: mix.as_ref(),
                loudness: Loudness::Off,
                subtitles: subtitles.as_ref(),
                output: &part.path,
                total,
                from: 0.0,
            };
            if let Some(mix) = &mix
                && mix.measures()
            {
                job.loudness = job.measure(mix, progress)?;
                job.from = MEASURE_SHARE;
            }
            match options.format {
                VideoFormat::Gif => job.gif(dir.path(), progress)?,
                VideoFormat::Mp4 => {
                    let enc = h264_encoder();
                    match job.video(Some(enc), progress) {
                        Err(MediaError::Ffmpeg(_)) if enc.is_hardware() => {
                            job.video(Some(H264Encoder::SOFTWARE), progress)?
                        }
                        r => r?,
                    }
                }
                VideoFormat::Webm => job.video(None, progress)?,
            }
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

fn stream_copy_args(
    source: &Path,
    (start, end): (f64, f64),
    options: &ExportOptions,
    subtitles: Option<&SubtitleTrack>,
    out: &Path,
) -> Vec<String> {
    let webm = options.format == VideoFormat::Webm;
    let mut a = Vec::new();
    // MP4: input seek; the GOP before `start` is kept and hidden by an edit list.
    if start > EPS && !webm {
        a.extend([s("-ss"), t(start)]);
    }
    a.extend([s("-i"), source.to_string_lossy().into_owned()]);
    if let Some(subs) = subtitles {
        a.extend(subs.input_args());
    }
    // WebM (start is a keyframe): output seek drops packets before it exactly. An input seek
    // would back off by the Opus pre-roll and land on the previous keyframe.
    if start > EPS && webm {
        a.extend([s("-ss"), t(start)]);
    }
    a.extend([s("-t"), t(end - start), s("-map"), s("0:v:0")]);
    if !options.mute {
        a.extend([s("-map"), s("0:a:0?")]);
    }
    a.extend([s("-c"), s("copy"), s("-map_metadata"), s("0")]);
    if let Some(subs) = subtitles {
        a.extend(subs.output_args(1, options.format));
    }
    match options.format {
        VideoFormat::Webm => {
            a.extend([s("-avoid_negative_ts"), s("make_zero"), s("-f"), s("webm")])
        }
        _ => a.extend([s("-movflags"), s("+faststart"), s("-f"), s("mp4")]),
    }
    a.extend([s("-y"), out.to_string_lossy().into_owned()]);
    a
}

struct Job<'a> {
    source: &'a Path,
    /// The file whose first sound track is the recording's sound: the source, or the new
    /// voice (`VideoProject::sound_path`), read through inputs of its own.
    sound: &'a Path,
    info: &'a MediaInfo,
    options: &'a ExportOptions,
    segments: &'a [(f64, f64)],
    layers: &'a [OverlayLayer],
    clicks: &'a [ClickLayer],
    /// Music, ducking and loudness when the soundtrack is active.
    mix: Option<&'a AudioMix>,
    loudness: Loudness,
    subtitles: Option<&'a SubtitleTrack>,
    output: &'a Path,
    total: f64,
    /// Progress the encode starts from (after a loudness measuring pass).
    from: f32,
}

impl Job<'_> {
    /// The source's sound goes into the output (on its own or under the mix).
    fn voice(&self) -> bool {
        self.info.has_audio && !self.options.mute && self.options.format != VideoFormat::Gif
    }

    /// The kept segments' sound alone, each padded or cut to its length and concatenated to
    /// `[voice]`: the sound `base_graph` sends to `[abase]`, without decoding any video.
    fn voice_graph(&self) -> (Vec<String>, String) {
        let mut inputs = Vec::new();
        let mut g = String::new();
        let n = self.segments.len();
        for (i, &(start, end)) in self.segments.iter().enumerate() {
            if start > EPS {
                inputs.extend([s("-ss"), t(start)]);
            }
            let len = t(end - start);
            inputs.extend([
                s("-t"),
                len.clone(),
                s("-i"),
                self.sound.to_string_lossy().into_owned(),
            ]);
            g.push_str(&format!(
                "[{i}:a:0]asetpts=PTS-STARTPTS,apad=whole_dur={len},atrim=end={len}[a{i}];"
            ));
        }
        for i in 0..n {
            g.push_str(&format!("[a{i}]"));
        }
        g.push_str(&format!("concat=n={n}:v=0:a=1[voice]"));
        (inputs, g)
    }

    /// Loudness measuring pass over the same sound the export will mix.
    fn measure(&self, mix: &AudioMix, progress: ProgressFn) -> Result<Loudness, MediaError> {
        let range = (0.0, MEASURE_SHARE);
        if self.voice() {
            let (inputs, graph) = self.voice_graph();
            mix.measure(inputs, &graph, self.segments.len(), progress, range)
        } else {
            mix.measure(Vec::new(), "", 0, progress, range)
        }
    }

    /// One input per kept segment (fast seek, decodes only what is kept), then the overlay images.
    fn inputs(&self, args: &mut Vec<String>) {
        for &(start, end) in self.segments {
            if start > EPS {
                args.extend([s("-ss"), t(start)]);
            }
            args.extend([
                s("-t"),
                t(end - start),
                s("-i"),
                self.source.to_string_lossy().into_owned(),
            ]);
        }
        for l in self.layers {
            args.extend([s("-i"), l.path.to_string_lossy().into_owned()]);
        }
        for l in self.clicks {
            args.extend([s("-i"), l.path.to_string_lossy().into_owned()]);
        }
        if self.separate_sound() {
            args.extend(self.voice_graph().0);
        }
    }

    fn input_count(&self) -> usize {
        let sound = if self.separate_sound() {
            self.segments.len()
        } else {
            0
        };
        self.segments.len() + self.layers.len() + self.clicks.len() + sound
    }

    /// The sound comes from another file than the picture (the new voice).
    fn separate_sound(&self) -> bool {
        self.voice() && self.sound != self.source
    }

    /// Filter graph up to the label `[vbase]` (cut, burned-in, resampled and scaled frames) and,
    /// with audio, `[abase]`.
    fn base_graph(&self) -> String {
        let n = self.segments.len();
        // The sound of the picture's inputs; a separate sound file has inputs of its own.
        let audio = self.voice() && !self.separate_sound();
        let mut g = String::new();
        if self.separate_sound() {
            let first = n + self.layers.len() + self.clicks.len();
            for (i, &(start, end)) in self.segments.iter().enumerate() {
                let len = t(end - start);
                g.push_str(&format!(
                    "[{}:a:0]asetpts=PTS-STARTPTS,apad=whole_dur={len},atrim=end={len}[sa{i}];",
                    first + i
                ));
            }
            for i in 0..n {
                g.push_str(&format!("[sa{i}]"));
            }
            g.push_str(&format!("concat=n={n}:v=0:a=1[abase];"));
        }
        if n == 1 {
            g.push_str("[0:v:0]setpts=PTS-STARTPTS[vcat];");
            if audio {
                g.push_str("[0:a:0]asetpts=PTS-STARTPTS[abase];");
            }
        } else {
            for i in 0..n {
                g.push_str(&format!("[{i}:v:0]setpts=PTS-STARTPTS[v{i}];"));
                if audio {
                    g.push_str(&format!("[{i}:a:0]asetpts=PTS-STARTPTS[a{i}];"));
                }
            }
            for i in 0..n {
                g.push_str(&format!("[v{i}]"));
                if audio {
                    g.push_str(&format!("[a{i}]"));
                }
            }
            g.push_str(&format!("concat=n={n}:v=1:a={}[vcat]", audio as u8));
            if audio {
                g.push_str("[abase]");
            }
            g.push(';');
        }
        let mut cur = s("vcat");
        for (k, l) in self.layers.iter().enumerate() {
            let enable = l
                .intervals
                .iter()
                .map(|&(a, b)| format!("gte(t\\,{})*lt(t\\,{})", t(a), t(b)))
                .collect::<Vec<_>>()
                .join("+");
            let next = format!("ov{k}");
            g.push_str(&format!(
                "[{cur}][{}:v]overlay=x={}:y={}:eof_action=repeat:enable='{enable}'[{next}];",
                n + k,
                l.x,
                l.y
            ));
            cur = next;
        }
        for (k, l) in self.clicks.iter().enumerate() {
            let when = |&(a, b, _, _): &(f64, f64, i64, i64)| {
                format!("gte(t\\,{})*lt(t\\,{})", t(a), t(b))
            };
            let enable = l.spans.iter().map(when).collect::<Vec<_>>().join("+");
            let coord = |pick: fn(&(f64, f64, i64, i64)) -> i64| {
                l.spans
                    .iter()
                    .map(|span| format!("{}*({})", when(span), pick(span)))
                    .collect::<Vec<_>>()
                    .join("+")
            };
            let next = format!("click{k}");
            g.push_str(&format!(
                "[{cur}][{}:v]overlay=x='{}':y='{}':eof_action=repeat:enable='{enable}'[{next}];",
                n + self.layers.len() + k,
                coord(|s| s.2),
                coord(|s| s.3),
            ));
            cur = next;
        }
        let mut chain = Vec::new();
        let fps = match self.options.format {
            VideoFormat::Gif => Some(self.options.fps.unwrap_or(GIF_DEFAULT_FPS)),
            _ => self.options.fps,
        };
        if let Some(f) = fps {
            chain.push(format!("fps={f}"));
        }
        let (ow, oh) = output_size(self.info, self.options);
        if (ow, oh) != (self.info.width, self.info.height) {
            if ow <= self.info.width
                && oh <= self.info.height
                && self.info.width - ow <= 1
                && self.info.height - oh <= 1
            {
                chain.push(format!("crop={ow}:{oh}:0:0"));
            } else {
                chain.push(format!("scale={ow}:{oh}:flags=lanczos"));
            }
        }
        if chain.is_empty() {
            chain.push(s("null"));
        }
        g.push_str(&format!("[{cur}]{}[vbase]", chain.join(",")));
        g
    }

    fn output_fps(&self) -> f64 {
        self.options
            .fps
            .map(f64::from)
            .unwrap_or(if self.info.fps > 0.0 {
                self.info.fps
            } else {
                30.0
            })
    }

    /// MP4 (`encoder` = H.264 encoder) or WebM (`None` = VP9).
    fn video(&self, encoder: Option<H264Encoder>, progress: ProgressFn) -> Result<(), MediaError> {
        let (ow, oh) = output_size(self.info, self.options);
        let mut a = encoder.map(|e| e.global_args()).unwrap_or_default();
        self.inputs(&mut a);
        let music = self.input_count();
        let mut subtitles = music;
        if let Some(mix) = self.mix {
            a.extend(mix.input_args());
            subtitles += mix.input_count();
        }
        if let Some(subs) = self.subtitles {
            a.extend(subs.input_args());
        }
        let upload = encoder.map_or("format=yuv420p", |e| e.upload_filter());
        let mut graph = format!("{};[vbase]{upload}[vout]", self.base_graph());
        let sound = match self.mix {
            Some(mix) => {
                let voice = self.voice().then_some("abase");
                graph.push(';');
                graph.push_str(&mix.graph(voice, music, self.loudness));
                Some("[aout]")
            }
            None => self.voice().then_some("[abase]"),
        };
        a.extend([s("-filter_complex"), graph, s("-map"), s("[vout]")]);
        if let Some(label) = sound {
            a.extend([s("-map"), s(label)]);
        }
        if let Some(subs) = self.subtitles {
            a.extend(subs.output_args(subtitles, self.options.format));
        }
        if self.mix.is_some() {
            a.extend(AudioMix::codec_args(
                self.options.format,
                has_encoder("libopus"),
            ));
        }
        match encoder {
            Some(e) => {
                a.extend(e.codec_args(ow, oh, self.output_fps()));
                if !e.is_hardware() {
                    a.extend([s("-pix_fmt"), s("yuv420p")]);
                }
                if self.voice() && self.mix.is_none() {
                    a.extend([s("-c:a"), s("aac"), s("-b:a"), s("160k")]);
                }
                a.extend([s("-movflags"), s("+faststart"), s("-f"), s("mp4")]);
            }
            None => {
                a.extend(webm_codec_args());
                a.extend([s("-pix_fmt"), s("yuv420p")]);
                if self.voice() && self.mix.is_none() {
                    if has_encoder("libopus") {
                        a.extend([s("-c:a"), s("libopus"), s("-b:a"), s("128k")]);
                    } else {
                        a.extend([
                            s("-c:a"),
                            s("opus"),
                            s("-strict"),
                            s("-2"),
                            s("-b:a"),
                            s("128k"),
                        ]);
                    }
                }
                a.extend([s("-f"), s("webm")]);
            }
        }
        a.extend([s("-y"), self.output.to_string_lossy().into_owned()]);
        run(&a, self.total, progress, self.from, 1.0)
    }

    /// Two passes so frames are never buffered in memory: palette, then palette-mapped frames.
    fn gif(&self, dir: &Path, progress: ProgressFn) -> Result<(), MediaError> {
        let hq = self.options.gif_high_quality;
        let palette = dir.join("palette.png");
        let palettegen = if hq {
            "palettegen=max_colors=256:stats_mode=diff"
        } else {
            "palettegen=max_colors=64:stats_mode=full"
        };
        let mut a = Vec::new();
        self.inputs(&mut a);
        a.extend([
            s("-filter_complex"),
            format!(
                "{};[vbase]showinfo=checksum=0,{palettegen}[vout]",
                self.base_graph()
            ),
            s("-map"),
            s("[vout]"),
            s("-update"),
            s("1"),
            s("-frames:v"),
            s("1"),
            s("-y"),
            palette.to_string_lossy().into_owned(),
        ]);
        run_frames(&a, self.total, progress, 0.0, 0.4)?;

        let paletteuse = if hq {
            "paletteuse=dither=sierra2_4a:diff_mode=rectangle"
        } else {
            "paletteuse=dither=bayer:bayer_scale=3:diff_mode=rectangle"
        };
        let mut a = Vec::new();
        self.inputs(&mut a);
        let pal_index = self.input_count();
        a.extend([s("-i"), palette.to_string_lossy().into_owned()]);
        a.extend([
            s("-filter_complex"),
            format!(
                "{};[vbase][{pal_index}:v]{paletteuse}[vout]",
                self.base_graph()
            ),
            s("-map"),
            s("[vout]"),
            s("-loop"),
            s("0"),
            s("-f"),
            s("gif"),
            s("-y"),
            self.output.to_string_lossy().into_owned(),
        ]);
        run(&a, self.total, progress, 0.4, 1.0)
    }
}

/// Runs ffmpeg with `-progress pipe:1`, mapping `out_time_us` over `total` seconds onto `lo..hi`.
/// Returning `false` from `progress` kills ffmpeg and yields [`MediaError::Cancelled`].
pub(crate) fn run(
    args: &[String],
    total: f64,
    progress: ProgressFn,
    lo: f32,
    hi: f32,
) -> Result<(), MediaError> {
    run_tail(args, total, progress, lo, hi).map(drop)
}

// Windows FFmpeg can report a slightly earlier out_time_us as it drains the
// last packets. Keep the highest value per pass, still polling for cancellation.
#[cfg(windows)]
fn windows_progress(progress: ProgressFn<'_>) -> impl FnMut(f32) -> bool + '_ {
    let mut latest = 0.0_f32;
    move |value| {
        latest = latest.max(value);
        progress(latest)
    }
}

#[cfg(all(test, windows))]
#[test]
fn regressing_timestamp_still_polls_for_cancellation() {
    let mut values = Vec::new();
    {
        let mut callback = |value| {
            values.push(value);
            values.len() < 3
        };
        let mut report = windows_progress(&mut callback);
        assert!(report(0.1));
        assert!(report(0.9928));
        assert!(!report(0.9925));
    }
    assert_eq!(values, [0.1, 0.9928, 0.9928]);
}

/// Like [`run`], returning the last lines ffmpeg wrote to stderr (filters such as `loudnorm`
/// report there).
pub(crate) fn run_tail(
    args: &[String],
    total: f64,
    progress: ProgressFn,
    lo: f32,
    hi: f32,
) -> Result<String, MediaError> {
    let mut full = vec![s("-progress"), s("pipe:1"), s("-stats_period"), s("0.25")];
    full.extend_from_slice(args);
    let mut p = FfmpegProcess::spawn_with(
        &full,
        SpawnOptions {
            pipe_stdin: false,
            pipe_stdout: true,
            ..Default::default()
        },
    )?;
    let stdout = p.take_stdout().expect("stdout piped");
    let mut line = String::new();
    let mut reader = BufReader::new(stdout);
    #[cfg(windows)]
    let mut progress = windows_progress(progress);
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        if let Some(us) = line.trim().strip_prefix("out_time_us=")
            && let Ok(us) = us.parse::<i64>()
        {
            let f = if total > 0.0 {
                (us.max(0) as f64 / 1e6 / total).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            if !progress(lo + (hi - lo) * f) {
                p.kill();
                return Err(MediaError::Cancelled);
            }
        }
    }
    p.finish()?;
    Ok(p.stderr_tail())
}

/// Like [`run`] for jobs whose output only appears at the end (palettegen): progress comes from
/// the frame times a `showinfo` filter in the graph logs.
pub(crate) fn run_frames(
    args: &[String],
    total: f64,
    progress: ProgressFn,
    lo: f32,
    hi: f32,
) -> Result<(), MediaError> {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut p = FfmpegProcess::spawn_with(
        args,
        SpawnOptions {
            frame_times: Some(tx),
            ..Default::default()
        },
    )?;
    for t in rx {
        let f = if total > 0.0 {
            (t.max(0.0) / total).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        if !progress(lo + (hi - lo) * f) {
            p.kill();
            return Err(MediaError::Cancelled);
        }
    }
    p.finish()
}
