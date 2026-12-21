//! Finishing an agent's recording in one FFmpeg pass: amber click rings from the cursor
//! track (where the recorder could not draw them live) and timed blurs over password fields.

use anyhow::{Context, bail};
use image::{Rgba, RgbaImage};
use std::path::Path;
use std::process::Command;

/// How long a ring shows (as the live rings on Wayland).
const RING_SECONDS: f64 = 0.9;
/// The ring is drawn in this many steps (growing, then fading).
const RING_STEPS: usize = 6;
const RING_RGB: [u8; 3] = [255, 184, 0];

/// A blur: `[start, end)` seconds and `[x, y, w, h]` in video pixels.
pub type Blur = (f64, f64, [f32; 4]);

/// One step of the ring (`t` in 0..1 of its life) for a video whose longer side is `long`,
/// centred in a square image; returns the image and its half size.
fn ring_image(t: f32, long: u32) -> (RgbaImage, u32) {
    let scale = (long as f32 / 1280.0).clamp(1.0, 3.0);
    let ease = 1.0 - (1.0 - t) * (1.0 - t);
    let radius = (12.0 + 22.0 * ease) * scale;
    let (half, edge, dot) = (3.0 * scale, 1.5 * scale, 9.0 * scale);
    let fade = if t < 0.4 { 1.0 } else { 1.0 - (t - 0.4) / 0.6 };
    let c = (34.0 * scale + half + edge + 2.0).ceil() as u32;
    let mut img = RgbaImage::new(2 * c, 2 * c);
    for (px, py, p) in img.enumerate_pixels_mut() {
        let d =
            ((px as f32 + 0.5 - c as f32).powi(2) + (py as f32 + 0.5 - c as f32).powi(2)).sqrt();
        let off = (d - radius).abs();
        let ring = (half + 0.5 - off).clamp(0.0, 1.0) * 0.95 * fade;
        let fill = (dot + 0.5 - d).clamp(0.0, 1.0) * 0.45 * fade;
        let dark = (half + edge + 0.5 - off).clamp(0.0, 1.0) * 0.4 * fade;
        let a = ring.max(fill);
        *p = if a > 0.0 {
            let [r, g, b] = RING_RGB;
            Rgba([r, g, b, (a.max(dark) * 255.0).round() as u8])
        } else {
            Rgba([0, 0, 0, (dark * 255.0).round() as u8])
        };
    }
    (img, c)
}

