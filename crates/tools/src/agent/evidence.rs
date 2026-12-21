//! `snaptern evidence`: turns an agent's screenshots and recordings into a numbered set of
//! files, one `clip.mp4` walking through every step, and a Markdown summary to paste under a
//! Jira or GitHub issue. Everything stays local; nothing is uploaded.

use anyhow::{Context, anyhow, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// One step: a screenshot or a recording (or both) with a title and a note.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Step {
    /// Short title ("Open the login page").
    pub title: String,
    /// What happened or what to look at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// An image file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<PathBuf>,
    /// A video file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<PathBuf>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Steps {
    /// Title of the summary ("Checkout fails after login").
    #[serde(default)]
    pub title: Option<String>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EvidenceParams {
    /// The steps inline (or use `steps_file`).
    #[serde(default)]
    pub steps: Option<Steps>,
    /// A JSON file with `{"title": …, "steps": [...]}` or just the array of steps.
    #[serde(default)]
    pub steps_file: Option<PathBuf>,
    /// Absolute output folder (created).
    pub out: PathBuf,
    /// Seconds each screenshot shows in clip.mp4 (default 2.5; 0 leaves screenshots out).
    #[serde(default)]
    pub still_secs: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EvidenceResult {
    pub dir: PathBuf,
    /// The numbered files, in order.
    pub files: Vec<PathBuf>,
    /// The walkthrough video (absent when there is nothing to show).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<PathBuf>,
    /// summary.md
    pub summary: PathBuf,
    /// The summary's text, ready to paste.
    pub markdown: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

pub fn load_steps(path: &Path) -> anyhow::Result<Steps> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    parse_steps(&text).with_context(|| format!("in {}", path.display()))
}

pub fn parse_steps(text: &str) -> anyhow::Result<Steps> {
    let value: serde_json::Value = serde_json::from_str(text)?;
    if value.is_array() {
        Ok(Steps {
            title: None,
            steps: serde_json::from_value(value)?,
        })
    } else {
        Ok(serde_json::from_value(value)?)
    }
}

/// `"Click Sign in!"` → `click-sign-in`.
fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.to_lowercase().chars() {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 40 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { "step".into() } else { out }
}

fn ext(path: &Path, default: &str) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_else(|| default.to_string())
}

/// Where a clip segment comes from.
enum Segment {
    Video(PathBuf),
    Still(PathBuf),
}

pub fn build(params: &EvidenceParams) -> anyhow::Result<EvidenceResult> {
    let steps = match (&params.steps, &params.steps_file) {
        (Some(s), None) => s.clone(),
        (None, Some(f)) => load_steps(f)?,
        (Some(_), Some(_)) => bail!("pass either steps or steps_file, not both"),
        (None, None) => bail!("no steps given"),
    };
    if steps.steps.is_empty() {
        bail!("there are no steps");
    }
    if !params.out.is_absolute() {
        bail!("the output folder must be an absolute path");
    }
    let still = params.still_secs.unwrap_or(2.5);
    if !(still.is_finite() && (0.0..=30.0).contains(&still)) {
        bail!("still_secs must be between 0 and 30");
    }
    std::fs::create_dir_all(&params.out)
        .with_context(|| format!("creating {}", params.out.display()))?;
    let mut files = Vec::new();
    let mut segments = Vec::new();
    let mut warnings = Vec::new();
    let mut md = String::new();
    let title = steps.title.clone().unwrap_or_else(|| "Evidence".into());
    md.push_str(&format!("### {title}\n\n"));
    let width = steps.steps.len().to_string().len().max(2);
    for (i, step) in steps.steps.iter().enumerate() {
        let n = format!("{:0width$}", i + 1);
        let name = format!("{n}-{}", slug(&step.title));
        md.push_str(&format!("{}. **{}**", i + 1, step.title.trim()));
        if let Some(note) = step.note.as_deref().filter(|n| !n.trim().is_empty()) {
            md.push_str(&format!(" — {}", note.trim()));
        }
        md.push('\n');
        let mut copy = |src: &Path, default_ext: &str, suffix: &str| -> anyhow::Result<PathBuf> {
            if !src.is_file() {
                bail!("step {}: {} does not exist", i + 1, src.display());
            }
            let dest = params
                .out
                .join(format!("{name}{suffix}.{}", ext(src, default_ext)));
            if dest != src {
                std::fs::copy(src, &dest)
                    .with_context(|| format!("copying {} to {}", src.display(), dest.display()))?;
            }
            files.push(dest.clone());
            Ok(dest)
        };
        let both = step.screenshot.is_some() && step.recording.is_some();
        if let Some(shot) = &step.screenshot {
            let dest = copy(shot, "png", "")?;
            let file = dest.file_name().unwrap_or_default().to_string_lossy();
            md.push_str(&format!("   ![{file}]({file})\n"));
            if still > 0.0 {
                segments.push(Segment::Still(dest));
            }
        }
        if let Some(video) = &step.recording {
            let dest = copy(video, "mp4", if both { "-clip" } else { "" })?;
            let file = dest.file_name().unwrap_or_default().to_string_lossy();
            let length = snaptern_media::probe(&dest)
                .map(|i| format!(" ({:.1} s)", i.duration))
                .unwrap_or_default();
            md.push_str(&format!("   [{file}]({file}){length}\n"));
            segments.push(Segment::Video(dest));
        }
        if step.screenshot.is_none() && step.recording.is_none() {
            warnings.push(format!("step {} has no screenshot or recording", i + 1));
        }
    }
    let clip = if segments.is_empty() {
        None
    } else {
        let clip = params.out.join("clip.mp4");
        match stitch(&segments, still, &clip) {
            Ok(()) => {
                let length = snaptern_media::probe(&clip)
                    .map(|i| format!(" ({:.1} s)", i.duration))
                    .unwrap_or_default();
                md.push_str(&format!(
                    "\nAll steps in one video: [clip.mp4](clip.mp4){length}\n"
                ));
                Some(clip)
            }
            Err(e) => {
                warnings.push(format!("clip.mp4 was not made: {e:#}"));
                None
            }
        }
    };
    md.push_str(&format!(
        "\n<sub>Captured with Snaptern {} on {}.</sub>\n",
        env!("CARGO_PKG_VERSION"),
        super::policy::now_rfc3339()
    ));
    let summary = params.out.join("summary.md");
    std::fs::write(&summary, &md).with_context(|| format!("writing {}", summary.display()))?;
    Ok(EvidenceResult {
        dir: params.out.clone(),
        files,
        clip,
        summary,
        markdown: md,
        warnings,
    })
}

/// Concatenates videos and stills (shown `still` seconds) into one H.264 MP4, each scaled
/// and letterboxed onto one canvas.
fn stitch(segments: &[Segment], still: f64, out: &Path) -> anyhow::Result<()> {
    let ffmpeg = snaptern_media::ffmpeg_path().ok_or_else(|| anyhow!("ffmpeg was not found"))?;
    // Canvas: the largest input, at most 1920 wide, even sizes.
    let (mut w, mut h) = (0u32, 0u32);
    for s in segments {
        let (sw, sh) = match s {
            Segment::Video(p) => snaptern_media::probe(p)
                .map(|i| (i.width, i.height))
                .unwrap_or((0, 0)),
            Segment::Still(p) => image::image_dimensions(p).unwrap_or((0, 0)),
        };
        w = w.max(sw);
        h = h.max(sh);
    }
    if w == 0 || h == 0 {
        bail!("no readable input");
    }
    if w > 1920 {
        h = (h as f64 * 1920.0 / w as f64).round() as u32;
        w = 1920;
    }
    let (w, h) = (w & !1, h & !1);
    let mut args: Vec<String> = vec!["-hide_banner".into(), "-nostdin".into(), "-y".into()];
    for s in segments {
        match s {
            Segment::Video(p) => {
                args.extend(["-i".into(), p.display().to_string()]);
            }
            Segment::Still(p) => {
                args.extend([
                    "-loop".into(),
                    "1".into(),
                    "-framerate".into(),
                    "30".into(),
                    "-t".into(),
                    format!("{still}"),
                    "-i".into(),
                    p.display().to_string(),
                ]);
            }
        }
    }
    let mut filter = String::new();
    for i in 0..segments.len() {
        filter.push_str(&format!(
            "[{i}:v]scale={w}:{h}:force_original_aspect_ratio=decrease,\
             pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=0x111318,setsar=1,fps=30,format=yuv420p[v{i}];"
        ));
    }
    for i in 0..segments.len() {
        filter.push_str(&format!("[v{i}]"));
    }
    filter.push_str(&format!("concat=n={}:v=1:a=0[out]", segments.len()));
    args.extend([
        "-filter_complex".into(),
        filter,
        "-map".into(),
        "[out]".into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "veryfast".into(),
        "-crf".into(),
        "23".into(),
        "-movflags".into(),
        "+faststart".into(),
        out.display().to_string(),
    ]);
    let output = std::process::Command::new(ffmpeg)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .output()
        .context("running ffmpeg")?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let tail: Vec<&str> = err.lines().rev().take(6).collect();
        bail!(
            "ffmpeg failed: {}",
            tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_and_step_files() {
        assert_eq!(slug("Click “Sign in”!"), "click-sign-in");
        assert_eq!(slug("!!!"), "step");
        let s = parse_steps(r#"[{"title":"A","screenshot":"/x.png"}]"#).unwrap();
        assert_eq!(s.steps.len(), 1);
        let s =
            parse_steps(r#"{"title":"Bug","steps":[{"title":"B","recording":"/v.mp4"}]}"#).unwrap();
        assert_eq!(s.title.as_deref(), Some("Bug"));
    }

    #[test]
    fn builds_a_numbered_set_and_summary() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("in.png");
        image::RgbaImage::from_pixel(64, 48, image::Rgba([200, 30, 30, 255]))
            .save(&src)
            .unwrap();
        let out = dir.path().join("evidence");
        let r = build(&EvidenceParams {
            steps: Some(Steps {
                title: Some("Login fails".into()),
                steps: vec![
                    Step {
                        title: "Open the login page".into(),
                        screenshot: Some(src.clone()),
                        ..Default::default()
                    },
                    Step {
                        title: "Error shown".into(),
                        note: Some("red banner".into()),
                        screenshot: Some(src),
                        ..Default::default()
                    },
                ],
            }),
            steps_file: None,
            out: out.clone(),
            still_secs: Some(0.5),
        })
        .unwrap();
        assert_eq!(r.files[0], out.join("01-open-the-login-page.png"));
        assert!(r.files[1].exists());
        assert!(r.markdown.contains("### Login fails"));
        assert!(r.markdown.contains("2. **Error shown** — red banner"));
        assert!(
            r.markdown
                .contains("![01-open-the-login-page.png](01-open-the-login-page.png)")
        );
        assert!(out.join("summary.md").exists());
        if snaptern_media::ffmpeg_path().is_some() {
            assert!(r.clip.is_some(), "{:?}", r.warnings);
        }
    }
}
