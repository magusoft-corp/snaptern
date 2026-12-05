//! Styling of screen recordings: the zoom lane, the Backdrop / Zoom / Cursor inspector,
//! auto zoom from the cursor track, the styled preview through `snaptern_render::Compositor`,
//! composed export through `snaptern_media::export_composed`, and the project sidecar
//! (`<stem>.snaptern-video.json`) that keeps zooms and style across reopening.
//!
//! The model functions at the top are pure and unit-tested.

use super::{Editor, State};
use crate::backdrop_ui;
use crate::{
    BackdropTile, VideoCameraModel, VideoCaptionRow, VideoCursorModel, VideoZoomModel, VideoZoomRow,
};
use image::RgbaImage;
use slint::{ModelRc, SharedString};
use snaptern_core::cursor::{CursorTrack, cursor_track_path};
use snaptern_core::motion::{self, Camera, CameraTrack, CursorPath, CursorState};
use snaptern_core::video::{
    ClickEffect, CursorMode, CursorSmoothing, CursorStyle, ExportOptions, MotionStyle,
    SpeedSegment, VideoProject, ZoomMotion, ZoomScope, ZoomSegment, ZoomTarget,
    project_sidecar_path,
};
use snaptern_core::{Annotation, Backdrop, Background, Color, ImageId, Rect};
use snaptern_media::{MediaError, MediaInfo};
use snaptern_render::{ComposeSpec, Compositor, FrameState, Images};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

// ----- zoom lane model ---------------------------------------------------------------------

pub const MIN_SCALE: f32 = 1.2;
pub const MAX_SCALE: f32 = 5.0;
pub const DEFAULT_SCALE: f32 = 2.0;
/// Length of a zoom added by clicking the lane.
pub const DEFAULT_ZOOM_SECONDS: f64 = 2.0;
/// Shortest zoom the lane allows.
pub const MIN_ZOOM_SECONDS: f64 = 0.3;

/// What a drag on a zoom bar changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoomDrag {
    Move,
    Start,
    End,
}

impl ZoomDrag {
    /// Lane modes: 1 move, 2 start edge, 3 end edge.
    pub fn from_index(index: i32) -> Self {
        match index {
            2 => ZoomDrag::Start,
            3 => ZoomDrag::End,
            _ => ZoomDrag::Move,
        }
    }
}

pub fn next_zoom_id(zooms: &[ZoomSegment]) -> u64 {
    zooms.iter().map(|z| z.id).max().unwrap_or(0) + 1
}

/// Free stretch of the timeline around `t` (end of the previous zoom, start of the next);
/// `None` when `t` is inside a zoom.
fn gap_around(zooms: &[ZoomSegment], t: f64, duration: f64) -> Option<(f64, f64)> {
    let (mut lo, mut hi) = (0.0_f64, duration);
    for z in zooms {
        if t >= z.start && t < z.end {
            return None;
        }
        if z.end <= t {
            lo = lo.max(z.end);
        } else {
            hi = hi.min(z.start);
        }
    }
    Some((lo, hi))
}

/// Adds a zoom starting at `at` (shifted left when the next zoom or the end is close);
/// returns its id, or `None` when `at` is inside a zoom or there is no room.
pub fn add_zoom(zooms: &mut Vec<ZoomSegment>, at: f64, duration: f64) -> Option<u64> {
    let at = at.clamp(0.0, duration.max(0.0));
    let (lo, hi) = gap_around(zooms, at, duration)?;
    let end = (at + DEFAULT_ZOOM_SECONDS).min(hi);
    let start = (end - DEFAULT_ZOOM_SECONDS).max(lo).min(at);
    if end - start < MIN_ZOOM_SECONDS {
        return None;
    }
    let id = next_zoom_id(zooms);
    zooms.push(ZoomSegment {
        id,
        start,
        end,
        scale: DEFAULT_SCALE,
        target: ZoomTarget::Cursor,
        instant: false,
        disabled: false,
    });
    zooms.sort_by(|a, b| a.start.total_cmp(&b.start));
    Some(id)
}

/// Moves or resizes zoom `id`, clamped so it never overlaps its neighbours, leaves
/// `0..duration` or gets shorter than [`MIN_ZOOM_SECONDS`]. Returns whether it changed.
pub fn set_zoom_time(
    zooms: &mut [ZoomSegment],
    id: u64,
    drag: ZoomDrag,
    start: f64,
    end: f64,
    duration: f64,
) -> bool {
    let Some(i) = zooms.iter().position(|z| z.id == id) else {
        return false;
    };
    let z = zooms[i];
    let lo = if i > 0 { zooms[i - 1].end } else { 0.0 };
    let hi = zooms.get(i + 1).map_or(duration, |next| next.start);
    let (s, e) = match drag {
        ZoomDrag::Move => {
            let length = (z.end - z.start).min(hi - lo);
            let s = start.min(hi - length).max(lo);
            (s, s + length)
        }
        ZoomDrag::Start => (start.min(z.end - MIN_ZOOM_SECONDS).max(lo), z.end),
        ZoomDrag::End => (z.start, end.max(z.start + MIN_ZOOM_SECONDS).min(hi)),
    };
    if (s - z.start).abs() < 1e-9 && (e - z.end).abs() < 1e-9 {
        return false;
    }
    zooms[i].start = s;
    zooms[i].end = e;
    true
}

pub fn remove_zoom(zooms: &mut Vec<ZoomSegment>, id: u64) -> bool {
    let before = zooms.len();
    zooms.retain(|z| z.id != id);
    zooms.len() != before
}

/// Adds generated zooms that don't overlap existing ones, with fresh ids; returns how many.
pub fn merge_generated(zooms: &mut Vec<ZoomSegment>, generated: &[ZoomSegment]) -> usize {
    let mut added = 0;
    for g in generated {
        // The parts of `g` that no zoom covers yet (a long generated range is clipped
        // around existing zooms instead of being dropped as a whole).
        let mut free = vec![(g.start, g.end)];
        for z in zooms.iter() {
            free = free
                .into_iter()
                .flat_map(|(a, b)| {
                    if z.end <= a || z.start >= b {
                        vec![(a, b)]
                    } else {
                        [(a, z.start.min(b)), (z.end.max(a), b)]
                            .into_iter()
                            .filter(|(x, y)| y > x)
                            .collect()
                    }
                })
                .collect();
        }
        for (start, end) in free {
            if end - start < MIN_ZOOM_SECONDS {
                continue;
            }
            let id = next_zoom_id(zooms);
            zooms.push(ZoomSegment {
                id,
                start,
                end,
                ..*g
            });
            added += 1;
        }
    }
    zooms.sort_by(|a, b| a.start.total_cmp(&b.start));
    added
}

/// Applies one Zoom-tab edit. Segment keys ("scale", "follow", "x", "y", "instant",
/// "disabled") need `selected`; "animation", "scope" and "blur" are project-wide.
pub fn apply_zoom_edit(
    project: &mut VideoProject,
    selected: Option<u64>,
    key: &str,
    value: f32,
) -> bool {
    let before = project.clone();
    let on = value > 0.5;
    match key {
        "animation" => {
            project.motion.zoom = if value.round() as i32 == 1 {
                ZoomMotion::Smooth
            } else {
                ZoomMotion::Focused
            }
        }
        "blur" => project.motion.blur = value.clamp(0.0, 1.0),
        "scope" => {
            project.motion.scope = if value.round() as i32 == 1 {
                ZoomScope::Frame
            } else {
                ZoomScope::Video
            }
        }
        _ => {
            let Some(z) = selected.and_then(|id| project.zooms.iter_mut().find(|z| z.id == id))
            else {
                return false;
            };
            let point = match z.target {
                ZoomTarget::Point { x, y } => (x, y),
                ZoomTarget::Cursor => (0.5, 0.5),
            };
            match key {
                "scale" => z.scale = value.clamp(MIN_SCALE, MAX_SCALE),
                "follow" if on => z.target = ZoomTarget::Cursor,
                "follow" => {
                    z.target = ZoomTarget::Point {
                        x: point.0,
                        y: point.1,
                    }
                }
                "x" => {
                    z.target = ZoomTarget::Point {
                        x: value.clamp(0.0, 1.0),
                        y: point.1,
                    }
                }
                "y" => {
                    z.target = ZoomTarget::Point {
                        x: point.0,
                        y: value.clamp(0.0, 1.0),
                    }
                }
                "instant" => z.instant = on,
                "disabled" => z.disabled = on,
                _ => return false,
            }
        }
    }
    *project != before
}

/// Whether the cursor can be restyled or hidden: the track must exist and the recording
/// must not have the cursor baked into its frames.
pub fn can_style_cursor(track: Option<&CursorTrack>) -> bool {
    track.is_some_and(|t| !t.cursor_in_video && !t.samples.is_empty())
}

/// Applies one Cursor-tab edit; Styled and Hidden are refused unless `can_style`.
pub fn apply_cursor_edit(style: &mut CursorStyle, key: &str, value: f32, can_style: bool) -> bool {
    let before = *style;
    let index = value.round() as i32;
    let on = value > 0.5;
    match key {
        "mode" => {
            style.mode = match index {
                1 if can_style => CursorMode::Styled,
                2 if can_style => CursorMode::Hidden,
                _ => CursorMode::Recorded,
            }
        }
        "size" => style.size = value.clamp(0.5, 3.0),
        "smoothing" => {
            style.smoothing = match index {
                0 => CursorSmoothing::Off,
                1 => CursorSmoothing::Rapid,
                3 => CursorSmoothing::Smooth,
                _ => CursorSmoothing::Medium,
            }
        }
        "hide-idle" => style.hide_when_idle = on,
        "click-effect" => {
            style.click_effect = match index {
                1 => ClickEffect::Ring,
                2 => ClickEffect::Ripple,
                _ => ClickEffect::None,
            }
        }
        "always-arrow" => style.always_arrow = on,
        _ => return false,
    }
    *style != before
}

/// Keys whose edits come from sliders: consecutive edits of one key coalesce into one undo step.
pub fn is_continuous(key: &str) -> bool {
    matches!(
        key,
        "padding"
            | "radius"
            | "inset"
            | "shadow"
            | "shadow-blur"
            | "shadow-distance"
            | "blur"
            | "scale"
            | "x"
            | "y"
            | "size"
    )
}

/// Groups bursts of edits of the same continuous key into one undo step.
#[derive(Debug, Default)]
pub struct Coalesce {
    last: Option<(String, Instant)>,
}

impl Coalesce {
    const WINDOW: Duration = Duration::from_millis(800);

    /// True when an edit of `key` at `now` starts a new undo step.
    pub fn starts_step(&mut self, key: &str, now: Instant) -> bool {
        let continues = is_continuous(key)
            && self
                .last
                .as_ref()
                .is_some_and(|(k, at)| k == key && now.duration_since(*at) < Self::WINDOW);
        self.last = Some((key.to_string(), now));
        !continues
    }

    pub fn reset(&mut self) {
        self.last = None;
    }
}

// ----- panel models --------------------------------------------------------------------------

