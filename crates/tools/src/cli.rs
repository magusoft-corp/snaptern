//! `snaptern-cli` — every Snaptern operation from the command line (CLI/MCP agent). The
//! `snaptern` app runs it for `snaptern annotate|redact|…` too.
//!
//! Exit codes: 0 ok, 1 error (message on stderr), 2 usage.

use crate::image_ops::{self, ImageResult};
use crate::mcp::tools;
use crate::spec::{
    BackdropSpec, BorderSpec, CameraSpec, CursorSpec, ImageSpec, MusicSpec, NoteSpec, OverlaySpec,
    SoundSpec, VideoStyleSpec, ZoomSpec,
};
use crate::video_ops::{self, VideoResult};
use crate::voice_ops;
use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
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
    /// Put an image on a backdrop (gradient, wallpaper, mesh or picture) with padding,
    /// corners and shadow.
    Beautify {
        input: PathBuf,
        #[command(flatten)]
        backdrop: BackdropArgs,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// List the built-in backdrop presets (gradients and wallpapers).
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
        /// Regular expression; matching text is hidden (repeatable).
        #[arg(long = "pattern")]
        patterns: Vec<String>,
        /// Rectangle X,Y,W,H in image pixels to hide (repeatable).
        #[arg(long = "rect", value_parser = parse_rect_f)]
        rects: Vec<[f32; 4]>,
        /// Also hide password fields.
        #[arg(long)]
        passwords: bool,
        /// Hide only --text, --pattern, --rect and --passwords (no automatic emails, phones…).
        #[arg(long)]
        only_listed: bool,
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
        /// Behind the subject: remove (transparent), blur, backdrop, sunset, ocean, mint,
        /// graphite or white.
        #[arg(long)]
        behind: Option<String>,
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
    /// Convert images (PNG/JPG/WebP/AVIF/HEIC/JPEG XL; BMP/GIF/TIFF in) and .snaptern
    /// projects; the output extension picks the format.
    Convert {
        input: PathBuf,
        output: PathBuf,
        /// Quality 1-100: jpg (default 90), avif and heic (default 50), jxl (default 100 =
        /// lossless). PNG and WebP are always lossless.
        #[arg(long)]
        quality: Option<u8>,
        /// Longest side in px.
        #[arg(long)]
        max_size: Option<u32>,
        /// png, jpg, webp, avif, heic or jxl (adds the extension when OUTPUT has none).
        #[arg(long)]
        format: Option<String>,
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
        /// editable (no cursor in the frames, track saved for a styled cursor in
        /// video-edit), baked or hidden.
        #[arg(long)]
        cursor: Option<String>,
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
        /// Also save the captions as .srt and .vtt next to the output and add them as a
        /// subtitle track viewers can turn on.
        #[arg(long)]
        subtitles: bool,
        /// Step notes for the parts nobody narrates: file, inline JSON or - (array of
        /// {"start", "end", "text"}, or {"notes": [...]}).
        #[arg(long)]
        notes: Option<String>,
        #[command(flatten)]
        style: VideoStyleArgs,
        #[command(flatten)]
        sound: Box<SoundArgs>,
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
        /// Compose the frame with the styling saved by the video editor (plus any styling
        /// flags; implied by them).
        #[arg(long)]
        styled: bool,
        #[command(flatten)]
        style: VideoStyleArgs,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// The voices on your ElevenLabs account (key from SNAPTERN_ELEVENLABS_API_KEY,
    /// ELEVENLABS_API_KEY or Snaptern's settings).
    Voices,
    /// Speak a recording's narration in another ElevenLabs voice. Without --yes nothing is
    /// uploaded: it prints the speech that would be sent and the credits it costs.
    ReplaceVoice {
        input: PathBuf,
        /// Voice id or name (see `snaptern-cli voices`).
        #[arg(long)]
        voice: String,
        /// Remove background noise from the speech first.
        #[arg(long)]
        remove_noise: bool,
        /// Upload the speech and spend the credits.
        #[arg(long)]
        yes: bool,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Print the JSON Schema of a tool's parameters or of a spec type (no NAME: list names).
    Schema { name: Option<String> },
    /// Run the MCP server on stdio (same as snaptern-mcp).
    Mcp,
    /// Set up Snaptern in AI agents (Claude Code, Codex, Cursor, VS Code…).
    Agents {
        #[command(subcommand)]
        action: AgentsCmd,
    },
}

#[derive(Subcommand)]
enum AgentsCmd {
    /// Show the supported agents: installed, registered and the command they start.
    List,
    /// Register the Snaptern MCP server (snaptern-mcp next to this program).
    Register {
        /// Agent ids from `agents list`, e.g. claude-code codex.
        #[arg(required_unless_present = "all")]
        agents: Vec<String>,
        /// Every installed agent.
        #[arg(long, conflicts_with = "agents")]
        all: bool,
    },
    /// Remove Snaptern from agents; their other settings stay.
    Unregister {
        /// Agent ids from `agents list`.
        #[arg(required_unless_present = "all")]
        agents: Vec<String>,
        /// Every agent Snaptern is registered with.
        #[arg(long, conflicts_with = "agents")]
        all: bool,
    },
}

#[derive(Args)]
struct BackdropArgs {
    /// Gradient or wallpaper preset (see `presets`).
    #[arg(long)]
    preset: Option<String>,
    /// Custom colors, comma-separated (#RRGGBB); one color = solid.
    #[arg(long, value_delimiter = ',')]
    colors: Option<Vec<String>>,
    /// Blend --colors as a smooth mesh (2-6 colors) instead of a linear gradient.
    #[arg(long)]
    mesh: bool,
    /// Seed that places the mesh colors.
    #[arg(long)]
    seed: Option<u32>,
    /// Picture used as the background (scaled to cover).
    #[arg(long)]
    backdrop_image: Option<PathBuf>,
    /// Blur of the background in px.
    #[arg(long)]
    backdrop_blur: Option<f32>,
    /// Gradient angle in degrees (default 135).
    #[arg(long)]
    angle: Option<f32>,
    /// Padding around the image in px.
    #[arg(long)]
    padding: Option<f32>,
    /// Corner radius of the image in px.
    #[arg(long)]
    radius: Option<f32>,
    /// Corner shape: round or continuous.
    #[arg(long)]
    corners: Option<String>,
    /// Space between the image and its rounded frame in px.
    #[arg(long)]
    inset: Option<f32>,
    /// Color of the inset (default: the image edge color).
    #[arg(long)]
    inset_color: Option<String>,
    /// Border around the frame: WIDTH or WIDTH,#COLOR.
    #[arg(long, value_parser = parse_border)]
    border: Option<BorderSpec>,
    /// Output aspect ratio, e.g. 16:9, 1:1, 4:5.
    #[arg(long)]
    aspect: Option<String>,
    /// No drop shadow.
    #[arg(long)]
    no_shadow: bool,
    /// Shadow opacity 0-1.
    #[arg(long)]
    shadow_opacity: Option<f32>,
    /// Shadow softness in px.
    #[arg(long)]
    shadow_blur: Option<f32>,
    /// Shadow offset in px.
    #[arg(long)]
    shadow_distance: Option<f32>,
}

impl BackdropArgs {
    fn spec(&self) -> Option<BackdropSpec> {
        let spec = BackdropSpec {
            preset: self.preset.clone(),
            colors: self.colors.clone(),
            style: self.mesh.then(|| "mesh".to_owned()),
            seed: self.seed,
            image: self.backdrop_image.clone(),
            angle: self.angle,
            blur: self.backdrop_blur,
            padding: self.padding,
            radius: self.radius,
            corners: self.corners.clone(),
            inset: self.inset,
            inset_color: self.inset_color.clone(),
            shadow: self.no_shadow.then_some(false),
            shadow_opacity: self.shadow_opacity,
            shadow_blur: self.shadow_blur,
            shadow_distance: self.shadow_distance,
            border: self.border.clone(),
            aspect: self.aspect.clone(),
        };
        (spec != BackdropSpec::default()).then_some(spec)
    }
}

#[derive(Args)]
struct VideoStyleArgs {
    /// Keep X,Y,W,H of the video (pixels).
    #[arg(long, value_parser = parse_crop)]
    crop: Option<[f32; 4]>,
    /// Put the video on a backdrop with the default look (implied by any backdrop flag).
    #[arg(long)]
    backdrop: bool,
    #[command(flatten)]
    backdrop_args: BackdropArgs,
    /// Zoom A-B[@X,Y][xSCALE] (repeatable), e.g. 3.2-6@0.4,0.3x2.5; without @X,Y the zoom
    /// follows the cursor.
    #[arg(long = "zoom", value_parser = parse_zoom)]
    zooms: Vec<ZoomSpec>,
    /// Add zooms on clicks (or pauses) from the recording's cursor track.
    #[arg(long)]
    auto_zoom: bool,
    /// Cursor: styled, recorded or hidden (styled needs an editable-cursor recording).
    #[arg(long)]
    cursor: Option<String>,
    /// Styled cursor size multiplier (implies --cursor styled).
    #[arg(long)]
    cursor_size: Option<f32>,
    /// Cursor smoothing: off, rapid, medium or smooth.
    #[arg(long)]
    cursor_smoothing: Option<String>,
    /// Click effect: none, ring or ripple.
    #[arg(long)]
    click_effect: Option<String>,
    /// Motion blur 0-1 (default 0.5).
    #[arg(long)]
    motion_blur: Option<f32>,
    /// What zooms magnify: video (default; the backdrop stays) or frame (the whole card).
    #[arg(long)]
    zoom_scope: Option<String>,
    /// Play A-B at a different rate, A-BxRATE (repeatable), e.g. 10-14x2.
    #[arg(long = "speed", value_parser = parse_speed)]
    speed: Vec<[f64; 3]>,
    /// Leave out the webcam bubble (shown when <video>.camera.mp4 exists).
    #[arg(long)]
    no_camera: bool,
    /// Webcam bubble shape: circle, squircle, rounded or square.
    #[arg(long)]
    camera_shape: Option<String>,
    /// Webcam bubble width over height, 0.5-2: a ratio such as 16:9 or a number such as
    /// 1.78 (default 1).
    #[arg(long, value_parser = parse_aspect)]
    camera_aspect: Option<f32>,
    /// Webcam bubble size, 0.1-0.5 of the shorter side.
    #[arg(long)]
    camera_size: Option<f32>,
    /// Webcam corner: top-left, top-right, bottom-left or bottom-right.
    #[arg(long)]
    camera_corner: Option<String>,
    /// Webcam bubble centre as X,Y fractions (0-1) of the video, in place of a corner.
    #[arg(long, value_parser = parse_position)]
    camera_position: Option<[f32; 2]>,
    /// Behind the person in the webcam: original, blur, remove or replace (needs the person
    /// model).
    #[arg(long)]
    camera_background: Option<String>,
    /// Picture behind the person with --camera-background replace: backdrop, sunset, ocean,
    /// mint, graphite or white.
    #[arg(long)]
    camera_scene: Option<String>,
    /// Keep the person centred in the webcam bubble.
    #[arg(long)]
    camera_center: bool,
    /// Leave out the keyboard shortcuts (shown when <video>.keys.json exists).
    #[arg(long)]
    no_keystrokes: bool,
    /// Burn in captions transcribed from the speech on this computer (needs the speech
    /// model; see docs/AUTOMATION.md).
    #[arg(long)]
    captions: bool,
    /// Caption line rules: standard (two lines of 42 characters), bbc (two lines of 37) or
    /// short (one line, for vertical videos).
    #[arg(long)]
    caption_rules: Option<String>,
    /// Where step notes show: top (default) or bottom.
    #[arg(long)]
    notes_position: Option<String>,
}

#[derive(Args)]
struct SoundArgs {
    /// Music under the whole video, looped (more tracks and options: --sound).
    #[arg(long)]
    music: Option<PathBuf>,
    /// Music level in dB (default -10).
    #[arg(long, allow_negative_numbers = true)]
    music_volume: Option<f32>,
    /// Music licence: cc0, pdm, by, by-sa, library, youtube, own… (default: the licence
    /// saved next to the track).
    #[arg(long)]
    music_licence: Option<String>,
    /// Track title for the credit (default: the saved licence's, else the file name).
    #[arg(long)]
    music_title: Option<String>,
    /// Who made the track, for the credit (CC BY asks for it).
    #[arg(long)]
    music_artist: Option<String>,
    /// Keep the music level while someone speaks.
    #[arg(long)]
    no_ducking: bool,
    /// How much quieter the music gets under speech, in dB (default 14).
    #[arg(long)]
    ducking_db: Option<f32>,
    /// Voice level change in dB, -12 to 12.
    #[arg(long, allow_negative_numbers = true)]
    voice_gain: Option<f32>,
    /// Reduce steady background noise in the voice.
    #[arg(long)]
    denoise: bool,
    /// Normalise the loudness to LUFS (YouTube: -14, the value when none is given).
    #[arg(
        long,
        num_args = 0..=1,
        default_missing_value = "-14",
        allow_negative_numbers = true
    )]
    loudness: Option<f32>,
    /// Caption the music where nobody speaks.
    #[arg(long)]
    music_captions: bool,
    /// Full sound settings: file, inline JSON or - (see `snaptern-cli schema sound`); the
    /// flags above are added to it.
    #[arg(long)]
    sound: Option<String>,
}

