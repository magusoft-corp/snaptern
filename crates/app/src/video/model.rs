//! Pure helpers of the video editor: time formatting, playback ranges, markup scaling,
//! timeline lanes and the small images the timeline needs. No window required.

use image::RgbaImage;
use snaptern_core::video::VideoProject;
use snaptern_core::{Annotation, AnnotationId, Color, Point, Rect, Shape};
use std::collections::HashMap;

/// `0:03.4`, `12:05.0`, `1:02:03` (tenths are dropped from one hour on).
pub fn format_time(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u64;
    let (h, m, s, d) = (
        tenths / 36000,
        tenths / 600 % 60,
        tenths / 10 % 60,
        tenths % 10,
    );
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}.{d}")
    }
}

/// Playback rate label: `1×`, `1.5×`, `−2×` (backwards).
pub fn format_rate(rate: f64) -> String {
    let sign = if rate < 0.0 { "−" } else { "" };
    format!("{sign}{}×", (rate.abs() * 100.0).round() / 100.0)
}

/// Approximate file size: `850 KB`, `12 MB`, `1.4 GB`.
pub fn format_size(bytes: f64) -> String {
    let mb = bytes / 1e6;
    if mb < 1.0 {
        format!("{} KB", ((bytes / 1e3).round() as u64).max(1))
    } else if mb < 10.0 {
        format!("{:.1} MB", mb)
    } else if mb < 1000.0 {
        format!("{} MB", mb.round() as u64)
    } else {
        format!("{:.1} GB", mb / 1000.0)
    }
}