pub fn zoom_rows(project: &VideoProject, selected: Option<u64>) -> Vec<VideoZoomRow> {
    project
        .zooms
        .iter()
        .map(|z| {
            let target = match z.target {
                ZoomTarget::Cursor => "",
                ZoomTarget::Point { .. } => " · Fixed",
            };
            VideoZoomRow {
                id: z.id as i32,
                start: z.start as f32,
                end: z.end as f32,
                label: format!("{:.1}×{target}", z.scale).into(),
                selected: selected == Some(z.id),
                disabled: z.disabled,
            }
        })
        .collect()
}

pub fn zoom_model(
    project: &VideoProject,
    selected: Option<u64>,
    track: Option<&CursorTrack>,
) -> VideoZoomModel {
    let zoom = selected.and_then(|id| project.zooms.iter().find(|z| z.id == id));
    let (x, y, follow) = match zoom.map(|z| z.target) {
        Some(ZoomTarget::Point { x, y }) => (x, y, false),
        _ => (0.5, 0.5, true),
    };
    let has_track = track.is_some_and(|t| !t.samples.is_empty());
    let auto_hint = if !has_track {
        "Recordings made with Snaptern remember where you clicked; this video has no cursor track."
    } else if track.is_some_and(CursorTrack::has_clicks) {
        "Adds a zoom around every burst of clicks."
    } else {
        "No clicks were recorded: zooms go where the pointer rests."
    };
    VideoZoomModel {
        has_selection: zoom.is_some(),
        scale: zoom.map_or(DEFAULT_SCALE, |z| z.scale),
        follow,
        x,
        y,
        instant: zoom.is_some_and(|z| z.instant),
        animation: (project.motion.zoom == ZoomMotion::Smooth) as i32,
        scope: (project.motion.scope == ZoomScope::Frame) as i32,
        blur: project.motion.blur,
        count: project.zooms.len() as i32,
        can_auto: has_track,
        auto_hint: auto_hint.into(),
    }
}

/// Caption state shown in the Overlays tab.
pub struct CaptionStatus<'a> {
    /// Progress text while captions are generated, empty when idle.
    pub busy: &'a str,
    pub has_audio: bool,
    pub model: bool,
}

fn captions_note(status: &CaptionStatus) -> String {
    if !status.has_audio {
        "This video has no sound to turn into captions.".into()
    } else if !status.model {
        let dir = snaptern_core::settings::data_dir()
            .join("models")
            .join("whisper");
        format!(
            "Captions need a Whisper speech model (English, ONNX): put encoder_model.onnx, \
             decoder_model.onnx and vocab.json in {}.",
            crate::settings_window::display_path(&dir)
        )
    } else {
        String::new()
    }
}

pub fn camera_model(project: &VideoProject, captions: &CaptionStatus) -> VideoCameraModel {
    use snaptern_core::video::{CameraBackground, CameraShape, Corner};
    let c = &project.camera;
    VideoCameraModel {
        available: snaptern_core::video::camera_path(&project.source).is_file(),
        enabled: c.enabled,
        shape: match c.shape {
            CameraShape::Circle => 0,
            CameraShape::Rounded => 1,
            CameraShape::Square => 2,
        },
        size: c.size,
        corner: match c.corner {
            Corner::TopLeft => 0,
            Corner::TopRight => 1,
            Corner::BottomLeft => 2,
            Corner::BottomRight => 3,
        },
        mirror: c.mirror,
        background: match c.background {
            CameraBackground::Original => 0,
            CameraBackground::Blur => 1,
            CameraBackground::Remove => 2,
            CameraBackground::Replace => 3,
        },
        scene: snaptern_core::Scene::ALL
            .iter()
            .position(|s| *s == c.scene)
            .unwrap_or(0) as i32,
        auto_center: c.auto_center,
        person_model: snaptern_ml::person_matting_available(),
        has_keys: !project.keys.is_empty(),
        keystrokes: project.keystrokes.enabled,
        captions_model: captions.model && captions.has_audio,
        captions_count: project.captions.len() as i32,
        captions_on: project.caption_style.enabled,
        captions_size: project.caption_style.size,
        captions_busy: captions.busy.into(),
        captions_note: captions_note(captions).into(),
    }
}

/// Applies one Camera-tab edit; returns whether the overlay changed.
pub fn apply_camera_edit(
    camera: &mut snaptern_core::video::CameraOverlay,
    key: &str,
    value: f32,
) -> bool {
    use snaptern_core::video::{CameraBackground, CameraShape, Corner};
    let before = *camera;
    match key {
        "enabled" => camera.enabled = value > 0.5,
        "shape" => {
            camera.shape = match value as i32 {
                1 => CameraShape::Rounded,
                2 => CameraShape::Square,
                _ => CameraShape::Circle,
            }
        }
        "size" => camera.size = value.clamp(0.1, 0.5),
        "corner" => {
            camera.corner = match value as i32 {
                0 => Corner::TopLeft,
                1 => Corner::TopRight,
                2 => Corner::BottomLeft,
                _ => Corner::BottomRight,
            }
        }
        "mirror" => camera.mirror = value > 0.5,
        "background" => {
            camera.background = match value as i32 {
                1 => CameraBackground::Blur,
                2 => CameraBackground::Remove,
                3 => CameraBackground::Replace,
                _ => CameraBackground::Original,
            }
        }
        "scene" => {
            let all = snaptern_core::Scene::ALL;
            camera.scene = all[(value.max(0.0) as usize).min(all.len() - 1)];
        }
        "auto-center" => camera.auto_center = value > 0.5,
        _ => {}
    }
    *camera != before
}

pub fn cursor_model(project: &VideoProject, track: Option<&CursorTrack>) -> VideoCursorModel {
    let c = &project.cursor;
    let can_style = can_style_cursor(track);
    let note = match track {
        None => "This video has no cursor track, so the pointer stays as recorded.",
        Some(t) if t.cursor_in_video => {
            "The pointer is part of the recorded picture. Record with an editable cursor to restyle or hide it."
        }
        Some(_) if c.mode == CursorMode::Recorded => {
            "This recording has no pointer in its picture, so Recorded shows none. Choose Styled to draw it."
        }
        Some(t) if c.click_effect != ClickEffect::None && !t.has_clicks() => {
            "No clicks were recorded with this video, so there are no click effects to show."
        }
        Some(_) => "",
    };
    VideoCursorModel {
        mode: match c.mode {
            CursorMode::Recorded => 0,
            CursorMode::Styled => 1,
            CursorMode::Hidden => 2,
        },
        size: c.size,
        smoothing: match c.smoothing {
            CursorSmoothing::Off => 0,
            CursorSmoothing::Rapid => 1,
            CursorSmoothing::Medium => 2,
            CursorSmoothing::Smooth => 3,
        },
        hide_idle: c.hide_when_idle,
        click_effect: match c.click_effect {
            ClickEffect::None => 0,
            ClickEffect::Ring => 1,
            ClickEffect::Ripple => 2,
        },
        always_arrow: c.always_arrow,
        can_style,
        note: note.into(),
    }
}

/// Shorter side of the visible (cropped) source: the panel shows padding in percent of it.
pub fn short_side(project: &VideoProject) -> f32 {
    let (w, h) = crop_size(project);
    w.min(h).max(1) as f32
}

// ----- canvas --------------------------------------------------------------------------------

/// Size of the visible part of the source, in source pixels.
pub fn crop_size(project: &VideoProject) -> (u32, u32) {
    match project.crop {
        Some(c) => (
            (c.width.round() as u32).clamp(1, project.width.max(1)),
            (c.height.round() as u32).clamp(1, project.height.max(1)),
        ),
        None => (project.width.max(1), project.height.max(1)),
    }
}

/// Backdrop canvas for content of `width × height` (source pixels).
fn backdrop_canvas(backdrop: &Backdrop, width: u32, height: u32) -> (f32, f32) {
    if !backdrop.enabled {
        return (width as f32, height as f32);
    }
    let layout = backdrop.layout(width, height);
    (layout.canvas.width as f32, layout.canvas.height as f32)
}

fn even(v: f32) -> u32 {
    let v = v.round().max(2.0) as u32;
    v + v % 2
}

/// Output canvas of a styled export: the backdrop canvas of the cropped source (with a fixed
/// aspect no longer than the recording's longer side: 9:16 of a 1600×1000 recording is
/// 900×1600, not 1728×3072), scaled uniformly to `height` when that is smaller (never up), with even
/// sides for H.264.
pub fn canvas_size(project: &VideoProject, height: Option<u32>) -> (u32, u32) {
    let (cw, ch) = crop_size(project);
    let (w, h) = backdrop_canvas(&project.backdrop, cw, ch);
    let longest = project.width.max(project.height).max(2) as f32;
    let fixed = project.backdrop.enabled && project.backdrop.aspect.is_some();
    let mut s = if fixed {
        (longest / w.max(h)).min(1.0)
    } else {
        1.0
    };
    if let Some(target) = height {
        s = s.min(target as f32 / h);
    }
    (even(w * s), even(h * s))
}

/// [`canvas_size`] for an export: GIFs without a chosen height stay within the usual GIF
/// width ([`snaptern_media::GIF_DEFAULT_MAX_WIDTH`]).
pub fn export_canvas(project: &VideoProject, options: &ExportOptions) -> (u32, u32) {
    let (w, h) = canvas_size(project, options.height);
    let max_w = snaptern_media::GIF_DEFAULT_MAX_WIDTH;
    if options.format == snaptern_core::video::VideoFormat::Gif
        && options.height.is_none()
        && w > max_w
    {
        let s = max_w as f32 / w as f32;
        return (even(w as f32 * s), even(h as f32 * s));
    }
    (w, h)
}

/// Canvas aspect presets of the export sheet, as indices into `backdrop_ui::ASPECTS`.
pub const CANVAS_PRESETS: [usize; 6] = [0, 1, 2, 3, 4, 6];

pub fn canvas_preset(backdrop: &Backdrop) -> i32 {
    CANVAS_PRESETS
        .iter()
        .position(|&i| match (backdrop_ui::ASPECTS[i], backdrop.aspect) {
            (None, None) => true,
            (Some(a), Some(b)) => (a - b).abs() < 1e-3,
            _ => false,
        })
        .map_or(-1, |p| p as i32)
}

/// Picks a canvas preset; a fixed aspect turns the backdrop on so the bars get a background.
pub fn set_canvas_preset(backdrop: &mut Backdrop, preset: usize) -> bool {
    let before = backdrop.clone();
    let aspect = CANVAS_PRESETS
        .get(preset)
        .and_then(|&i| backdrop_ui::ASPECTS[i]);
    backdrop.aspect = aspect;
    if aspect.is_some() {
        backdrop.enabled = true;
    }
    *backdrop != before
}

/// Backdrop with every length multiplied by `k` (source pixels → decoded preview pixels).
fn scale_backdrop(backdrop: &Backdrop, k: f32) -> Backdrop {
    let mut b = backdrop.clone();
    b.padding *= k;
    b.corner_radius *= k;
    b.inset *= k;
    b.background_blur *= k;
    if let Some(s) = &mut b.shadow_style {
        s.blur *= k;
        s.distance *= k;
    }
    if let Some(border) = &mut b.border {
        border.width *= k;
    }
    b
}

fn scale_rect(r: Rect, k: f32) -> Rect {
    Rect::new(r.x * k, r.y * k, r.width * k, r.height * k)
}

// ----- view mapping --------------------------------------------------------------------------