impl SoundArgs {
    fn spec(&self) -> anyhow::Result<SoundSpec> {
        let mut spec: SoundSpec = match &self.sound {
            Some(arg) => load_json(arg)?,
            None => SoundSpec::default(),
        };
        if let Some(path) = &self.music {
            spec.music.push(MusicSpec {
                path: path.clone(),
                volume_db: self.music_volume,
                licence: self.music_licence.clone(),
                title: self.music_title.clone(),
                artist: self.music_artist.clone(),
                ..MusicSpec::default()
            });
        } else if self.music_volume.is_some()
            || self.music_licence.is_some()
            || self.music_title.is_some()
            || self.music_artist.is_some()
        {
            bail!("--music-volume, --music-licence, --music-title and --music-artist need --music");
        }
        if self.no_ducking {
            spec.ducking = Some(false);
        }
        spec.ducking_db = self.ducking_db.or(spec.ducking_db);
        spec.voice_gain_db = self.voice_gain.or(spec.voice_gain_db);
        spec.denoise |= self.denoise;
        spec.loudness = self.loudness.or(spec.loudness);
        spec.music_captions |= self.music_captions;
        Ok(spec)
    }
}

impl VideoStyleArgs {
    fn spec(&self) -> VideoStyleSpec {
        let cursor_given = self.cursor.is_some()
            || self.cursor_size.is_some()
            || self.cursor_smoothing.is_some()
            || self.click_effect.is_some();
        VideoStyleSpec {
            crop: self.crop,
            backdrop: self
                .backdrop_args
                .spec()
                .or_else(|| self.backdrop.then(BackdropSpec::default)),
            zooms: self.zooms.clone(),
            auto_zoom: self.auto_zoom,
            cursor: cursor_given.then(|| CursorSpec {
                mode: self.cursor.clone(),
                size: self.cursor_size,
                smoothing: self.cursor_smoothing.clone(),
                click: self.click_effect.clone(),
                ..CursorSpec::default()
            }),
            motion_blur: self.motion_blur,
            zoom_scope: self.zoom_scope.clone(),
            speed: self.speed.clone(),
            camera: (self.no_camera
                || self.camera_shape.is_some()
                || self.camera_aspect.is_some()
                || self.camera_size.is_some()
                || self.camera_corner.is_some()
                || self.camera_position.is_some()
                || self.camera_background.is_some()
                || self.camera_scene.is_some()
                || self.camera_center)
                .then(|| CameraSpec {
                    enabled: self.no_camera.then_some(false),
                    shape: self.camera_shape.clone(),
                    aspect: self.camera_aspect,
                    size: self.camera_size,
                    corner: self.camera_corner.clone(),
                    position: self.camera_position,
                    mirror: None,
                    background: self.camera_background.clone(),
                    scene: self.camera_scene.clone(),
                    auto_center: self.camera_center.then_some(true),
                }),
            keystrokes: self.no_keystrokes.then_some(false),
            captions: self.captions,
            caption_rules: self.caption_rules.clone(),
            notes: Vec::new(),
            notes_position: self.notes_position.clone(),
        }
    }
}

