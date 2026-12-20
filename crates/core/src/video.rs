//! Video editing model: trim points, cuts and timed markups over a source recording.

use crate::annotation::Annotation;
use crate::color::Color;
use crate::cursor::Click;
use crate::document::{Backdrop, ImageId};
use crate::geom::Rect;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum VideoFormat {
    #[default]
    Mp4,
    Webm,
    Gif,
}

impl VideoFormat {
    pub fn extension(self) -> &'static str {
        match self {
            VideoFormat::Mp4 => "mp4",
            VideoFormat::Webm => "webm",
            VideoFormat::Gif => "gif",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportOptions {
    pub format: VideoFormat,
    /// Output height in pixels (720, 1080, 2160); `None` keeps the source size.
    pub height: Option<u32>,
    pub fps: Option<u32>,
    /// GIF quality preset: true = high (more colors, dithering).
    pub gif_high_quality: bool,
    pub mute: bool,
    /// Writes the captions as `.srt` and `.vtt` files next to the video (the files YouTube
    /// takes as closed captions) and adds them as a subtitle track (MP4 and WebM).
    #[serde(default)]
    pub subtitles: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: VideoFormat::Mp4,
            height: None,
            fps: None,
            gif_high_quality: true,
            mute: false,
            subtitles: false,
        }
    }
}

/// A screen recording being edited. All times are in seconds of the source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoProject {
    pub source: PathBuf,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub trim_start: f64,
    pub trim_end: f64,
    /// Ranges removed from the middle of the clip.
    pub cuts: Vec<(f64, f64)>,
    /// Markups drawn over the video; each has a `time` range.
    pub markups: Vec<Annotation>,
    /// Visible part of the source in source pixels; `None` = whole frame.
    #[serde(default)]
    pub crop: Option<Rect>,
    /// Frame around the (cropped) video; lengths in source pixels, disabled by default.
    #[serde(default)]
    pub backdrop: Backdrop,
    /// Background pictures referenced by `Background::Image`, loaded lazily.
    #[serde(default)]
    pub images: BTreeMap<ImageId, PathBuf>,
    /// Zoom segments, sorted by `start`, never overlapping.
    #[serde(default)]
    pub zooms: Vec<ZoomSegment>,
    #[serde(default)]
    pub cursor: CursorStyle,
    #[serde(default)]
    pub motion: MotionStyle,
    /// Playback-rate changes, sorted by `start`, never overlapping.
    #[serde(default)]
    pub speeds: Vec<SpeedSegment>,
    /// Webcam picture-in-picture from `<stem>.camera.mp4` (see [`camera_path`]).
    #[serde(default)]
    pub camera: CameraOverlay,
    /// Keyboard shortcuts shown on screen, from `<stem>.keys.json`.
    #[serde(default)]
    pub keystrokes: KeystrokeStyle,
    /// Captions (source seconds), generated from the speech in the video.
    #[serde(default)]
    pub captions: Vec<Caption>,
    #[serde(default)]
    pub caption_style: CaptionStyle,
    /// Recognised words (source seconds) the speech captions were laid out from, so they can
    /// be laid out again with other rules without transcribing again.
    #[serde(default)]
    pub transcript: Vec<crate::subtitles::Word>,
    /// Where someone speaks (source seconds, sorted), from voice detection; `None` until it
    /// ran. Drives music ducking, silent-gap notes and music cues.
    #[serde(default)]
    pub speech: Option<Vec<(f64, f64)>>,
    /// Language of the speech (ISO 639-1), when known.
    #[serde(default)]
    pub language: Option<String>,
    /// Background music, voice level, ducking and loudness of the exported sound.
    #[serde(default)]
    pub soundtrack: crate::soundtrack::Soundtrack,
    /// The shortcuts recorded with the video (reloaded with it, not saved in the project).
    #[serde(skip)]
    pub keys: Vec<crate::keys::KeyStroke>,
    /// Mouse clicks recorded with the video, from its cursor track (reloaded with the video,
    /// not saved in the project). Drawn when `cursor.click_effect` is not `None`.
    #[serde(skip)]
    pub clicks: Vec<Click>,
}