/// Maps between the displayed preview (0..1 of the image shown) and the source
/// (0..1 of the whole recording), through backdrop, crop and camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewMap {
    /// Content rectangle inside the canvas, 0..1 of the canvas.
    pub content: Rect,
    /// Visible part of the cropped source, 0..1 (the camera).
    pub visible: Rect,
    /// Crop, 0..1 of the source.
    pub crop: Rect,
}

impl ViewMap {
    pub const IDENTITY: ViewMap = ViewMap {
        content: Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
        visible: Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
        crop: Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
    };

    pub fn to_source(self, x: f32, y: f32) -> (f32, f32) {
        let u = (x - self.content.x) / self.content.width.max(1e-6);
        let v = (y - self.content.y) / self.content.height.max(1e-6);
        let cu = self.visible.x + u * self.visible.width;
        let cv = self.visible.y + v * self.visible.height;
        (
            self.crop.x + cu * self.crop.width,
            self.crop.y + cv * self.crop.height,
        )
    }

    pub fn to_view(self, x: f32, y: f32) -> (f32, f32) {
        let cu = (x - self.crop.x) / self.crop.width.max(1e-6);
        let cv = (y - self.crop.y) / self.crop.height.max(1e-6);
        let u = (cu - self.visible.x) / self.visible.width.max(1e-6);
        let v = (cv - self.visible.y) / self.visible.height.max(1e-6);
        (
            self.content.x + u * self.content.width,
            self.content.y + v * self.content.height,
        )
    }

    /// Scale from source-normalized lengths to view-normalized lengths.
    pub fn scale(self) -> (f32, f32) {
        (
            self.content.width / (self.visible.width * self.crop.width).max(1e-6),
            self.content.height / (self.visible.height * self.crop.height).max(1e-6),
        )
    }
}

/// The project crop as a fraction of the source frame.
fn crop_fraction(project: &VideoProject) -> Rect {
    let (pw, ph) = (project.width.max(1) as f32, project.height.max(1) as f32);
    project.crop.map_or(ViewMap::IDENTITY.crop, |c| {
        Rect::new(c.x / pw, c.y / ph, c.width / pw, c.height / ph)
    })
}

/// Output time at which source time `t` shows, or the nearest kept moment.
fn output_time(project: &VideoProject, t: f64) -> f64 {
    motion::source_to_output(project, t).unwrap_or_else(|| {
        project
            .segments()
            .iter()
            .map(|&(s, e)| (t.min(e) - s).max(0.0))
            .sum()
    })
}

// ----- timelines, preview and export --- ------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct TimelineKey {
    zooms: Vec<ZoomSegment>,
    motion: MotionStyle,
    cursor: CursorStyle,
    trim: (f64, f64),
    cuts: Vec<(f64, f64)>,
    speeds: Vec<SpeedSegment>,
    crop: Option<Rect>,
}

impl TimelineKey {
    fn of(p: &VideoProject) -> Self {
        Self {
            zooms: p.zooms.clone(),
            motion: p.motion,
            cursor: p.cursor,
            trim: (p.trim_start, p.trim_end),
            cuts: p.cuts.clone(),
            speeds: p.speeds.clone(),
            crop: p.crop,
        }
    }
}

/// Camera and cursor timelines of one project state.
struct Timelines {
    key: TimelineKey,
    camera: CameraTrack,
    cursor: Option<CursorPath>,
}

impl Timelines {
    fn build(project: &VideoProject, track: Option<&CursorTrack>) -> Self {
        Self {
            key: TimelineKey::of(project),
            camera: CameraTrack::build(project, track),
            cursor: CursorPath::for_project(project, track),
        }
    }

    fn cursor_at(&self, t: f64) -> Option<CursorState> {
        self.cursor.as_ref().and_then(|c| c.at(t))
    }
}

#[derive(Debug, Clone, PartialEq)]
struct ComposeKey {
    source: (u32, u32),
    crop: Option<Rect>,
    backdrop: Backdrop,
    output: (u32, u32),
    cursor: CursorStyle,
    images: Vec<ImageId>,
}

/// Loads the pictures a backdrop refers to (missing files are skipped: the renderer falls back).
fn load_images(
    paths: &std::collections::BTreeMap<ImageId, PathBuf>,
    needed: &Background,
) -> Images {
    let mut images = Images::new();
    if let Background::Image { image } = needed
        && let Some(path) = paths.get(image)
    {
        match crate::imaging::load(path) {
            Ok(img) => {
                images.insert(*image, Arc::new(img));
            }
            Err(e) => log::warn!("backdrop picture {}: {e}", path.display()),
        }
    }
    images
}

/// Styled preview with caches that live as long as the editor window.
#[derive(Default)]
pub struct Styler {
    timelines: Option<Timelines>,
    compositor: Option<(ComposeKey, Compositor)>,
    images: HashMap<ImageId, Arc<RgbaImage>>,
    /// The webcam video of the current project, read as the preview moves.
    camera: Option<(PathBuf, snaptern_media::CameraFeed)>,
    /// The person in the webcam (background removal, auto-centring); created on first use.
    person: Option<snaptern_ml::PersonStage>,
    /// The picture behind the webcam person, for the background, scene and backdrop it was
    /// rendered for.
    scene: Option<(SceneKey, Option<RgbaImage>)>,
}

type SceneKey = (
    snaptern_core::video::CameraBackground,
    snaptern_core::Scene,
    Background,
);

/// Largest side of webcam frames decoded for the bubble.
const CAMERA_MAX_SIDE: u32 = 720;

impl Styler {
    /// The webcam frame at source time `t`, when the project shows the camera.
    fn camera_frame<'a>(
        camera: &'a mut Option<(PathBuf, snaptern_media::CameraFeed)>,
        project: &VideoProject,
        t: f64,
    ) -> Option<&'a RgbaImage> {
        if !project.camera.enabled {
            return None;
        }
        let path = snaptern_core::video::camera_path(&project.source);
        if camera.as_ref().is_none_or(|(p, _)| *p != path) {
            let feed = snaptern_media::CameraFeed::new(&path, 30.0, CAMERA_MAX_SIDE);
            *camera = Some((path, feed));
        }
        let (_, feed) = camera.as_mut()?;
        feed.frame_at(t - project.camera.offset)
    }
}

impl Styler {
    fn timelines(&mut self, project: &VideoProject, track: Option<&CursorTrack>) -> &Timelines {
        let key = TimelineKey::of(project);
        if self.timelines.as_ref().is_none_or(|t| t.key != key) {
            self.timelines = Some(Timelines::build(project, track));
        }
        self.timelines.as_ref().expect("built above")
    }

    fn images(&mut self, project: &VideoProject) -> Images {
        let mut out = Images::new();
        if let Background::Image { image } = project.backdrop.background {
            if !self.images.contains_key(&image) {
                let loaded = load_images(&project.images, &project.backdrop.background);
                self.images.extend(loaded);
            }
            if let Some(img) = self.images.get(&image) {
                out.insert(image, img.clone());
            }
        }
        out
    }

    /// The styled preview of `frame` (a decoded preview frame) at source time `position`,
    /// and how it maps to the source. `None` = show the plain frame (unstyled project or
    /// engines not available). `overview` keeps the camera at rest (editing a zoom focus).
    fn preview(
        &mut self,
        project: &VideoProject,
        track: Option<&CursorTrack>,
        frame: &RgbaImage,
        position: f64,
        overview: bool,
    ) -> Option<(RgbaImage, ViewMap)> {
        if !project.is_styled() {
            return None;
        }
        let k = frame.width() as f32 / project.width.max(1) as f32;
        let (cw, ch) = canvas_size(project, None);
        let fit = (super::decoder::PREVIEW_MAX.0 as f32 / cw as f32)
            .min(super::decoder::PREVIEW_MAX.1 as f32 / ch as f32)
            .min(k);
        let output = (even(cw as f32 * fit), even(ch as f32 * fit));
        let images = self.images(project);
        let mut cursor = project.cursor;
        cursor.size *= k;
        let key = ComposeKey {
            source: frame.dimensions(),
            crop: project.crop.map(|c| scale_rect(c, k)),
            backdrop: scale_backdrop(&project.backdrop, k),
            output,
            cursor,
            images: images.keys().copied().collect(),
        };
        if self.compositor.as_ref().is_none_or(|(k, _)| *k != key) {
            let spec = ComposeSpec {
                source: key.source,
                crop: key.crop,
                backdrop: key.backdrop.clone(),
                output: key.output,
                images,
                cursor: key.cursor,
            };
            self.compositor = Some((key, Compositor::new(spec)));
        }
        let t = output_time(project, position);
        let (camera, cursor) = {
            let timelines = self.timelines(project, track);
            let camera = if overview {
                Camera::IDENTITY
            } else {
                timelines.camera.at(t)
            };
            let cursor = timelines.cursor_at(t).map(|mut c| {
                c.x *= k;
                c.y *= k;
                c
            });
            (camera, cursor)
        };
        let mut source = frame.clone();
        let markups: Vec<Annotation> = project
            .markups
            .iter()
            .map(|m| super::model::scaled(m, k))
            .collect();
        snaptern_render::apply_markups(&mut source, &markups, position);
        let state = FrameState {
            camera,
            prev_camera: None,
            cursor,
            prev_cursor: None,
            blur: project.motion,
            fast: true,
        };
        let (mut image, content) = {
            let (_, compositor) = self.compositor.as_mut().expect("created above");
            (
                compositor.frame(&source, &state).clone(),
                compositor.content_in_output(camera, project.motion.scope),
            )
        };
        let overlay = project.camera;
        if let Some(frame) = Self::camera_frame(&mut self.camera, project, position) {
            let (w, h) = image.dimensions();
            let look = self
                .person
                .get_or_insert_with(snaptern_ml::PersonStage::for_preview)
                .look(frame, position - overlay.offset, &overlay);
            let key = (
                overlay.background,
                overlay.scene,
                project.backdrop.background.clone(),
            );
            if self.scene.as_ref().is_none_or(|(k, _)| *k != key) {
                let mut images = Images::new();
                if let Background::Image { image } = project.backdrop.background
                    && let Some(img) = self.images.get(&image)
                {
                    images.insert(image, img.clone());
                }
                let bg = &project.backdrop.background;
                let scene = snaptern_render::camera_scene(&overlay, bg, &images);
                self.scene = Some((key, scene));
            }
            let scene = self.scene.as_ref().and_then(|(_, s)| s.as_ref());
            draw_camera(&mut image, (w, h), frame, &overlay, &look, scene);
        }
        let (w, h) = image.dimensions();
        let caption = project.caption_at(position);
        if let Some(c) = caption {
            snaptern_render::draw_caption(&mut image, w, h, &c.text, &project.caption_style);
        }
        if let Some((key, age)) = project.keystrokes.visible_at(&project.keys, position) {
            snaptern_render::draw_keystroke(
                &mut image,
                w,
                h,
                &key.keys,
                age,
                &project.keystrokes,
                caption.is_some(),
            );
        }
        let view = ViewMap {
            content,
            visible: ViewMap::IDENTITY.visible,
            crop: crop_fraction(project),
        };
        Some((image, view))
    }
}