/// The folder of ring images, removed when done.
struct Rings(std::path::PathBuf);
impl Drop for Rings {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The filter graph: inputs 1..=RING_STEPS are the ring steps.
fn graph(clicks: &[(f64, f32, f32)], blurs: &[Blur], size: (u32, u32), half: u32) -> String {
    let mut g = String::new();
    let mut cur = "0:v:0".to_string();
    let mut n = 0;
    let mut next = |g: &mut String, cur: &mut String, chain: String| {
        n += 1;
        g.push_str(
            &chain
                .replace("{in}", cur)
                .replace("{out}", &format!("v{n}")),
        );
        *cur = format!("v{n}");
    };
    for (i, &(a, b, [x, y, w, h])) in blurs.iter().enumerate() {
        let x0 = (x.max(0.0) as u32 / 2 * 2).min(size.0.saturating_sub(2));
        let y0 = (y.max(0.0) as u32 / 2 * 2).min(size.1.saturating_sub(2));
        let w = ((w.ceil() as u32).div_ceil(2) * 2).min(size.0 - x0) / 2 * 2;
        let h = ((h.ceil() as u32).div_ceil(2) * 2).min(size.1 - y0) / 2 * 2;
        // Slivers are no field, and FFmpeg's chroma breaks on them.
        if w < 8 || h < 8 {
            continue;
        }
        // Pixelate, then scale back smoothly (gblur leaves colour lines on small crops).
        let (bw, bh) = ((w / 8).max(1), (h / 8).max(1));
        next(
            &mut g,
            &mut cur,
            format!(
                "[{{in}}]split[bm{i}][bs{i}];[bs{i}]crop={w}:{h}:{x0}:{y0},scale={bw}:{bh}:flags=area,\
                 scale={w}:{h}:flags=bicubic[be{i}];\
                 [bm{i}][be{i}]overlay={x0}:{y0}:enable='between(t,{a:.3},{b:.3})'[{{out}}];"
            ),
        );
    }
    if !clicks.is_empty() {
        for k in 0..RING_STEPS {
            let outs: String = (0..clicks.len()).map(|c| format!("[r{k}_{c}]")).collect();
            g.push_str(&format!("[{}:v]split={}{outs};", k + 1, clicks.len()));
        }
    }
    let step = RING_SECONDS / RING_STEPS as f64;
    for (c, &(t, x, y)) in clicks.iter().enumerate() {
        for k in 0..RING_STEPS {
            let (a, b) = (t + step * k as f64, t + step * (k + 1) as f64);
            let (ox, oy) = (
                x.round() as i64 - half as i64,
                y.round() as i64 - half as i64,
            );
            next(
                &mut g,
                &mut cur,
                format!(
                    "[{{in}}][r{k}_{c}]overlay={ox}:{oy}:eof_action=repeat:\
                     enable='between(t,{a:.3},{b:.3})'[{{out}}];"
                ),
            );
        }
    }
    g.push_str(&format!("[{cur}]format=yuv420p[vout]"));
    g
}

/// Rewrites the `size` video at `path` with `clicks` (seconds, x, y in video pixels) drawn
/// as rings and `blurs` applied. Needs FFmpeg with libx264.
pub fn finish(
    path: &Path,
    size: (u32, u32),
    fps: f64,
    clicks: &[(f64, f32, f32)],
    blurs: &[Blur],
) -> anyhow::Result<()> {
    if clicks.is_empty() && blurs.is_empty() {
        return Ok(());
    }
    if !snaptern_media::encoders::available_encoders().contains("libx264") {
        bail!("FFmpeg has no libx264");
    }
    let ffmpeg = snaptern_media::ffmpeg_path().context("FFmpeg is missing")?;
    let dir = Rings(path.with_extension("rings"));
    std::fs::create_dir_all(&dir.0)?;
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-v", "error", "-y", "-i"]).arg(path);
    let mut half = 0;
    if !clicks.is_empty() {
        for k in 0..RING_STEPS {
            let (img, c) = ring_image((k as f32 + 0.5) / RING_STEPS as f32, size.0.max(size.1));
            half = c;
            let png = dir.0.join(format!("ring{k}.png"));
            img.save(&png)?;
            cmd.arg("-i").arg(png);
        }
    }
    let tmp = path.with_extension("finishing.mp4");
    let graph = graph(clicks, blurs, size, half);
    log::debug!("finishing {}: {graph}", path.display());
    cmd.args(["-filter_complex", &graph])
        .args(["-map", "[vout]", "-map", "0:a?", "-c:a", "copy"])
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "20"])
        .args(["-r", &format!("{fps}"), "-movflags", "+faststart"])
        .arg(&tmp);
    let out = cmd.output()?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp);
        bail!("ffmpeg: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_is_amber_around_an_empty_centre_ring() {
        let (img, c) = ring_image(0.1, 1000);
        let p = |x: u32, y: u32| *img.get_pixel(x, y);
        assert_eq!(p(0, 0)[3], 0);
        let centre = p(c, c);
        assert_eq!(&centre.0[..3], &RING_RGB);
        let r = (12.0 + 22.0 * (1.0 - 0.9f32 * 0.9)).round() as u32;
        assert!(p(c + r, c)[3] > 200);
    }

    #[test]
    fn graph_chains_blurs_then_rings() {
        let g = graph(
            &[(1.0, 100.0, 50.0)],
            &[(0.0, 2.0, [11.0, 21.0, 31.0, 9.0])],
            (640, 480),
            40,
        );
        assert!(
            g.starts_with("[0:v:0]split[bm0][bs0];[bs0]crop=32:10:10:20,scale=4:1:flags=area,")
        );
        assert!(g.contains("[1:v]split=1[r0_0];"));
        assert!(g.contains(
            "[v1][r0_0]overlay=60:10:eof_action=repeat:enable='between(t,1.000,1.150)'[v2];"
        ));
        assert!(g.ends_with("[v7]format=yuv420p[vout]"));
    }
}