/// A zoomed stretch of the source timeline (source seconds).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ZoomSegment {
    /// Unique within the project; stable across edits (for selection and undo).
    pub id: u64,
    pub start: f64,
    pub end: f64,
    /// Magnification, 1.2..=5.0.
    pub scale: f32,
    pub target: ZoomTarget,
    /// Jump to the zoom instead of animating with the spring.
    #[serde(default)]
    pub instant: bool,
    /// Kept in the project but ignored by the camera.
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ZoomTarget {
    /// Follow the cursor (click clusters, then the smoothed position).
    #[default]
    Cursor,
    /// Fixed focus; `x`, `y` in 0..1 of the cropped source.
    Point { x: f32, y: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorMode {
    /// Whatever is baked into the frames; nothing drawn on top.
    #[default]
    Recorded,
    /// Drawn by the compositor from the cursor track (needs `cursor_in_video == false`).
    Styled,
    /// No cursor drawn (the frames must not contain one either).
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorSmoothing {
    Off,
    Rapid,
    #[default]
    Medium,
    Smooth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickEffect {
    #[default]
    None,
    Ring,
    Ripple,
}

/// How the styled cursor looks and moves (used when `mode == Styled`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CursorStyle {
    pub mode: CursorMode,
    /// Multiplier of the natural cursor size (1.0 = 24 source px tall at 1x).
    pub size: f32,
    pub smoothing: CursorSmoothing,
    pub hide_when_idle: bool,
    /// Seconds without movement before the cursor fades out.
    pub idle_delay: f32,
    pub click_effect: ClickEffect,
    pub click_color: Color,
    /// Shrink to 0.85 for 150 ms on press.
    pub press_scale: bool,
    /// Lean the cursor in the direction of travel.
    pub tilt: bool,
    /// Draw every shape as the arrow.
    pub always_arrow: bool,
    /// Glide back to the first position over the final 0.7 s.
    pub loop_to_start: bool,
}

impl Default for CursorStyle {
    fn default() -> Self {
        Self {
            mode: CursorMode::Recorded,
            size: 1.0,
            smoothing: CursorSmoothing::Medium,
            hide_when_idle: false,
            idle_delay: 2.0,
            click_effect: ClickEffect::None,
            click_color: Color::rgba(255, 255, 255, 200),
            press_scale: true,
            tilt: false,
            always_arrow: false,
            loop_to_start: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoomMotion {
    /// Spring 0.55 s, damping 1.0.
    #[default]
    Focused,
    /// Spring 0.9 s, damping 0.9.
    Smooth,
}

/// What a zoom magnifies when the video has a backdrop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoomScope {
    /// Only the video inside the card; the background, padding and card stay put.
    #[default]
    Video,
    /// The whole card over the background, so the padding melts away as the zoom grows.
    Frame,
}

/// Camera animation and motion blur (blur amounts 0..1; `blur` scales the per-channel ones).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MotionStyle {
    pub zoom: ZoomMotion,
    pub scope: ZoomScope,
    pub blur: f32,
    pub blur_cursor: f32,
    pub blur_zoom: f32,
    pub blur_pan: f32,
}

impl Default for MotionStyle {
    fn default() -> Self {
        Self {
            zoom: ZoomMotion::Focused,
            scope: ZoomScope::Video,
            blur: 0.5,
            blur_cursor: 1.0,
            blur_zoom: 1.0,
            blur_pan: 1.0,
        }
    }
}

/// Plays `start..end` (source seconds) at `rate` (0.25..=16, 1 = normal).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpeedSegment {
    pub start: f64,
    pub end: f64,
    pub rate: f32,
}

/// Shape of the webcam bubble.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CameraShape {
    /// Round ends: a circle when the bubble is square, a pill when it is not.
    #[default]
    Circle,
    /// A superellipse: flat sides that bend into soft corners.
    Squircle,
    Rounded,
    Square,
}

/// Corner of the output the webcam bubble sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

/// What the webcam bubble shows behind the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CameraBackground {
    /// The room as the camera saw it.
    #[default]
    Original,
    /// The room blurred, so the person stands out.
    Blur,
    /// No room: the person is cut out and stands over the screen (no bubble).
    Remove,
    /// The room swapped for [`CameraOverlay::scene`], inside the bubble.
    Replace,
}

/// Webcam recorded next to the screen, drawn as a bubble over the composed frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraOverlay {
    pub enabled: bool,
    pub shape: CameraShape,
    /// Bubble size as a fraction of the output's shorter side (0.1..=0.5).
    /// The bubble covers the area of a square this size; [`Self::aspect`] reshapes it.
    pub size: f32,
    /// Width over height of the bubble (0.5..=2).
    pub aspect: f32,
    pub corner: Corner,
    /// Gap to the output edges as a fraction of the shorter side.
    pub margin: f32,
    /// Centre of the bubble as fractions of the output width and height, once the user
    /// moved it freely. `None` places it in [`Self::corner`].
    pub center: Option<[f32; 2]>,
    /// Show the camera like a mirror (what people expect of their own face).
    pub mirror: bool,
    /// Seconds the camera starts after the screen recording (usually ~0).
    pub offset: f64,
    pub background: CameraBackground,
    /// What replaces the room with [`CameraBackground::Replace`].
    pub scene: crate::Scene,
    /// Follow the person: keep them centred and framed in the bubble even when they sit
    /// off to one side of the camera.
    pub auto_center: bool,
}