/// Draws the webcam bubble with what was found of the person in it.
fn draw_camera(
    out: &mut [u8],
    (w, h): (u32, u32),
    frame: &RgbaImage,
    overlay: &snaptern_core::video::CameraOverlay,
    look: &snaptern_ml::PersonLook,
    scene: Option<&RgbaImage>,
) {
    let look = snaptern_render::CameraLook {
        matte: look.matte.as_ref(),
        view: look.view,
        scene,
    };
    snaptern_render::draw_camera_look(out, w, h, frame, overlay, &look);
}

/// Exports a styled project through the compositor on the calling (background) thread.
pub fn export_styled(
    project: &VideoProject,
    options: &ExportOptions,
    output: &Path,
    progress: &mut dyn FnMut(f32) -> bool,
) -> Result<(), MediaError> {
    let track = load_track(&project.source);
    let timelines = Timelines::build(project, track.as_ref());
    let canvas = export_canvas(project, options);
    let mut cursor = project.cursor;
    if !can_style_cursor(track.as_ref()) {
        cursor.mode = CursorMode::Recorded;
    }
    let spec = ComposeSpec {
        source: (project.width, project.height),
        crop: project.crop,
        backdrop: project.backdrop.clone(),
        output: canvas,
        images: load_images(&project.images, &project.backdrop.background),
        cursor,
    };
    let camera_scene =
        snaptern_render::camera_scene(&project.camera, &project.backdrop.background, &spec.images);
    let mut compositor = Compositor::new(spec);
    let mut camera_feed = project.camera.enabled.then(|| {
        snaptern_media::CameraFeed::new(
            &snaptern_core::video::camera_path(&project.source),
            f64::from(options.fps.unwrap_or(30).max(1)),
            CAMERA_MAX_SIDE,
        )
    });
    let mut person = snaptern_ml::PersonStage::new();
    let mut prev: Option<(Camera, Option<CursorState>)> = None;
    let mut compose = |source_t: f64, output_t: f64, mut frame: RgbaImage, out: &mut [u8]| {
        snaptern_render::apply_markups(&mut frame, &project.markups, source_t);
        let camera = timelines.camera.at(output_t);
        let cursor = timelines.cursor_at(output_t);
        let state = FrameState {
            camera,
            prev_camera: prev.map(|p| p.0),
            cursor,
            prev_cursor: prev.and_then(|p| p.1),
            blur: project.motion,
            fast: false,
        };
        compositor.frame_into(&frame, &state, out);
        let camera_t = source_t - project.camera.offset;
        if let Some(feed) = camera_feed.as_mut()
            && let Some(cam) = feed.frame_at(camera_t)
        {
            let look = person.look(cam, camera_t, &project.camera);
            draw_camera(
                out,
                canvas,
                cam,
                &project.camera,
                &look,
                camera_scene.as_ref(),
            );
        }
        let caption = project.caption_at(source_t);
        if let Some(c) = caption {
            snaptern_render::draw_caption(out, canvas.0, canvas.1, &c.text, &project.caption_style);
        }
        if let Some((key, age)) = project.keystrokes.visible_at(&project.keys, source_t) {
            snaptern_render::draw_keystroke(
                out,
                canvas.0,
                canvas.1,
                &key.keys,
                age,
                &project.keystrokes,
                caption.is_some(),
            );
        }
        prev = Some((camera, cursor));
    };
    snaptern_media::export_composed(project, options, canvas, &mut compose, output, progress)
}

// ----- files ---------------------------------------------------------------------------------

/// The cursor track recorded next to `source`, if any.
pub fn load_track(source: &Path) -> Option<CursorTrack> {
    let path = cursor_track_path(source);
    if !path.exists() {
        return None;
    }
    match CursorTrack::load(&path) {
        Ok(track) if !track.samples.is_empty() => Some(track),
        Ok(_) => None,
        Err(e) => {
            log::warn!("cursor track {}: {e}", path.display());
            None
        }
    }
}

/// The saved project of `source`, when it still matches the video (same size and length).
pub fn load_sidecar(source: &Path, info: &MediaInfo) -> Option<VideoProject> {
    let path = project_sidecar_path(source);
    let data = std::fs::read(&path).ok()?;
    let mut project: VideoProject = match serde_json::from_slice(&data) {
        Ok(p) => p,
        Err(e) => {
            log::warn!("ignoring {}: {e}", path.display());
            return None;
        }
    };
    if project.width != info.width
        || project.height != info.height
        || (project.duration - info.duration).abs() > 0.5
    {
        log::info!("ignoring {}: the video changed", path.display());
        return None;
    }
    project.source = source.to_path_buf();
    project.duration = info.duration;
    let (start, end) = (project.trim_start, project.trim_end);
    project.set_trim(start, end);
    project.zooms.sort_by(|a, b| a.start.total_cmp(&b.start));
    Some(project)
}

/// Writes the project next to its source (atomically: temporary file, then rename).
pub fn save_sidecar(project: &VideoProject) -> std::io::Result<()> {
    let path = project_sidecar_path(&project.source);
    let mut tmp = path.clone().into_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let data = serde_json::to_vec_pretty(project).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, &path)
}

/// Zooms generated from the cursor track.
pub fn generate_zooms(project: &VideoProject, track: &CursorTrack) -> Vec<ZoomSegment> {
    motion::auto_zooms(track, project.duration, DEFAULT_SCALE)
}

// ----- editor integration --------------------------------------------------------------------

/// Styling state of one editor window.
#[derive(Default)]
pub struct Styling {
    /// Write the sidecar on committed edits (off for screenshot demos).
    pub persist: bool,
    /// The project as last loaded or saved.
    saved: Option<VideoProject>,
    /// The saved project when the window opened (`Some(None)`: there was none), so
    /// "Don't Save" can put it back.
    opened: Option<Option<VideoProject>>,
    track: Option<CursorTrack>,
    selected_zoom: Option<u64>,
    /// Progress text while captions are generated.
    captions_busy: Option<String>,
    /// Set to stop the caption generation that is running.
    captions_cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Caption count last pushed to the list (the list is rebuilt only when it changes,
    /// so typing in a line isn't interrupted).
    captions_shown: Option<Vec<snaptern_core::video::Caption>>,
    coalesce: Coalesce,
    styler: Styler,
    view: Option<ViewMap>,
    /// Size of the styled preview image last shown, to restore the plain aspect.
    styled_size: Option<(u32, u32)>,
}

impl Styling {
    pub fn new(persist: bool) -> Self {
        Self {
            persist,
            ..Self::default()
        }
    }
}

impl Editor {
    /// After probing: restores the saved project, loads the cursor track and, on the first
    /// open of a recording with a track, adds automatic zooms.
    pub(super) fn style_loaded(&self, info: &MediaInfo) {
        let source = self.state.borrow().project.source.clone();
        let track = load_track(&source);
        let saved = load_sidecar(&source, info);
        let mut st = self.state.borrow_mut();
        let mut sty = self.style.borrow_mut();
        match saved {
            Some(mut project) => {
                // Recorded with the video, not saved in the project.
                project.clicks = std::mem::take(&mut st.project.clicks);
                project.keys = std::mem::take(&mut st.project.keys);
                st.next_id = project.markups.iter().map(|m| m.id).max().unwrap_or(0) + 1;
                sty.opened = Some(Some(project.clone()));
                st.project = project;
                sty.saved = Some(st.project.clone());
            }
            None => {
                sty.opened = Some(None);
                // A webcam or shortcuts recorded with the screen show from the start.
                st.project.camera.enabled = snaptern_core::video::camera_path(&source).is_file();
                st.project.camera.offset = snaptern_core::video::camera_offset(&source);
                st.project.keystrokes.enabled = !st.project.keys.is_empty();
                if let Some(preset) = self.app.settings.borrow().video_style.clone() {
                    st.project.backdrop = preset.backdrop;
                    st.project.cursor = preset.cursor;
                    st.project.motion = preset.motion;
                }
                // The pointer drawn by the editor only works without one in the frames.
                if can_style_cursor(track.as_ref()) {
                    if st.project.cursor.mode == CursorMode::Recorded {
                        st.project.cursor.mode = CursorMode::Styled;
                    }
                } else if st.project.cursor.mode != CursorMode::Recorded {
                    st.project.cursor.mode = CursorMode::Recorded;
                }
                sty.saved = Some(st.project.clone());
                if let Some(track) = &track {
                    let generated = generate_zooms(&st.project, track);
                    if merge_generated(&mut st.project.zooms, &generated) > 0 {
                        // Kept as an undoable edit, saved like any other.
                        let before = sty.saved.clone().expect("set above");
                        Editor::push_undo(&mut st, before);
                    }
                }
            }
        }
        sty.track = track;
    }

    /// "Don't Save": the saved project goes back to how it was when the window opened
    /// (edits are autosaved as they happen).
    pub(super) fn discard_edits(&self) {
        let mut sty = self.style.borrow_mut();
        if !sty.persist {
            return;
        }
        // Nothing may autosave over the restored project while the window closes.
        sty.persist = false;
        let source = self.state.borrow().project.source.clone();
        match &sty.opened {
            Some(Some(project)) => {
                if let Err(e) = save_sidecar(project) {
                    log::warn!("restoring the video project: {e}");
                }
            }
            Some(None) => {
                let _ = std::fs::remove_file(project_sidecar_path(&source));
            }
            None => {}
        }
    }

    /// Writes the sidecar when the project differs from the saved one.
    pub(super) fn autosave(&self) {
        let st = self.state.borrow();
        let mut sty = self.style.borrow_mut();
        if !sty.persist || !st.loaded || sty.saved.as_ref() == Some(&st.project) {
            return;
        }
        match save_sidecar(&st.project) {
            Ok(()) => sty.saved = Some(st.project.clone()),
            Err(e) => log::warn!("saving the video project: {e}"),
        }
    }

    /// Shows the composed frame when the project is styled; false = draw the plain frame.
    pub(super) fn render_styled_preview(&self) -> bool {
        let overview = self.window.get_zoom_dot_visible();
        let result = {
            let st = self.state.borrow();
            let Some(frame) = &st.frame else { return false };
            let mut sty = self.style.borrow_mut();
            let sty = &mut *sty;
            sty.styler.preview(
                &st.project,
                sty.track.as_ref(),
                frame,
                st.position,
                overview,
            )
        };
        let w = &self.window;
        match result {
            Some((image, view)) => {
                w.set_frame_width(image.width() as i32);
                w.set_frame_height(image.height() as i32);
                w.set_frame(crate::imaging::to_slint(&image));
                let mut sty = self.style.borrow_mut();
                sty.view = Some(view);
                sty.styled_size = Some(image.dimensions());
                true
            }
            None => {
                let mut sty = self.style.borrow_mut();
                sty.view = None;
                if sty.styled_size.take().is_some() {
                    let st = self.state.borrow();
                    w.set_frame_width(st.project.width.max(1) as i32);
                    w.set_frame_height(st.project.height.max(1) as i32);
                }
                false
            }
        }
    }

    fn view(&self) -> ViewMap {
        self.style.borrow().view.unwrap_or(ViewMap::IDENTITY)
    }

    /// Pointer position over the preview (0..1 of the image) → 0..1 of the source.
    pub(super) fn view_to_source(&self, x: f32, y: f32) -> (f32, f32) {
        self.view().to_source(x, y)
    }

