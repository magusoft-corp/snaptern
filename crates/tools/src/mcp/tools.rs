//! The MCP tools: name, description, input schema and how to run each operation.

use crate::agent::{self, Op, RecordStartArgs, ScreenshotArgs};
use crate::{image_ops, spec, video_ops, voice_ops};
use base64::Engine;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

/// Longest side of the preview images returned with results.
pub const PREVIEW_SIZE: u32 = 1024;

/// Parameters of tools that take no arguments.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct NoParams {}

/// A single input file.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct InputParams {
    /// Absolute path of the input file.
    pub input: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ContrastParams {
    /// Text color, `#RRGGBB`.
    pub foreground: String,
    /// Background color, `#RRGGBB`.
    pub background: String,
}

/// What a tool produced: its JSON result and, optionally, a file to preview.
pub struct Output {
    json: Value,
    preview: Preview,
}

enum Preview {
    None,
    Image(PathBuf),
    /// A video and its duration (a frame from the middle is shown).
    Video(PathBuf, f64),
}

pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub read_only: bool,
    pub open_world: bool,
    pub schema: fn() -> Value,
    run: fn(Value) -> anyhow::Result<Output>,
}

impl Tool {
    /// The `tools/list` entry.
    pub fn describe(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "inputSchema": (self.schema)(),
            "annotations": {
                "title": self.title,
                "readOnlyHint": self.read_only,
                "destructiveHint": false,
                "openWorldHint": self.open_world,
            },
        })
    }
}

/// JSON Schema of a params type, as used for an MCP `inputSchema`.
pub fn schema<P: JsonSchema>() -> Value {
    let mut value = serde_json::to_value(schemars::schema_for!(P)).unwrap_or_default();
    compact(&mut value);
    if let Some(obj) = value.as_object_mut() {
        obj.remove("$schema");
        obj.entry("type").or_insert_with(|| json!("object"));
        if obj.get("type") == Some(&json!("object")) {
            obj.entry("properties").or_insert_with(|| json!({}));
        }
    }
    value
}

/// Drops schema noise that costs agents context without guiding them: `"default": null`,
/// Rust number formats (`float`, `uint32`, …; the `minimum` stays) and `null` in the types
/// of optional fields (omitting a field is the way to leave it unset).
fn compact(value: &mut Value) {
    match value {
        Value::Object(obj) => {
            if obj.get("default") == Some(&Value::Null) {
                obj.remove("default");
            }
            if obj.get("format").and_then(Value::as_str).is_some_and(|f| {
                f == "float" || f == "double" || f.starts_with("int") || f.starts_with("uint")
            }) {
                obj.remove("format");
            }
            if let Some(Value::Array(types)) = obj.get_mut("type") {
                types.retain(|t| t != "null");
                if types.len() == 1 {
                    let only = types.remove(0);
                    obj.insert("type".into(), only);
                }
            }
            for key in ["anyOf", "oneOf"] {
                if let Some(Value::Array(options)) = obj.get_mut(key) {
                    options.retain(|o| o.get("type") != Some(&json!("null")));
                    if options.len() == 1 && obj.len() <= 2 {
                        let only = obj
                            .get_mut(key)
                            .and_then(|o| o.as_array_mut())
                            .map(|o| o.remove(0));
                        obj.remove(key);
                        if let Some(Value::Object(inner)) = only {
                            for (k, v) in inner {
                                obj.entry(k).or_insert(v);
                            }
                        }
                    }
                }
            }
            obj.values_mut().for_each(compact);
        }
        Value::Array(items) => items.iter_mut().for_each(compact),
        _ => {}
    }
}

/// Deserializes tool arguments, rejecting unknown top-level fields (a misspelled field would
/// otherwise be ignored silently).
pub fn parse<P: DeserializeOwned + JsonSchema>(args: Value) -> anyhow::Result<P> {
    let args = if args.is_null() { json!({}) } else { args };
    let Some(obj) = args.as_object() else {
        anyhow::bail!("invalid arguments: expected a JSON object, got {args}");
    };
    let schema = schema::<P>();
    if let Some(props) = schema.get("properties").and_then(Value::as_object) {
        let unknown: Vec<&str> = obj
            .keys()
            .filter(|k| !props.contains_key(*k))
            .map(String::as_str)
            .collect();
        if !unknown.is_empty() {
            let mut known: Vec<&str> = props.keys().map(String::as_str).collect();
            known.sort_unstable();
            anyhow::bail!(
                "invalid arguments: unknown field(s) {}; expected {}",
                unknown.join(", "),
                if known.is_empty() {
                    "no arguments".to_owned()
                } else {
                    known.join(", ")
                }
            );
        }
    }
    serde_json::from_value(args).map_err(|e| anyhow::anyhow!("invalid arguments: {e}"))
}

