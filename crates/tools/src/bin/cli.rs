//! `snaptern-cli` — every Snaptern operation from the command line (CLI/MCP agent).
//!
//! Exit codes: 0 ok, 1 error (message on stderr), 2 usage.

use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use snaptern_tools::image_ops::{self, ImageResult};
use snaptern_tools::mcp::tools;
use snaptern_tools::spec::{BackdropSpec, ImageSpec, OverlaySpec};
use snaptern_tools::video_ops::{self, VideoResult};
use std::io::Read;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "snaptern-cli",
    version,
    about = "Snaptern from the command line: screenshots, annotated graphics, OCR and video edits",
    after_help = "SPEC and OVERLAYS arguments take a file path, inline JSON or - for stdin.\n\
        Outputs default to $SNAPTERN_OUTPUT_DIR (else <Pictures>/Snaptern Agent).\n\
        Print a JSON Schema with `snaptern-cli schema NAME`. Docs: docs/AUTOMATION.md"
)]
struct Cli {
    /// Print the result as JSON instead of text.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List connected displays.
    Displays,
    /// List top-level windows (empty on Wayland).
    Windows,
    /// Capture the screen, all displays, a window or a region.
    Screenshot {
        /// screen, all, window or region (default: inferred from --window/--region, else screen).
        target: Option<String>,
        /// Display id (see `displays`).
        #[arg(long)]
        display: Option<u32>,
        /// Window id (see `windows`).
        #[arg(long)]
        window: Option<u32>,
        /// Region X,Y,W,H in logical desktop pixels.
        #[arg(long, value_parser = parse_region)]
        region: Option<[i32; 4]>,
        /// Seconds to wait first.
        #[arg(long)]
        delay: Option<f32>,
        /// No window shadow for window captures.
        #[arg(long)]
        no_shadow: bool,
        /// Annotation spec applied before saving (file, JSON or -).
        #[arg(long)]
        spec: Option<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Screenshot a web page with a local headless Chrome/Chromium/Edge.
    Webpage {
        url: String,
        /// Viewport width in CSS px (default 1440).
        #[arg(long)]
        width: Option<u32>,
        /// Viewport height in CSS px (default 900).
        #[arg(long)]
        height: Option<u32>,
        /// Capture the whole scrollable page.
        #[arg(long)]
        full_page: bool,
        /// Device scale factor (default 2).
        #[arg(long)]
        scale: Option<f32>,
        /// Extra seconds to wait after load.
        #[arg(long)]
        wait: Option<f32>,
        /// Annotation spec applied to the capture (file, JSON or -).
        #[arg(long)]
        spec: Option<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Apply annotations, crop, backdrop and scale from a spec.
    Annotate {
        input: PathBuf,
        /// Spec: file, inline JSON or - for stdin.
        #[arg(long)]
        spec: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Put an image on a gradient backdrop with padding, corners and shadow.
    Beautify {
        input: PathBuf,
        #[command(flatten)]
        backdrop: BackdropArgs,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// List the built-in backdrop presets.
    Presets,
    /// Place several images on one canvas.
    Compose {
        #[arg(required = true, num_args = 1..)]
        inputs: Vec<PathBuf>,
        /// row, column or grid (default row).
        #[arg(long)]
        layout: Option<String>,
        /// Gap between images in px (default 32).
        #[arg(long)]
        gap: Option<f32>,
        #[command(flatten)]
        backdrop: BackdropArgs,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Recognize text (with line boxes).
    Ocr {
        input: PathBuf,
        /// Only lines containing this text (case-insensitive).
        #[arg(long)]
        find: Option<String>,
    },
    /// Hide sensitive text (emails, phone and card numbers…).
    Redact {
        input: PathBuf,
        /// Comma-separated: email, phone, card, iban, ip, url (default: all but url).
        #[arg(long, value_delimiter = ',')]
        kinds: Option<Vec<String>>,
        /// Extra text to hide (repeatable).
        #[arg(long = "text")]
        texts: Vec<String>,
        /// blur, pixelate or redact (default redact).
        #[arg(long)]
        style: Option<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Cut out the subject onto a transparent background.
    RemoveBg {
        input: PathBuf,
        /// fast or quality.
        #[arg(long)]
        quality: Option<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Decode QR codes.
    Qr { input: PathBuf },
    /// WCAG and APCA contrast of two #RRGGBB colors.
    Contrast {
        foreground: String,
        background: String,
    },
    /// Convert images (PNG/JPG/WebP) and .snaptern projects; the extension picks the format.
    Convert {
        input: PathBuf,
        output: PathBuf,
        /// JPG/WebP quality 1-100.
        #[arg(long)]
        quality: Option<u8>,
        /// Longest side in px.
        #[arg(long)]
        max_size: Option<u32>,
    },
    /// Record the screen, a window or a region for a fixed duration (MP4).
    Record {
        /// screen, window or region (default: inferred from --window/--region, else screen).
        target: Option<String>,
        /// Seconds to record.
        #[arg(long, value_parser = parse_time)]
        duration: f64,
        #[arg(long)]
        display: Option<u32>,
        #[arg(long)]
        window: Option<u32>,
        /// Region X,Y,W,H in logical desktop pixels.
        #[arg(long, value_parser = parse_region)]
        region: Option<[i32; 4]>,
        #[arg(long)]
        fps: Option<u32>,
        /// Record the microphone.
        #[arg(long)]
        mic: bool,
        /// Record system audio.
        #[arg(long)]
        system_audio: bool,
        /// Hide the mouse pointer.
        #[arg(long)]
        no_cursor: bool,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Duration, size, frame rate and codec of a video.
    VideoInfo { input: PathBuf },
    /// Trim, cut, add timed overlays and export MP4/WebM/GIF.
    VideoEdit {
        input: PathBuf,
        /// Keep from this time (seconds or [HH:]MM:SS).
        #[arg(long, value_parser = parse_time)]
        start: Option<f64>,
        /// Keep until this time.
        #[arg(long, value_parser = parse_time)]
        end: Option<f64>,
        /// Remove A-B (repeatable), e.g. --cut 4.5-7 --cut 0:12-0:15.
        #[arg(long = "cut", value_parser = parse_cut)]
        cuts: Vec<[f64; 2]>,
        /// Timed overlays: file, inline JSON or - (array, or {"overlays": [...]}).
        #[arg(long)]
        overlays: Option<String>,
        /// mp4, webm or gif (default: from the output extension, else mp4).
        #[arg(long)]
        format: Option<String>,
        /// Output height: source, 2160, 1080, 720, 480.
        #[arg(long)]
        size: Option<String>,
        /// Frames per second (GIF default 15).
        #[arg(long)]
        fps: Option<u32>,
        /// Drop the audio track.
        #[arg(long)]
        mute: bool,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Save one frame of a video as an image.
    Frame {
        input: PathBuf,
        /// Time in seconds or [HH:]MM:SS.
        #[arg(long, value_parser = parse_time)]
        time: f64,
        /// Longest side in px.
        #[arg(long)]
        max_width: Option<u32>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Print the JSON Schema of a tool's parameters or of a spec type (no NAME: list names).
    Schema { name: Option<String> },
    /// Run the MCP server on stdio (same as snaptern-mcp).
    Mcp,
}

#[derive(Args)]
struct BackdropArgs {
    /// Gradient preset (see `presets`).
    #[arg(long)]
    preset: Option<String>,
    /// Custom gradient colors, comma-separated (#RRGGBB); one color = solid.
    #[arg(long, value_delimiter = ',')]
    colors: Option<Vec<String>>,
    /// Gradient angle in degrees (default 135).
    #[arg(long)]
    angle: Option<f32>,
    /// Padding around the image in px.
    #[arg(long)]
    padding: Option<f32>,
    /// Corner radius of the image in px.
    #[arg(long)]
    radius: Option<f32>,
    /// Output aspect ratio, e.g. 16:9, 1:1, 4:5.
    #[arg(long)]
    aspect: Option<String>,
    /// No drop shadow.
    #[arg(long)]
    no_shadow: bool,
}

impl BackdropArgs {
    fn spec(&self) -> Option<BackdropSpec> {
        let spec = BackdropSpec {
            preset: self.preset.clone(),
            colors: self.colors.clone(),
            angle: self.angle,
            padding: self.padding,
            radius: self.radius,
            shadow: self.no_shadow.then_some(false),
            aspect: self.aspect.clone(),
        };
        (spec != BackdropSpec::default()).then_some(spec)
    }
}

fn main() {
    snaptern_tools::mcp::run_worker_if_requested();
    std::panic::set_hook(Box::new(|info| {
        let message = info.payload_as_str().unwrap_or("panic");
        let location = info
            .location()
            .map(|l| format!(" at {}:{}", l.file(), l.line()))
            .unwrap_or_default();
        eprintln!("error: internal error: {message}{location}");
        std::process::exit(1);
    }));
    let cli = Cli::parse();
    if let Err(e) = run(cli) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> anyhow::Result<()> {
    let json = cli.json;
    match cli.command {
        Cmd::Displays => {
            let displays = image_ops::list_displays()?;
            emit(json, &displays, |list| {
                list.iter()
                    .map(|d| {
                        format!(
                            "{}\t{}\t{}x{} at {},{}\tscale {}{}",
                            d.id,
                            d.name,
                            d.width,
                            d.height,
                            d.x,
                            d.y,
                            d.scale_factor,
                            if d.primary { "\tprimary" } else { "" }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        }
        Cmd::Windows => {
            let windows = image_ops::list_windows()?;
            emit(json, &windows, |list| {
                if list.is_empty() {
                    return "no windows (window listing is not available on Wayland)".into();
                }
                list.iter()
                    .map(|w| {
                        format!(
                            "{}\t{} — {}\t{}x{} at {},{}",
                            w.id, w.app_name, w.title, w.width, w.height, w.x, w.y
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        }
        Cmd::Screenshot {
            target,
            display,
            window,
            region,
            delay,
            no_shadow,
            spec,
            output,
        } => {
            let params = image_ops::ScreenshotParams {
                target: infer_target(target, window, region),
                display,
                window,
                region,
                delay,
                shadow: no_shadow.then_some(false),
                spec: spec.as_deref().map(load_json::<ImageSpec>).transpose()?,
                output,
            };
            emit_image(json, &image_ops::screenshot(&params)?)
        }
        Cmd::Webpage {
            url,
            width,
            height,
            full_page,
            scale,
            wait,
            spec,
            output,
        } => {
            let params = image_ops::WebpageParams {
                url,
                width,
                height,
                full_page,
                scale,
                wait,
                spec: spec.as_deref().map(load_json::<ImageSpec>).transpose()?,
                output,
            };
            emit_image(json, &image_ops::capture_webpage(&params)?)
        }
        Cmd::Annotate {
            input,
            spec,
            output,
        } => {
            let params = image_ops::AnnotateParams {
                input,
                spec: load_json(&spec)?,
                output,
            };
            emit_image(json, &image_ops::annotate(&params)?)
        }
        Cmd::Beautify {
            input,
            backdrop,
            output,
        } => {
            let params = image_ops::BeautifyParams {
                input,
                backdrop: backdrop.spec().unwrap_or_default(),
                output,
            };
            emit_image(json, &image_ops::beautify(&params)?)
        }
        Cmd::Presets => emit(json, &image_ops::backdrop_presets(), |p| p.join("\n")),
        Cmd::Compose {
            inputs,
            layout,
            gap,
            backdrop,
            output,
        } => {
            let params = image_ops::ComposeParams {
                inputs,
                layout,
                gap,
                backdrop: backdrop.spec(),
                output,
            };
            emit_image(json, &image_ops::compose(&params)?)
        }
        Cmd::Ocr { input, find } => {
            let finding = find.is_some();
            let result = image_ops::ocr(&image_ops::OcrParams { input, find })?;
            emit(json, &result, |r| {
                if !finding {
                    return r.text.clone();
                }
                if r.lines.is_empty() {
                    return "not found".into();
                }
                r.lines
                    .iter()
                    .map(|l| format!("{}\t{}", rect(l.rect), l.text))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        }
        Cmd::Redact {
            input,
            kinds,
            texts,
            style,
            output,
        } => {
            let params = image_ops::RedactParams {
                input,
                kinds,
                texts,
                style,
                output,
            };
            let result = image_ops::redact(&params)?;
            warn(&result.image.warnings);
            emit(json, &result, |r| {
                let mut out = image_line(&r.image);
                out.push_str(&format!("\nhid {} item(s)", r.hidden.len()));
                for h in &r.hidden {
                    out.push_str(&format!("\n{}\t{}", rect(h.rect), h.text));
                }
                out
            })
        }
        Cmd::RemoveBg {
            input,
            quality,
            output,
        } => {
            let params = image_ops::RemoveBackgroundParams {
                input,
                quality,
                output,
            };
            emit_image(json, &image_ops::remove_background(&params)?)
        }
        Cmd::Qr { input } => {
            let codes = image_ops::decode_qr(&input)?;
            emit(json, &codes, |codes| {
                if codes.is_empty() {
                    return "no QR code found".into();
                }
                codes
                    .iter()
                    .map(|c| format!("{}\t{}", rect(c.rect), c.text))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        }
        Cmd::Contrast {
            foreground,
            background,
        } => {
            let result = image_ops::contrast(&foreground, &background)?;
            emit(json, &result, |r| {
                let pass = |ok: bool| if ok { "pass" } else { "fail" };
                format!(
                    "{:.2}:1  WCAG AA {}  AAA {}  APCA Lc {:.1}",
                    r.ratio,
                    pass(r.wcag_aa),
                    pass(r.wcag_aaa),
                    r.apca_lc
                )
            })
        }
        Cmd::Convert {
            input,
            output,
            quality,
            max_size,
        } => {
            let params = image_ops::ConvertParams {
                input,
                output,
                quality,
                max_size,
            };
            emit_image(json, &image_ops::convert(&params)?)
        }
        Cmd::Record {
            target,
            duration,
            display,
            window,
            region,
            fps,
            mic,
            system_audio,
            no_cursor,
            output,
        } => {
            let params = video_ops::RecordParams {
                target: infer_target(target, window, region),
                display,
                window,
                region,
                duration,
                fps,
                microphone: mic,
                system_audio,
                show_cursor: no_cursor.then_some(false),
                output,
            };
            emit_video(json, &video_ops::record(&params)?)
        }
        Cmd::VideoInfo { input } => {
            let info = video_ops::info(&input)?;
            emit(json, &info, |i| {
                format!(
                    "{}\n{}x{}  {:.2} fps  {:.2} s  {}{}",
                    i.path.display(),
                    i.width,
                    i.height,
                    i.fps,
                    i.duration,
                    i.codec,
                    if i.has_audio { "  audio" } else { "  no audio" }
                )
            })
        }
        Cmd::VideoEdit {
            input,
            start,
            end,
            cuts,
            overlays,
            format,
            size,
            fps,
            mute,
            output,
        } => {
            let overlays = match overlays {
                Some(arg) => load_overlays(&arg)?,
                None => Vec::new(),
            };
            let params = video_ops::EditParams {
                input,
                start,
                end,
                cuts,
                overlays,
                format,
                size,
                fps,
                mute,
                output,
            };
            emit_video(json, &video_ops::edit(&params)?)
        }
        Cmd::Frame {
            input,
            time,
            max_width,
            output,
        } => {
            let params = video_ops::FrameParams {
                input,
                time,
                max_width,
                output,
            };
            emit_image(json, &video_ops::frame(&params)?)
        }
        Cmd::Schema { name } => schema(name.as_deref()),
        Cmd::Mcp => snaptern_tools::mcp::serve_stdio(),
    }
}

/// CLI command names → MCP tool names, for `schema`.
const ALIASES: &[(&str, &str)] = &[
    ("displays", "list_displays"),
    ("windows", "list_windows"),
    ("screenshot", "take_screenshot"),
    ("webpage", "capture_webpage"),
    ("annotate", "annotate_image"),
    ("beautify", "beautify_image"),
    ("presets", "list_backdrop_presets"),
    ("compose", "compose_images"),
    ("ocr", "ocr_image"),
    ("redact", "redact_sensitive"),
    ("remove-bg", "remove_background"),
    ("qr", "decode_qr"),
    ("contrast", "color_contrast"),
    ("convert", "convert_image"),
    ("record", "record_screen"),
    ("video-info", "video_info"),
    ("video-edit", "edit_video"),
    ("frame", "extract_frame"),
];

fn schema(name: Option<&str>) -> anyhow::Result<()> {
    let extras = tools::extra_schemas();
    let Some(name) = name else {
        for tool in tools::TOOLS {
            println!("{}\t{}", tool.name, tool.title);
        }
        for (name, _) in &extras {
            println!("{name}\t(spec type)");
        }
        return Ok(());
    };
    let tool_name = ALIASES
        .iter()
        .find(|(alias, _)| *alias == name)
        .map_or(name, |(_, tool)| tool);
    let schema = match tools::find(tool_name) {
        Some(tool) => (tool.schema)(),
        None => match extras.into_iter().find(|(n, _)| *n == name) {
            Some((_, schema)) => schema,
            None => bail!("no schema named {name:?}; run `snaptern-cli schema` for the list"),
        },
    };
    println!("{}", serde_json::to_string_pretty(&schema)?);
    Ok(())
}

/// Reads JSON from inline text, `-` (stdin) or a file.
fn read_json_arg(arg: &str) -> anyhow::Result<Value> {
    let (text, source) = if arg == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .context("reading stdin")?;
        (text, "stdin".to_owned())
    } else if arg.trim_start().starts_with(['{', '[']) {
        (arg.to_owned(), "inline JSON".to_owned())
    } else {
        let text = std::fs::read_to_string(arg).with_context(|| format!("reading {arg}"))?;
        (text, arg.to_owned())
    };
    serde_json::from_str(&text).with_context(|| format!("invalid JSON in {source}"))
}

fn load_json<T: DeserializeOwned>(arg: &str) -> anyhow::Result<T> {
    let value = read_json_arg(arg)?;
    serde_json::from_value(value)
        .context("spec does not match the format (see `snaptern-cli schema spec`)")
}

fn load_overlays(arg: &str) -> anyhow::Result<Vec<OverlaySpec>> {
    let mut value = read_json_arg(arg)?;
    if let Some(list) = value.get_mut("overlays") {
        value = list.take();
    }
    serde_json::from_value(value)
        .context("overlays do not match the format (see `snaptern-cli schema overlays`)")
}

fn infer_target(target: Option<String>, window: Option<u32>, region: Option<[i32; 4]>) -> String {
    target.unwrap_or_else(|| {
        if window.is_some() {
            "window"
        } else if region.is_some() {
            "region"
        } else {
            "screen"
        }
        .to_owned()
    })
}

fn emit<T: Serialize>(
    json: bool,
    value: &T,
    human: impl FnOnce(&T) -> String,
) -> anyhow::Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(value)?);
    } else {
        let text = human(value);
        if !text.is_empty() {
            println!("{text}");
        }
    }
    Ok(())
}

fn emit_image(json: bool, result: &ImageResult) -> anyhow::Result<()> {
    warn(&result.warnings);
    emit(json, result, image_line)
}

fn emit_video(json: bool, result: &VideoResult) -> anyhow::Result<()> {
    warn(&result.warnings);
    emit(json, result, |r| {
        format!(
            "{}\t{}x{}\t{:.2} s",
            r.path.display(),
            r.width,
            r.height,
            r.duration
        )
    })
}

fn image_line(r: &ImageResult) -> String {
    format!("{}\t{}x{}", r.path.display(), r.width, r.height)
}

fn warn(warnings: &[String]) {
    for w in warnings {
        eprintln!("warning: {w}");
    }
}

fn rect(r: [f32; 4]) -> String {
    format!("{},{},{},{}", r[0], r[1], r[2], r[3])
}

fn parse_region(s: &str) -> Result<[i32; 4], String> {
    let parts: Vec<i32> = s
        .split(',')
        .map(|p| p.trim().parse::<i32>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("expected X,Y,W,H integers, got {s:?}"))?;
    <[i32; 4]>::try_from(parts).map_err(|_| format!("expected X,Y,W,H, got {s:?}"))
}

/// Seconds (`12.5`) or `[HH:]MM:SS[.frac]`.
fn parse_time(s: &str) -> Result<f64, String> {
    let bad = || format!("expected seconds or [HH:]MM:SS, got {s:?}");
    let mut total = 0.0;
    let parts: Vec<&str> = s.trim().split(':').collect();
    if parts.len() > 3 {
        return Err(bad());
    }
    for part in &parts {
        let v: f64 = part.parse().map_err(|_| bad())?;
        if !v.is_finite() || v < 0.0 {
            return Err(bad());
        }
        total = total * 60.0 + v;
    }
    Ok(total)
}

fn parse_cut(s: &str) -> Result<[f64; 2], String> {
    let (a, b) = s
        .split_once('-')
        .ok_or_else(|| format!("expected START-END, got {s:?}"))?;
    let (a, b) = (parse_time(a)?, parse_time(b)?);
    if b <= a {
        return Err(format!("cut end must be after start in {s:?}"));
    }
    Ok([a, b])
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn every_tool_has_a_command() {
        for tool in tools::TOOLS {
            assert!(
                ALIASES.iter().any(|(_, t)| *t == tool.name),
                "{} has no CLI alias",
                tool.name
            );
        }
    }

    #[test]
    fn parses_times_and_cuts() {
        assert_eq!(parse_time("12.5"), Ok(12.5));
        assert_eq!(parse_time("1:05.5"), Ok(65.5));
        assert_eq!(parse_time("1:00:00"), Ok(3600.0));
        assert!(parse_time("x").is_err());
        assert_eq!(parse_cut("4.5-7"), Ok([4.5, 7.0]));
        assert_eq!(parse_cut("0:12-0:15"), Ok([12.0, 15.0]));
        assert!(parse_cut("7-4").is_err());
        assert_eq!(parse_region("10,20,300,200"), Ok([10, 20, 300, 200]));
        assert!(parse_region("10,20").is_err());
    }

    #[test]
    fn overlays_accept_array_or_object() {
        let one = r#"[{"start":0,"end":2,"type":"text","at":[10,10],"text":"Hi"}]"#;
        assert_eq!(load_overlays(one).unwrap().len(), 1);
        let wrapped = format!(r#"{{"overlays": {one}}}"#);
        assert_eq!(load_overlays(&wrapped).unwrap().len(), 1);
    }
}