    /// 0..1 of the source → 0..1 of the preview image.
    pub(super) fn source_to_view(&self, x: f32, y: f32) -> (f32, f32) {
        self.view().to_view(x, y)
    }

    /// Source-normalized rectangle → preview-normalized rectangle.
    pub(super) fn rect_to_view(&self, x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32, f32) {
        let view = self.view();
        let (vx, vy) = view.to_view(x, y);
        let (sx, sy) = view.scale();
        (vx, vy, w * sx, h * sy)
    }

    /// Pushes inspector, zoom lane and export-canvas state to the window.
    pub(super) fn sync_style(&self) {
        let st = self.state.borrow();
        let mut sty = self.style.borrow_mut();
        if sty
            .selected_zoom
            .is_some_and(|id| !st.project.zooms.iter().any(|z| z.id == id))
        {
            sty.selected_zoom = None;
        }
        if sty.captions_shown.as_ref() != Some(&st.project.captions) {
            let rows: Vec<VideoCaptionRow> = st
                .project
                .captions
                .iter()
                .map(|c| VideoCaptionRow {
                    time: format!(
                        "{} – {}",
                        super::model::format_time(c.start),
                        super::model::format_time(c.end)
                    )
                    .into(),
                    text: c.text.clone().into(),
                })
                .collect();
            self.window.set_captions(ModelRc::from(rows.as_slice()));
            sty.captions_shown = Some(st.project.captions.clone());
        }
        let w = &self.window;
        let track = sty.track.as_ref();
        let rows = zoom_rows(&st.project, sty.selected_zoom);
        super::update_model(&self.zoom_rows, rows, |a, b| a.id == b.id);
        w.set_zoom(zoom_model(&st.project, sty.selected_zoom, track));
        w.set_cursor_style(cursor_model(&st.project, track));
        let busy = sty.captions_busy.clone().unwrap_or_default();
        w.set_camera(camera_model(
            &st.project,
            &CaptionStatus {
                busy: &busy,
                has_audio: st.info.has_audio,
                model: snaptern_ml::captions_available(),
            },
        ));
        w.set_can_auto_zoom(track.is_some());

        let short = short_side(&st.project);
        let backdrop = &st.project.backdrop;
        w.set_backdrop(backdrop_ui::model(backdrop, Some(short)));
        let tiles = backdrop_ui::tiles(&backdrop.background);
        w.set_wallpapers(ModelRc::from(tiles.wallpapers.as_slice()));
        w.set_gradients(ModelRc::from(tiles.gradients.as_slice()));
        let images: Vec<BackdropTile> = st
            .project
            .images
            .iter()
            .map(|(id, path)| BackdropTile {
                image: slint::Image::default(),
                label: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("Picture {id}"))
                    .into(),
                selected: backdrop.background == Background::Image { image: *id },
            })
            .collect();
        w.set_backdrop_images(ModelRc::from(images.as_slice()));
        w.set_export_canvas(canvas_preset(backdrop));
        w.set_export_styled(st.project.is_styled());
        drop(sty);
        drop(st);
        self.sync_zoom_dot();
    }

    /// The focus dot and zoom frame over the preview while a fixed zoom is being edited.
    fn sync_zoom_dot(&self) {
        let w = &self.window;
        let point = {
            let st = self.state.borrow();
            let sty = self.style.borrow();
            sty.selected_zoom
                .and_then(|id| st.project.zooms.iter().find(|z| z.id == id))
                .filter(|_| w.get_inspector_open() && w.get_inspector_tab() == 1)
                .and_then(|z| match z.target {
                    ZoomTarget::Point { x, y } => Some((x, y, z.scale)),
                    ZoomTarget::Cursor => None,
                })
                .map(|p| (p, st.project.crop, st.project.width, st.project.height))
        };
        let was_visible = w.get_zoom_dot_visible();
        match point {
            Some(((x, y, scale), crop, pw, ph)) => {
                // Point is 0..1 of the cropped source; the view maps 0..1 of the source.
                let (pw, ph) = (pw.max(1) as f32, ph.max(1) as f32);
                let c = crop.map_or(Rect::new(0.0, 0.0, 1.0, 1.0), |c| {
                    Rect::new(c.x / pw, c.y / ph, c.width / pw, c.height / ph)
                });
                let size = 1.0 / scale.max(1.0);
                let rx = (x - size / 2.0).clamp(0.0, 1.0 - size);
                let ry = (y - size / 2.0).clamp(0.0, 1.0 - size);
                w.set_zoom_dot_visible(true);
                if !was_visible {
                    // Show the whole frame while the focus is edited.
                    self.render_preview();
                }
                let (dx, dy) = self.source_to_view(c.x + x * c.width, c.y + y * c.height);
                let (fx, fy, fw, fh) = self.rect_to_view(
                    c.x + rx * c.width,
                    c.y + ry * c.height,
                    size * c.width,
                    size * c.height,
                );
                w.set_zoom_dot_x(dx);
                w.set_zoom_dot_y(dy);
                w.set_zoom_frame_x(fx);
                w.set_zoom_frame_y(fy);
                w.set_zoom_frame_width(fw);
                w.set_zoom_frame_height(fh);
            }
            None => {
                w.set_zoom_dot_visible(false);
                if was_visible {
                    self.render_preview();
                }
            }
        }
    }

    /// One undoable style edit: continuous keys coalesce into one step.
    fn style_edit(&self, key: &str, edit: impl FnOnce(&mut State) -> bool) {
        let changed = {
            let mut st = self.state.borrow_mut();
            if !st.loaded {
                return;
            }
            let before = st.project.clone();
            if !edit(&mut st) {
                return;
            }
            let new_step = self
                .style
                .borrow_mut()
                .coalesce
                .starts_step(key, Instant::now());
            if new_step || st.undo.is_empty() {
                Editor::push_undo(&mut st, before);
            } else {
                st.redo.clear();
            }
            true
        };
        if changed {
            self.sync_history();
            self.sync_timeline();
            self.sync_style();
            self.render_preview();
        }
    }

    fn backdrop_edit(&self, key: &str, value: f32) {
        self.style_edit(key, |st| {
            let short = short_side(&st.project);
            backdrop_ui::apply(&mut st.project.backdrop, key, value, Some(short))
        });
    }

    fn backdrop_pick(&self, tab: i32, index: i32) {
        if tab == 3 {
            let id = self
                .state
                .borrow()
                .project
                .images
                .keys()
                .nth(index.max(0) as usize)
                .copied();
            if let Some(image) = id {
                self.style_edit("pick", |st| {
                    let bg = Background::Image { image };
                    let changed =
                        st.project.backdrop.background != bg || !st.project.backdrop.enabled;
                    st.project.backdrop.background = bg;
                    st.project.backdrop.enabled = true;
                    changed
                });
            }
            return;
        }
        self.style_edit("pick", |st| {
            backdrop_ui::pick(&mut st.project.backdrop, tab, index.max(0) as usize)
        });
    }

    fn backdrop_pick_color(&self, color: slint::Color) {
        let c = Color::rgba(color.red(), color.green(), color.blue(), color.alpha());
        self.style_edit("pick-color", |st| {
            backdrop_ui::pick_color(&mut st.project.backdrop, c)
        });
    }

    /// "Use for New Recordings": new recordings open with this backdrop, cursor and motion.
    fn style_make_default(&self) {
        let preset = {
            let st = self.state.borrow();
            snaptern_core::settings::VideoStylePreset {
                backdrop: st.project.backdrop.clone(),
                cursor: st.project.cursor,
                motion: st.project.motion,
            }
        };
        if matches!(preset.backdrop.background, Background::Image { .. }) {
            self.toast(
                "A picture background can't be the default yet; pick a wallpaper or gradient",
            );
            return;
        }
        self.app.settings.borrow_mut().video_style = Some(preset);
        self.app.save_settings();
        self.toast("New recordings will open with this look");
    }

    fn backdrop_shuffle(&self) {
        self.style_edit("shuffle", |st| {
            backdrop_ui::shuffle(&mut st.project.backdrop)
        });
    }

    /// Adds a picture to the project and uses it as the background.
    fn backdrop_use_picture(&self, path: PathBuf) {
        self.style_edit("picture", |st| {
            let images = &mut st.project.images;
            let id = match images.iter().find(|(_, p)| **p == path) {
                Some((id, _)) => *id,
                None => {
                    let id = images.keys().max().map_or(1, |id| id + 1);
                    images.insert(id, path.clone());
                    id
                }
            };
            st.project.backdrop.background = Background::Image { image: id };
            st.project.backdrop.enabled = true;
            true
        });
    }

    fn backdrop_choose_image(self: &Rc<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Choose a background picture")
            .add_filter("Images", snaptern_media::image_codec::OPEN_EXTENSIONS);
        let weak = Rc::downgrade(self);
        let _ = slint::spawn_local(async move {
            let Some(file) = dialog.pick_file().await else {
                return;
            };
            if let Some(editor) = weak.upgrade() {
                editor.backdrop_use_picture(file.path().to_path_buf());
            }
        });
    }

    fn backdrop_desktop_wallpaper(&self) {
        match crate::desktop_wallpaper::current() {
            Some(path) => self.backdrop_use_picture(path),
            None => self.toast("The desktop wallpaper couldn't be found"),
        }
    }

    fn zoom_edit(&self, key: &str, value: f32) {
        let selected = self.style.borrow().selected_zoom;
        self.style_edit(key, |st| {
            apply_zoom_edit(&mut st.project, selected, key, value)
        });
    }

    fn cursor_edit(&self, key: &str, value: f32) {
        let can_style = can_style_cursor(self.style.borrow().track.as_ref());
        self.style_edit(key, |st| {
            apply_cursor_edit(&mut st.project.cursor, key, value, can_style)
        });
        // A refused choice snaps the segmented control back.
        self.sync_style();
    }

    fn camera_edit(&self, key: &str, value: f32) {
        let key_name = format!("camera-{key}");
        self.style_edit(&key_name, |st| {
            if key == "keystrokes" {
                let on = value > 0.5;
                let changed = st.project.keystrokes.enabled != on;
                st.project.keystrokes.enabled = on;
                return changed;
            }
            if key == "captions" {
                let on = value > 0.5;
                let changed = st.project.caption_style.enabled != on;
                st.project.caption_style.enabled = on;
                return changed;
            }
            if key == "caption-size" {
                let size = value.clamp(0.5, 2.0);
                let changed = (st.project.caption_style.size - size).abs() > 1e-4;
                st.project.caption_style.size = size;
                return changed;
            }
            apply_camera_edit(&mut st.project.camera, key, value)
        });
        self.sync_style();
        self.render_preview();
    }