/// Runs `snaptern-cli` with `args` (the first one is the program name) and exits.
pub fn main_with(args: Vec<std::ffi::OsString>) -> ! {
    snaptern_media::image_codec::register_image_hooks();
    crate::mcp::run_worker_if_requested();
    // The agent commands (`targets`, `window --target …`, `record start`, `mcp install`…).
    let rest: Vec<String> = args
        .iter()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if crate::agent::cli::wants(&rest) {
        std::process::exit(crate::agent::cli::run(&rest));
    }
    std::panic::set_hook(Box::new(|info| {
        let message = info.payload_as_str().unwrap_or("panic");
        let location = info
            .location()
            .map(|l| format!(" at {}:{}", l.file(), l.line()))
            .unwrap_or_default();
        eprintln!("error: internal error: {message}{location}");
        std::process::exit(1);
    }));
    // Debug builds need about 1 MB of stack to build the parser: all of Windows' main thread.
    let cli = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || Cli::parse_from(args))
        .expect("start the argument parser")
        .join()
        .unwrap_or_else(|_| std::process::exit(1));
    if let Err(e) = run(cli) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
    std::process::exit(0)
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
        Cmd::Presets => emit(json, &image_ops::backdrop_preset_entries(), |entries| {
            entries
                .iter()
                .map(|e| format!("{}\t{}", e.name, e.kind))
                .collect::<Vec<_>>()
                .join("\n")
        }),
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
            patterns,
            rects,
            passwords,
            only_listed,
            style,
            output,
        } => {
            let params = image_ops::RedactParams {
                input,
                kinds,
                texts,
                patterns,
                rects,
                passwords,
                only_listed,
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
            behind,
            output,
        } => {
            let params = image_ops::RemoveBackgroundParams {
                input,
                quality,
                behind,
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
            format,
        } => {
            let params = image_ops::ConvertParams {
                input,
                output,
                quality,
                max_size,
                format,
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
            cursor,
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
                cursor,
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
            subtitles,
            notes,
            style,
            sound,
            output,
        } => {
            let overlays = match overlays {
                Some(arg) => load_overlays(&arg)?,
                None => Vec::new(),
            };
            let mut style = style.spec();
            if let Some(arg) = notes {
                style.notes = load_notes(&arg)?;
            }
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
                subtitles,
                output,
                style,
                sound: sound.spec()?,
            };
            emit_video(json, &video_ops::edit(&params)?)
        }
        Cmd::Frame {
            input,
            time,
            max_width,
            styled,
            style,
            output,
        } => {
            let params = video_ops::FrameParams {
                input,
                time,
                max_width,
                output,
                styled,
                style: style.spec(),
            };
            emit_image(json, &video_ops::frame(&params)?)
        }
        Cmd::Voices => {
            let r = voice_ops::list_voices()?;
            emit(json, &r, |r| {
                let mut text: String = r
                    .voices
                    .iter()
                    .map(|v| format!("{}\t{}\t{}\n", v.id, v.name, v.detail))
                    .collect();
                if let (Some(plan), Some(left)) = (&r.plan, r.credits_left) {
                    text.push_str(&format!("\nPlan: {plan}, {left} credits left"));
                }
                text.trim_end().to_string()
            })
        }
        Cmd::ReplaceVoice {
            input,
            voice,
            remove_noise,
            yes,
            output,
        } => {
            let r = voice_ops::replace_voice(&voice_ops::ReplaceVoiceParams {
                input,
                voice,
                remove_noise,
                confirm_upload: yes,
                output,
            })?;
            if let Some(w) = &r.warning {
                eprintln!("warning: {w}");
            }
            emit(json, &r, |r| {
                let speech = format!(
                    "{} pieces of speech ({} converted before), {:.1} s to upload, about {} \
                     credits",
                    r.pieces, r.cached_pieces, r.upload_seconds, r.estimated_credits
                );
                match &r.output {
                    Some(path) => format!("{}\n{speech}", path.display()),
                    None => format!(
                        "Nothing was uploaded. With --yes, {voice} would replace the voice: \
                         {speech}.",
                        voice = r.voice
                    ),
                }
            })
        }
        Cmd::Schema { name } => schema(name.as_deref()),
        Cmd::Mcp => crate::mcp::serve_stdio(),
        Cmd::Agents { action } => agents(json, action),
    }
}