impl CameraOverlay {
    /// Whether drawing the bubble needs the person found in each camera frame.
    pub fn needs_person(&self) -> bool {
        self.enabled && (self.auto_center || self.background != CameraBackground::Original)
    }
}

impl Default for CameraOverlay {
    fn default() -> Self {
        Self {
            enabled: false,
            shape: CameraShape::Circle,
            size: 0.24,
            aspect: 1.0,
            corner: Corner::BottomRight,
            margin: 0.04,
            center: None,
            mirror: true,
            offset: 0.0,
            background: CameraBackground::Original,
            scene: crate::Scene::Backdrop,
            auto_center: false,
        }
    }
}

/// What a caption is: spoken words, a note explaining a step, or a sound description.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaptionKind {
    /// Words someone says (bottom of the picture).
    #[default]
    Speech,
    /// A note for a step nobody narrates, e.g. "Click “Save”" (top of the picture).
    Note,
    /// A sound description such as "[music playing]" (bottom, like speech).
    Sound,
}

/// Subtitles shown from `start` to `end` (source seconds); `text` may hold a line break.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Caption {
    pub start: f64,
    pub end: f64,
    pub text: String,
    #[serde(default)]
    pub kind: CaptionKind,
}

impl Caption {
    pub fn speech(start: f64, end: f64, text: impl Into<String>) -> Self {
        Self::new(start, end, text, CaptionKind::Speech)
    }

    pub fn note(start: f64, end: f64, text: impl Into<String>) -> Self {
        Self::new(start, end, text, CaptionKind::Note)
    }

    pub fn sound(start: f64, end: f64, text: impl Into<String>) -> Self {
        Self::new(start, end, text, CaptionKind::Sound)
    }

    pub fn new(start: f64, end: f64, text: impl Into<String>, kind: CaptionKind) -> Self {
        Self {
            start,
            end,
            text: text.into(),
            kind,
        }
    }
}

/// Where step notes are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NotePlacement {
    /// A banner at the top of the picture, like a step title.
    #[default]
    Top,
    /// Like spoken subtitles, at the bottom (above them when both show).
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptionStyle {
    pub enabled: bool,
    /// Size multiplier of the text (0.5..=2).
    pub size: f32,
    /// Line-length, reading-speed and timing rules for laying out speech.
    pub preset: crate::subtitles::SubtitlePreset,
    pub notes: NotePlacement,
    /// Adds "[music playing]" (in the speech language) where music plays without speech.
    pub music_cues: bool,
}

impl Default for CaptionStyle {
    fn default() -> Self {
        Self {
            enabled: true,
            size: 1.0,
            preset: crate::subtitles::SubtitlePreset::Standard,
            notes: NotePlacement::Top,
            music_cues: false,
        }
    }
}

/// Splits a spoken sentence into lines of at most `max_chars`, timed in proportion to their
/// length, so captions stay short enough to read.
pub fn split_caption(start: f64, end: f64, text: &str, max_chars: usize) -> Vec<Caption> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= max_chars => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    let total: usize = lines
        .iter()
        .map(|l| l.chars().count())
        .sum::<usize>()
        .max(1);
    let mut t = start;
    lines
        .into_iter()
        .map(|text| {
            let share = text.chars().count() as f64 / total as f64;
            let next = t + (end - start) * share;
            let c = Caption::speech(t, next, text);
            t = next;
            c
        })
        .collect()
}