fn plain(value: impl Serialize) -> anyhow::Result<Output> {
    Ok(Output {
        json: serde_json::to_value(value)?,
        preview: Preview::None,
    })
}

fn image(result: image_ops::ImageResult) -> anyhow::Result<Output> {
    let path = result.path.clone();
    Ok(Output {
        json: serde_json::to_value(result)?,
        preview: Preview::Image(path),
    })
}

fn video(result: video_ops::VideoResult) -> anyhow::Result<Output> {
    let preview = Preview::Video(result.path.clone(), result.duration);
    Ok(Output {
        json: serde_json::to_value(result)?,
        preview,
    })
}

/// Sends a request to the running Snaptern (started in the tray when needed). Errors keep
/// their stable code so agents can react (`permission_required`, `target_not_found`, `busy`…).
fn agent_call(op: Op) -> anyhow::Result<Value> {
    agent::client::request(op).map_err(|e| {
        let mut message = format!("{}: {}", e.code.as_str(), e.message);
        if let Some(hint) = &e.hint {
            message.push_str(&format!("\nhint: {hint}"));
        }
        anyhow::anyhow!(message)
    })
}

/// `screenshot` tool input.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AgentScreenshotParams {
    /// What to capture: `screen` / `screen:N`, `window:"<title regex>"`, `window-id:N`,
    /// `app:<name>` or `rect:x,y,w,h` (see list_targets).
    pub target: String,
    /// Absolute output path (.png, .jpg, .webp…); default: the Snaptern output folder.
    #[serde(default)]
    pub out: Option<PathBuf>,
    /// Drop shadow around window captures.
    #[serde(default)]
    pub shadow: bool,
}

/// `record_start` tool input.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AgentRecordParams {
    /// Same forms as for `screenshot`.
    pub target: String,
    /// Absolute output path (.mp4); default: the Snaptern output folder.
    #[serde(default)]
    pub out: Option<PathBuf>,
    /// Frames per second (default 30).
    #[serde(default)]
    pub fps: Option<u32>,
    /// Draw a ring at every mouse click.
    #[serde(default)]
    pub show_clicks: bool,
    /// Stop by itself after this many seconds (default 120, at most 3600).
    #[serde(default)]
    pub max_secs: Option<f64>,
}

/// `record_stop` / `record_status` input.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct AgentIdParams {
    /// Recording id from record_start; may be omitted when only one runs.
    #[serde(default)]
    pub id: Option<String>,
}

