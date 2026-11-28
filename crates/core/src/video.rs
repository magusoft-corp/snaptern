//! Video editing model: trim points, cuts and timed markups over a source recording.

use crate::annotation::Annotation;
use crate::cursor_track::Click;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: VideoFormat::Mp4,
            height: None,
            fps: None,
            gif_high_quality: true,
            mute: false,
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
    /// Mouse clicks recorded with the video (from its cursor track).
    #[serde(default)]
    pub clicks: Vec<Click>,
    /// Draw a ripple at every click.
    #[serde(default)]
    pub show_clicks: bool,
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
            clicks: Vec::new(),
            show_clicks: false,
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

    pub fn output_duration(&self) -> f64 {
        self.segments().iter().map(|(s, e)| e - s).sum()
    }

    pub fn is_plain_trim(&self) -> bool {
        self.cuts.is_empty() && self.markups.iter().all(|m| m.hidden) && !self.shows_clicks()
    }

    /// True when click ripples will be drawn.
    pub fn shows_clicks(&self) -> bool {
        self.show_clicks && !self.clicks.is_empty()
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