/// The captions on screen at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VisibleCaptions<'a> {
    /// Speech or a sound description, at the bottom (or a note placed at the bottom).
    pub bottom: Option<&'a Caption>,
    /// A step note at the top (or above the bottom caption when both are placed there).
    pub top: Option<&'a Caption>,
}

impl VideoProject {
    /// The first caption shown at source time `t`, when captions are on.
    pub fn caption_at(&self, t: f64) -> Option<&Caption> {
        let v = self.captions_at(t);
        v.bottom.or(v.top)
    }

    /// The captions shown at source time `t`, when captions are on: speech and sound at the
    /// bottom, notes where `caption_style.notes` puts them.
    pub fn captions_at(&self, t: f64) -> VisibleCaptions<'_> {
        let mut v = VisibleCaptions::default();
        if !self.caption_style.enabled {
            return v;
        }
        let shown = |c: &&Caption| c.start <= t && t < c.end && !c.text.trim().is_empty();
        let note = self
            .captions
            .iter()
            .filter(shown)
            .find(|c| c.kind == CaptionKind::Note);
        v.bottom = self
            .captions
            .iter()
            .filter(shown)
            .find(|c| c.kind != CaptionKind::Note);
        match self.caption_style.notes {
            NotePlacement::Bottom if v.bottom.is_none() => v.bottom = note,
            _ => v.top = note,
        }
        v
    }
}

/// On-screen display of the keyboard shortcuts pressed while recording.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeystrokeStyle {
    pub enabled: bool,
    /// Size multiplier of the key labels (0.5..=2).
    pub size: f32,
    /// Seconds each shortcut stays on screen.
    pub duration: f64,
}

impl Default for KeystrokeStyle {
    fn default() -> Self {
        Self {
            enabled: false,
            size: 1.0,
            duration: 1.2,
        }
    }
}

impl KeystrokeStyle {
    /// The shortcut to show at source time `t`, with its age in seconds.
    pub fn visible_at<'a>(
        &self,
        keys: &'a [crate::keys::KeyStroke],
        t: f64,
    ) -> Option<(&'a crate::keys::KeyStroke, f64)> {
        if !self.enabled {
            return None;
        }
        keys.iter()
            .rev()
            .find(|k| k.t <= t && t < k.t + self.duration)
            .map(|k| (k, t - k.t))
    }
}

/// Longest time a webcam video may start before its screen recording (seconds).
const MAX_CAMERA_LEAD: f64 = 3600.0;

/// `<stem>.camera.mp4` next to the source: the webcam recorded with it.
pub fn camera_path(source: &Path) -> PathBuf {
    source.with_extension("camera.mp4")
}

/// Seconds of the screen recording that had passed when its webcam video started, saved by
/// the recorder in `<stem>.camera.json` (0 when unknown). Negative when the camera was
/// opened before the screen started (its video then begins earlier).
pub fn camera_offset(source: &Path) -> f64 {
    #[derive(Deserialize)]
    struct Timing {
        offset: f64,
    }
    std::fs::read(source.with_extension("camera.json"))
        .ok()
        .and_then(|d| serde_json::from_slice::<Timing>(&d).ok())
        .map_or(0.0, |t| t.offset.clamp(-MAX_CAMERA_LEAD, 10.0))
}

/// Writes the timing read by [`camera_offset`].
pub fn save_camera_offset(source: &Path, offset: f64) -> std::io::Result<()> {
    std::fs::write(
        source.with_extension("camera.json"),
        format!("{{\"offset\":{offset:.4}}}"),
    )
}

/// Names of the sound tracks of a recording with the microphone and the computer's sound:
/// the first track is their mix (what players play), the others hold each source alone.
pub const MIX_TRACK: &str = "Mix";
pub const MIC_TRACK: &str = "Microphone";
pub const SYSTEM_TRACK: &str = "System sound";

/// Where the voice and the other sound are in a recording whose tracks are named
/// `track_names` (audio stream order): `(voice, other)` indices of audio streams, or `None`
/// when the sound is a single mix.
pub fn separate_tracks(track_names: &[String]) -> Option<(usize, usize)> {
    let find = |name: &str| track_names.iter().position(|n| n.trim() == name);
    Some((find(MIC_TRACK)?, find(SYSTEM_TRACK)?))
}