pub static TOOLS: &[Tool] = &[
    Tool {
        name: "list_targets",
        title: "List capture targets",
        description: "Screens and windows you may capture, each with a ready `target` string \
            for screenshot and record_start (e.g. `window:\"^Pull request\"`, `app:chrome`, \
            `screen:0`), title, app and bounds. Windows the user's policy denies are marked \
            `allowed: false`.",
        read_only: true,
        open_world: false,
        schema: schema::<NoParams>,
        run: |a| {
            parse::<NoParams>(a)?;
            plain(agent_call(Op::ListTargets)?)
        },
    },
    Tool {
        name: "screenshot",
        title: "Screenshot",
        description: "Saves a screenshot of a screen, a window (by title regex, app or id) or \
            a rectangle without any dialog and returns its absolute `path`. Password fields \
            are blurred by default. Fails fast with `permission_required` (and a one-line \
            instruction for the user) when access was never granted.",
        read_only: false,
        open_world: false,
        schema: schema::<AgentScreenshotParams>,
        run: |a| {
            let p: AgentScreenshotParams = parse(a)?;
            let json = agent_call(Op::Screenshot(ScreenshotArgs {
                target: p.target,
                out: p.out,
                shadow: p.shadow,
            }))?;
            let preview = json["path"].as_str().map(PathBuf::from);
            Ok(Output {
                json,
                preview: preview.map_or(Preview::None, Preview::Image),
            })
        },
    },
    Tool {
        name: "record_start",
        title: "Start recording",
        description: "Starts recording a screen, window or rectangle to MP4 and returns at \
            once with `{id, path}`; the user sees a recording indicator. Do the steps to show, \
            then call record_stop. `show_clicks` draws a ring at each click. Stops by itself \
            after `max_secs` (default 120).",
        read_only: false,
        open_world: false,
        schema: schema::<AgentRecordParams>,
        run: |a| {
            let p: AgentRecordParams = parse(a)?;
            plain(agent_call(Op::RecordStart(RecordStartArgs {
                target: p.target,
                out: p.out,
                fps: p.fps,
                show_clicks: p.show_clicks,
                max_secs: p.max_secs,
            }))?)
        },
    },
    Tool {
        name: "record_stop",
        title: "Stop recording",
        description: "Stops a recording and returns `{path, duration, size}` once the MP4 is \
            finished.",
        read_only: false,
        open_world: false,
        schema: schema::<AgentIdParams>,
        run: |a| {
            let p: AgentIdParams = parse(a)?;
            plain(agent_call(Op::RecordStop { id: p.id })?)
        },
    },
    Tool {
        name: "record_status",
        title: "Recording status",
        description: "Running and finished agent recordings with id, state, path and elapsed \
            seconds.",
        read_only: true,
        open_world: false,
        schema: schema::<AgentIdParams>,
        run: |a| {
            let p: AgentIdParams = parse(a)?;
            plain(agent_call(Op::RecordStatus { id: p.id })?)
        },
    },
    Tool {
        name: "list_displays",
        title: "List displays",
        description: "Connected displays with their id, position, size (logical px) and scale \
            factor. Use an id as `display` for take_screenshot or record_screen.",
        read_only: true,
        open_world: false,
        schema: schema::<NoParams>,
        run: |a| {
            parse::<NoParams>(a)?;
            plain(json!({ "displays": image_ops::list_displays()? }))
        },
    },
    Tool {
        name: "list_windows",
        title: "List windows",
        description: "Top-level windows with id, title, app name and bounds. Use an id as \
            `window` for take_screenshot or record_screen. Empty on Wayland.",
        read_only: true,
        open_world: false,
        schema: schema::<NoParams>,
        run: |a| {
            parse::<NoParams>(a)?;
            plain(json!({ "windows": image_ops::list_windows()? }))
        },
    },
    Tool {
        name: "take_screenshot",
        title: "Take screenshot",
        description: "Captures the screen, all displays, one window or a region and saves it \
            as PNG/JPG/WebP/AVIF/HEIC/JPEG XL. An optional `spec` (same format as annotate_image) is applied \
            before saving. Needs a graphical session.",
        read_only: false,
        open_world: false,
        schema: schema::<image_ops::ScreenshotParams>,
        run: |a| image(image_ops::screenshot(&parse(a)?)?),
    },
    Tool {
        name: "capture_webpage",
        title: "Capture web page",
        description: "Screenshot of a URL (or file:// page) with a local headless \
            Chrome/Chromium/Edge: set viewport, full_page and scale (default 2x for crisp \
            marketing images). The cleanest source for product graphics. An optional `spec` is \
            applied to the capture.",
        read_only: false,
        open_world: true,
        schema: schema::<image_ops::WebpageParams>,
        run: |a| image(image_ops::capture_webpage(&parse(a)?)?),
    },
    Tool {
        name: "annotate_image",
        title: "Annotate image",
        description: "Applies a spec to an image: annotations (arrow, line, rect, ellipse, \
            highlight, freehand, text, step, blur, pixelate, redact, spotlight, magnify, image), \
            then crop, backdrop and scale. Points/rects are pixel coordinates or text targets \
            like {\"text\": \"Pricing\"} found by OCR. Returns the output path and a preview.",
        read_only: false,
        open_world: false,
        schema: schema::<image_ops::AnnotateParams>,
        run: |a| image(image_ops::annotate(&parse(a)?)?),
    },
    Tool {
        name: "beautify_image",
        title: "Beautify image",
        description: "Places an image on a backdrop with padding, rounded corners and shadow, \
            optionally at a fixed aspect ratio (\"16:9\", \"1:1\", \"4:5\"). The background \
            is a preset gradient or procedural wallpaper (list_backdrop_presets), custom \
            `colors` (linear or `style: \"mesh\"`), or a picture (`image`, optionally \
            `blur`red). Also: `inset`, `border`, `corners`, and shadow_opacity/blur/distance.",
        read_only: false,
        open_world: false,
        schema: schema::<image_ops::BeautifyParams>,
        run: |a| image(image_ops::beautify(&parse(a)?)?),
    },
    Tool {
        name: "list_backdrop_presets",
        title: "List backdrop presets",
        description: "Names of the built-in backdrop presets for `backdrop.preset`: `presets` \
            lists all, `gradients` and `wallpapers` split them by kind.",
        read_only: true,
        open_world: false,
        schema: schema::<NoParams>,
        run: |a| {
            parse::<NoParams>(a)?;
            let entries = image_ops::backdrop_preset_entries();
            let of = |kind: &str| -> Vec<&str> {
                entries
                    .iter()
                    .filter(|e| e.kind == kind)
                    .map(|e| e.name.as_str())
                    .collect()
            };
            plain(json!({
                "presets": image_ops::backdrop_presets(),
                "gradients": of("gradient"),
                "wallpapers": of("wallpaper"),
            }))
        },
    },
    Tool {
        name: "compose_images",
        title: "Compose images",
        description: "Places several images on one canvas in a row, column or grid with a gap \
            and an optional backdrop (before/after, feature grids, multi-screen shots).",
        read_only: false,
        open_world: false,
        schema: schema::<image_ops::ComposeParams>,
        run: |a| image(image_ops::compose(&parse(a)?)?),
    },
    Tool {
        name: "ocr_image",
        title: "Read text (OCR)",
        description: "Recognizes text with line boxes ([x, y, width, height] in image pixels). \
            Use `find` to return only lines containing a text, e.g. to check that a text \
            target exists or to get exact coordinates.",
        read_only: true,
        open_world: false,
        schema: schema::<image_ops::OcrParams>,
        run: |a| plain(image_ops::ocr(&parse(a)?)?),
    },
    Tool {
        name: "redact_sensitive",
        title: "Redact sensitive text",
        description: "Finds and hides emails, phone, card and IBAN numbers, IP addresses (and \
            URLs on request) plus any extra `texts`, with a solid box, blur or pixelation. \
            Returns the boxes it hid.",
        read_only: false,
        open_world: false,
        schema: schema::<image_ops::RedactParams>,
        run: |a| {
            let result = image_ops::redact(&parse(a)?)?;
            let path = result.image.path.clone();
            Ok(Output {
                json: serde_json::to_value(result)?,
                preview: Preview::Image(path),
            })
        },
    },
    Tool {
        name: "remove_background",
        title: "Remove background",
        description: "Cuts out the main subject and saves a PNG with a transparent background, or with the background blurred (behind: blur) or replaced by a scene (behind: sunset, ocean, mint, graphite, white or backdrop).",
        read_only: false,
        open_world: false,
        schema: schema::<image_ops::RemoveBackgroundParams>,
        run: |a| image(image_ops::remove_background(&parse(a)?)?),
    },
    Tool {
        name: "decode_qr",
        title: "Decode QR codes",
        description: "Decodes every QR code in an image with its text and box.",
        read_only: true,
        open_world: false,
        schema: schema::<InputParams>,
        run: |a| {
            let p: InputParams = parse(a)?;
            plain(json!({ "codes": image_ops::decode_qr(&p.input)? }))
        },
    },
    Tool {
        name: "color_contrast",
        title: "Color contrast",
        description: "WCAG 2 contrast ratio (with AA/AAA pass) and APCA Lc of a text color on \
            a background color. Check headline and callout colors with it.",
        read_only: true,
        open_world: false,
        schema: schema::<ContrastParams>,
        run: |a| {
            let p: ContrastParams = parse(a)?;
            plain(image_ops::contrast(&p.foreground, &p.background)?)
        },
    },
    Tool {
        name: "convert_image",
        title: "Convert image",
        description: "Converts between PNG, JPG, WebP, AVIF, HEIC and JPEG XL (also reads \
            BMP, GIF, TIFF; optional quality, max size and format), \
            renders a .snaptern project to an image, or saves an image as an editable \
            .snaptern project; the output extension picks the format.",
        read_only: false,
        open_world: false,
        schema: schema::<image_ops::ConvertParams>,
        run: |a| image(image_ops::convert(&parse(a)?)?),
    },
    Tool {
        name: "record_screen",
        title: "Record screen",
        description: "Records the screen, a window or a region to MP4 for `duration` seconds \
            (blocks until done), optionally with microphone and system audio. With `cursor: \
            \"editable\"` the frames have no cursor and a cursor track is saved next to the \
            video, so edit_video can draw a smooth styled cursor and auto-zoom on clicks. Edit \
            or convert the result with edit_video.",
        read_only: false,
        open_world: false,
        schema: schema::<video_ops::RecordParams>,
        run: |a| video(video_ops::record(&parse(a)?)?),
    },
    Tool {
        name: "video_info",
        title: "Video info",
        description: "Duration, size, frame rate, codec and audio presence of a video file.",
        read_only: true,
        open_world: false,
        schema: schema::<InputParams>,
        run: |a| {
            let p: InputParams = parse(a)?;
            plain(video_ops::info(&p.input)?)
        },
    },
    Tool {
        name: "edit_video",
        title: "Edit video",
        description: "In one pass: trims (`start`/`end`), removes `cuts`, burns in timed \
            `overlays` (any annotation plus `start`/`end` seconds of the source, e.g. a text \
            callout or an arrow), scales (`size`) and exports MP4, WebM or GIF. Screen \
            Studio-style styling: `crop`, `backdrop` (as for images), `zooms` ({start, end, \
            scale, x, y}; omit x/y to follow the cursor), `auto_zoom` (zooms on clicks from the \
            recording's cursor track), `cursor` (styled cursor size, smoothing, click effect), \
            `motion_blur`, `zoom_scope` (`video` keeps the backdrop still, `frame` zooms the \
            whole card) and `speed` ([start, end, rate]). Tutorials: `captions` (offline \
            speech recognition, laid out by `caption_rules`), step `notes` for the parts nobody \
            narrates, `subtitles` (.srt/.vtt files and a soft subtitle track), `music` (each \
            {path, start, volume_db, licence…}; lowered under speech unless `ducking` is \
            false), `loudness` (YouTube: -14 LUFS), `denoise`. Returns the output, a preview \
            frame, the music `credits` and YouTube `chapters` for the description.",
        read_only: false,
        open_world: false,
        schema: schema::<video_ops::EditParams>,
        run: |a| video(video_ops::edit(&parse(a)?)?),
    },
    Tool {
        name: "extract_frame",
        title: "Extract frame",
        description: "Saves the frame at `time` seconds of a video as an image (poster image, \
            thumbnail, or a still to annotate). `styled: true` (or any styling field as in \
            edit_video) returns the composed frame with backdrop, zoom and cursor.",
        read_only: false,
        open_world: false,
        schema: schema::<video_ops::FrameParams>,
        run: |a| image(video_ops::frame(&parse(a)?)?),
    },
    Tool {
        name: "list_voices",
        title: "List voices",
        description: "The voices on the user's ElevenLabs account (id, name, accent, use), \
            with the plan and credits left, for replace_voice. Sends the user's API key to \
            api.elevenlabs.io; the key comes from SNAPTERN_ELEVENLABS_API_KEY / \
            ELEVENLABS_API_KEY or Snaptern's settings, never from a parameter.",
        read_only: true,
        open_world: true,
        schema: schema::<NoParams>,
        run: |_| plain(voice_ops::list_voices()?),
    },
    Tool {
        name: "replace_voice",
        title: "Replace voice",
        description: "Speaks the narration of a recording in another ElevenLabs voice (voice \
            changer: the timing, pauses and emphasis stay, so the picture stays in sync) and \
            writes the video with it. Only the detected speech is uploaded; clicks, pauses and \
            the computer's sound keep the recorded sound. Without `confirm_upload: true` \
            nothing is sent: the result shows the seconds of speech and the estimated credits \
            (about 1,000 per minute) so the user can agree first. Converted pieces are kept \
            next to the recording, so running it again costs nothing. On the free ElevenLabs \
            plan the voice may not be used commercially (`warning`).",
        read_only: false,
        open_world: true,
        schema: schema::<voice_ops::ReplaceVoiceParams>,
        run: |a| plain(voice_ops::replace_voice(&parse(a)?)?),
    },
    Tool {
        name: "annotate",
        title: "Annotate",
        description: "Same as annotate_image: draws arrows, boxes, step numbers, captions, \
            blur… (`spec.annotations`) on an existing image and returns the new file's path.",
        read_only: false,
        open_world: false,
        schema: schema::<image_ops::AnnotateParams>,
        run: |a| image(image_ops::annotate(&parse(a)?)?),
    },
    Tool {
        name: "redact",
        title: "Redact",
        description: "Hides parts of an image: `rects` ([x, y, width, height] px), `patterns` \
            (regexes matched against OCR text), `texts`, `passwords` (password fields) and, \
            unless `only_listed`, emails, phone/card/IBAN numbers and IP addresses. Returns \
            the new path and the boxes hidden.",
        read_only: false,
        open_world: false,
        schema: schema::<image_ops::RedactParams>,
        run: |a| {
            let result = image_ops::redact(&parse(a)?)?;
            let path = result.image.path.clone();
            Ok(Output {
                json: serde_json::to_value(result)?,
                preview: Preview::Image(path),
            })
        },
    },
    Tool {
        name: "export",
        title: "Export video",
        description: "Converts a recording to mp4, webm, gif or webp with optional trim \
            (`start`/`end` seconds), `speed` (e.g. 2 = twice as fast), `width` and `fps`. \
            Returns the new file's absolute path.",
        read_only: false,
        open_world: false,
        schema: schema::<crate::export::ExportParams>,
        run: |a| video(crate::export::export(&parse(a)?)?),
    },
    Tool {
        name: "evidence",
        title: "Evidence for a ticket",
        description: "Collects screenshots and recordings into a numbered set (01-….png, …), \
            one clip.mp4 and summary.md (Markdown to paste under a Jira or GitHub issue). \
            `steps`: [{title, screenshot | recording, note}]. Writes local files only.",
        read_only: false,
        open_world: false,
        schema: schema::<agent::evidence::EvidenceParams>,
        run: |a| plain(agent::evidence::build(&parse(a)?)?),
    },
];

