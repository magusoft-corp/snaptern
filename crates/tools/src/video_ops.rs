//! Video operations (video agent). CONTRACT: signatures and serde shapes are stable.

use crate::image_ops::ImageResult;
use crate::spec::{
    AnnotationSpec, CursorSpec, OverlaySpec, PointSpec, RectSpec, SoundSpec, StyleSpec, Target,
    VideoStyleSpec,
};
use anyhow::{Context, anyhow, bail};
use image::{Pixel, Rgba, RgbaImage};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use snaptern_capture::{RecordConfig, RecordTarget, Recorder};
use snaptern_core::cursor::{CursorTrack, RecordCursor, cursor_track_path};
use snaptern_core::motion::{self, CameraTrack, CursorPath};
use snaptern_core::soundtrack::{LicenceKind, MusicClip, TrackLicence};
use snaptern_core::subtitles::SubtitlePreset;
use snaptern_core::video::{
    Caption, ClickEffect, CursorMode, CursorSmoothing, ExportOptions, NotePlacement, SpeedSegment,
    VideoFormat, VideoProject, ZoomSegment, ZoomTarget, project_sidecar_path,
};
use snaptern_core::{
    Annotation, Color, LineStyle, Point, Rect, Shape, Style, TextAlign, TimeRange,
};
use snaptern_media::MediaInfo;
use snaptern_media::process::FfmpegProcess;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct RecordParams {
    /// "screen" (primary or `display`), "window" (`window` id) or "region".
    pub target: String,
    #[serde(default)]
    pub display: Option<u32>,
    #[serde(default)]
    pub window: Option<u32>,
    #[serde(default)]
    pub region: Option<[i32; 4]>,
    /// Seconds to record (required for agents; recording stops by itself).
    pub duration: f64,
    #[serde(default)]
    pub fps: Option<u32>,
    #[serde(default)]
    pub microphone: bool,
    #[serde(default)]
    pub system_audio: bool,
    /// Draw the system cursor into the frames (default true). Ignored when `cursor` is set.
    #[serde(default)]
    pub show_cursor: Option<bool>,
    /// "editable" (no cursor in the frames; a cursor track next to the video lets
    /// edit_video draw a smooth styled cursor), "baked" (system cursor in the frames) or
    /// "hidden". Default: from `show_cursor`.
    #[serde(default)]
    pub cursor: Option<String>,
    /// .mp4 (default) — convert with `export` for WebM/GIF.
    #[serde(default)]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VideoResult {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub duration: f64,
    /// Music credits to paste into the video description, as the licences ask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits: Option<String>,
    /// YouTube chapters made from the step notes (description text).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapters: Option<String>,
    /// Subtitle files written next to the video (`subtitles: true`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtitles: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

pub fn record(params: &RecordParams) -> anyhow::Result<VideoResult> {
    if !(params.duration.is_finite() && params.duration > 0.0) {
        bail!("duration must be a positive number of seconds");
    }
    let target = record_target(params)?;
    let output = crate::output_path(params.output.as_deref(), "recording", "mp4")?;
    let config = RecordConfig {
        target,
        fps: params.fps.unwrap_or(30).clamp(1, 120),
        microphone: params.microphone,
        system_audio: params.system_audio,
        show_cursor: params.show_cursor.unwrap_or(true),
        cursor: params
            .cursor
            .as_deref()
            .map(parse_record_cursor)
            .transpose()?,
        output,
        click_highlights: false,
        no_dialogs: true,
    };
    let recorder =
        Recorder::start(config).map_err(|e| anyhow!("could not start recording: {e}"))?;
    let want = Duration::from_secs_f64(params.duration);
    // The recorder's clock starts when capture really begins; never wait forever for it.
    let deadline = Instant::now() + want + Duration::from_secs(20);
    let mut warnings = Vec::new();
    loop {
        let elapsed = recorder.elapsed();
        if elapsed >= want {
            break;
        }
        if Instant::now() > deadline {
            warnings.push(format!(
                "recording stopped after {:.1} s: capture started late",
                elapsed.as_secs_f64()
            ));
            break;
        }
        std::thread::sleep((want - elapsed).min(Duration::from_millis(20)));
    }
    warnings.extend(recorder.warnings().iter().cloned());
    let path = recorder
        .stop()
        .map_err(|e| anyhow!("recording failed: {e}"))?;
    let info = snaptern_media::probe(&path)?;
    Ok(VideoResult {
        path,
        width: info.width,
        height: info.height,
        duration: info.duration,
        credits: None,
        chapters: None,
        subtitles: Vec::new(),
        warnings,
    })
}

fn parse_record_cursor(value: &str) -> anyhow::Result<RecordCursor> {
    Ok(match value.trim().to_ascii_lowercase().as_str() {
        "editable" | "styled" => RecordCursor::Editable,
        "baked" | "show" | "visible" => RecordCursor::Baked,
        "hidden" | "none" | "off" => RecordCursor::Hidden,
        other => bail!("unknown cursor {other:?}: use \"editable\", \"baked\" or \"hidden\""),
    })
}

fn record_target(params: &RecordParams) -> anyhow::Result<RecordTarget> {
    let display = || -> anyhow::Result<u32> {
        if let Some(id) = params.display {
            return Ok(id);
        }
        let displays = snaptern_capture::displays()?;
        displays
            .iter()
            .find(|d| d.primary)
            .or(displays.first())
            .map(|d| d.id)
            .context("no display found")
    };
    Ok(match params.target.trim().to_ascii_lowercase().as_str() {
        "screen" | "display" | "" => RecordTarget::Display(display()?),
        "window" => RecordTarget::Window(
            params
                .window
                .context("target \"window\" needs a `window` id (see list_windows)")?,
        ),
        "region" => {
            let [x, y, w, h] = params
                .region
                .context("target \"region\" needs `region`: [x, y, width, height]")?;
            if w <= 0 || h <= 0 {
                bail!("region width and height must be positive");
            }
            RecordTarget::Region {
                display: display()?,
                x,
                y,
                width: w as u32,
                height: h as u32,
            }
        }
        other => bail!("unknown target {other:?}: use \"screen\", \"window\" or \"region\""),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VideoInfo {
    pub path: PathBuf,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
    pub codec: String,
}

pub fn info(input: &std::path::Path) -> anyhow::Result<VideoInfo> {
    let m = probe(input)?;
    Ok(VideoInfo {
        path: input.to_path_buf(),
        duration: m.duration,
        width: m.width,
        height: m.height,
        fps: m.fps,
        has_audio: m.has_audio,
        codec: m.video_codec,
    })
}

fn probe(input: &Path) -> anyhow::Result<MediaInfo> {
    if !input.is_file() {
        bail!("{} does not exist", input.display());
    }
    let m = snaptern_media::probe(input)
        .with_context(|| format!("could not read {}", input.display()))?;
    if m.width == 0 || m.height == 0 {
        bail!("{} has no video stream", input.display());
    }
    Ok(m)
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EditParams {
    pub input: PathBuf,
    /// Keep from this second (default 0).
    #[serde(default)]
    pub start: Option<f64>,
    /// Keep until this second (default: end).
    #[serde(default)]
    pub end: Option<f64>,
    /// `[start, end]` ranges (source seconds) to remove.
    #[serde(default)]
    pub cuts: Vec<[f64; 2]>,
    /// Annotations shown during time ranges (arrows, boxes, text, blur…).
    #[serde(default)]
    pub overlays: Vec<OverlaySpec>,
    /// "mp4" (default), "webm" or "gif"; or taken from `output`'s extension.
    #[serde(default)]
    pub format: Option<String>,
    /// Output height: "source" (default), "2160", "1080", "720", "480".
    #[serde(default)]
    pub size: Option<String>,
    /// Frames per second for GIF (default 15) or to resample video.
    #[serde(default)]
    pub fps: Option<u32>,
    /// Drop the audio track.
    #[serde(default)]
    pub mute: bool,
    /// Also write the captions as `.srt` and `.vtt` next to the output and add them as a
    /// subtitle track viewers can turn on (MP4, WebM).
    #[serde(default)]
    pub subtitles: bool,
    #[serde(default)]
    pub output: Option<PathBuf>,
    /// Crop, backdrop, zooms, auto zoom, styled cursor, motion blur, speed, captions and
    /// step notes.
    #[serde(flatten)]
    pub style: VideoStyleSpec,
    /// Music, ducking, voice level and loudness.
    #[serde(flatten)]
    pub sound: SoundSpec,
}

/// Trims, cuts, burns in timed overlays and exports MP4/WebM/GIF in one pass (stream copy
/// for plain trims). With styling (crop, backdrop, zooms, cursor, speed) every frame goes
/// through the compositor.
pub fn edit(params: &EditParams) -> anyhow::Result<VideoResult> {
    let info = probe(&params.input)?;
    let format = output_format(params.format.as_deref(), params.output.as_deref())?;
    let options = ExportOptions {
        format,
        height: output_height(params.size.as_deref())?,
        fps: match params.fps {
            Some(0) => bail!("fps must be at least 1"),
            f => f,
        },
        gif_high_quality: true,
        mute: params.mute,
        subtitles: params.subtitles,
    };

    let mut project =
        VideoProject::new(params.input.clone(), info.duration, info.width, info.height);
    let start = params.start.unwrap_or(0.0).max(0.0);
    let end = params.end.unwrap_or(info.duration).min(info.duration);
    if !(start.is_finite() && end.is_finite()) || start >= end {
        bail!(
            "invalid range {start:.3}–{end:.3} s for a {:.3} s video",
            info.duration
        );
    }
    project.set_trim(start, end);
    for &[a, b] in &params.cuts {
        if !(a.is_finite() && b.is_finite()) || a >= b {
            bail!("invalid cut [{a}, {b}]: start must be before end");
        }
        project.add_cut(a, b);
    }
    if project.output_duration() <= 1e-3 {
        bail!("nothing left to export after trimming and cuts");
    }

    let mut warnings = Vec::new();
    let track = load_cursor_track(&params.input, &mut warnings);
    apply_style(&mut project, &params.style, track.as_ref(), &mut warnings)?;
    apply_sound(&mut project, &params.sound, info.has_audio, &mut warnings)?;
    if params.subtitles && snaptern_core::subtitles::output_cues(&project).is_empty() {
        warnings.push("subtitles: there are no captions or notes in the kept part".into());
    }
    let overlays = Overlays::build(&params.overlays, &params.input, &info, &mut warnings)?;
    let output = crate::output_path(params.output.as_deref(), "video", format.extension())?;
    if project.is_styled() {
        project.markups = overlays.source_markups();
        let fps = options
            .fps
            .map(f64::from)
            .unwrap_or(match format {
                VideoFormat::Gif => f64::from(snaptern_media::GIF_DEFAULT_FPS),
                _ => info.fps,
            })
            .max(1.0);
        let canvas = project.composed_size(options.height);
        let mut frames = StyledFrames::new(&project, track.as_ref(), overlays.images, fps, canvas)?;
        snaptern_media::export_composed(
            &project,
            &options,
            canvas,
            &mut |src_t, out_t, frame, out| frames.compose_into(src_t, out_t, frame, out),
            &output,
            &mut |_| true,
        )
        .map_err(|e| anyhow!("export failed: {e}"))?;
        let failed = frames.person.failures();
        if failed > 0 {
            warnings.push(format!(
                "the person couldn't be found in {failed} webcam frames (see the log)"
            ));
        }
        return video_result(output, &project, warnings);
    }
    project.markups = overlays.markups;
    let images = overlays.images;

    // Blur, pixelate and magnifier need the video pixels: ffmpeg applies them in a lossless
    // pre-pass over the kept range, and the export then works on that intermediate.
    let scratch = ScratchDir::new()?;
    let effects: Vec<&Effect> = overlays
        .effects
        .iter()
        .filter(|e| e.time.start < project.trim_end && e.time.end > project.trim_start)
        .collect();
    if !effects.is_empty() {
        let offset = project.trim_start;
        let length = project.trim_end - project.trim_start;
        let source = apply_effects(&params.input, &info, (offset, length), &effects, &scratch.0)?;
        let inter = probe(&source)?;
        let mut shifted = VideoProject::new(source, inter.duration, inter.width, inter.height);
        shifted.set_trim(0.0, length.min(inter.duration));
        for &(a, b) in &project.cuts {
            if b > offset {
                shifted.add_cut((a - offset).max(0.0), b - offset);
            }
        }
        shifted.markups = std::mem::take(&mut project.markups);
        for m in &mut shifted.markups {
            if let Some(t) = &mut m.time {
                t.start -= offset;
                t.end -= offset;
            }
        }
        project = shifted;
    }

    let (w, h) = (project.width, project.height);
    let markups = &project.markups;
    let overlay = |t: f64| render_markups(markups, &images, w, h, t);
    snaptern_media::export(&project, &options, &overlay, &output, &mut |_| true)
        .map_err(|e| anyhow!("export failed: {e}"))?;
    drop(scratch);
    video_result(output, &project, warnings)
}

fn video_result(
    output: PathBuf,
    project: &VideoProject,
    mut warnings: Vec<String>,
) -> anyhow::Result<VideoResult> {
    let out = probe(&output)?;
    let credits = project.soundtrack.credits();
    warnings.extend(
        project
            .soundtrack
            .warnings()
            .into_iter()
            .map(|w| format!("music: {w}")),
    );
    let subtitles = ["srt", "vtt"]
        .map(|ext| output.with_extension(ext))
        .into_iter()
        .filter(|p| p.is_file())
        .collect();
    Ok(VideoResult {
        credits: (!credits.is_empty()).then_some(credits),
        chapters: snaptern_core::subtitles::chapters(project, "Intro"),
        subtitles,
        path: output,
        width: out.width,
        height: out.height,
        duration: out.duration,
        warnings,
    })
}

/// The `<stem>.cursor.json` track recorded next to `video`, if there is one.
fn load_cursor_track(video: &Path, warnings: &mut Vec<String>) -> Option<CursorTrack> {
    let path = cursor_track_path(video);
    if !path.is_file() {
        return None;
    }
    match CursorTrack::load(&path) {
        Ok(track) => Some(track),
        Err(e) => {
            warnings.push(format!("ignored cursor track {}: {e}", path.display()));
            None
        }
    }
}

fn parse_choice<T: Copy>(what: &str, value: &str, choices: &[(&str, T)]) -> anyhow::Result<T> {
    let v = value.trim().to_ascii_lowercase();
    choices
        .iter()
        .find(|(name, _)| *name == v)
        .map(|(_, c)| *c)
        .ok_or_else(|| {
            let names: Vec<&str> = choices.iter().map(|(n, _)| *n).collect();
            anyhow!("unknown {what} {value:?}: use {}", names.join(", "))
        })
}

/// Applies `style` to `project` (all lengths in source pixels, times in source seconds).
/// `track` is the recording's cursor track (needed for auto zoom and the styled cursor).
pub fn apply_style(
    project: &mut VideoProject,
    style: &VideoStyleSpec,
    track: Option<&CursorTrack>,
    warnings: &mut Vec<String>,
) -> anyhow::Result<()> {
    project.clicks = track.map_or_else(Vec::new, |t| t.clicks_in(project.width, project.height));
    if let Some([x, y, w, h]) = style.crop {
        let frame = Rect::new(0.0, 0.0, project.width as f32, project.height as f32);
        let crop = Rect::new(x, y, w, h)
            .intersect(&frame)
            .filter(|r| r.width >= 2.0 && r.height >= 2.0)
            .ok_or_else(|| {
                anyhow!(
                    "crop {:?} is outside the {}×{} video",
                    style.crop,
                    project.width,
                    project.height
                )
            })?;
        project.crop = Some(crop);
    }
    if let Some(spec) = &style.backdrop {
        let crop = project.crop_rect();
        let images = &mut project.images;
        project.backdrop = crate::spec::backdrop_with_images(
            spec,
            crop.width as u32,
            crop.height as u32,
            &mut |path: &Path| {
                if !path.is_file() {
                    bail!("backdrop image {} does not exist", path.display());
                }
                let id = images.keys().next_back().copied().unwrap_or(0) + 1;
                images.insert(id, path.to_path_buf());
                Ok(id)
            },
        )?;
    }
    if let Some(blur) = style.motion_blur {
        if !blur.is_finite() {
            bail!("motion_blur must be a number from 0 to 1");
        }
        project.motion.blur = blur.clamp(0.0, 1.0);
    }
    if let Some(scope) = style.zoom_scope.as_deref() {
        project.motion.scope = match scope {
            "video" => snaptern_core::video::ZoomScope::Video,
            "frame" => snaptern_core::video::ZoomScope::Frame,
            other => bail!("zoom_scope must be video or frame, not {other:?}"),
        };
    }
    for (i, &[start, end, rate]) in style.speed.iter().enumerate() {
        if !(start.is_finite() && end.is_finite()) || start >= end {
            bail!("speed {i}: start ({start}) must be before end ({end})");
        }
        if !(0.25..=16.0).contains(&rate) {
            bail!("speed {i}: rate {rate} is outside 0.25–16");
        }
        project.speeds.push(SpeedSegment {
            start: start.max(0.0),
            end: end.min(project.duration),
            rate: rate as f32,
        });
    }
    project.speeds.sort_by(|a, b| a.start.total_cmp(&b.start));
    if project.speeds.windows(2).any(|w| w[1].start < w[0].end) {
        bail!("speed ranges must not overlap");
    }

    let mut zooms = Vec::new();
    for (i, z) in style.zooms.iter().enumerate() {
        if !(z.start.is_finite() && z.end.is_finite()) || z.start >= z.end {
            bail!(
                "zoom {i}: start ({}) must be before end ({})",
                z.start,
                z.end
            );
        }
        let scale = z.scale.unwrap_or(2.0);
        if !(1.0..=5.0).contains(&scale) {
            bail!("zoom {i}: scale {scale} is outside 1.2–5");
        }
        let target = match (z.x, z.y) {
            (None, None) => ZoomTarget::Cursor,
            (Some(x), Some(y)) if (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) => {
                ZoomTarget::Point { x, y }
            }
            (Some(_), Some(_)) => bail!("zoom {i}: x and y are fractions from 0 to 1"),
            _ => bail!("zoom {i}: give both x and y, or neither to follow the cursor"),
        };
        if target == ZoomTarget::Cursor && track.is_none() {
            warnings.push(format!(
                "zoom {i}: no cursor track next to the video, zooming on the center"
            ));
        }
        zooms.push(ZoomSegment {
            id: i as u64 + 1,
            start: z.start.max(0.0),
            end: z.end.min(project.duration),
            scale: scale.max(1.2),
            target,
            instant: z.instant,
            disabled: false,
        });
    }
    zooms.sort_by(|a, b| a.start.total_cmp(&b.start));
    if zooms.windows(2).any(|w| w[1].start < w[0].end) {
        bail!("zoom ranges must not overlap");
    }
    if style.auto_zoom {
        match track {
            Some(track) => {
                let mut next = zooms.len() as u64 + 1;
                let auto = motion::auto_zooms(track, project.duration, 2.0);
                if auto.is_empty() {
                    warnings.push("auto zoom found no clicks or pauses to zoom on".into());
                }
                for mut z in auto {
                    if zooms.iter().any(|m| z.start < m.end && m.start < z.end) {
                        continue;
                    }
                    z.id = next;
                    next += 1;
                    zooms.push(z);
                }
                zooms.sort_by(|a, b| a.start.total_cmp(&b.start));
            }
            None => warnings.push(format!(
                "auto zoom needs the cursor track {} that Snaptern records next to the video; \
                 skipped",
                cursor_track_path(&project.source).display()
            )),
        }
    }
    project.zooms = zooms;

    apply_camera(project, style.camera.as_ref(), warnings)?;
    project.keys =
        snaptern_core::keys::KeyTrack::load(&snaptern_core::keys::keys_path(&project.source))
            .map(|t| t.strokes)
            .unwrap_or_default();
    if let Some(rules) = style.caption_rules.as_deref() {
        project.caption_style.preset = parse_choice(
            "caption_rules",
            rules,
            &[
                ("standard", SubtitlePreset::Standard),
                ("bbc", SubtitlePreset::Bbc),
                ("short", SubtitlePreset::Short),
            ],
        )?;
    }
    if let Some(position) = style.notes_position.as_deref() {
        project.caption_style.notes = parse_choice(
            "notes_position",
            position,
            &[
                ("top", NotePlacement::Top),
                ("bottom", NotePlacement::Bottom),
            ],
        )?;
    }
    if style.captions {
        let transcript = transcribe(&project.source, project.duration)?;
        project.transcript = transcript.words;
        project.speech = Some(transcript.speech);
        project.language = transcript.language;
        snaptern_core::subtitles::relayout_speech(project);
        project.caption_style.enabled = true;
        if project.transcript.is_empty() {
            warnings.push("no speech was found for captions".into());
        }
    }
    for (i, n) in style.notes.iter().enumerate() {
        if !(n.start.is_finite() && n.end.is_finite()) || n.start >= n.end {
            bail!(
                "note {i}: start ({}) must be before end ({})",
                n.start,
                n.end
            );
        }
        if n.text.trim().is_empty() {
            bail!("note {i} has no text");
        }
        project.captions.push(Caption::note(
            n.start.max(0.0),
            n.end.min(project.duration),
            n.text.trim(),
        ));
        project.caption_style.enabled = true;
    }
    snaptern_core::subtitles::sort_captions(&mut project.captions);
    project.keystrokes.enabled = style.keystrokes.unwrap_or(!project.keys.is_empty());
    if project.keystrokes.enabled && project.keys.is_empty() {
        warnings.push("no keyboard shortcuts were recorded with this video".into());
        project.keystrokes.enabled = false;
    }

    match &style.cursor {
        Some(cursor) => apply_cursor(project, cursor, track, warnings)?,
        // A recording without the pointer in its frames gets the styled one.
        None if track.is_some_and(|t| !t.cursor_in_video && !t.samples.is_empty()) => {
            project.cursor.mode = CursorMode::Styled;
        }
        None => {}
    }
    Ok(())
}

/// Words and speech of `source`: voice detection, then the best installed speech model
/// (16 kHz mono through ffmpeg, streamed).
fn transcribe(source: &Path, duration: f64) -> anyhow::Result<snaptern_ml::Transcript> {
    if snaptern_ml::speech_engine().is_none() {
        bail!(
            "captions need a speech model: download it once in the video editor (Overlays › \
             Captions), or put the Parakeet files in {} (see docs/AUTOMATION.md)",
            snaptern_ml::parakeet_install_dir().display()
        );
    }
    let mut reader = voice_reader(source)?;
    let mut failed = None;
    let transcript = snaptern_ml::transcribe_speech(
        |buf| match reader.read(buf) {
            Ok(n) => n,
            Err(e) => {
                failed = Some(e);
                0
            }
        },
        duration,
        |_| true,
    )?;
    if let Some(e) = failed {
        return Err(e.into());
    }
    snaptern_ml::release_models();
    Ok(transcript)
}

/// The voice of `source` for speech recognition: the microphone's own track when the
/// recording kept one, else the sound as recorded.
fn voice_reader(source: &Path) -> anyhow::Result<snaptern_media::AudioReader> {
    let track = snaptern_media::probe(source).map_or(0, |i| i.voice_track());
    Ok(snaptern_media::AudioReader::open_track(
        source,
        track,
        0.0,
        None,
        snaptern_ml::SPEECH_SAMPLE_RATE,
        1,
    )?)
}

/// Where someone speaks in `source` (voice detection, no model needed).
pub(crate) fn detect_speech(source: &Path, duration: f64) -> anyhow::Result<Vec<(f64, f64)>> {
    let mut reader = voice_reader(source)?;
    let mut failed = None;
    let speech = snaptern_ml::detect_speech(
        |buf| match reader.read(buf) {
            Ok(n) => n,
            Err(e) => {
                failed = Some(e);
                0
            }
        },
        duration,
        |_| true,
    );
    match failed {
        Some(e) => Err(e.into()),
        None => Ok(speech),
    }
}

/// Puts the music, voice and loudness settings of `sound` on `project`.
pub fn apply_sound(
    project: &mut VideoProject,
    sound: &SoundSpec,
    has_audio: bool,
    warnings: &mut Vec<String>,
) -> anyhow::Result<()> {
    let s = &mut project.soundtrack;
    if let Some(db) = sound.voice_gain_db {
        if !(-12.0..=12.0).contains(&db) {
            bail!("voice_gain_db {db} is outside −12 to 12");
        }
        s.voice_gain_db = db;
    }
    s.denoise = sound.denoise;
    if let Some(on) = sound.ducking {
        s.ducking = on;
    }
    if let Some(db) = sound.ducking_db {
        if !(3.0..=30.0).contains(&db) {
            bail!("ducking_db {db} is outside 3–30");
        }
        s.ducking_db = db;
    }
    if let Some(lufs) = sound.loudness {
        if !(-30.0..=-5.0).contains(&lufs) {
            bail!("loudness {lufs} LUFS is outside −30 to −5 (YouTube: −14)");
        }
        s.loudness = Some(lufs);
    }
    for (i, m) in sound.music.iter().enumerate() {
        if !m.path.is_file() {
            bail!("music {i}: {} does not exist", m.path.display());
        }
        let seconds = snaptern_media::audio_duration(&m.path).with_context(|| {
            format!(
                "music {i}: {} has no sound that can be read",
                m.path.display()
            )
        })?;
        if seconds <= 0.5 {
            bail!("music {i}: {} is too short", m.path.display());
        }
        let mut clip = MusicClip::new(s.next_id(), m.path.clone(), seconds);
        clip.start = m.start.unwrap_or(0.0).max(0.0);
        clip.offset = m.offset.unwrap_or(0.0).clamp(0.0, seconds);
        clip.length = m.length.filter(|l| *l > 0.0);
        if let Some(db) = m.volume_db {
            clip.gain_db = db.clamp(-40.0, 6.0);
        }
        if let Some(f) = m.fade_in {
            clip.fade_in = f.clamp(0.0, 10.0);
        }
        if let Some(f) = m.fade_out {
            clip.fade_out = f.clamp(0.0, 10.0);
        }
        if let Some(looped) = m.looped {
            clip.looped = looped;
        }
        let mut licence = TrackLicence::load_beside(&m.path).unwrap_or_default();
        if let Some(code) = m.licence.as_deref() {
            licence.kind = parse_licence(code)
                .ok_or_else(|| anyhow!("music {i}: unknown licence {code:?}"))?;
        }
        for (field, value) in [
            (&mut licence.title, &m.title),
            (&mut licence.artist, &m.artist),
            (&mut licence.source_url, &m.source_url),
        ] {
            if let Some(v) = value {
                *field = v.trim().to_string();
            }
        }
        clip.licence = licence;
        s.music.push(clip);
    }
    // Ducking follows the speech: found here when captions didn't already.
    if project.soundtrack.is_active()
        && project.speech.is_none()
        && has_audio
        && (project.soundtrack.ducking || sound.music_captions)
    {
        match detect_speech(&project.source, project.duration) {
            Ok(speech) => project.speech = Some(speech),
            Err(e) => warnings.push(format!("speech detection failed, ducking by level: {e}")),
        }
    }
    if sound.music_captions {
        project.caption_style.music_cues = true;
        project.caption_style.enabled = true;
        snaptern_core::subtitles::refresh_music_cues(project);
    }
    Ok(())
}

fn parse_licence(code: &str) -> Option<LicenceKind> {
    match code.trim().to_ascii_lowercase().as_str() {
        "library" => Some(LicenceKind::Library),
        "youtube" | "youtube-audio-library" => Some(LicenceKind::YouTubeAudioLibrary),
        "own" => Some(LicenceKind::Own),
        "unknown" => Some(LicenceKind::Unknown),
        "cc-by" => Some(LicenceKind::CcBy),
        other => Some(LicenceKind::from_cc_code(other.trim_start_matches("cc-")))
            .filter(|k| *k != LicenceKind::Unknown),
    }
}

fn apply_camera(
    project: &mut VideoProject,
    spec: Option<&crate::spec::CameraSpec>,
    warnings: &mut Vec<String>,
) -> anyhow::Result<()> {
    use snaptern_core::Scene;
    use snaptern_core::video::{CameraBackground, CameraShape, Corner};
    let path = snaptern_core::video::camera_path(&project.source);
    let exists = path.is_file();
    let offset = snaptern_core::video::camera_offset(&project.source);
    let c = &mut project.camera;
    c.offset = offset;
    c.enabled = spec.and_then(|s| s.enabled).unwrap_or(exists);
    if c.enabled && !exists {
        warnings.push(format!("no camera video {}; skipped", path.display()));
        c.enabled = false;
    }
    let Some(spec) = spec else { return Ok(()) };
    if let Some(shape) = &spec.shape {
        c.shape = parse_choice(
            "camera shape",
            shape,
            &[
                ("circle", CameraShape::Circle),
                ("squircle", CameraShape::Squircle),
                ("rounded", CameraShape::Rounded),
                ("square", CameraShape::Square),
            ],
        )?;
    }
    if let Some(size) = spec.size {
        if !(size.is_finite() && size > 0.0) {
            bail!("camera size must be a positive fraction");
        }
        c.size = size.clamp(0.1, 0.5);
    }
    if let Some(aspect) = spec.aspect {
        if !(aspect.is_finite() && aspect > 0.0) {
            bail!("camera aspect must be a positive width / height ratio");
        }
        c.aspect = aspect.clamp(0.5, 2.0);
    }
    if let Some([x, y]) = spec.position {
        if !(x.is_finite() && y.is_finite()) {
            bail!("camera position must be two fractions of the video size");
        }
        c.center = Some([x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)]);
    }
    if let Some(corner) = &spec.corner {
        c.corner = parse_choice(
            "camera corner",
            corner,
            &[
                ("top-left", Corner::TopLeft),
                ("top-right", Corner::TopRight),
                ("bottom-left", Corner::BottomLeft),
                ("bottom-right", Corner::BottomRight),
            ],
        )?;
    }
    if let Some(mirror) = spec.mirror {
        c.mirror = mirror;
    }
    if let Some(background) = &spec.background {
        c.background = parse_choice(
            "camera background",
            background,
            &[
                ("original", CameraBackground::Original),
                ("blur", CameraBackground::Blur),
                ("remove", CameraBackground::Remove),
                ("replace", CameraBackground::Replace),
            ],
        )?;
    }
    if let Some(scene) = &spec.scene {
        let scenes: Vec<(String, Scene)> = Scene::ALL
            .iter()
            .map(|s| (s.label().to_lowercase(), *s))
            .collect();
        let choices: Vec<(&str, Scene)> = scenes.iter().map(|(n, s)| (n.as_str(), *s)).collect();
        c.scene = parse_choice("camera scene", scene, &choices)?;
    }
    if let Some(auto_center) = spec.auto_center {
        c.auto_center = auto_center;
    }
    if c.enabled && c.needs_person() && !snaptern_ml::person_matting_available() {
        warnings.push(
            "camera background and auto-centering need the person model (rvm.onnx); skipped".into(),
        );
    }
    Ok(())
}

fn apply_cursor(
    project: &mut VideoProject,
    spec: &CursorSpec,
    track: Option<&CursorTrack>,
    warnings: &mut Vec<String>,
) -> anyhow::Result<()> {
    let c = &mut project.cursor;
    c.mode = match spec.mode.as_deref() {
        None => CursorMode::Styled,
        Some(m) => parse_choice(
            "cursor mode",
            m,
            &[
                ("styled", CursorMode::Styled),
                ("recorded", CursorMode::Recorded),
                ("hidden", CursorMode::Hidden),
            ],
        )?,
    };
    if let Some(size) = spec.size {
        if !(size.is_finite() && size > 0.0) {
            bail!("cursor size must be a positive number");
        }
        c.size = size.clamp(0.25, 8.0);
    }
    if let Some(s) = &spec.smoothing {
        c.smoothing = parse_choice(
            "cursor smoothing",
            s,
            &[
                ("off", CursorSmoothing::Off),
                ("rapid", CursorSmoothing::Rapid),
                ("medium", CursorSmoothing::Medium),
                ("smooth", CursorSmoothing::Smooth),
            ],
        )?;
    }
    if let Some(e) = &spec.click {
        c.click_effect = parse_choice(
            "click effect",
            e,
            &[
                ("none", ClickEffect::None),
                ("ring", ClickEffect::Ring),
                ("ripple", ClickEffect::Ripple),
            ],
        )?;
    }
    if let Some(color) = &spec.click_color {
        c.click_color = crate::spec::parse_color(color)?;
    }
    c.hide_when_idle = spec.hide_when_idle;
    c.always_arrow = spec.always_arrow;
    match (c.mode, track) {
        (CursorMode::Styled, None) => {
            warnings.push(format!(
                "styled cursor needs the cursor track {}; keeping the recorded cursor",
                cursor_track_path(&project.source).display()
            ));
            c.mode = CursorMode::Recorded;
        }
        (CursorMode::Styled, Some(t)) if t.cursor_in_video => {
            warnings.push(
                "the cursor is baked into this recording (record with cursor \"editable\" to \
                 restyle it); keeping the recorded cursor"
                    .into(),
            );
            c.mode = CursorMode::Recorded;
        }
        (CursorMode::Hidden, Some(t)) if t.cursor_in_video => {
            warnings.push("the cursor is baked into this recording and cannot be hidden".into())
        }
        _ => {}
    }
    if c.click_effect != ClickEffect::None && project.clicks.is_empty() {
        warnings.push("no clicks were recorded with this video; click effects show nothing".into());
    }
    Ok(())
}

/// Per-frame state for composing a styled project: compositor, camera, cursor and markups.
struct StyledFrames {
    compositor: snaptern_render::Compositor,
    camera: CameraTrack,
    cursor: Option<CursorPath>,
    markups: Vec<Annotation>,
    images: HashMap<u64, RgbaImage>,
    motion: snaptern_core::video::MotionStyle,
    dt: f64,
    camera_overlay: snaptern_core::video::CameraOverlay,
    /// Captions, notes and shortcuts (the rest of the project is not used).
    text: VideoProject,
    camera_feed: Option<snaptern_media::CameraFeed>,
    person: snaptern_ml::PersonStage,
    camera_scene: Option<RgbaImage>,
    output: (u32, u32),
}

impl StyledFrames {
    fn new(
        project: &VideoProject,
        track: Option<&CursorTrack>,
        images: HashMap<u64, RgbaImage>,
        fps: f64,
        output: (u32, u32),
    ) -> anyhow::Result<Self> {
        let mut pictures: snaptern_render::Images = BTreeMap::new();
        for (id, path) in &project.images {
            pictures.insert(*id, Arc::new(crate::spec::load_backdrop_image(path)?));
        }
        let spec = snaptern_render::ComposeSpec {
            source: (project.width, project.height),
            crop: project.crop.map(|_| project.crop_rect()),
            backdrop: project.backdrop.clone(),
            output,
            images: pictures,
            cursor: project.cursor,
        };
        let cursor = CursorPath::for_project(project, track);
        let camera_scene = snaptern_render::camera_scene(
            &project.camera,
            &project.backdrop.background,
            &spec.images,
        );
        Ok(Self {
            compositor: snaptern_render::Compositor::new(spec),
            camera: CameraTrack::build(project, track),
            cursor,
            markups: project.markups.clone(),
            images,
            motion: project.motion,
            dt: 1.0 / fps,
            camera_overlay: project.camera,
            text: {
                let mut text = VideoProject::new(
                    project.source.clone(),
                    project.duration,
                    project.width,
                    project.height,
                );
                text.captions = project.captions.clone();
                text.caption_style = project.caption_style;
                text.keys = project.keys.clone();
                text.keystrokes = project.keystrokes;
                text
            },
            camera_feed: project.camera.enabled.then(|| {
                snaptern_media::CameraFeed::new(
                    &snaptern_core::video::camera_path(&project.source),
                    fps,
                    720,
                )
            }),
            person: snaptern_ml::PersonStage::new(),
            camera_scene,
            output,
        })
    }

    fn state(&self, out_t: f64) -> snaptern_render::FrameState {
        let prev = out_t - self.dt;
        let has_prev = prev >= 0.0;
        snaptern_render::FrameState {
            camera: self.camera.at(out_t),
            prev_camera: has_prev.then(|| self.camera.at(prev)),
            cursor: self.cursor.as_ref().and_then(|c| c.at(out_t)),
            prev_cursor: if has_prev {
                self.cursor.as_ref().and_then(|c| c.at(prev))
            } else {
                None
            },
            blur: self.motion,
            fast: false,
        }
    }

    /// Burns the markups visible at `src_t` into the source frame (so they zoom with it).
    fn burn(&self, frame: &mut RgbaImage, src_t: f64) {
        let visible = |m: &&Annotation| m.is_visible_at(Some(src_t));
        if !self.markups.iter().any(|m| visible(&m)) {
            return;
        }
        let drawn: Vec<Annotation> = self
            .markups
            .iter()
            .filter(|m| !matches!(m.shape, Shape::Image { .. }))
            .cloned()
            .collect();
        snaptern_render::apply_markups(frame, &drawn, src_t);
        for m in self.markups.iter().filter(visible) {
            if let Shape::Image { image_id, rect } = &m.shape
                && let Some(img) = self.images.get(image_id)
            {
                image::imageops::overlay(frame, img, rect.x.round() as i64, rect.y.round() as i64);
            }
        }
    }

    fn compose_into(&mut self, src_t: f64, out_t: f64, mut frame: RgbaImage, out: &mut [u8]) {
        self.burn(&mut frame, src_t);
        let state = self.state(out_t);
        self.compositor.frame_into(&frame, &state, out);
        let overlay = self.camera_overlay;
        let camera_t = src_t - overlay.offset;
        if let Some(feed) = self.camera_feed.as_mut()
            && let Some(cam) = feed.frame_at(camera_t)
        {
            let person = self.person.look(cam, camera_t, &overlay);
            let look = snaptern_render::CameraLook {
                matte: person.matte.as_ref(),
                view: person.view,
                scene: self.camera_scene.as_ref(),
            };
            snaptern_render::draw_camera_look(
                out,
                self.output.0,
                self.output.1,
                cam,
                &overlay,
                &look,
            );
        }
        snaptern_render::draw_text_overlays(out, self.output.0, self.output.1, &self.text, src_t);
    }
}

fn output_format(format: Option<&str>, output: Option<&Path>) -> anyhow::Result<VideoFormat> {
    let name = match format {
        Some(f) => f.trim().trim_start_matches('.').to_ascii_lowercase(),
        None => match output.and_then(|p| p.extension()) {
            Some(ext) => ext.to_string_lossy().to_ascii_lowercase(),
            None => return Ok(VideoFormat::Mp4),
        },
    };
    Ok(match name.as_str() {
        "mp4" | "m4v" | "mov" => VideoFormat::Mp4,
        "webm" => VideoFormat::Webm,
        "gif" => VideoFormat::Gif,
        other => bail!("unsupported video format {other:?}: use mp4, webm or gif"),
    })
}

fn output_height(size: Option<&str>) -> anyhow::Result<Option<u32>> {
    let Some(size) = size else { return Ok(None) };
    let s = size.trim().to_ascii_lowercase();
    Ok(match s.trim_end_matches('p') {
        "" | "source" | "original" => None,
        "4k" | "2160" => Some(2160),
        "1080" => Some(1080),
        "720" => Some(720),
        "480" => Some(480),
        _ => bail!("unsupported size {size:?}: use source, 2160, 1080, 720 or 480"),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FrameParams {
    pub input: PathBuf,
    /// Seconds.
    pub time: f64,
    /// Longest side in px (default: source size).
    #[serde(default)]
    pub max_width: Option<u32>,
    #[serde(default)]
    pub output: Option<PathBuf>,
    /// Return the composed frame: the styling saved by the video editor
    /// (`<name>.snaptern-video.json`) plus any styling fields given here. Implied when a
    /// styling field is given.
    #[serde(default)]
    pub styled: bool,
    /// Crop, backdrop, zooms, auto zoom, styled cursor, motion blur and speed.
    #[serde(flatten)]
    pub style: VideoStyleSpec,
}

/// One frame as an image (poster images, thumbnails).
pub fn frame(params: &FrameParams) -> anyhow::Result<crate::image_ops::ImageResult> {
    let info = probe(&params.input)?;
    if !params.time.is_finite() || params.time < 0.0 {
        bail!("time must be 0 or more seconds");
    }
    // `extract_frame` limits the width; turn "longest side" into a width limit.
    let max_width = match params.max_width {
        Some(0) => bail!("max_width must be at least 1"),
        Some(m) if info.height > info.width => {
            ((m as u64 * info.width as u64) / info.height as u64).max(1) as u32
        }
        Some(m) => m,
        None => 0,
    };
    let max_width = if max_width >= info.width {
        0
    } else {
        max_width
    };
    let mut warnings = Vec::new();
    let styled = params.styled || params.style != VideoStyleSpec::default();
    let img = if styled {
        let img = styled_frame(params, &info, &mut warnings)?;
        match params.max_width {
            Some(m) if img.width().max(img.height()) > m => {
                let k = m as f32 / img.width().max(img.height()) as f32;
                let w = ((img.width() as f32 * k).round() as u32).max(1);
                let h = ((img.height() as f32 * k).round() as u32).max(1);
                image::imageops::resize(&img, w, h, image::imageops::FilterType::Lanczos3)
            }
            _ => img,
        }
    } else {
        snaptern_media::extract_frame(&params.input, params.time.min(info.duration), max_width)
            .map_err(|e| anyhow!("could not read a frame at {:.3} s: {e}", params.time))?
    };
    let ext = params
        .output
        .as_deref()
        .and_then(|p| p.extension())
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_else(|| "png".into());
    let path = crate::output_path(params.output.as_deref(), "frame", &ext)?;
    save_image(&img, &path)?;
    Ok(ImageResult {
        path,
        width: img.width(),
        height: img.height(),
        warnings,
    })
}

/// The composed frame at source second `params.time`: the editor's saved project (if any)
/// with `params.style` applied on top.
fn styled_frame(
    params: &FrameParams,
    info: &MediaInfo,
    warnings: &mut Vec<String>,
) -> anyhow::Result<RgbaImage> {
    let sidecar = project_sidecar_path(&params.input);
    let mut project = match std::fs::read(&sidecar) {
        Ok(data) => match serde_json::from_slice::<VideoProject>(&data) {
            Ok(p) if (p.width, p.height) == (info.width, info.height) => p,
            Ok(_) => {
                warnings.push(format!("ignored {}: size differs", sidecar.display()));
                VideoProject::new(params.input.clone(), info.duration, info.width, info.height)
            }
            Err(e) => {
                warnings.push(format!("ignored {}: {e}", sidecar.display()));
                VideoProject::new(params.input.clone(), info.duration, info.width, info.height)
            }
        },
        Err(_) => VideoProject::new(params.input.clone(), info.duration, info.width, info.height),
    };
    project.source = params.input.clone();
    let track = load_cursor_track(&params.input, warnings);
    apply_style(&mut project, &params.style, track.as_ref(), warnings)?;
    let time = params.time.min(info.duration);
    let out_t = motion::source_to_output(&project, time).unwrap_or_else(|| {
        warnings.push(format!(
            "{time:.3} s is trimmed or cut in the saved project; using the unzoomed camera"
        ));
        0.0
    });
    let source = snaptern_media::extract_frame(&params.input, time, 0)
        .map_err(|e| anyhow!("could not read a frame at {time:.3} s: {e}"))?;
    let mut frames = StyledFrames::new(
        &project,
        track.as_ref(),
        HashMap::new(),
        info.fps.max(1.0),
        project.composed_size(None),
    )?;
    let mut source = source;
    frames.burn(&mut source, time);
    let state = frames.state(out_t);
    Ok(frames.compositor.frame(&source, &state).clone())
}

fn save_image(img: &RgbaImage, path: &Path) -> anyhow::Result<()> {
    let format = image::ImageFormat::from_path(path)
        .with_context(|| format!("unknown image type for {}", path.display()))?;
    let result = match format {
        image::ImageFormat::Jpeg | image::ImageFormat::Bmp => {
            image::DynamicImage::ImageRgba8(img.clone())
                .to_rgb8()
                .save_with_format(path, format)
        }
        _ => img.save_with_format(path, format),
    };
    result.with_context(|| format!("could not write {}", path.display()))
}

// ----- timed overlays ----------------------------------------------------------------------
//
// A converter from `AnnotationSpec` to core annotations for video. Defaults follow the video
// editor: stroke widths and sizes scale with the video height.

/// An effect that samples the video pixels, applied by ffmpeg before the export.
#[derive(Debug, Clone, PartialEq)]
enum EffectKind {
    Blur {
        rect: Rect,
        sigma: f32,
    },
    Pixelate {
        rect: Rect,
        block: f32,
    },
    Magnify {
        source: Point,
        center: Point,
        radius: f32,
        zoom: f32,
    },
}

#[derive(Debug, Clone, PartialEq)]
struct Effect {
    kind: EffectKind,
    time: TimeRange,
}

#[derive(Default)]
struct Overlays {
    markups: Vec<Annotation>,
    effects: Vec<Effect>,
    /// Pixels of image annotations by annotation id, already scaled to their rect.
    images: HashMap<u64, RgbaImage>,
    /// Ids of the rings drawn around magnifiers (the compositor path draws its own).
    rings: Vec<u64>,
}

impl Overlays {
    /// Every overlay as a core annotation, effects included, for drawing on the decoded
    /// source frame (the compositor path, which needs no ffmpeg pre-pass).
    fn source_markups(&self) -> Vec<Annotation> {
        let mut out: Vec<Annotation> = self
            .markups
            .iter()
            .filter(|m| !(self.rings.contains(&m.id) && matches!(m.shape, Shape::Ellipse { .. })))
            .cloned()
            .collect();
        let next = out.iter().map(|m| m.id).max().unwrap_or(0) + 1;
        for (i, e) in self.effects.iter().enumerate() {
            let shape = match e.kind {
                EffectKind::Blur { rect, sigma } => Shape::Blur {
                    rect,
                    radius: sigma * 2.0,
                },
                EffectKind::Pixelate { rect, block } => Shape::Pixelate { rect, block },
                EffectKind::Magnify {
                    source,
                    center,
                    radius,
                    zoom,
                } => Shape::Magnifier {
                    source,
                    center,
                    radius,
                    zoom,
                },
            };
            let mut a = Annotation::new(next + i as u64, shape, Style::default());
            a.time = Some(e.time);
            // Effects come first, like the ffmpeg pre-pass of the plain export.
            out.insert(i, a);
        }
        out
    }
}

struct Ctx {
    index: usize,
    /// Source second at which text targets are looked up.
    time: f64,
}

impl Overlays {
    fn build(
        specs: &[OverlaySpec],
        source: &Path,
        info: &MediaInfo,
        warnings: &mut Vec<String>,
    ) -> anyhow::Result<Overlays> {
        let mut out = Overlays::default();
        let mut resolver = Resolver {
            source,
            ocr: HashMap::new(),
            ocr_missing_warned: false,
        };
        let h = info.height as f32;
        let mut steps = 0u32;
        for (i, spec) in specs.iter().enumerate() {
            let id = i as u64 + 1;
            if !(spec.start.is_finite() && spec.end.is_finite()) || spec.start >= spec.end {
                bail!(
                    "overlay {i}: start ({}) must be before end ({})",
                    spec.start,
                    spec.end
                );
            }
            let time = TimeRange {
                start: spec.start.max(0.0),
                end: spec.end,
            };
            let ctx = Ctx {
                index: i,
                time: time.start.min(info.duration),
            };
            let mut push = |shape: Shape, style: Style| {
                let mut a = Annotation::new(id, shape, style);
                a.time = Some(time);
                out.markups.push(a);
            };
            macro_rules! resolve {
                ($e:expr) => {
                    match $e {
                        Some(v) => v,
                        None => {
                            warnings.push(format!(
                                "overlay {i}: text target not found at {:.2} s, skipped",
                                ctx.time
                            ));
                            continue;
                        }
                    }
                };
            }
            match &spec.annotation {
                AnnotationSpec::Arrow {
                    from,
                    to,
                    curve,
                    double_headed,
                    style,
                } => {
                    let (from, to) = resolve!(resolver.segment(from, to, &ctx, warnings));
                    let control = (curve.abs() > 1e-3).then(|| {
                        let mid = Point::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
                        mid.offset(-(to.y - from.y) * curve, (to.x - from.x) * curve)
                    });
                    push(
                        Shape::Arrow {
                            from,
                            to,
                            control,
                            double_headed: *double_headed,
                        },
                        make_style(style, &ctx, Color::RED, (h / 150.0).max(2.0))?,
                    );
                }
                AnnotationSpec::Line { from, to, style } => {
                    let (from, to) = resolve!(resolver.segment(from, to, &ctx, warnings));
                    push(
                        Shape::Line { from, to },
                        make_style(style, &ctx, Color::RED, (h / 150.0).max(2.0))?,
                    );
                }
                AnnotationSpec::Rect {
                    rect,
                    radius,
                    padding,
                    style,
                } => {
                    let rect = resolve!(resolver.rect(rect, &ctx, warnings)).inflate(*padding);
                    push(
                        Shape::Rect {
                            rect,
                            corner_radius: *radius,
                        },
                        make_style(style, &ctx, Color::RED, (h / 180.0).max(2.0))?,
                    );
                }
                AnnotationSpec::Ellipse {
                    rect,
                    padding,
                    style,
                } => {
                    let rect = resolve!(resolver.rect(rect, &ctx, warnings)).inflate(*padding);
                    push(
                        Shape::Ellipse { rect },
                        make_style(style, &ctx, Color::RED, (h / 180.0).max(2.0))?,
                    );
                }
                AnnotationSpec::Highlight { rect, style } => {
                    let r = resolve!(resolver.rect(rect, &ctx, warnings));
                    // A marker stroke through the middle, as thick as the box (round caps).
                    let inset = (r.height / 2.0).min(r.width / 2.0);
                    let y = r.y + r.height / 2.0;
                    let mut st = make_style(style, &ctx, Color::YELLOW, r.height.max(2.0))?;
                    st.shadow = style.shadow.unwrap_or(false);
                    push(
                        Shape::Highlighter {
                            points: vec![
                                Point::new(r.x + inset, y),
                                Point::new(r.right() - inset, y),
                            ],
                        },
                        st,
                    );
                }
                AnnotationSpec::Freehand { points, style } => {
                    if points.is_empty() {
                        bail!("overlay {i}: freehand needs at least one point");
                    }
                    let mut st = make_style(style, &ctx, Color::RED, (h / 180.0).max(2.0))?;
                    st.shadow = style.shadow.unwrap_or(false);
                    push(
                        Shape::Freehand {
                            points: points.iter().map(|p| Point::new(p[0], p[1])).collect(),
                        },
                        st,
                    );
                }
                AnnotationSpec::Text {
                    at,
                    text,
                    size,
                    bold,
                    background,
                    style,
                } => {
                    let origin = resolve!(resolver.point(at, &ctx, warnings));
                    let background = background
                        .as_deref()
                        .map(|c| parse_color(c, &ctx))
                        .transpose()?;
                    let ink = background.map_or(Color::RED, ink_on);
                    let mut st = make_style(style, &ctx, ink, 2.0)?;
                    st.shadow = style.shadow.unwrap_or(background.is_none());
                    push(
                        Shape::Text {
                            origin,
                            text: text.clone(),
                            font_size: size.unwrap_or((h / 22.0).max(14.0)),
                            bold: *bold,
                            align: TextAlign::Left,
                            background,
                        },
                        st,
                    );
                }
                AnnotationSpec::Step {
                    at,
                    number,
                    radius,
                    style,
                } => {
                    let center = resolve!(resolver.point(at, &ctx, warnings));
                    steps += 1;
                    let mut st = make_style(style, &ctx, Color::RED, (h / 220.0).max(2.0))?;
                    st.fill = st.fill.or(Some(st.stroke));
                    push(
                        Shape::Counter {
                            center,
                            number: number.unwrap_or(steps),
                            radius: radius.unwrap_or((h / 34.0).max(10.0)),
                        },
                        st,
                    );
                }
                AnnotationSpec::Blur {
                    rect,
                    radius,
                    padding,
                } => {
                    let rect = resolve!(resolver.rect(rect, &ctx, warnings)).inflate(*padding);
                    let radius = radius.unwrap_or((h / 60.0).max(6.0));
                    out.effects.push(Effect {
                        kind: EffectKind::Blur {
                            rect,
                            sigma: (radius * 0.5).max(0.5),
                        },
                        time,
                    });
                }
                AnnotationSpec::Pixelate {
                    rect,
                    block,
                    padding,
                } => {
                    let rect = resolve!(resolver.rect(rect, &ctx, warnings)).inflate(*padding);
                    out.effects.push(Effect {
                        kind: EffectKind::Pixelate {
                            rect,
                            block: block.unwrap_or((h / 90.0).max(12.0)).max(2.0),
                        },
                        time,
                    });
                }
                AnnotationSpec::Redact {
                    rect,
                    padding,
                    style,
                } => {
                    let rect = resolve!(resolver.rect(rect, &ctx, warnings)).inflate(*padding);
                    let mut st = make_style(style, &ctx, Color::BLACK, 1.0)?;
                    st.fill = st.fill.or(Some(st.stroke));
                    st.shadow = style.shadow.unwrap_or(false);
                    push(Shape::Redact { rect }, st);
                }
                AnnotationSpec::Spotlight { rect, dim, padding } => {
                    let rect = resolve!(resolver.rect(rect, &ctx, warnings)).inflate(*padding);
                    push(
                        Shape::Spotlight {
                            rect,
                            dim: dim.unwrap_or(0.55).clamp(0.0, 1.0),
                        },
                        Style {
                            shadow: false,
                            ..Style::default()
                        },
                    );
                }
                AnnotationSpec::Magnify {
                    source,
                    at,
                    radius,
                    zoom,
                } => {
                    let src = resolve!(resolver.point(source, &ctx, warnings));
                    let center = resolve!(resolver.point(at, &ctx, warnings));
                    let radius = radius.unwrap_or((h / 12.0).max(40.0)).max(4.0);
                    out.effects.push(Effect {
                        kind: EffectKind::Magnify {
                            source: src,
                            center,
                            radius,
                            zoom: zoom.unwrap_or(2.0).max(1.0),
                        },
                        time,
                    });
                    // The loupe's ring; the enlarged pixels come from the ffmpeg pass.
                    out.rings.push(id);
                    push(
                        Shape::Ellipse {
                            rect: Rect::new(
                                center.x - radius,
                                center.y - radius,
                                radius * 2.0,
                                radius * 2.0,
                            ),
                        },
                        Style {
                            stroke: Color::WHITE,
                            width: (h / 270.0).max(2.0),
                            ..Style::default()
                        },
                    );
                }
                AnnotationSpec::Image { path, rect } => {
                    let [x, y, w, ih] = *rect;
                    if w < 1.0 || ih < 1.0 {
                        bail!("overlay {i}: image rect needs a positive size");
                    }
                    let img = snaptern_media::image_codec::open_image(path.as_ref())
                        .with_context(|| format!("overlay {i}: could not open image {path}"))?;
                    let img = image::imageops::resize(
                        &img,
                        w.round() as u32,
                        ih.round() as u32,
                        image::imageops::FilterType::Lanczos3,
                    );
                    out.images.insert(id, img);
                    push(
                        Shape::Image {
                            image_id: id,
                            rect: Rect::new(x, y, w, ih),
                        },
                        Style {
                            shadow: false,
                            ..Style::default()
                        },
                    );
                }
            }
        }
        Ok(out)
    }
}

fn parse_color(s: &str, ctx: &Ctx) -> anyhow::Result<Color> {
    Color::from_hex(s).with_context(|| {
        format!(
            "overlay {}: invalid color {s:?} (use #RRGGBB or #RRGGBBAA)",
            ctx.index
        )
    })
}

fn make_style(
    spec: &StyleSpec,
    ctx: &Ctx,
    default_color: Color,
    default_width: f32,
) -> anyhow::Result<Style> {
    let line_style = match spec.line.as_deref().map(str::to_ascii_lowercase).as_deref() {
        None | Some("solid") => LineStyle::Solid,
        Some("dashed") => LineStyle::Dashed,
        Some("dotted") => LineStyle::Dotted,
        Some(other) => bail!(
            "overlay {}: unknown line style {other:?} (solid, dashed or dotted)",
            ctx.index
        ),
    };
    Ok(Style {
        stroke: match &spec.color {
            Some(c) => parse_color(c, ctx)?,
            None => default_color,
        },
        fill: spec
            .fill
            .as_deref()
            .map(|c| parse_color(c, ctx))
            .transpose()?,
        width: spec.width.unwrap_or(default_width).max(0.5),
        opacity: spec.opacity.unwrap_or(1.0).clamp(0.0, 1.0),
        line_style,
        hand_drawn: spec.sketch,
        shadow: spec.shadow.unwrap_or(true),
    })
}

/// Black or white, whichever reads better on `background` (as in the video editor).
fn ink_on(background: Color) -> Color {
    if background.relative_luminance() > 0.45 {
        Color::BLACK
    } else {
        Color::WHITE
    }
}

/// Space between an arrow tip and the box of a text target.
const ARROW_GAP: f32 = 6.0;

/// Resolves points and rectangles, looking text targets up by OCR on the source frame at the
/// overlay's start time.
struct Resolver<'a> {
    source: &'a Path,
    /// OCR lines by frame time in milliseconds; `None` when OCR failed for that frame.
    ocr: HashMap<i64, Option<Vec<snaptern_ml::TextLine>>>,
    ocr_missing_warned: bool,
}

impl Resolver<'_> {
    fn target(&mut self, target: &Target, ctx: &Ctx, warnings: &mut Vec<String>) -> Option<Rect> {
        if !snaptern_ml::ocr_available() {
            if !self.ocr_missing_warned {
                self.ocr_missing_warned = true;
                warnings.push(
                    "OCR models are not installed: overlays with text targets were skipped".into(),
                );
            }
            return None;
        }
        let key = (ctx.time * 1000.0).round() as i64;
        let source = self.source;
        let lines = self.ocr.entry(key).or_insert_with(|| {
            let frame = snaptern_media::extract_frame(source, ctx.time, 0)
                .map_err(|e| {
                    warnings.push(format!("could not read frame at {:.2} s: {e}", ctx.time))
                })
                .ok()?;
            snaptern_ml::recognize_text(&frame)
                .map_err(|e| warnings.push(format!("OCR failed at {:.2} s: {e}", ctx.time)))
                .ok()
        });
        find_text(lines.as_deref()?, target)
    }

    fn rect(&mut self, spec: &RectSpec, ctx: &Ctx, warnings: &mut Vec<String>) -> Option<Rect> {
        match spec {
            RectSpec::Xywh([x, y, w, h]) => Some(Rect::new(*x, *y, *w, *h)),
            RectSpec::Target(t) => self.target(t, ctx, warnings),
        }
    }

    fn point(&mut self, spec: &PointSpec, ctx: &Ctx, warnings: &mut Vec<String>) -> Option<Point> {
        match spec {
            PointSpec::Xy([x, y]) => Some(Point::new(*x, *y)),
            PointSpec::Target(t) => self.target(t, ctx, warnings).map(|r| r.center()),
        }
    }

    /// Endpoints of an arrow or line; an end on a text target stops at the edge of its box.
    fn segment(
        &mut self,
        from: &PointSpec,
        to: &PointSpec,
        ctx: &Ctx,
        warnings: &mut Vec<String>,
    ) -> Option<(Point, Point)> {
        let mut end = |spec: &PointSpec| -> Option<(Point, Option<Rect>)> {
            Some(match spec {
                PointSpec::Xy([x, y]) => (Point::new(*x, *y), None),
                PointSpec::Target(t) => {
                    let r = self.target(t, ctx, warnings)?;
                    (r.center(), Some(r))
                }
            })
        };
        let (a, ra) = end(from)?;
        let (b, rb) = end(to)?;
        let a2 = ra.map_or(a, |r| edge_toward(r.inflate(ARROW_GAP), b));
        let b2 = rb.map_or(b, |r| edge_toward(r.inflate(ARROW_GAP), a));
        Some((a2, b2))
    }
}

/// Where the line from the center of `rect` toward `p` leaves `rect`.
fn edge_toward(rect: Rect, p: Point) -> Point {
    let c = rect.center();
    if rect.contains(p) {
        return c;
    }
    let (dx, dy) = (p.x - c.x, p.y - c.y);
    let scale = |half: f32, d: f32| {
        if d.abs() > f32::EPSILON {
            half / d.abs()
        } else {
            f32::INFINITY
        }
    };
    let s = scale(rect.width / 2.0, dx)
        .min(scale(rect.height / 2.0, dy))
        .min(1.0);
    Point::new(c.x + dx * s, c.y + dy * s)
}

/// The `target.index`-th OCR match of `target.text` (case-insensitive substring), narrowed to
/// the matching characters when the line is longer.
fn find_text(lines: &[snaptern_ml::TextLine], target: &Target) -> Option<Rect> {
    let needle: Vec<char> = target.text.trim().to_lowercase().chars().collect();
    if needle.is_empty() {
        return None;
    }
    let mut found = 0;
    for line in lines {
        let hay: Vec<char> = line.text.to_lowercase().chars().collect();
        if hay.len() < needle.len() {
            continue;
        }
        for start in 0..=hay.len() - needle.len() {
            if hay[start..start + needle.len()] != needle[..] {
                continue;
            }
            if found == target.index {
                let n = hay.len() as f32;
                let b = line.bbox;
                return Some(Rect::new(
                    b.x + b.width * start as f32 / n,
                    b.y,
                    b.width * needle.len() as f32 / n,
                    b.height,
                ));
            }
            found += 1;
        }
    }
    None
}

// ----- rendering ---------------------------------------------------------------------------

/// Markups visible at `t` on a transparent canvas: vector annotations through
/// `snaptern_render::render_overlay`, spotlights and images drawn here (in order).
fn render_markups(
    markups: &[Annotation],
    images: &HashMap<u64, RgbaImage>,
    width: u32,
    height: u32,
    t: f64,
) -> RgbaImage {
    let mut out = RgbaImage::new(width, height);
    let mut batch: Vec<Annotation> = Vec::new();
    let flush = |out: &mut RgbaImage, batch: &mut Vec<Annotation>| {
        if !batch.is_empty() {
            let layer = snaptern_render::render_overlay(batch, width, height, Some(t));
            image::imageops::overlay(out, &layer, 0, 0);
            batch.clear();
        }
    };
    for m in markups.iter().filter(|m| m.is_visible_at(Some(t))) {
        match &m.shape {
            Shape::Spotlight { rect, dim } => {
                flush(&mut out, &mut batch);
                spotlight(&mut out, *rect, dim * m.style.opacity);
            }
            Shape::Image { image_id, rect } => {
                flush(&mut out, &mut batch);
                if let Some(img) = images.get(image_id) {
                    image::imageops::overlay(
                        &mut out,
                        img,
                        rect.x.round() as i64,
                        rect.y.round() as i64,
                    );
                }
            }
            _ => batch.push(m.clone()),
        }
    }
    flush(&mut out, &mut batch);
    out
}

/// Dims everything outside `rect`.
fn spotlight(out: &mut RgbaImage, rect: Rect, dim: f32) {
    let shade = Rgba([0, 0, 0, (dim.clamp(0.0, 1.0) * 255.0).round() as u8]);
    for (x, y, p) in out.enumerate_pixels_mut() {
        if !rect.contains(Point::new(x as f32 + 0.5, y as f32 + 0.5)) {
            p.blend(&shade);
        }
    }
}

// ----- pixel effects (ffmpeg pre-pass) -----------------------------------------------------

/// A temporary directory, removed on drop.
struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new() -> anyhow::Result<ScratchDir> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("snaptern-tools-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(ScratchDir(dir))
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Pixel box of `rect` inside a `w × h` frame with even offsets and sizes (chroma-subsampled
/// crops need them).
fn even_box(rect: Rect, w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
    let x0 = (rect.x.max(0.0).floor() as u32 / 2 * 2).min(w);
    let y0 = (rect.y.max(0.0).floor() as u32 / 2 * 2).min(h);
    let x1 = ((rect.right().max(0.0).ceil() as u32).div_ceil(2) * 2).min(w & !1);
    let y1 = ((rect.bottom().max(0.0).ceil() as u32).div_ceil(2) * 2).min(h & !1);
    (x1 >= x0 + 2 && y1 >= y0 + 2).then(|| (x0, y0, x1 - x0, y1 - y0))
}

/// Filter graph applying `effects` (times shifted by `-offset`) from `[0:v:0]` to `[vout]`.
fn effects_graph(info: &MediaInfo, effects: &[&Effect], offset: f64) -> String {
    let (fw, fh) = (info.width, info.height);
    let mut g = String::new();
    let mut cur = String::from("0:v:0");
    for (i, e) in effects.iter().enumerate() {
        let enable = format!(
            "between(t,{:.6},{:.6})",
            e.time.start - offset,
            e.time.end - offset
        );
        let next = format!("fx{i}");
        let effect = match e.kind {
            EffectKind::Blur { rect, sigma } => {
                let Some((x, y, w, h)) = even_box(rect, fw, fh) else {
                    continue;
                };
                (
                    format!("crop={w}:{h}:{x}:{y},gblur=sigma={sigma:.2}"),
                    x as i64,
                    y as i64,
                )
            }
            EffectKind::Pixelate { rect, block } => {
                let Some((x, y, w, h)) = even_box(rect, fw, fh) else {
                    continue;
                };
                let bw = ((w as f32 / block).round() as u32).max(1);
                let bh = ((h as f32 / block).round() as u32).max(1);
                (
                    format!(
                        "crop={w}:{h}:{x}:{y},scale={bw}:{bh}:flags=area,\
                         scale={w}:{h}:flags=neighbor"
                    ),
                    x as i64,
                    y as i64,
                )
            }
            EffectKind::Magnify {
                source,
                center,
                radius,
                zoom,
            } => {
                let d = ((radius * 2.0).round() as u32 / 2 * 2).max(4);
                let r = d / 2;
                let side = ((d as f32 / zoom).round() as u32 / 2 * 2).clamp(2, fw.min(fh) & !1);
                let corner = |c: f32, frame: u32| {
                    ((c - side as f32 / 2.0).round().max(0.0) as u32).min(frame - side) / 2 * 2
                };
                let (sx, sy) = (corner(source.x, fw), corner(source.y, fh));
                (
                    format!(
                        "crop={side}:{side}:{sx}:{sy},scale={d}:{d}:flags=lanczos,\
                         format=yuva444p,geq=lum='lum(X,Y)':cb='cb(X,Y)':cr='cr(X,Y)':\
                         a='255*clip({r}+0.5-hypot(X+0.5-{r},Y+0.5-{r}),0,1)'"
                    ),
                    (center.x - r as f32).round() as i64,
                    (center.y - r as f32).round() as i64,
                )
            }
        };
        let (chain, x, y) = effect;
        g.push_str(&format!(
            "[{cur}]split[m{i}][s{i}];[s{i}]{chain}[e{i}];\
             [m{i}][e{i}]overlay={x}:{y}:enable='{enable}'[{next}];"
        ));
        cur = next;
    }
    let pix_fmt = match info.pix_fmt.as_str() {
        f @ ("yuv420p" | "yuv422p" | "yuv444p") => f,
        _ => "yuv420p",
    };
    g.push_str(&format!("[{cur}]format={pix_fmt}[vout]"));
    g
}

/// Renders `effects` into a lossless copy of `source` covering `offset .. offset + length`.
fn apply_effects(
    source: &Path,
    info: &MediaInfo,
    (offset, length): (f64, f64),
    effects: &[&Effect],
    dir: &Path,
) -> anyhow::Result<PathBuf> {
    let out = dir.join("effects.mkv");
    let mut args: Vec<String> = Vec::new();
    if offset > 0.0 {
        args.extend(["-ss".into(), format!("{offset:.6}")]);
    }
    args.extend([
        "-t".into(),
        format!("{length:.6}"),
        "-i".into(),
        source.to_string_lossy().into_owned(),
        "-filter_complex".into(),
        effects_graph(info, effects, offset),
        "-map".into(),
        "[vout]".into(),
        "-map".into(),
        "0:a?".into(),
        "-c:a".into(),
        "copy".into(),
    ]);
    if snaptern_media::encoders::has_encoder("libx264") {
        args.extend(["-c:v", "libx264", "-preset", "ultrafast", "-qp", "0"].map(String::from));
    } else {
        args.extend(["-c:v", "ffv1"].map(String::from));
    }
    args.extend(["-y".into(), out.to_string_lossy().into_owned()]);
    FfmpegProcess::spawn(&args, false)
        .and_then(FfmpegProcess::wait)
        .map_err(|e| anyhow!("blur/pixelate/magnify pass failed: {e}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_sizes() {
        assert_eq!(output_format(None, None).unwrap(), VideoFormat::Mp4);
        assert_eq!(
            output_format(None, Some(Path::new("a/b.GIF"))).unwrap(),
            VideoFormat::Gif
        );
        assert_eq!(
            output_format(Some("webm"), Some(Path::new("x.mp4"))).unwrap(),
            VideoFormat::Webm
        );
        assert!(output_format(Some("avi"), None).is_err());
        assert_eq!(output_height(Some("720p")).unwrap(), Some(720));
        assert_eq!(output_height(Some("source")).unwrap(), None);
        assert!(output_height(Some("123")).is_err());
    }

    #[test]
    fn even_boxes_stay_inside() {
        assert_eq!(
            even_box(Rect::new(3.0, 5.0, 10.0, 7.0), 640, 360),
            Some((2, 4, 12, 8))
        );
        assert_eq!(
            even_box(Rect::new(630.0, 350.0, 50.0, 50.0), 640, 360),
            Some((630, 350, 10, 10))
        );
        assert_eq!(even_box(Rect::new(700.0, 0.0, 5.0, 5.0), 640, 360), None);
    }

    #[test]
    fn arrow_stops_at_box_edge() {
        let r = Rect::new(100.0, 100.0, 100.0, 50.0);
        let p = edge_toward(r, Point::new(0.0, 125.0));
        assert_eq!((p.x, p.y), (100.0, 125.0));
    }

    #[test]
    fn text_match_narrows_to_words() {
        let lines = vec![snaptern_ml::TextLine {
            text: "Start free trial".into(),
            bbox: Rect::new(0.0, 10.0, 160.0, 20.0),
            confidence: 1.0,
        }];
        let target = Target {
            text: "FREE".into(),
            index: 0,
        };
        let r = find_text(&lines, &target).unwrap();
        assert_eq!((r.x, r.width), (60.0, 40.0));
        let second = Target {
            text: "free".into(),
            index: 1,
        };
        assert!(find_text(&lines, &second).is_none());
    }
}