/// `<stem>.snaptern-video.json` next to the source: where the editor saves the project.
pub fn project_sidecar_path(source: &Path) -> PathBuf {
    source.with_extension("snaptern-video.json")
}

impl VideoProject {
    pub fn new(source: PathBuf, duration: f64, width: u32, height: u32) -> Self {
        Self {
            source,
            duration,
            width,
            height,
            trim_start: 0.0,
            trim_end: duration,
            cuts: Vec::new(),
            markups: Vec::new(),
            crop: None,
            backdrop: Backdrop::default(),
            images: BTreeMap::new(),
            zooms: Vec::new(),
            cursor: CursorStyle::default(),
            motion: MotionStyle::default(),
            speeds: Vec::new(),
            camera: CameraOverlay::default(),
            keystrokes: KeystrokeStyle::default(),
            keys: Vec::new(),
            captions: Vec::new(),
            caption_style: CaptionStyle::default(),
            transcript: Vec::new(),
            speech: None,
            language: None,
            soundtrack: crate::soundtrack::Soundtrack::default(),
            clicks: Vec::new(),
        }
    }

    pub fn set_trim(&mut self, start: f64, end: f64) {
        let start = start.clamp(0.0, self.duration);
        let end = end.clamp(0.0, self.duration);
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        self.trim_start = start;
        self.trim_end = end.max(start);
    }

    /// Adds a cut, merging overlapping ranges.
    pub fn add_cut(&mut self, start: f64, end: f64) {
        let (s, e) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        self.cuts.push((s.max(0.0), e.min(self.duration)));
        self.cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for c in self.cuts.drain(..) {
            match merged.last_mut() {
                Some(last) if c.0 <= last.1 => last.1 = last.1.max(c.1),
                _ => merged.push(c),
            }
        }
        self.cuts = merged;
    }

    /// The file whose first sound track plays for this project: the new voice when it is
    /// enabled, else the recording.
    pub fn sound_path(&self) -> &Path {
        self.soundtrack
            .new_voice()
            .map_or(self.source.as_path(), |v| v.track.as_path())
    }

    /// Kept segments of the source after trimming and cuts.
    pub fn segments(&self) -> Vec<(f64, f64)> {
        let mut out = Vec::new();
        let mut t = self.trim_start;
        for &(s, e) in &self.cuts {
            if e <= t || s >= self.trim_end {
                continue;
            }
            if s > t {
                out.push((t, s));
            }
            t = t.max(e);
        }
        if t < self.trim_end {
            out.push((t, self.trim_end));
        }
        out
    }

    /// Length of the exported video: kept segments, with speed segments applied.
    pub fn output_duration(&self) -> f64 {
        crate::motion::output_duration(self)
    }

    /// No cuts, no visible markups, no styling and the recorded sound as it is: a stream copy
    /// reproduces it exactly.
    pub fn is_plain_trim(&self) -> bool {
        self.cuts.is_empty()
            && self.markups.iter().all(|m| m.hidden)
            && !self.is_styled()
            && !self.soundtrack.is_active()
    }

    /// Visible part of the source in whole pixels: the crop clamped to the frame (at least
    /// 2×2), or the whole frame.
    pub fn crop_rect(&self) -> Rect {
        let full = Rect::new(0.0, 0.0, self.width as f32, self.height as f32);
        let Some(c) = self.crop else { return full };
        let x =
            c.x.max(0.0)
                .floor()
                .min(self.width.saturating_sub(2) as f32);
        let y =
            c.y.max(0.0)
                .floor()
                .min(self.height.saturating_sub(2) as f32);
        let w = c.width.round().clamp(2.0, (self.width as f32 - x).max(2.0));
        let h = c
            .height
            .round()
            .clamp(2.0, (self.height as f32 - y).max(2.0));
        if c.width.is_finite() && c.height.is_finite() {
            Rect::new(x, y, w, h)
        } else {
            full
        }
    }