pub fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.name == name)
}

/// An `isError` `CallToolResult` with a message for the agent.
pub fn error_result(message: impl Into<String>) -> Value {
    json!({
        "content": [{ "type": "text", "text": message.into() }],
        "isError": true,
    })
}

/// Runs a tool in this process and returns its `CallToolResult`. Errors and panics become
/// `isError` results. `None` when there is no such tool.
pub fn call(name: &str, args: Value) -> Option<Value> {
    let tool = find(name)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| (tool.run)(args)));
    Some(match outcome {
        Ok(Ok(output)) => success(output),
        Ok(Err(e)) => error_result(format!("{name} failed: {e:#}")),
        Err(panic) => error_result(format!(
            "{name} hit an internal error: {}. This is a bug in Snaptern; try different \
             parameters or another tool.",
            panic_message(panic.as_ref())
        )),
    })
}

pub(crate) fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = panic.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = panic.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic".to_owned()
    }
}

fn success(output: Output) -> Value {
    let structured = match output.json {
        Value::Object(_) => output.json,
        other => json!({ "result": other }),
    };
    let mut content = vec![json!({ "type": "text", "text": structured.to_string() })];
    if let Some(png) = preview(&output.preview) {
        content.push(json!({
            "type": "image",
            "data": base64::engine::general_purpose::STANDARD.encode(png),
            "mimeType": "image/png",
        }));
    }
    json!({
        "content": content,
        "structuredContent": structured,
        "isError": false,
    })
}