/// Ruler labels: `0:05`, `1:30`, `1:02:00`.
fn format_tick(seconds: f64) -> String {
    let total = seconds.round() as u64;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Evenly spaced ruler ticks, at most a dozen, on round numbers of seconds.
pub fn ticks(duration: f64) -> Vec<(f64, String)> {
    if duration <= 0.0 {
        return Vec::new();
    }
    const STEPS: [f64; 13] = [
        1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0,
    ];
    let step = STEPS
        .iter()
        .copied()
        .find(|step| duration / step <= 12.0)
        .unwrap_or_else(|| (duration / 12.0 / 3600.0).ceil() * 3600.0);
    let mut out = Vec::new();
    let mut t = 0.0;
    // Leave room for the last label before the end of the track.
    while t <= duration - step * 0.35 || t == 0.0 {
        out.push((t, format_tick(t)));
        t += step;
    }
    out
}

/// The kept segments still ahead of `position`; playback restarts from the beginning when
/// the playhead is at (or past) the end.
pub fn segments_from(project: &VideoProject, position: f64) -> Vec<(f64, f64, f64)> {
    const NEAR_END: f64 = 0.04;
    let all = snaptern_core::motion::rated_segments(project);
    let ahead: Vec<(f64, f64, f64)> = all
        .iter()
        .filter(|(_, end, _)| *end > position + NEAR_END)
        .map(|&(start, end, rate)| (start.max(position), end, rate))
        .collect();
    if ahead.is_empty() { all } else { ahead }
}

/// Scales an annotation from project pixels to a preview of a different size.
pub fn scaled(annotation: &Annotation, s: f32) -> Annotation {
    let p = |p: &Point| Point::new(p.x * s, p.y * s);
    let r = |r: &Rect| Rect::new(r.x * s, r.y * s, r.width * s, r.height * s);
    let shape = match &annotation.shape {
        Shape::Arrow {
            from,
            to,
            control,
            double_headed,
        } => Shape::Arrow {
            from: p(from),
            to: p(to),
            control: control.as_ref().map(p),
            double_headed: *double_headed,
        },
        Shape::Line { from, to } => Shape::Line {
            from: p(from),
            to: p(to),
        },
        Shape::Rect {
            rect,
            corner_radius,
        } => Shape::Rect {
            rect: r(rect),
            corner_radius: corner_radius * s,
        },
        Shape::Ellipse { rect } => Shape::Ellipse { rect: r(rect) },
        Shape::Freehand { points } => Shape::Freehand {
            points: points.iter().map(p).collect(),
        },
        Shape::Highlighter { points } => Shape::Highlighter {
            points: points.iter().map(p).collect(),
        },
        Shape::Text {
            origin,
            text,
            font_size,
            bold,
            align,
            background,
        } => Shape::Text {
            origin: p(origin),
            text: text.clone(),
            font_size: font_size * s,
            bold: *bold,
            align: *align,
            background: *background,
        },
        Shape::Counter {
            center,
            number,
            radius,
        } => Shape::Counter {
            center: p(center),
            number: *number,
            radius: radius * s,
        },
        Shape::Blur { rect, radius } => Shape::Blur {
            rect: r(rect),
            radius: radius * s,
        },
        Shape::Pixelate { rect, block } => Shape::Pixelate {
            rect: r(rect),
            block: block * s,
        },
        Shape::Redact { rect } => Shape::Redact { rect: r(rect) },
        Shape::Spotlight { rect, dim } => Shape::Spotlight {
            rect: r(rect),
            dim: *dim,
        },
        Shape::Magnifier {
            source,
            center,
            radius,
            zoom,
        } => Shape::Magnifier {
            source: p(source),
            center: p(center),
            radius: radius * s,
            zoom: *zoom,
        },
        Shape::Measure { from, to } => Shape::Measure {
            from: p(from),
            to: p(to),
        },
        Shape::Image { image_id, rect } => Shape::Image {
            image_id: *image_id,
            rect: r(rect),
        },
    };
    let mut out = annotation.clone();
    out.shape = shape;
    out.style.width *= s;
    out
}

/// Bounds used for the selection frame; text is measured with the real font.
pub fn selection_bounds(annotation: &Annotation) -> Rect {
    match &annotation.shape {
        Shape::Text {
            origin,
            text,
            font_size,
            bold,
            ..
        } => {
            let (w, h) = snaptern_render::text_size(text, *font_size, *bold);
            Rect::new(origin.x, origin.y, w, h).inflate(font_size * 0.35)
        }
        _ => annotation.bounds(),
    }
}

/// Name of a markup on its timeline bar, and the icon index used by the UI.
pub fn markup_label(shape: &Shape) -> (String, i32) {
    match shape {
        Shape::Arrow { .. } | Shape::Line { .. } => ("Arrow".into(), 1),
        Shape::Rect { .. } | Shape::Ellipse { .. } => ("Rectangle".into(), 2),
        Shape::Text { text, .. } => (text.lines().next().unwrap_or("Text").to_string(), 3),
        Shape::Highlighter { .. } | Shape::Freehand { .. } => ("Highlight".into(), 4),
        Shape::Blur { .. } | Shape::Pixelate { .. } | Shape::Redact { .. } => ("Blur".into(), 5),
        Shape::Counter { number, .. } => (format!("Step {number}"), 6),
        _ => ("Markup".into(), 2),
    }
}

/// Color of a markup's timeline bar.
pub fn markup_tint(annotation: &Annotation) -> Color {
    match &annotation.shape {
        Shape::Text {
            background: Some(background),
            ..
        } => *background,
        Shape::Blur { .. } | Shape::Pixelate { .. } => Color::rgb(0x8E, 0x8E, 0x93),
        _ => annotation.style.stroke,
    }
}

/// Black or white, whichever reads better on `background`.
pub fn ink_on(background: Color) -> Color {
    if background.relative_luminance() > 0.45 {
        Color::BLACK
    } else {
        Color::WHITE
    }
}

/// Lane per markup so that markups overlapping in time never share a lane; a new lane opens
/// whenever all existing ones are busy.
pub fn assign_lanes(markups: &[Annotation]) -> HashMap<AnnotationId, i32> {
    let mut order: Vec<&Annotation> = markups.iter().collect();
    order.sort_by(|a, b| {
        let start = |m: &Annotation| m.time.map_or(0.0, |t| t.start);
        start(a).total_cmp(&start(b)).then(a.id.cmp(&b.id))
    });
    let mut busy_until: Vec<f64> = Vec::new();
    let mut out = HashMap::new();
    for markup in order {
        let (start, end) = markup
            .time
            .map_or((0.0, f64::INFINITY), |t| (t.start, t.end));
        let lane = busy_until
            .iter()
            .position(|until| *until <= start)
            .unwrap_or_else(|| {
                busy_until.push(f64::NEG_INFINITY);
                busy_until.len() - 1
            });
        busy_until[lane] = end;
        out.insert(markup.id, lane as i32);
    }
    out
}

/// Number for a new counter: one more than the highest so far, so numbers never repeat.
pub fn next_counter(markups: &[Annotation]) -> u32 {
    markups
        .iter()
        .filter_map(|m| match m.shape {
            Shape::Counter { number, .. } => Some(number),
            _ => None,
        })
        .max()
        .unwrap_or(0)
        + 1
}

/// Draws `img` (straight alpha) onto the opaque `frame` with its top-left corner at `(x, y)`.
pub fn blend_at(frame: &mut RgbaImage, img: &RgbaImage, x: i64, y: i64) {
    for (ix, iy, p) in img.enumerate_pixels() {
        let a = u32::from(p.0[3]);
        let (fx, fy) = (x + i64::from(ix), y + i64::from(iy));
        if a == 0
            || fx < 0
            || fy < 0
            || fx >= i64::from(frame.width())
            || fy >= i64::from(frame.height())
        {
            continue;
        }
        let dst = frame.get_pixel_mut(fx as u32, fy as u32);
        for c in 0..3 {
            dst.0[c] =
                ((u32::from(p.0[c]) * a + u32::from(dst.0[c]) * (255 - a) + 127) / 255) as u8;
        }
    }
}

/// Draws `overlay` (straight alpha) over the opaque `frame`.
pub fn blend_over(frame: &mut RgbaImage, overlay: &RgbaImage) {
    if frame.dimensions() != overlay.dimensions() {
        return;
    }
    let (dst, _) = frame.as_chunks_mut::<4>();
    let (src, _) = overlay.as_chunks::<4>();
    for (dst, src) in dst.iter_mut().zip(src) {
        let a = u32::from(src[3]);
        if a == 0 {
            continue;
        }
        for c in 0..3 {
            dst[c] = ((u32::from(src[c]) * a + u32::from(dst[c]) * (255 - a) + 127) / 255) as u8;
        }
        dst[3] = 255;
    }
}

/// Seamless diagonal stripes that mark removed ranges on the filmstrip.
pub fn hatch_tile() -> RgbaImage {
    RgbaImage::from_fn(16, 16, |x, y| {
        if (x + y) % 8 < 3 {
            image::Rgba([255, 255, 255, 72])
        } else {
            image::Rgba([0, 0, 0, 0])
        }
    })
}

/// Joins thumbnails side by side into one filmstrip image with rounded ends.
pub fn filmstrip(thumbs: &[RgbaImage]) -> Option<RgbaImage> {
    let height = thumbs.iter().map(|t| t.height()).min()?;
    let width: u32 = thumbs.iter().map(|t| t.width()).sum();
    if width == 0 || height == 0 {
        return None;
    }
    let mut strip = RgbaImage::new(width, height);
    let mut x = 0;
    for thumb in thumbs {
        image::imageops::replace(&mut strip, thumb, i64::from(x), 0);
        x += thumb.width();
    }
    crate::home::round_corners(&mut strip, 8.0);
    Some(strip)
}

/// Number of filmstrip thumbnails that roughly fill a 1140 × 56 pt track.
pub fn filmstrip_count(width: u32, height: u32) -> usize {
    let aspect = width.max(1) as f32 / height.max(1) as f32;
    ((1140.0 / (56.0 * aspect)).ceil() as usize).clamp(4, 40)
}

#[cfg(test)]
mod tests {
    use super::*;
    use snaptern_core::{Style, TimeRange};

    fn markup(id: u64, start: f64, end: f64) -> Annotation {
        let mut a = Annotation::new(
            id,
            Shape::Rect {
                rect: Rect::new(10.0, 20.0, 100.0, 50.0),
                corner_radius: 4.0,
            },
            Style::default(),
        );
        a.time = Some(TimeRange { start, end });
        a
    }

    #[test]
    fn times_are_formatted_like_a_player() {
        assert_eq!(format_time(0.0), "0:00.0");
        assert_eq!(format_time(3.44), "0:03.4");
        assert_eq!(format_time(59.96), "1:00.0");
        assert_eq!(format_time(725.0), "12:05.0");
        assert_eq!(format_time(3723.0), "1:02:03");
        assert_eq!(format_time(-1.0), "0:00.0");
    }

    #[test]
    fn ruler_has_a_readable_number_of_ticks() {
        for duration in [0.4, 3.0, 24.0, 95.0, 600.0, 7200.0, 100_000.0] {
            let t = ticks(duration);
            assert!((1..=13).contains(&t.len()), "{duration}: {}", t.len());
            assert_eq!(t[0], (0.0, "0:00".to_string()));
            assert!(t.iter().all(|(time, _)| *time <= duration));
        }
        assert!(ticks(0.0).is_empty());
        assert_eq!(ticks(24.0)[1].1, "0:02");
    }

    #[test]
    fn playback_skips_cuts_and_restarts_at_the_end() {
        let mut p = VideoProject::new("a.mp4".into(), 20.0, 1920, 1080);
        p.set_trim(2.0, 18.0);
        p.add_cut(8.0, 10.0);
        assert_eq!(
            segments_from(&p, 0.0),
            vec![(2.0, 8.0, 1.0), (10.0, 18.0, 1.0)]
        );
        assert_eq!(
            segments_from(&p, 5.0),
            vec![(5.0, 8.0, 1.0), (10.0, 18.0, 1.0)]
        );
        assert_eq!(segments_from(&p, 9.0), vec![(10.0, 18.0, 1.0)]);
        assert_eq!(
            segments_from(&p, 18.0),
            vec![(2.0, 8.0, 1.0), (10.0, 18.0, 1.0)]
        );
        // A speed segment splits the kept range it overlaps.
        p.speeds.push(snaptern_core::video::SpeedSegment {
            start: 12.0,
            end: 14.0,
            rate: 4.0,
        });
        assert_eq!(
            segments_from(&p, 11.0),
            vec![(11.0, 12.0, 1.0), (12.0, 14.0, 4.0), (14.0, 18.0, 1.0)]
        );
    }

    #[test]
    fn scaling_keeps_everything_in_proportion() {
        let a = markup(1, 0.0, 1.0);
        let half = scaled(&a, 0.5);
        assert_eq!(
            half.shape,
            Shape::Rect {
                rect: Rect::new(5.0, 10.0, 50.0, 25.0),
                corner_radius: 2.0
            }
        );
        assert_eq!(half.style.width, a.style.width * 0.5);
        assert_eq!(half.time, a.time);
    }

    #[test]
    fn overlapping_markups_get_their_own_lane() {
        let markups = [
            markup(1, 0.0, 5.0),
            markup(2, 1.0, 4.0),
            markup(3, 5.0, 8.0),
            markup(4, 2.0, 3.0),
        ];
        let lanes = assign_lanes(&markups);
        assert_eq!(lanes[&1], 0);
        assert_eq!(lanes[&2], 1);
        assert_eq!(lanes[&4], 2);
        assert_eq!(lanes[&3], 0);
    }

    #[test]
    fn a_fourth_overlapping_markup_opens_a_lane() {
        let markups = [
            markup(1, 0.0, 5.0),
            markup(2, 0.5, 5.0),
            markup(3, 1.0, 5.0),
            markup(4, 1.5, 5.0),
        ];
        let lanes = assign_lanes(&markups);
        let mut used: Vec<i32> = lanes.values().copied().collect();
        used.sort();
        assert_eq!(used, [0, 1, 2, 3]);
    }

    #[test]
    fn counters_continue_after_a_deletion() {
        let counter = |id, number| {
            Annotation::new(
                id,
                Shape::Counter {
                    center: Point::new(0.0, 0.0),
                    number,
                    radius: 10.0,
                },
                Style::default(),
            )
        };
        assert_eq!(next_counter(&[]), 1);
        // 1, 2, 3 drawn, then 1 deleted: the next one is 4, not a second 3.
        assert_eq!(next_counter(&[counter(2, 2), counter(3, 3)]), 4);
    }

    #[test]
    fn rates_and_sizes_read_naturally() {
        assert_eq!(format_rate(1.0), "1×");
        assert_eq!(format_rate(1.5), "1.5×");
        assert_eq!(format_rate(-2.0), "−2×");
        assert_eq!(format_size(850_000.0), "850 KB");
        assert_eq!(format_size(4_240_000.0), "4.2 MB");
        assert_eq!(format_size(123_400_000.0), "123 MB");
        assert_eq!(format_size(1_400_000_000.0), "1.4 GB");
    }

    #[test]
    fn blending_at_an_offset_clips_to_the_frame() {
        let mut frame = RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 255]));
        let dot = RgbaImage::from_pixel(2, 2, image::Rgba([255, 255, 255, 255]));
        blend_at(&mut frame, &dot, 3, -1);
        assert_eq!(frame.get_pixel(3, 0).0, [255, 255, 255, 255]);
        assert_eq!(frame.get_pixel(2, 0).0, [0, 0, 0, 255]);
        assert_eq!(frame.get_pixel(3, 1).0, [0, 0, 0, 255]);
    }

    #[test]
    fn blending_respects_alpha() {
        let mut frame = RgbaImage::from_pixel(2, 1, image::Rgba([0, 0, 0, 255]));
        let mut overlay = RgbaImage::new(2, 1);
        overlay.put_pixel(0, 0, image::Rgba([255, 255, 255, 255]));
        overlay.put_pixel(1, 0, image::Rgba([255, 255, 255, 0]));
        blend_over(&mut frame, &overlay);
        assert_eq!(frame.get_pixel(0, 0).0, [255, 255, 255, 255]);
        assert_eq!(frame.get_pixel(1, 0).0, [0, 0, 0, 255]);
    }

    #[test]
    fn filmstrip_joins_thumbnails() {
        let thumbs = vec![RgbaImage::new(40, 20), RgbaImage::new(40, 20)];
        assert_eq!(filmstrip(&thumbs).unwrap().dimensions(), (80, 20));
        assert!(filmstrip(&[]).is_none());
        assert_eq!(filmstrip_count(1920, 1080), 12);
    }
}