    /// Size of the composed output: the backdrop layout of the cropped source, scaled
    /// uniformly to `height` (`None` keeps the source scale), rounded to even numbers for
    /// H.264.
    pub fn composed_size(&self, height: Option<u32>) -> (u32, u32) {
        let crop = self.crop_rect();
        let canvas = self
            .backdrop
            .layout(crop.width as u32, crop.height as u32)
            .canvas;
        let (cw, ch) = (canvas.width.max(1) as f64, canvas.height.max(1) as f64);
        // Without a height, a fixed-aspect canvas is no longer than the recording's longer
        // side (9:16 of a landscape recording shrinks instead of growing past it).
        let longest = f64::from(self.width.max(self.height).max(2));
        let fit = if self.backdrop.enabled && self.backdrop.aspect.is_some() {
            (longest / cw.max(ch)).min(1.0)
        } else {
            1.0
        };
        let scale = height.filter(|h| *h > 0).map_or(fit, |h| f64::from(h) / ch);
        let even = |v: f64| (((v / 2.0).round() as u32) * 2).max(2);
        (even(cw * scale), even(ch * scale))
    }

    /// True when export must compose frames: a crop, an enabled backdrop, an enabled zoom,
    /// a non-recorded cursor mode, click effects or a speed change.
    pub fn is_styled(&self) -> bool {
        self.crop.is_some()
            || self.shows_clicks()
            || self.backdrop.enabled
            || self.zooms.iter().any(|z| !z.disabled)
            || self.cursor.mode != CursorMode::Recorded
            || self.speeds.iter().any(|s| s.rate != 1.0)
            || self.camera.enabled
            || (self.keystrokes.enabled && !self.keys.is_empty())
            || (self.caption_style.enabled && !self.captions.is_empty())
    }

    /// True when click effects will be drawn.
    pub fn shows_clicks(&self) -> bool {
        self.cursor.click_effect != ClickEffect::None && !self.clicks.is_empty()
    }