    /// Transcribes the video's sound on a background thread and adds the captions as one
    /// undoable edit.
    fn generate_captions(self: &Rc<Self>) {
        if self.style.borrow().captions_busy.is_some() {
            return;
        }
        let (source, duration) = {
            let st = self.state.borrow();
            (st.project.source.clone(), st.project.duration)
        };
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let mut sty = self.style.borrow_mut();
            sty.captions_busy = Some("Reading the sound…".into());
            sty.captions_cancel = Some(Arc::clone(&cancel));
        }
        self.sync_style();
        let id = self.id;
        std::thread::spawn(move || {
            let result = (|| -> Result<Vec<snaptern_core::video::Caption>, String> {
                let rate = snaptern_ml::CAPTION_SAMPLE_RATE;
                let mut reader = snaptern_media::AudioReader::open(&source, 0.0, None, rate, 1)
                    .map_err(|e| e.to_string())?;
                let mut failed = None;
                // Streams 30 s at a time, so long recordings never sit in memory as a whole.
                let segments = snaptern_ml::transcribe_stream(
                    |buf| match reader.read(buf) {
                        Ok(n) => n,
                        Err(e) => {
                            failed = Some(e.to_string());
                            0
                        }
                    },
                    duration,
                    |done| {
                        let text = format!("Listening… {}%", (done * 100.0).round());
                        super::post(id, move |e| {
                            if e.style.borrow().captions_busy.is_some() {
                                e.style.borrow_mut().captions_busy = Some(text);
                                e.sync_style();
                            }
                        });
                        !cancel.load(std::sync::atomic::Ordering::Relaxed)
                    },
                )
                .map_err(|e| e.to_string())?;
                if let Some(e) = failed {
                    return Err(e);
                }
                snaptern_ml::release_models();
                Ok(segments
                    .iter()
                    .flat_map(|s| snaptern_core::video::split_caption(s.start, s.end, &s.text, 42))
                    .collect())
            })();
            let cancelled = cancel.load(std::sync::atomic::Ordering::Relaxed);
            super::post(id, move |e| {
                {
                    let mut sty = e.style.borrow_mut();
                    sty.captions_busy = None;
                    sty.captions_cancel = None;
                }
                if cancelled {
                    e.toast("Captions cancelled");
                    e.sync_style();
                    return;
                }
                match result {
                    Ok(captions) if captions.is_empty() => e.toast("No speech was found"),
                    Ok(captions) => {
                        let n = captions.len();
                        e.style_edit("captions-generate", |st| {
                            st.project.captions = captions;
                            st.project.caption_style.enabled = true;
                            true
                        });
                        e.render_preview();
                        e.toast(&format!("Added {n} captions"));
                    }
                    Err(err) => e.toast(&format!("Captions failed: {err}")),
                }
                e.sync_style();
            });
        });
    }

    /// A click on a zoom in the lane: select it, show its settings and, when the playhead
    /// is outside it, move into it so the preview shows the zoom.
    fn zoom_clicked(&self, id: u64) {
        self.select_zoom(Some(id));
        self.window.set_inspector_open(true);
        self.window.set_inspector_tab(1);
        let (zoom, position) = {
            let st = self.state.borrow();
            (
                st.project.zooms.iter().find(|z| z.id == id).copied(),
                st.position,
            )
        };
        if let Some(z) = zoom
            && !(z.start..z.end).contains(&position)
        {
            // A little after the start, once the zoom has moved in.
            self.seek((z.start + 0.8).min((z.start + z.end) / 2.0));
        }
        self.sync_style();
    }

    fn cancel_captions(&self) {
        if let Some(cancel) = self.style.borrow().captions_cancel.as_ref() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.style.borrow_mut().captions_busy = Some("Stopping…".into());
        self.sync_style();
    }

    /// A caption line edited in the Overlays tab (an empty line removes it).
    fn caption_text(&self, index: usize, text: &str) {
        let text = text.trim().to_string();
        self.style_edit("caption-text", |st| {
            match st.project.captions.get_mut(index) {
                Some(c) if c.text == text => false,
                Some(_) if text.is_empty() => {
                    st.project.captions.remove(index);
                    true
                }
                Some(c) => {
                    c.text = text;
                    true
                }
                None => false,
            }
        });
        self.sync_style();
        self.render_preview();
    }

    /// Right-click on a zoom: off (kept in the lane, dimmed) or back on.
    fn zoom_toggled(&self, id: u64) {
        let off = self
            .state
            .borrow()
            .project
            .zooms
            .iter()
            .find(|z| z.id == id)
            .is_some_and(|z| !z.disabled);
        self.style_edit("zoom-toggle", |st| {
            apply_zoom_edit(
                &mut st.project,
                Some(id),
                "disabled",
                if off { 1.0 } else { 0.0 },
            )
        });
        self.toast(if off {
            "Zoom turned off"
        } else {
            "Zoom turned on"
        });
        self.sync_style();
        self.render_preview();
    }

    fn select_zoom(&self, id: Option<u64>) {
        self.style.borrow_mut().selected_zoom = id;
        if id.is_some() {
            self.state.borrow_mut().selected = None;
            self.sync_markups();
        }
        self.sync_style();
    }

    /// Clears the zoom selection when a markup gets selected.
    pub(super) fn markup_selection_changed(&self) {
        let markup_selected = self.state.borrow().selected.is_some();
        if markup_selected && self.style.borrow().selected_zoom.is_some() {
            self.style.borrow_mut().selected_zoom = None;
            self.sync_style();
        }
    }

    fn open_zoom_settings(&self, id: u64) {
        self.select_zoom(Some(id));
        self.window.set_inspector_open(true);
        self.window.set_inspector_tab(1);
        self.sync_style();
    }

    fn zoom_add(&self, time: f64) {
        self.pause();
        let mut added = None;
        // Without a cursor track "follow the cursor" has nothing to follow: aim at the centre.
        let follow = self.style.borrow().track.is_some();
        self.style_edit("add-zoom", |st| {
            let duration = st.project.duration;
            added = add_zoom(&mut st.project.zooms, time, duration);
            if !follow
                && let Some(id) = added
                && let Some(z) = st.project.zooms.iter_mut().find(|z| z.id == id)
            {
                z.target = ZoomTarget::Point { x: 0.5, y: 0.5 };
            }
            added.is_some()
        });
        match added {
            Some(id) => self.open_zoom_settings(id),
            None => self.toast("There is no room for a zoom here"),
        }
    }

    fn zoom_time(&self, id: u64, start: f64, end: f64, mode: i32, done: bool) {
        self.pause();
        self.begin_gesture();
        {
            let mut st = self.state.borrow_mut();
            let duration = st.project.duration;
            set_zoom_time(
                &mut st.project.zooms,
                id,
                ZoomDrag::from_index(mode),
                start,
                end,
                duration,
            );
        }
        self.style.borrow_mut().coalesce.reset();
        if done {
            self.end_gesture();
            self.sync_history();
        }
        self.sync_style();
        self.render_preview();
    }

    fn zoom_point(&self, x: f32, y: f32, done: bool) {
        let Some(id) = self.style.borrow().selected_zoom else {
            return;
        };
        let (sx, sy) = self.view_to_source(x, y);
        self.begin_gesture();
        {
            let mut st = self.state.borrow_mut();
            let (pw, ph) = (
                st.project.width.max(1) as f32,
                st.project.height.max(1) as f32,
            );
            let c = st.project.crop.map_or(Rect::new(0.0, 0.0, 1.0, 1.0), |c| {
                Rect::new(c.x / pw, c.y / ph, c.width / pw, c.height / ph)
            });
            if let Some(z) = st.project.zooms.iter_mut().find(|z| z.id == id) {
                // The camera can't look past the edges: keep the dot where the zoomed view
                // can be centred, so the dot and its frame agree.
                let half = 0.5 / z.scale.max(1.0);
                z.target = ZoomTarget::Point {
                    x: ((sx - c.x) / c.width.max(1e-6)).clamp(half, 1.0 - half),
                    y: ((sy - c.y) / c.height.max(1e-6)).clamp(half, 1.0 - half),
                };
            }
        }
        if done {
            self.end_gesture();
            self.sync_history();
        }
        self.sync_style();
    }

    fn zoom_delete(&self) {
        let Some(id) = self.style.borrow().selected_zoom else {
            return;
        };
        self.style_edit("delete-zoom", |st| remove_zoom(&mut st.project.zooms, id));
        self.style.borrow_mut().selected_zoom = None;
        self.sync_style();
        self.render_preview();
    }

    fn auto_zoom(&self) {
        let Some(track) = self.style.borrow().track.clone() else {
            return self.toast("This video has no cursor track");
        };
        let mut added = 0;
        self.style_edit("auto-zoom", |st| {
            let generated = generate_zooms(&st.project, &track);
            added = merge_generated(&mut st.project.zooms, &generated);
            added > 0
        });
        self.toast(&match added {
            0 => "No new zooms: every click is already covered".to_string(),
            1 => "Added 1 zoom".to_string(),
            n => format!("Added {n} zooms"),
        });
    }

    fn export_canvas_changed(&self, preset: i32) {
        self.style_edit("canvas", |st| {
            set_canvas_preset(&mut st.project.backdrop, preset.max(0) as usize)
        });
        self.open_export();
    }

    /// Keys for the zoom lane: Delete removes the selected zoom, Return opens its settings.
    /// `None` = not handled here.
    pub(super) fn style_key(&self, text: &str) -> Option<bool> {
        use slint::platform::Key;
        let is = |key: Key| text == SharedString::from(key).as_str();
        let id = self.style.borrow().selected_zoom?;
        if self.state.borrow().selected.is_some() {
            return None;
        }
        if is(Key::Delete) || is(Key::Backspace) {
            self.zoom_delete();
            Some(true)
        } else if is(Key::Return) {
            self.open_zoom_settings(id);
            Some(true)
        } else if is(Key::Escape) {
            self.select_zoom(None);
            None
        } else {
            None
        }
    }

    /// Canvas size and note of the export sheet for styled projects.
    pub(super) fn styled_export_summary(
        &self,
        options: &ExportOptions,
    ) -> Option<((u32, u32), String)> {
        let st = self.state.borrow();
        if !st.project.is_styled() {
            return None;
        }
        let size = export_canvas(&st.project, options);
        let note = "The video is re-encoded with its backdrop, zooms and cursor style.";
        Some((size, note.to_string()))
    }
}

/// Connects the inspector, zoom lane and export-canvas callbacks.
pub(super) fn connect(editor: &Rc<Editor>) {
    let w = &editor.window;
    macro_rules! on {
        ($setter:ident, |$editor:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = Rc::downgrade(editor);
            w.$setter(move |$($arg),*| {
                if let Some($editor) = weak.upgrade() {
                    $body
                }
            });
        }};
    }
    on!(on_inspector_changed, |e| {
        e.sync_style();
        e.render_preview();
    });
    on!(on_backdrop_edit, |e, key, value| e
        .backdrop_edit(&key, value));
    on!(on_backdrop_pick, |e, tab, index| e
        .backdrop_pick(tab, index));
    on!(on_backdrop_pick_color, |e, color| e
        .backdrop_pick_color(color));
    on!(on_backdrop_choose_image, |e| e.backdrop_choose_image());
    on!(on_backdrop_desktop_wallpaper, |e| e
        .backdrop_desktop_wallpaper());
    on!(on_backdrop_shuffle, |e| e.backdrop_shuffle());
    on!(on_style_make_default, |e| e.style_make_default());
    on!(on_zoom_edit, |e, key, value| e.zoom_edit(&key, value));
    on!(on_zoom_delete, |e| e.zoom_delete());
    on!(on_auto_zoom, |e| e.auto_zoom());
    on!(on_cursor_edit, |e, key, value| e.cursor_edit(&key, value));
    on!(on_camera_edit, |e, key, value| e.camera_edit(&key, value));
    on!(on_generate_captions, |e| e.generate_captions());
    on!(on_cancel_captions, |e| e.cancel_captions());
    on!(on_caption_text, |e, index, text| e
        .caption_text(index.max(0) as usize, &text));
    on!(on_zoom_add, |e, time| e.zoom_add(f64::from(time)));
    on!(on_zoom_selected, |e, id| e.zoom_clicked(id as u64));
    on!(on_zoom_toggled, |e, id| e.zoom_toggled(id as u64));
    on!(on_speed_toggled, |e, id| e.speed_toggled(id));
    on!(on_zoom_open, |e, id| e.open_zoom_settings(id as u64));
    on!(on_speed_add, |e, time| e.speed_add(f64::from(time)));
    on!(on_speed_selected, |e, id| e
        .select_speed(usize::try_from(id - 1).ok()));
    on!(on_speed_cycle, |e, id| e.speed_cycle(id));
    on!(on_speed_time, |e, id, start, end, mode, done| e.speed_time(
        id,
        f64::from(start),
        f64::from(end),
        mode,
        done
    ));
    on!(on_zoom_time, |e, id, start, end, mode, done| e.zoom_time(
        id as u64,
        f64::from(start),
        f64::from(end),
        mode,
        done
    ));
    on!(on_zoom_point, |e, x, y, done| e.zoom_point(x, y, done));
    on!(on_export_canvas_changed, |e, preset| e
        .export_canvas_changed(preset));
}

