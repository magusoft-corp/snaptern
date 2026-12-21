//! `export`: one video into MP4, WebM, GIF or animated WebP, with trim, speed, size and frame
//! rate — the quick conversions agents need for tickets and READMEs. (`edit_video` does the
//! styled edits.)

use crate::video_ops::VideoResult;
use anyhow::{Context, anyhow, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ExportParams {
    /// Absolute path of the source video.
    pub input: PathBuf,
    /// "mp4", "webm", "gif" or "webp" (animated); default from `output`'s extension, else mp4.
    #[serde(default)]
    pub format: Option<String>,
    /// Keep from this second.
    #[serde(default)]
    pub start: Option<f64>,
    /// Keep until this second.
    #[serde(default)]
    pub end: Option<f64>,
    /// Playback speed, 0.25 to 4 (2 = twice as fast).
    #[serde(default)]
    pub speed: Option<f64>,
    /// Output width in pixels (height follows).
    #[serde(default)]
    pub width: Option<u32>,
    /// Frames per second (default: source for video, 12 for GIF, 15 for WebP).
    #[serde(default)]
    pub fps: Option<u32>,
    /// Drop the sound (GIF and WebP never have any).
    #[serde(default)]
    pub mute: bool,
    /// Absolute output path; default next to the agent outputs.
    #[serde(default)]
    pub output: Option<PathBuf>,
}

fn format_of(params: &ExportParams) -> anyhow::Result<String> {
    let f = match (&params.format, &params.output) {
        (Some(f), _) => f.trim().trim_start_matches('.').to_ascii_lowercase(),
        (None, Some(out)) => out
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp4")
            .to_ascii_lowercase(),
        (None, None) => "mp4".into(),
    };
    match f.as_str() {
        "mp4" | "webm" | "gif" | "webp" => Ok(f),
        "m4v" | "mov" => Ok("mp4".into()),
        other => bail!("unknown format {other:?} (mp4, webm, gif or webp)"),
    }
}

/// `atempo` accepts 0.5–2 per filter: chain them for other speeds.
fn atempo(speed: f64) -> String {
    let mut parts = Vec::new();
    let mut s = speed;
    while s > 2.0 {
        parts.push("atempo=2.0".to_string());
        s /= 2.0;
    }
    while s < 0.5 {
        parts.push("atempo=0.5".to_string());
        s /= 0.5;
    }
    parts.push(format!("atempo={s:.4}"));
    parts.join(",")
}

/// The ffmpeg arguments after the input (filters, codec, output).
fn arguments(
    params: &ExportParams,
    format: &str,
    has_audio: bool,
    out: &Path,
    webp_encoder: &str,
) -> Vec<String> {
    let speed = params.speed.unwrap_or(1.0);
    let mut vf = Vec::new();
    if (speed - 1.0).abs() > 1e-6 {
        vf.push(format!("setpts=PTS/{speed:.4}"));
    }
    let fps = params.fps.or(match format {
        "gif" => Some(12),
        "webp" => Some(15),
        _ => None,
    });
    if let Some(fps) = fps {
        vf.push(format!("fps={fps}"));
    }
    if let Some(w) = params.width {
        let w = if format == "gif" || format == "webp" {
            w
        } else {
            w & !1
        };
        vf.push(format!("scale={w}:-2:flags=lanczos"));
    }
    let mut args: Vec<String> = Vec::new();
    let chain = if vf.is_empty() {
        "null".to_string()
    } else {
        vf.join(",")
    };
    match format {
        "gif" => {
            args.extend([
                "-filter_complex".into(),
                format!(
                    "[0:v]{chain},split[a][b];[a]palettegen=stats_mode=diff[p];\
                     [b][p]paletteuse=dither=sierra2_4a"
                ),
                "-loop".into(),
                "0".into(),
                "-an".into(),
            ]);
        }
        "webp" => {
            args.extend([
                "-vf".into(),
                chain,
                "-c:v".into(),
                webp_encoder.into(),
                "-lossless".into(),
                "0".into(),
                "-q:v".into(),
                "70".into(),
                "-loop".into(),
                "0".into(),
                "-an".into(),
            ]);
        }
        _ => {
            args.extend(["-vf".into(), format!("{chain},format=yuv420p")]);
            if format == "webm" {
                args.extend([
                    "-c:v".into(),
                    "libvpx-vp9".into(),
                    "-crf".into(),
                    "34".into(),
                    "-b:v".into(),
                    "0".into(),
                ]);
            } else {
                args.extend([
                    "-c:v".into(),
                    "libx264".into(),
                    "-preset".into(),
                    "veryfast".into(),
                    "-crf".into(),
                    "23".into(),
                    "-movflags".into(),
                    "+faststart".into(),
                ]);
            }
            if has_audio && !params.mute {
                if (speed - 1.0).abs() > 1e-6 {
                    args.extend(["-af".into(), atempo(speed)]);
                }
                args.extend([
                    "-c:a".into(),
                    if format == "webm" { "libopus" } else { "aac" }.into(),
                ]);
            } else {
                args.push("-an".into());
            }
        }
    }
    args.push(out.display().to_string());
    args
}

pub fn export(params: &ExportParams) -> anyhow::Result<VideoResult> {
    let format = format_of(params)?;
    if !params.input.is_file() {
        bail!("{} does not exist", params.input.display());
    }
    if let Some(s) = params.speed
        && !(s.is_finite() && (0.25..=4.0).contains(&s))
    {
        bail!("speed must be between 0.25 and 4");
    }
    if let Some(w) = params.width
        && !(16..=7680).contains(&w)
    {
        bail!("width must be between 16 and 7680");
    }
    if let Some(f) = params.fps
        && !(1..=120).contains(&f)
    {
        bail!("fps must be between 1 and 120");
    }
    if let (Some(a), Some(b)) = (params.start, params.end)
        && b <= a
    {
        bail!("end must come after start");
    }
    let info = snaptern_media::probe(&params.input)?;
    let out = crate::output_path(params.output.as_deref(), "export", &format)?;
    let ffmpeg = snaptern_media::ffmpeg_path().ok_or_else(|| anyhow!("ffmpeg was not found"))?;
    let mut input: Vec<String> = vec!["-hide_banner".into(), "-nostdin".into(), "-y".into()];
    if let Some(s) = params.start.filter(|s| *s > 0.0) {
        input.extend(["-ss".into(), format!("{s:.3}")]);
    }
    if let Some(e) = params.end {
        input.extend(["-to".into(), format!("{e:.3}")]);
    }
    input.extend(["-i".into(), params.input.display().to_string()]);
    let run = |encoder: &str| -> anyhow::Result<()> {
        let mut args = input.clone();
        args.extend(arguments(params, &format, info.has_audio, &out, encoder));
        let o = std::process::Command::new(&ffmpeg)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .output()
            .context("running ffmpeg")?;
        if o.status.success() {
            return Ok(());
        }
        let err = String::from_utf8_lossy(&o.stderr);
        let tail: Vec<&str> = err.lines().rev().take(4).collect();
        bail!(
            "ffmpeg failed: {}",
            tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
        )
    };
    if format == "webp" {
        run("libwebp_anim").or_else(|_| run("libwebp"))?;
    } else {
        run("")?;
    }
    let (width, height, duration) = match snaptern_media::probe(&out) {
        Ok(i) => (i.width, i.height, i.duration),
        // Animated WebP isn't always readable back; report what we know.
        Err(_) => (params.width.unwrap_or(info.width), 0, 0.0),
    };
    Ok(VideoResult {
        path: out,
        width,
        height,
        duration,
        credits: None,
        chapters: None,
        subtitles: Vec::new(),
        warnings: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_filters() {
        let p = ExportParams {
            output: Some("/x/a.GIF".into()),
            ..Default::default()
        };
        assert_eq!(format_of(&p).unwrap(), "gif");
        assert!(
            format_of(&ExportParams {
                format: Some("avi".into()),
                ..Default::default()
            })
            .is_err()
        );
        assert_eq!(atempo(4.0), "atempo=2.0,atempo=2.0000");
        assert_eq!(atempo(0.25), "atempo=0.5,atempo=0.5000");
        let args = arguments(
            &ExportParams {
                speed: Some(2.0),
                width: Some(641),
                ..Default::default()
            },
            "mp4",
            true,
            Path::new("/o.mp4"),
            "",
        );
        let joined = args.join(" ");
        assert!(
            joined.contains("setpts=PTS/2.0000,scale=640:-2"),
            "{joined}"
        );
        assert!(joined.contains("atempo=2.0000"));
        let gif = arguments(
            &ExportParams::default(),
            "gif",
            true,
            Path::new("/o.gif"),
            "",
        )
        .join(" ");
        assert!(gif.contains("fps=12") && gif.contains("palettegen") && gif.contains("-an"));
    }
}