    /// Where source time `t` lands in the exported video, or `None` when it is trimmed or cut.
    pub fn output_time(&self, t: f64) -> Option<f64> {
        let mut offset = 0.0;
        for (s, e) in self.segments() {
            if t >= s && t < e {
                return Some(offset + t - s);
            }
            offset += e - s;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_offset_may_be_negative() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("rec.mp4");
        assert_eq!(camera_offset(&source), 0.0, "unknown");
        save_camera_offset(&source, -0.4).unwrap();
        assert_eq!(
            camera_offset(&source),
            -0.4,
            "camera opened before the screen"
        );
        save_camera_offset(&source, 1.25).unwrap();
        assert_eq!(camera_offset(&source), 1.25);
        save_camera_offset(&source, 99.0).unwrap();
        assert_eq!(camera_offset(&source), 10.0);
    }

    #[test]
    fn camera_from_before_free_placement() {
        let old = r#"{"enabled":true,"shape":"rounded","size":0.3,"corner":"top-left"}"#;
        let camera: CameraOverlay = serde_json::from_str(old).unwrap();
        assert_eq!(camera.aspect, 1.0);
        assert_eq!(camera.center, None);
        assert_eq!(camera.corner, Corner::TopLeft);
        let moved = CameraOverlay {
            shape: CameraShape::Squircle,
            aspect: 16.0 / 9.0,
            center: Some([0.3, 0.6]),
            ..camera
        };
        let json = serde_json::to_string(&moved).unwrap();
        assert!(json.contains(r#""shape":"squircle""#), "{json}");
        assert_eq!(serde_json::from_str::<CameraOverlay>(&json).unwrap(), moved);
    }

    #[test]
    fn segments_with_cuts() {
        let mut p = VideoProject::new("a.mp4".into(), 60.0, 1920, 1080);
        p.set_trim(5.0, 50.0);
        p.add_cut(10.0, 20.0);
        p.add_cut(15.0, 25.0);
        p.add_cut(48.0, 70.0);
        assert_eq!(p.cuts, vec![(10.0, 25.0), (48.0, 60.0)]);
        assert_eq!(p.segments(), vec![(5.0, 10.0), (25.0, 48.0)]);
        assert!((p.output_duration() - 28.0).abs() < 1e-9);
    }

    #[test]
    fn old_project_json_loads_unstyled() {
        let json = r#"{"source":"a.mp4","duration":10.0,"width":640,"height":480,
            "trim_start":1.0,"trim_end":9.0,"cuts":[[2.0,3.0]],"markups":[]}"#;
        let p: VideoProject = serde_json::from_str(json).unwrap();
        assert_eq!(p.cuts, vec![(2.0, 3.0)]);
        assert!(!p.is_styled());
        assert!(!p.backdrop.enabled);
        assert_eq!(p.cursor, CursorStyle::default());
        let back: VideoProject = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn motion_without_a_scope_zooms_only_the_video() {
        let motion: MotionStyle = serde_json::from_str(r#"{"zoom":"smooth","blur":0.3}"#).unwrap();
        assert_eq!(motion.scope, ZoomScope::Video);
        let frame: MotionStyle = serde_json::from_str(r#"{"scope":"frame"}"#).unwrap();
        assert_eq!(frame.scope, ZoomScope::Frame);
    }

    #[test]
    fn styled_project_round_trips() {
        let mut p = VideoProject::new("a.mp4".into(), 10.0, 640, 480);
        assert!(p.is_plain_trim());
        p.zooms.push(ZoomSegment {
            id: 1,
            start: 1.0,
            end: 3.0,
            scale: 2.0,
            target: ZoomTarget::Point { x: 0.4, y: 0.3 },
            instant: false,
            disabled: false,
        });
        p.cursor.mode = CursorMode::Styled;
        assert!(p.is_styled() && !p.is_plain_trim());
        let back: VideoProject = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn click_effects_are_composed() {
        let mut p = VideoProject::new("a.mp4".into(), 10.0, 640, 480);
        p.cursor.click_effect = ClickEffect::Ring;
        assert!(!p.is_styled(), "no clicks recorded");
        p.clicks = vec![Click {
            t: 1.0,
            x: 10.0,
            y: 20.0,
        }];
        assert!(p.is_styled() && !p.is_plain_trim());
        p.cursor.click_effect = ClickEffect::None;
        assert!(!p.is_styled() && p.is_plain_trim());
    }

    #[test]
    fn composed_size_follows_crop_backdrop_and_height() {
        let mut p = VideoProject::new("a.mp4".into(), 10.0, 1920, 1080);
        assert_eq!(p.composed_size(None), (1920, 1080));
        assert_eq!(p.composed_size(Some(720)), (1280, 720));
        p.crop = Some(Rect::new(100.0, 50.0, 1001.0, 601.0));
        assert_eq!(p.crop_rect(), Rect::new(100.0, 50.0, 1001.0, 601.0));
        assert_eq!(p.composed_size(None), (1002, 602));
        p.crop = Some(Rect::new(1900.0, 0.0, 500.0, 500.0));
        assert_eq!(p.crop_rect(), Rect::new(1900.0, 0.0, 20.0, 500.0));
        p.crop = None;
        p.backdrop.enabled = true;
        p.backdrop.padding = 60.0;
        p.backdrop.aspect = Some(1.0);
        assert_eq!(p.composed_size(None), (1920, 1920));
        assert_eq!(p.composed_size(Some(1080)), (1080, 1080));
    }

    #[test]
    fn long_captions_split_into_timed_lines() {
        let lines = split_caption(
            0.0,
            10.0,
            "And so my fellow Americans ask not what your country can do for you",
            30,
        );
        assert!(lines.len() >= 2 && lines.iter().all(|l| l.text.chars().count() <= 30));
        assert_eq!(lines[0].start, 0.0);
        assert!((lines.last().unwrap().end - 10.0).abs() < 1e-9);
        assert!(
            lines
                .windows(2)
                .all(|w| (w[0].end - w[1].start).abs() < 1e-9)
        );
    }

    #[test]
    fn output_time_skips_cuts() {
        let mut p = VideoProject::new("a.mp4".into(), 60.0, 1920, 1080);
        p.set_trim(5.0, 50.0);
        p.add_cut(10.0, 20.0);
        assert_eq!(p.output_time(4.0), None);
        assert_eq!(p.output_time(6.0), Some(1.0));
        assert_eq!(p.output_time(15.0), None);
        assert_eq!(p.output_time(21.0), Some(6.0));
        assert_eq!(p.output_time(50.0), None);
    }

    #[test]
    fn trim_clamps_and_orders() {
        let mut p = VideoProject::new("a.mp4".into(), 10.0, 1, 1);
        p.set_trim(12.0, -1.0);
        assert_eq!((p.trim_start, p.trim_end), (0.0, 10.0));
    }
}