/// Demo styling for `--screenshots`: a backdrop, two zooms (one selected) and a track.
pub(super) fn demo(editor: &Editor) {
    {
        let mut st = editor.state.borrow_mut();
        let p = &mut st.project;
        p.backdrop.enabled = true;
        p.backdrop.padding = 96.0;
        p.backdrop.corner_radius = 18.0;
        p.zooms = vec![
            ZoomSegment {
                id: 1,
                start: 3.0,
                end: 6.6,
                scale: 2.0,
                target: ZoomTarget::Cursor,
                instant: false,
                disabled: false,
            },
            ZoomSegment {
                id: 2,
                start: 12.4,
                end: 15.8,
                scale: 2.5,
                target: ZoomTarget::Point { x: 0.32, y: 0.28 },
                instant: false,
                disabled: false,
            },
        ];
        p.cursor.mode = CursorMode::Styled;
        p.cursor.click_effect = ClickEffect::Ripple;
        p.cursor.size = 1.4;
        p.speeds = vec![snaptern_core::video::SpeedSegment {
            start: 7.5,
            end: 11.0,
            rate: 4.0,
        }];
    }
    let mut sty = editor.style.borrow_mut();
    sty.track = Some(CursorTrack {
        version: snaptern_core::cursor::CURSOR_TRACK_VERSION,
        width: 1920,
        height: 1080,
        samples: vec![snaptern_core::cursor::CursorSample {
            t: 0.0,
            x: 960.0,
            y: 540.0,
            buttons: 1,
            shape: 0,
        }],
        cursor_in_video: false,
    });
}