fn preview(preview: &Preview) -> Option<Vec<u8>> {
    let result = match preview {
        Preview::None => return None,
        Preview::Image(path) => crate::preview_png(path, PREVIEW_SIZE),
        Preview::Video(path, duration) => video_preview(path, *duration),
    };
    match result {
        Ok(png) => Some(png),
        Err(e) => {
            log_stderr(&format!("no preview: {e:#}"));
            None
        }
    }
}

fn video_preview(path: &Path, duration: f64) -> anyhow::Result<Vec<u8>> {
    let still = std::env::temp_dir().join(format!(
        "snaptern-preview-{}-{}.png",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let frame = video_ops::frame(&video_ops::FrameParams {
        input: path.to_path_buf(),
        time: (duration / 2.0).max(0.0),
        max_width: Some(PREVIEW_SIZE),
        output: Some(still.clone()),
        styled: false,
        style: Default::default(),
    });
    let png = frame.and_then(|f| crate::preview_png(&f.path, PREVIEW_SIZE));
    let _ = std::fs::remove_file(&still);
    png
}

fn log_stderr(message: &str) {
    eprintln!("snaptern-mcp: {message}");
}

/// Schemas the CLI `schema` command can print besides the tools: name → schema.
pub fn extra_schemas() -> Vec<(&'static str, Value)> {
    vec![
        ("spec", schema::<spec::ImageSpec>()),
        ("backdrop", schema::<spec::BackdropSpec>()),
        ("annotation", schema::<spec::AnnotationSpec>()),
        ("overlays", schema::<Vec<spec::OverlaySpec>>()),
        ("notes", schema::<Vec<spec::NoteSpec>>()),
        ("sound", schema::<spec::SoundSpec>()),
    ]
}