fn agents(json: bool, action: AgentsCmd) -> anyhow::Result<()> {
    use snaptern_agents::{CLIENTS, Change, Registration, ServerCommand};
    let Some(env) = snaptern_agents::Env::current() else {
        bail!("no home folder (set HOME)");
    };
    let current = ServerCommand::detect();
    let pick = |ids: &[String], all: bool, keep: fn(&snaptern_agents::Status) -> bool| {
        if all {
            return Ok(CLIENTS
                .iter()
                .map(|c| snaptern_agents::status(c, &env))
                .filter(keep)
                .map(|s| s.client)
                .collect::<Vec<_>>());
        }
        ids.iter()
            .map(|id| {
                snaptern_agents::client(id).with_context(|| {
                    format!("unknown agent {id:?}; run `snaptern-cli agents list` for the ids")
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()
    };
    let (clients, register) = match &action {
        AgentsCmd::List => {
            let statuses: Vec<_> = CLIENTS
                .iter()
                .map(|c| snaptern_agents::status(c, &env))
                .collect();
            let rows: Vec<Value> = statuses
                .iter()
                .map(|s| {
                    let cmd = s.registered();
                    serde_json::json!({
                        "id": s.client.id,
                        "name": s.client.name,
                        "installed": s.installed,
                        "registered": cmd.is_some(),
                        "command": cmd.map(|c| &c.command),
                        "args": cmd.map(|c| &c.args),
                        "current": cmd.is_some() && cmd == current.as_ref(),
                        "stale": cmd.is_some_and(ServerCommand::is_stale),
                        "config": s.config,
                        "error": match &s.registration {
                            Registration::Unreadable(e) => Some(e),
                            _ => None,
                        },
                    })
                })
                .collect();
            return emit(json, &rows, |_| {
                let mut out = format!(
                    "{:<20} {:<16} {:<10} {:<11} {}\n",
                    "AGENT", "ID", "INSTALLED", "REGISTERED", "COMMAND"
                );
                for s in &statuses {
                    let (registered, command) = match &s.registration {
                        Registration::NotRegistered => ("no", String::new()),
                        Registration::Unreadable(e) => ("?", format!("can't read config: {e}")),
                        Registration::Registered(cmd) if cmd.is_stale() => {
                            ("yes", format!("{} (missing)", cmd.display()))
                        }
                        Registration::Registered(cmd) => ("yes", cmd.display()),
                    };
                    out += &format!(
                        "{:<20} {:<16} {:<10} {:<11} {}\n",
                        s.client.name,
                        s.client.id,
                        if s.installed { "yes" } else { "no" },
                        registered,
                        command
                    );
                }
                match &current {
                    Some(cmd) => {
                        out += &format!("\nThis installation: {}", cmd.display());
                        out += "\nRegister with: snaptern-cli agents register --all";
                    }
                    None => out += "\nsnaptern-mcp was not found next to snaptern-cli.",
                }
                out
            });
        }
        AgentsCmd::Register { agents, all } => (pick(agents, *all, |s| s.installed)?, true),
        AgentsCmd::Unregister { agents, all } => {
            (pick(agents, *all, |s| s.registered().is_some())?, false)
        }
    };
    let command = match (register, &current) {
        (true, None) => bail!(
            "snaptern-mcp was not found next to snaptern-cli; keep both programs in the same folder"
        ),
        _ => current
            .clone()
            .unwrap_or_else(|| ServerCommand::new("", &[])),
    };
    if clients.is_empty() {
        let what = if register {
            "No installed agents found"
        } else {
            "Snaptern is not registered with any agent"
        };
        return emit(json, &Vec::<Value>::new(), |_| what.to_string());
    }
    let mut failed = false;
    let mut changed = false;
    let mut rows = Vec::new();
    for client in clients {
        let result = if register {
            snaptern_agents::register(client, &env, &command)
        } else {
            snaptern_agents::unregister(client, &env)
        };
        let config = client.config_path(&env);
        let (change, error, line) = match &result {
            Ok(change) => {
                changed |= *change != Change::Unchanged;
                let text = match change {
                    Change::Added => format!("Registered with {}", client.name),
                    Change::Updated => format!("Updated {}", client.name),
                    Change::Removed => format!("Removed from {}", client.name),
                    Change::Unchanged if register => {
                        format!("{}: already registered", client.name)
                    }
                    Change::Unchanged => format!("{}: not registered", client.name),
                };
                let change = format!("{change:?}").to_lowercase();
                (Some(change), None, format!("{text} ({})", config.display()))
            }
            Err(e) => {
                failed = true;
                (
                    None,
                    Some(e.message.clone()),
                    format!("{}: {e} (file left unchanged)", client.name),
                )
            }
        };
        rows.push(serde_json::json!({
            "id": client.id, "name": client.name, "config": config,
            "change": change, "error": error, "line": line,
        }));
    }
    emit(json, &rows, |rows| {
        rows.iter()
            .filter_map(|r| r["line"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    if register && changed && !failed {
        eprintln!("Restart the agents to load Snaptern.");
    }
    if failed {
        std::process::exit(1);
    }
    Ok(())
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
    ("voices", "list_voices"),
    ("replace-voice", "replace_voice"),
    // Agent commands (`snaptern targets`, `snaptern window --target …`, `record start` …).
    ("targets", "list_targets"),
    ("window", "screenshot"),
    ("record-start", "record_start"),
    ("record-stop", "record_stop"),
    ("record-status", "record_status"),
    ("annotate", "annotate"),
    ("redact", "redact"),
    ("export", "export"),
    ("evidence", "evidence"),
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

fn load_notes(arg: &str) -> anyhow::Result<Vec<NoteSpec>> {
    let mut value = read_json_arg(arg)?;
    if let Some(list) = value.get_mut("notes") {
        value = list.take();
    }
    serde_json::from_value(value).context(
        "notes do not match the format: [{\"start\": 6, \"end\": 9, \"text\": \"Click Export\"}]",
    )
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
        let mut text = format!(
            "{}\t{}x{}\t{:.2} s",
            r.path.display(),
            r.width,
            r.height,
            r.duration
        );
        for path in &r.subtitles {
            text.push_str(&format!("\n{}", path.display()));
        }
        if let Some(credits) = &r.credits {
            text.push_str(&format!(
                "\n\nMusic credits for the description:\n{credits}"
            ));
        }
        if let Some(chapters) = &r.chapters {
            text.push_str(&format!("\n\nChapters:\n{chapters}"));
        }
        text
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

fn parse_rect_f(s: &str) -> Result<[f32; 4], String> {
    let v: Vec<f32> = s
        .split(',')
        .map(|p| p.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("expected X,Y,W,H, got {s:?}"))?;
    match v[..] {
        [x, y, w, h] if w > 0.0 && h > 0.0 => Ok([x, y, w, h]),
        _ => Err(format!("expected X,Y,W,H with a positive size, got {s:?}")),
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

fn parse_crop(s: &str) -> Result<[f32; 4], String> {
    let parts: Vec<f32> = s
        .split(',')
        .map(|p| p.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("expected X,Y,W,H, got {s:?}"))?;
    <[f32; 4]>::try_from(parts).map_err(|_| format!("expected X,Y,W,H, got {s:?}"))
}

/// `WIDTH` or `WIDTH,#COLOR`.
fn parse_border(s: &str) -> Result<BorderSpec, String> {
    let (width, color) = match s.split_once(',') {
        Some((w, c)) => (w, Some(c.trim().to_owned())),
        None => (s, None),
    };
    let width: f32 = width
        .trim()
        .parse()
        .map_err(|_| format!("expected WIDTH or WIDTH,#COLOR, got {s:?}"))?;
    Ok(BorderSpec { width, color })
}

/// Splits a trailing `xNUMBER` off `s`.
fn split_factor(s: &str) -> Result<(&str, Option<f64>), String> {
    match s.rsplit_once(['x', 'X']) {
        Some((head, f)) => {
            let f: f64 = f
                .trim()
                .parse()
                .map_err(|_| format!("invalid factor {f:?} in {s:?}"))?;
            Ok((head, Some(f)))
        }
        None => Ok((s, None)),
    }
}

/// `A-B[@X,Y][xSCALE]`.
fn parse_zoom(s: &str) -> Result<ZoomSpec, String> {
    let (rest, scale) = split_factor(s.trim())?;
    let (range, point) = match rest.split_once('@') {
        Some((r, p)) => {
            let (x, y) = p
                .split_once(',')
                .ok_or_else(|| format!("expected @X,Y in {s:?}"))?;
            let num = |v: &str| {
                v.trim()
                    .parse::<f32>()
                    .map_err(|_| format!("invalid focus {p:?} in {s:?}"))
            };
            (r, Some((num(x)?, num(y)?)))
        }
        None => (rest, None),
    };
    let [start, end] = parse_cut(range)?;
    Ok(ZoomSpec {
        start,
        end,
        scale: scale.map(|v| v as f32),
        x: point.map(|p| p.0),
        y: point.map(|p| p.1),
        instant: false,
    })
}

/// `A-BxRATE`.
fn parse_speed(s: &str) -> Result<[f64; 3], String> {
    let (range, rate) = split_factor(s.trim())?;
    let rate = rate.ok_or_else(|| format!("expected A-BxRATE, got {s:?}"))?;
    let [a, b] = parse_cut(range)?;
    Ok([a, b, rate])
}

/// `W:H` or a number.
fn parse_aspect(s: &str) -> Result<f32, String> {
    let err = || format!("expected W:H or a number, got {s:?}");
    let ratio = match s.split_once(':') {
        Some((w, h)) => {
            let w: f32 = w.trim().parse().map_err(|_| err())?;
            let h: f32 = h.trim().parse().map_err(|_| err())?;
            w / h
        }
        None => s.trim().parse().map_err(|_| err())?,
    };
    (ratio.is_finite() && ratio > 0.0)
        .then_some(ratio)
        .ok_or_else(err)
}

fn parse_position(s: &str) -> Result<[f32; 2], String> {
    let err = || format!("expected X,Y, got {s:?}");
    let (x, y) = s.split_once(',').ok_or_else(err)?;
    Ok([
        x.trim().parse().map_err(|_| err())?,
        y.trim().parse().map_err(|_| err())?,
    ])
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
    fn sound_levels_take_negative_numbers_but_not_the_next_flag() {
        let edit = |args: &[&str]| {
            let cli =
                Cli::try_parse_from([&["snaptern-cli", "video-edit", "in.mp4"], args].concat())
                    .unwrap();
            let Cmd::VideoEdit {
                subtitles, sound, ..
            } = cli.command
            else {
                panic!("not video-edit");
            };
            (subtitles, sound.loudness, sound.music_volume)
        };
        assert_eq!(
            edit(&["--loudness", "--subtitles"]),
            (true, Some(-14.0), None)
        );
        assert_eq!(
            edit(&["--loudness", "-16", "--music-volume", "-20"]),
            (false, Some(-16.0), Some(-20.0))
        );
        assert_eq!(
            edit(&["--subtitles", "--loudness"]),
            (true, Some(-14.0), None)
        );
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
        assert_eq!(parse_aspect("16:9"), Ok(16.0 / 9.0));
        assert_eq!(parse_aspect("0.75"), Ok(0.75));
        assert!(parse_aspect("16:0").is_err());
        assert!(parse_aspect("wide").is_err());
        assert_eq!(parse_position("0.25, 0.8"), Ok([0.25, 0.8]));
        assert!(parse_position("0.25").is_err());
        assert_eq!(parse_region("10,20,300,200"), Ok([10, 20, 300, 200]));
        let z = parse_zoom("3.2-6.0@0.4,0.3x2.5").unwrap();
        assert_eq!(
            (z.start, z.end, z.x, z.y, z.scale),
            (3.2, 6.0, Some(0.4), Some(0.3), Some(2.5))
        );
        let z = parse_zoom("0:05-0:09").unwrap();
        assert_eq!((z.start, z.end, z.x, z.scale), (5.0, 9.0, None, None));
        assert!(parse_zoom("5-3").is_err() && parse_zoom("1-2@0.5").is_err());
        assert_eq!(parse_speed("10-14x2"), Ok([10.0, 14.0, 2.0]));
        assert!(parse_speed("10-14").is_err());
        assert_eq!(parse_crop("0,0,640,360"), Ok([0.0, 0.0, 640.0, 360.0]));
        let b = parse_border("2,#FFFFFF80").unwrap();
        assert_eq!((b.width, b.color.as_deref()), (2.0, Some("#FFFFFF80")));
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