pub(super) fn demo_select_zoom(editor: &Editor, id: Option<u64>) {
    editor.select_zoom(id);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(id: u64, start: f64, end: f64) -> ZoomSegment {
        ZoomSegment {
            id,
            start,
            end,
            scale: 2.0,
            target: ZoomTarget::Cursor,
            instant: false,
            disabled: false,
        }
    }

    fn project() -> VideoProject {
        VideoProject::new("/tmp/a.mp4".into(), 20.0, 1920, 1080)
    }

    fn no_overlap(zooms: &[ZoomSegment]) -> bool {
        zooms
            .windows(2)
            .all(|w| w[0].end <= w[1].start + 1e-9 && w[0].start < w[0].end)
    }

    #[test]
    fn adding_a_zoom_fills_free_space_only() {
        let mut zooms = Vec::new();
        assert_eq!(add_zoom(&mut zooms, 4.0, 20.0), Some(1));
        assert_eq!((zooms[0].start, zooms[0].end), (4.0, 6.0));
        assert_eq!(zooms[0].scale, DEFAULT_SCALE);
        // Inside an existing zoom: rejected.
        assert_eq!(add_zoom(&mut zooms, 5.0, 20.0), None);
        // Right before it: shifted left so it ends where the next one starts.
        assert_eq!(add_zoom(&mut zooms, 3.0, 20.0), Some(2));
        assert_eq!((zooms[0].start, zooms[0].end), (2.0, 4.0));
        // Near the end of the video: shifted left as well.
        assert_eq!(add_zoom(&mut zooms, 19.5, 20.0), Some(3));
        assert_eq!((zooms[2].start, zooms[2].end), (18.0, 20.0));
        // A gap shorter than the minimum: rejected.
        let mut tight = vec![seg(1, 0.0, 5.0), seg(2, 5.2, 8.0)];
        assert_eq!(add_zoom(&mut tight, 5.1, 20.0), None);
        assert!(no_overlap(&zooms));
        assert_eq!(zooms.iter().map(|z| z.id).collect::<Vec<_>>(), [2, 1, 3]);
    }

    #[test]
    fn resizing_and_moving_never_overlaps() {
        let mut zooms = vec![seg(1, 2.0, 4.0), seg(2, 6.0, 8.0), seg(3, 10.0, 11.0)];
        // Resize the end into the next zoom: stops at its start.
        assert!(set_zoom_time(&mut zooms, 2, ZoomDrag::End, 6.0, 12.0, 20.0));
        assert_eq!((zooms[1].start, zooms[1].end), (6.0, 10.0));
        // Resize the start past the end: keeps the minimum length.
        assert!(set_zoom_time(
            &mut zooms,
            2,
            ZoomDrag::Start,
            11.0,
            10.0,
            20.0
        ));
        assert!((zooms[1].start - (10.0 - MIN_ZOOM_SECONDS)).abs() < 1e-9);
        // Move left onto the previous zoom: stops at its end (already there), length kept.
        assert!(!set_zoom_time(
            &mut zooms,
            3,
            ZoomDrag::Move,
            0.0,
            1.0,
            20.0
        ));
        assert_eq!((zooms[2].start, zooms[2].end), (10.0, 11.0));
        // Move right into the next zoom: stops at its start.
        assert!(set_zoom_time(
            &mut zooms,
            1,
            ZoomDrag::Move,
            9.0,
            11.0,
            20.0
        ));
        let gap = zooms[1].start;
        assert_eq!((zooms[0].start, zooms[0].end), (gap - 2.0, gap));
        // Move past the end of the video: clamped.
        assert!(set_zoom_time(
            &mut zooms,
            3,
            ZoomDrag::Move,
            30.0,
            31.0,
            20.0
        ));
        assert_eq!((zooms[2].start, zooms[2].end), (19.0, 20.0));
        // No change, unknown id.
        assert!(!set_zoom_time(
            &mut zooms,
            3,
            ZoomDrag::Move,
            19.0,
            20.0,
            20.0
        ));
        assert!(!set_zoom_time(
            &mut zooms,
            9,
            ZoomDrag::Move,
            1.0,
            2.0,
            20.0
        ));
        assert!(no_overlap(&zooms));
    }

    #[test]
    fn generated_zooms_fill_around_existing_ones_with_fresh_ids() {
        let mut zooms = vec![seg(1, 2.0, 4.0)];
        let generated = [seg(1, 3.0, 5.0), seg(2, 6.0, 8.0), seg(3, 9.0, 9.1)];
        // 4–5 s (the uncovered part of 3–5 s) and 6–8 s; 9–9.1 s is too short.
        assert_eq!(merge_generated(&mut zooms, &generated), 2);
        let spans: Vec<(f64, f64)> = zooms.iter().map(|z| (z.start, z.end)).collect();
        assert_eq!(spans, [(2.0, 4.0), (4.0, 5.0), (6.0, 8.0)]);
        assert!(no_overlap(&zooms));
        let mut ids: Vec<u64> = zooms.iter().map(|z| z.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 3, "fresh ids");
        // One long generated range around a shortened zoom: the clicks after it get one.
        let mut zooms = vec![seg(1, 1.3, 6.3)];
        assert_eq!(merge_generated(&mut zooms, &[seg(1, 1.3, 9.3)]), 1);
        assert_eq!((zooms[1].start, zooms[1].end), (6.3, 9.3));
        assert!(remove_zoom(&mut zooms, 1));
        assert!(!remove_zoom(&mut zooms, 1));
    }

    #[test]
    fn zoom_settings_edit_the_selected_segment() {
        let mut p = project();
        p.zooms = vec![seg(1, 2.0, 4.0)];
        assert!(!apply_zoom_edit(&mut p, None, "scale", 3.0));
        assert!(apply_zoom_edit(&mut p, Some(1), "scale", 9.0));
        assert_eq!(p.zooms[0].scale, MAX_SCALE);
        assert!(apply_zoom_edit(&mut p, Some(1), "follow", 0.0));
        assert_eq!(p.zooms[0].target, ZoomTarget::Point { x: 0.5, y: 0.5 });
        assert!(apply_zoom_edit(&mut p, Some(1), "x", 0.2));
        assert!(apply_zoom_edit(&mut p, Some(1), "y", 1.4));
        assert_eq!(p.zooms[0].target, ZoomTarget::Point { x: 0.2, y: 1.0 });
        assert!(apply_zoom_edit(&mut p, Some(1), "follow", 1.0));
        assert_eq!(p.zooms[0].target, ZoomTarget::Cursor);
        assert!(apply_zoom_edit(&mut p, Some(1), "instant", 1.0));
        assert!(apply_zoom_edit(&mut p, None, "animation", 1.0));
        assert_eq!(p.motion.zoom, ZoomMotion::Smooth);
        assert!(apply_zoom_edit(&mut p, None, "blur", 0.25));
        assert!(!apply_zoom_edit(&mut p, None, "blur", 0.25));
        assert_eq!(p.motion.scope, ZoomScope::Video);
        assert!(apply_zoom_edit(&mut p, None, "scope", 1.0));
        assert_eq!(p.motion.scope, ZoomScope::Frame);
        assert!(!apply_zoom_edit(&mut p, Some(1), "nope", 1.0));
        let m = zoom_model(&p, Some(1), None);
        assert!(m.has_selection && m.follow && m.instant && !m.can_auto);
        assert_eq!((m.animation, m.scope, m.count), (1, 1, 1));
    }

    #[test]
    fn cursor_style_needs_an_editable_track() {
        let mut style = CursorStyle::default();
        assert!(!apply_cursor_edit(&mut style, "mode", 1.0, false));
        assert_eq!(style.mode, CursorMode::Recorded);
        assert!(apply_cursor_edit(&mut style, "mode", 2.0, true));
        assert_eq!(style.mode, CursorMode::Hidden);
        assert!(apply_cursor_edit(&mut style, "size", 10.0, true));
        assert_eq!(style.size, 3.0);
        assert!(apply_cursor_edit(&mut style, "smoothing", 3.0, true));
        assert_eq!(style.smoothing, CursorSmoothing::Smooth);
        assert!(apply_cursor_edit(&mut style, "click-effect", 2.0, true));
        assert_eq!(style.click_effect, ClickEffect::Ripple);
        assert!(apply_cursor_edit(&mut style, "hide-idle", 1.0, true));
        assert!(apply_cursor_edit(&mut style, "always-arrow", 1.0, true));

        let mut baked = CursorTrack {
            version: 1,
            width: 10,
            height: 10,
            samples: vec![snaptern_core::cursor::CursorSample {
                t: 0.0,
                x: 1.0,
                y: 1.0,
                buttons: 0,
                shape: 0,
            }],
            cursor_in_video: true,
        };
        assert!(!can_style_cursor(Some(&baked)));
        assert!(!can_style_cursor(None));
        baked.cursor_in_video = false;
        assert!(can_style_cursor(Some(&baked)));
        let p = project();
        assert!(cursor_model(&p, Some(&baked)).can_style);
        assert!(!cursor_model(&p, None).can_style);
    }

    /// The editor's undo stores whole-project snapshots; a burst of slider edits of one key
    /// is one step, a different key or a pause starts a new one, and restoring the snapshot
    /// brings the zoom lane back exactly.
    #[test]
    fn edits_coalesce_into_undo_steps() {
        let mut c = Coalesce::default();
        let t0 = Instant::now();
        assert!(c.starts_step("scale", t0));
        assert!(!c.starts_step("scale", t0 + Duration::from_millis(100)));
        assert!(c.starts_step("padding", t0 + Duration::from_millis(200)));
        assert!(c.starts_step("padding", t0 + Duration::from_secs(2)));
        // Discrete keys never coalesce.
        assert!(c.starts_step("instant", t0 + Duration::from_secs(2)));
        assert!(c.starts_step("instant", t0 + Duration::from_secs(2)));
        c.reset();
        assert!(c.starts_step("scale", t0 + Duration::from_secs(2)));

        let mut p = project();
        let mut undo = vec![p.clone()];
        add_zoom(&mut p.zooms, 1.0, p.duration).unwrap();
        undo.push(p.clone());
        set_zoom_time(&mut p.zooms, 1, ZoomDrag::End, 0.0, 5.0, 20.0);
        assert_eq!(p.zooms[0].end, 5.0);
        p = undo.pop().unwrap();
        assert_eq!((p.zooms[0].start, p.zooms[0].end), (1.0, 3.0));
        p = undo.pop().unwrap();
        assert!(p.zooms.is_empty());
    }

    #[test]
    fn sidecar_round_trips_and_rejects_other_videos() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("clip.mp4");
        let info = MediaInfo {
            duration: 20.0,
            width: 1920,
            height: 1080,
            ..MediaInfo::default()
        };
        assert!(load_sidecar(&source, &info).is_none());
        let mut p = VideoProject::new(source.clone(), 20.0, 1920, 1080);
        p.zooms = vec![seg(1, 2.0, 4.0)];
        p.backdrop.enabled = true;
        p.cursor.mode = CursorMode::Styled;
        save_sidecar(&p).unwrap();
        assert!(project_sidecar_path(&source).exists());
        assert_eq!(load_sidecar(&source, &info), Some(p.clone()));
        let other = MediaInfo {
            width: 1280,
            ..info.clone()
        };
        assert!(load_sidecar(&source, &other).is_none());
        std::fs::write(project_sidecar_path(&source), b"{ broken").unwrap();
        assert!(load_sidecar(&source, &info).is_none());
    }

    #[test]
    fn canvas_follows_backdrop_crop_and_height() {
        let mut p = project();
        assert_eq!(canvas_size(&p, None), (1920, 1080));
        assert_eq!(canvas_size(&p, Some(720)), (1280, 720));
        assert_eq!(canvas_size(&p, Some(4000)), (1920, 1080));
        p.crop = Some(Rect::new(0.0, 0.0, 1000.0, 1000.0));
        assert_eq!(canvas_size(&p, None), (1000, 1000));
        p.crop = None;
        assert!(set_canvas_preset(&mut p.backdrop, 2));
        assert!(p.backdrop.enabled);
        assert_eq!(canvas_preset(&p.backdrop), 2);
        let (w, h) = canvas_size(&p, None);
        assert!((w as f32 / h as f32 - 9.0 / 16.0).abs() < 0.01, "{w}x{h}");
        assert!(h == 1920 && w % 2 == 0 && h % 2 == 0, "{w}x{h}");
        assert!(set_canvas_preset(&mut p.backdrop, 0));
        assert_eq!(p.backdrop.aspect, None);
        // GIFs keep the usual GIF width.
        p.backdrop.enabled = false;
        let gif = ExportOptions {
            format: snaptern_core::video::VideoFormat::Gif,
            ..ExportOptions::default()
        };
        assert_eq!(export_canvas(&p, &gif), (960, 540));
    }

    #[test]
    fn panel_maps_padding_in_percent_of_the_short_side() {
        let mut b = Backdrop::default();
        assert!(backdrop_ui::apply(&mut b, "padding", 10.0, Some(1080.0)));
        assert_eq!(b.padding, 108.0);
        let m = backdrop_ui::model(&b, Some(1080.0));
        assert!((m.padding - 10.0).abs() < 1e-4 && m.padding_percent);
        assert!(!backdrop_ui::apply(&mut b, "unknown", 1.0, Some(1080.0)));
    }

    #[test]
    fn view_map_round_trips() {
        let map = ViewMap {
            content: Rect::new(0.1, 0.1, 0.8, 0.8),
            visible: Rect::new(0.25, 0.25, 0.5, 0.5),
            crop: Rect::new(0.0, 0.0, 0.5, 1.0),
        };
        let (vx, vy) = map.to_view(0.2, 0.4);
        let (sx, sy) = map.to_source(vx, vy);
        assert!((sx - 0.2).abs() < 1e-5 && (sy - 0.4).abs() < 1e-5);
        assert_eq!(ViewMap::IDENTITY.to_view(0.3, 0.7), (0.3, 0.7));
    }

    /// Backdrop + one zoom through the real compositor and composed export; checks the output
    /// size and that a corner pixel is background, not video.
    #[test]
    fn styled_export_has_canvas_size_and_backdrop() {
        let dir = tempfile::tempdir().unwrap();
        let Some(clip) = super::super::decoder::tests::sample_clip(dir.path()) else {
            eprintln!("skipped: ffmpeg not found");
            return;
        };
        let info = snaptern_media::probe(&clip).unwrap();
        let mut p = VideoProject::new(clip, info.duration, info.width, info.height);
        p.backdrop.enabled = true;
        p.backdrop.padding = 40.0;
        p.backdrop.background = Background::Solid {
            color: Color::rgb(255, 0, 255),
        };
        p.zooms = vec![seg(1, 0.5, 1.5)];
        let output = dir.path().join("styled.mp4");
        let options = ExportOptions::default();
        export_styled(&p, &options, &output, &mut |_| true).unwrap();
        let out = snaptern_media::probe(&output).unwrap();
        assert_eq!((out.width, out.height), canvas_size(&p, None));
        let frame = snaptern_media::extract_frame(&output, 0.2, out.width).unwrap();
        let corner = frame.get_pixel(4, 4).0;
        assert!(
            corner[0] > 200 && corner[1] < 60 && corner[2] > 200,
            "{corner:?}"
        );
    }

    /// A black clip with a cursor track that sits still, then presses at 1.0 s.
    fn cursor_clip(dir: &Path) -> Option<(PathBuf, CursorTrack)> {
        let ffmpeg = snaptern_media::ffmpeg_path()?;
        let clip = dir.join("cursor.mp4");
        let ok = std::process::Command::new(ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("color=c=black:duration=2:size=640x360:rate=30")
            .args(["-pix_fmt", "yuv420p"])
            .arg(&clip)
            .status()
            .ok()?
            .success();
        if !ok {
            return None;
        }
        let sample = |t: f64, buttons: u8| snaptern_core::cursor::CursorSample {
            t,
            x: 320.0,
            y: 180.0,
            buttons,
            shape: 0,
        };
        let track = CursorTrack {
            version: snaptern_core::cursor::CURSOR_TRACK_VERSION,
            width: 640,
            height: 360,
            samples: vec![sample(0.0, 0), sample(1.0, 1), sample(1.1, 0)],
            cursor_in_video: false,
        };
        track
            .save(&snaptern_core::cursor::cursor_track_path(&clip))
            .unwrap();
        Some((clip, track))
    }

    /// Light pixels in a square of `r` around (`x`, `y`).
    fn bright_near(frame: &RgbaImage, x: u32, y: u32, r: u32) -> usize {
        let (w, h) = frame.dimensions();
        let mut n = 0;
        for py in y.saturating_sub(r)..(y + r).min(h) {
            for px in x.saturating_sub(r)..(x + r).min(w) {
                let p = frame.get_pixel(px, py).0;
                if p[0] > 60 && p[1] > 60 && p[2] > 60 {
                    n += 1;
                }
            }
        }
        n
    }

    #[test]
    fn styled_cursor_and_clicks_reach_the_export() {
        let dir = tempfile::tempdir().unwrap();
        let Some((clip, track)) = cursor_clip(dir.path()) else {
            eprintln!("skipped: ffmpeg not found");
            return;
        };
        let info = snaptern_media::probe(&clip).unwrap();
        let mut p = VideoProject::new(clip, info.duration, info.width, info.height);
        p.clicks = track.clicks();
        p.cursor.mode = CursorMode::Styled;
        p.cursor.click_effect = ClickEffect::Ripple;
        p.cursor.size = 2.0;
        let output = dir.path().join("styled.mp4");
        export_styled(&p, &ExportOptions::default(), &output, &mut |_| true).unwrap();
        let before = snaptern_media::extract_frame(&output, 0.5, 640).unwrap();
        let during = snaptern_media::extract_frame(&output, 1.2, 640).unwrap();
        let cursor = bright_near(&before, 330, 200, 30);
        assert!(cursor > 20, "no cursor drawn: {cursor}");
        let ring_before = bright_near(&before, 320, 180, 80) - cursor;
        let ring = bright_near(&during, 320, 180, 80);
        assert!(
            ring > ring_before + 50,
            "no click effect: {ring} vs {ring_before}"
        );
    }

    #[test]
    fn recorded_cursor_clicks_reach_a_styled_export() {
        let dir = tempfile::tempdir().unwrap();
        let Some((clip, track)) = cursor_clip(dir.path()) else {
            eprintln!("skipped: ffmpeg not found");
            return;
        };
        let info = snaptern_media::probe(&clip).unwrap();
        let mut p = VideoProject::new(clip, info.duration, info.width, info.height);
        p.clicks = track.clicks();
        p.cursor.mode = CursorMode::Recorded;
        p.cursor.click_effect = ClickEffect::Ripple;
        p.backdrop.enabled = true;
        p.backdrop.padding = 0.0;
        p.backdrop.corner_radius = 0.0;
        p.backdrop.shadow = 0.0;
        assert!(p.is_styled());
        let output = dir.path().join("recorded.mp4");
        export_styled(&p, &ExportOptions::default(), &output, &mut |_| true).unwrap();
        let out = snaptern_media::probe(&output).unwrap();
        let during = snaptern_media::extract_frame(&output, 1.2, out.width).unwrap();
        let (cx, cy) = (out.width / 2, out.height / 2);
        let ring = bright_near(&during, cx, cy, 80);
        assert!(ring > 50, "no click effect: {ring}");
    }
}
