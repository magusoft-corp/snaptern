//! Image operations (image agent). CONTRACT: signatures and serde shapes are stable.

use crate::spec::{self, BackdropSpec, ImageSpec};
use anyhow::{Context, anyhow, bail};
use image::{RgbaImage, imageops};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use snaptern_core::settings::ImageFormat;
use snaptern_core::{Background, Color, Document, Rect};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// ----- capture -------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DisplayEntry {
    pub id: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
    pub primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WindowEntry {
    pub id: u32,
    pub title: String,
    pub app_name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Connected displays.
pub fn list_displays() -> anyhow::Result<Vec<DisplayEntry>> {
    Ok(snaptern_capture::displays()?
        .into_iter()
        .map(|d| DisplayEntry {
            id: d.id,
            name: d.name,
            x: d.x,
            y: d.y,
            width: d.width,
            height: d.height,
            scale_factor: d.scale_factor,
            primary: d.primary,
        })
        .collect())
}

/// Top-level windows (empty on Wayland).
pub fn list_windows() -> anyhow::Result<Vec<WindowEntry>> {
    Ok(snaptern_capture::windows()?
        .into_iter()
        .map(|w| WindowEntry {
            id: w.id,
            title: w.title,
            app_name: w.app_name,
            x: w.x,
            y: w.y,
            width: w.width,
            height: w.height,
        })
        .collect())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ScreenshotParams {
    /// "screen" (primary or `display`), "all" (every display side by side), "window"
    /// (`window` id; not on Wayland) or "region" (`region`, logical desktop pixels).
    pub target: String,
    #[serde(default)]
    pub display: Option<u32>,
    #[serde(default)]
    pub window: Option<u32>,
    #[serde(default)]
    pub region: Option<[i32; 4]>,
    /// Seconds to wait first.
    #[serde(default)]
    pub delay: Option<f32>,
    /// Window shadow for window captures (default true).
    #[serde(default)]
    pub shadow: Option<bool>,
    /// Applied to the capture before saving.
    #[serde(default)]
    pub spec: Option<ImageSpec>,
    /// .png, .jpg, .webp, .avif, .heic or .jxl; default a PNG in the output folder.
    #[serde(default)]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ImageResult {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    /// Notes for the caller (e.g. unresolved text targets that were skipped).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

pub fn screenshot(params: &ScreenshotParams) -> anyhow::Result<ImageResult> {
    if let Some(delay) = params.delay.filter(|d| d.is_finite() && *d > 0.0) {
        std::thread::sleep(Duration::from_secs_f32(delay));
    }
    let image = match params.target.trim().to_ascii_lowercase().as_str() {
        "" | "screen" | "display" => {
            let id = match params.display {
                Some(id) => id,
                None => {
                    let displays = snaptern_capture::displays()?;
                    displays
                        .iter()
                        .find(|d| d.primary)
                        .or(displays.first())
                        .ok_or_else(|| anyhow!("no display found"))?
                        .id
                }
            };
            snaptern_capture::capture_display(id)?.image
        }
        "all" => desktop_image(&snaptern_capture::capture_all_displays()?)?.0,
        "window" => {
            let id = params
                .window
                .ok_or_else(|| anyhow!("target \"window\" needs `window` (see list_windows)"))?;
            snaptern_capture::capture_window(id, params.shadow.unwrap_or(true))?
        }
        "region" => {
            let [x, y, w, h] = params
                .region
                .ok_or_else(|| anyhow!("target \"region\" needs `region` [x, y, width, height]"))?;
            let (desktop, origin, scale) =
                desktop_image(&snaptern_capture::capture_all_displays()?)?;
            let logical = Rect::new(
                (x - origin.0) as f32,
                (y - origin.1) as f32,
                w as f32,
                h as f32,
            );
            let physical = Rect::new(
                logical.x * scale,
                logical.y * scale,
                logical.width * scale,
                logical.height * scale,
            );
            let (px, py, pw, ph) = physical
                .to_pixels(snaptern_core::Size::new(desktop.width(), desktop.height()))
                .ok_or_else(|| anyhow!("region {:?} is outside every display", params.region))?;
            imageops::crop_imm(&desktop, px, py, pw, ph).to_image()
        }
        other => bail!("unknown screenshot target {other:?} (screen, all, window or region)"),
    };
    let (image, warnings) = apply_spec(image, params.spec.as_ref())?;
    finish(
        &image,
        params.output.as_deref(),
        "screenshot",
        None,
        warnings,
    )
}

/// Every display on one canvas at the highest display scale, laid out as on the
/// desktop. Returns the image, the logical desktop origin and the pixel scale.
fn desktop_image(
    captures: &[snaptern_capture::DisplayCapture],
) -> anyhow::Result<(RgbaImage, (i32, i32), f32)> {
    if captures.is_empty() {
        bail!("no display found");
    }
    let scale = captures
        .iter()
        .map(|c| c.image.width() as f32 / c.info.width.max(1) as f32)
        .fold(1.0f32, f32::max);
    let x0 = captures.iter().map(|c| c.info.x).min().unwrap_or(0);
    let y0 = captures.iter().map(|c| c.info.y).min().unwrap_or(0);
    let x1 = captures
        .iter()
        .map(|c| c.info.x + c.info.width as i32)
        .max()
        .unwrap_or(0);
    let y1 = captures
        .iter()
        .map(|c| c.info.y + c.info.height as i32)
        .max()
        .unwrap_or(0);
    let px = |v: i32| (v as f32 * scale).round() as u32;
    let mut out = RgbaImage::new(px(x1 - x0), px(y1 - y0));
    for c in captures {
        let (w, h) = (px(c.info.width as i32), px(c.info.height as i32));
        let img = if c.image.dimensions() == (w, h) {
            c.image.clone()
        } else {
            imageops::resize(&c.image, w, h, imageops::FilterType::Lanczos3)
        };
        imageops::replace(
            &mut out,
            &img,
            i64::from(px(c.info.x - x0)),
            i64::from(px(c.info.y - y0)),
        );
    }
    Ok((out, (x0, y0), scale))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct WebpageParams {
    pub url: String,
    /// Viewport width in CSS px (default 1440).
    #[serde(default)]
    pub width: Option<u32>,
    /// Viewport height (default 900).
    #[serde(default)]
    pub height: Option<u32>,
    /// Capture the whole scrollable page.
    #[serde(default)]
    pub full_page: bool,
    /// Device scale factor (default 2 for crisp marketing images).
    #[serde(default)]
    pub scale: Option<f32>,
    /// Extra wait after load, in seconds.
    #[serde(default)]
    pub wait: Option<f32>,
    #[serde(default)]
    pub spec: Option<ImageSpec>,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

/// Screenshot of a web page with a local headless Chrome/Chromium/Edge.
///
/// `full_page` renders into a very tall window (up to 10000 device pixels) and trims
/// the uniform rows below the content, so pages that size themselves to the viewport
/// height (`100vh` layouts) are taller than in a browser, and longer pages are cut off.
pub fn capture_webpage(params: &WebpageParams) -> anyhow::Result<ImageResult> {
    let browser = find_browser().ok_or_else(|| {
        anyhow!(
            "no Chrome, Chromium, Edge or Brave found; install one or set SNAPTERN_BROWSER \
             to its executable"
        )
    })?;
    let url = page_url(&params.url)?;
    let width = params.width.unwrap_or(1440).clamp(200, 8192);
    let height = params.height.unwrap_or(900).clamp(200, 8192);
    let scale = params.scale.unwrap_or(2.0).clamp(0.5, 4.0);
    // Tall enough for most landing pages; taller windows render very slowly without a GPU.
    const MAX_DEVICE_SIDE: f32 = 10_000.0;
    let window_height = if params.full_page {
        ((MAX_DEVICE_SIDE / scale) as u32).max(height)
    } else {
        height
    };
    let work = unique_temp_dir("snaptern-browser")?;
    let shot = work.join("page.png");
    let budget_ms = (params.wait.unwrap_or(0.0).max(0.0) * 1000.0) as u64 + 500;
    let mut cmd = std::process::Command::new(&browser);
    cmd.arg("--headless")
        .arg("--disable-gpu")
        .arg("--hide-scrollbars")
        .arg("--mute-audio")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-extensions")
        .arg("--disable-sync")
        .arg("--run-all-compositor-stages-before-draw")
        // Unattended: never wait for the login keychain (macOS) or a password store,
        // and skip background network chatter.
        .arg("--use-mock-keychain")
        .arg("--password-store=basic")
        .arg("--disable-background-networking")
        .arg("--disable-component-update")
        .arg(format!(
            "--user-data-dir={}",
            work.join("profile").display()
        ))
        .arg(format!("--window-size={width},{window_height}"))
        .arg(format!("--force-device-scale-factor={scale}"))
        .arg(format!("--virtual-time-budget={budget_ms}"))
        .arg(format!("--screenshot={}", shot.display()))
        .arg(&url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let limit = if params.full_page { 180 } else { 60 };
    let result = run_with_timeout(cmd, Duration::from_secs(limit + budget_ms / 1000), &shot);
    let loaded = result.and_then(|stderr| {
        image::open(&shot)
            .map(|i| i.into_rgba8())
            .with_context(|| format!("{} did not write a screenshot: {stderr}", browser.display()))
    });
    let _ = std::fs::remove_dir_all(&work);
    let mut image = loaded?;
    if params.full_page {
        let min = (height as f32 * scale).round() as u32;
        image = trim_bottom(image, min);
    }
    let (image, warnings) = apply_spec(image, params.spec.as_ref())?;
    finish(&image, params.output.as_deref(), "webpage", None, warnings)
}

/// URLs pass through; existing local paths become `file://` URLs.
fn page_url(input: &str) -> anyhow::Result<String> {
    let s = input.trim();
    if s.is_empty() {
        bail!("url is empty");
    }
    if s.contains("://") || s.starts_with("data:") || s.starts_with("about:") {
        return Ok(s.to_owned());
    }
    let path = Path::new(s);
    if path.exists() {
        let abs = path.canonicalize()?;
        let text = abs.to_string_lossy().replace('\\', "/");
        let text = text.trim_start_matches("//?/");
        return Ok(if text.starts_with('/') {
            format!("file://{text}")
        } else {
            format!("file:///{text}")
        });
    }
    Ok(format!("https://{s}"))
}

/// Chrome-family browser: `$SNAPTERN_BROWSER`, then `PATH`, then common install paths.
pub fn find_browser() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("SNAPTERN_BROWSER").map(PathBuf::from)
        && p.is_file()
    {
        return Some(p);
    }
    let names = [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "chrome",
        "microsoft-edge",
        "microsoft-edge-stable",
        "msedge",
        "brave-browser",
        "brave",
    ];
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in names {
                let candidate = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg!(target_os = "macos") {
        let apps = [
            "Google Chrome.app/Contents/MacOS/Google Chrome",
            "Chromium.app/Contents/MacOS/Chromium",
            "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "Brave Browser.app/Contents/MacOS/Brave Browser",
        ];
        let mut roots = vec![PathBuf::from("/Applications")];
        if let Some(home) = std::env::var_os("HOME") {
            roots.push(PathBuf::from(home).join("Applications"));
        }
        for root in roots {
            candidates.extend(apps.iter().map(|a| root.join(a)));
        }
    }
    if cfg!(windows) {
        let apps = [
            r"Google\Chrome\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
            r"BraveSoftware\Brave-Browser\Application\brave.exe",
            r"Chromium\Application\chrome.exe",
        ];
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(root) = std::env::var_os(var) {
                candidates.extend(apps.iter().map(|a| PathBuf::from(&root).join(a)));
            }
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Runs the browser until it exits, or until `output` has been written completely (some
/// headless builds keep running after the screenshot), killing it after `timeout`.
/// Returns the end of its stderr.
fn run_with_timeout(
    mut cmd: std::process::Command,
    timeout: Duration,
    output: &Path,
) -> anyhow::Result<String> {
    use std::io::Read;
    let mut child = cmd.spawn().context("cannot start the browser")?;
    let mut stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    let tail = |text: String| text.lines().rev().take(4).collect::<Vec<_>>().join(" | ");
    let start = Instant::now();
    let mut last_size = None;
    let mut stable_since = Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        // Done once the screenshot exists and stopped growing for half a second.
        let size = std::fs::metadata(output)
            .ok()
            .map(|m| m.len())
            .filter(|&n| n > 0);
        if size != last_size {
            last_size = size;
            stable_since = Instant::now();
        } else if size.is_some() && stable_since.elapsed() > Duration::from_millis(500) {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            let text = reader.join().unwrap_or_default();
            bail!(
                "the browser did not finish within {} s: {}",
                timeout.as_secs(),
                tail(text)
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(tail(reader.join().unwrap_or_default()))
}

/// Removes trailing rows identical to the bottom row (blank space below a page), keeping
/// at least `min_height` rows.
pub fn trim_bottom(image: RgbaImage, min_height: u32) -> RgbaImage {
    let (w, h) = image.dimensions();
    if h <= min_height || w == 0 {
        return image;
    }
    let row = |y: u32| &image.as_raw()[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
    let last = row(h - 1);
    let same = |y: u32| row(y).iter().zip(last).all(|(a, b)| a.abs_diff(*b) <= 2);
    let mut bottom = h;
    while bottom > min_height && same(bottom - 1) {
        bottom -= 1;
    }
    // Keep a little of the page's bottom margin.
    let keep = (bottom + (h - bottom).min(w / 40)).max(min_height).min(h);
    if keep == h {
        image
    } else {
        imageops::crop_imm(&image, 0, 0, w, keep).to_image()
    }
}

fn unique_temp_dir(prefix: &str) -> anyhow::Result<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

// ----- editing -------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AnnotateParams {
    pub input: PathBuf,
    pub spec: ImageSpec,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

/// Applies annotations, crop, backdrop and scale; resolves text targets with OCR.
pub fn annotate(params: &AnnotateParams) -> anyhow::Result<ImageResult> {
    let image = load_image(&params.input)?;
    let (image, warnings) = apply_spec(image, Some(&params.spec))?;
    finish(
        &image,
        params.output.as_deref(),
        "annotated",
        None,
        warnings,
    )
}

/// Renders `spec` onto `image` (OCR runs only when a text target is used). Returns the
/// flattened image and warnings about skipped annotations.
pub fn apply_spec(
    image: RgbaImage,
    spec: Option<&ImageSpec>,
) -> anyhow::Result<(RgbaImage, Vec<String>)> {
    let Some(spec) = spec else {
        return Ok((image, Vec::new()));
    };
    let mut warnings = Vec::new();
    let lines = if spec.needs_ocr() {
        match recognize(&image) {
            Ok(lines) => Some(lines),
            Err(e) => {
                warnings.push(format!("text targets unavailable: {e}"));
                None
            }
        }
    } else {
        None
    };
    let (doc, skipped) = spec::to_document(spec, image, lines.as_deref())?;
    warnings.extend(skipped);
    let mut out = snaptern_render::export(&doc);
    if let Some(scale) = spec
        .scale
        .filter(|s| s.is_finite() && *s > 0.0 && *s != 1.0)
    {
        let w = ((out.width() as f32 * scale).round() as u32).max(1);
        let h = ((out.height() as f32 * scale).round() as u32).max(1);
        out = imageops::resize(&out, w, h, imageops::FilterType::Lanczos3);
    }
    Ok((out, warnings))
}

/// Whether OCR models and the ONNX runtime are installed.
pub fn ocr_ready() -> bool {
    snaptern_ml::ocr_available() && snaptern_ml::runtime_path().is_some()
}

fn recognize(image: &RgbaImage) -> anyhow::Result<Vec<snaptern_ml::TextLine>> {
    if !ocr_ready() {
        bail!("OCR models or ONNX Runtime are not installed (see scripts/fetch-models.sh)");
    }
    Ok(snaptern_ml::recognize_text(image)?)
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BeautifyParams {
    pub input: PathBuf,
    #[serde(default)]
    pub backdrop: BackdropSpec,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

/// Puts the image on a gradient backdrop with padding, rounded corners and shadow.
pub fn beautify(params: &BeautifyParams) -> anyhow::Result<ImageResult> {
    let image = load_image(&params.input)?;
    let spec = ImageSpec {
        backdrop: Some(params.backdrop.clone()),
        ..ImageSpec::default()
    };
    let (image, warnings) = apply_spec(image, Some(&spec))?;
    finish(
        &image,
        params.output.as_deref(),
        "beautified",
        None,
        warnings,
    )
}

/// Names of the built-in backdrop presets: the gradients, then the procedural wallpapers.
pub fn backdrop_presets() -> Vec<String> {
    backdrop_preset_entries()
        .into_iter()
        .map(|e| e.name)
        .collect()
}

/// A backdrop preset and its kind ("gradient" or "wallpaper").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PresetEntry {
    pub name: String,
    pub kind: String,
}

/// Every backdrop preset with its kind, gradients first.
pub fn backdrop_preset_entries() -> Vec<PresetEntry> {
    let entry = |name: &str, kind: &str| PresetEntry {
        name: name.to_owned(),
        kind: kind.to_owned(),
    };
    spec::BACKDROP_PRESETS
        .iter()
        .map(|n| entry(n, "gradient"))
        .chain(
            spec::wallpaper_presets()
                .into_iter()
                .map(|n| entry(n, "wallpaper")),
        )
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ComposeParams {
    pub inputs: Vec<PathBuf>,
    /// "row", "column" or "grid" (default "row").
    #[serde(default)]
    pub layout: Option<String>,
    /// Gap between images in px (default 32, scaled up for large images).
    #[serde(default)]
    pub gap: Option<f32>,
    #[serde(default)]
    pub backdrop: Option<BackdropSpec>,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

/// Several images on one canvas (before/after, feature grids).
///
/// Images keep their aspect ratio and are never enlarged: a row uses the smallest
/// height, a column and a grid the smallest width. With a backdrop, each image gets
/// rounded corners and its own shadow.
pub fn compose(params: &ComposeParams) -> anyhow::Result<ImageResult> {
    if params.inputs.is_empty() {
        bail!("compose needs at least one input");
    }
    let images = params
        .inputs
        .iter()
        .map(|p| load_image(p))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let sizes: Vec<(u32, u32)> = images.iter().map(|i| i.dimensions()).collect();
    let layout = params.layout.as_deref().unwrap_or("row");
    let (lw, lh) = sizes
        .iter()
        .fold((0, 0), |(w, h), s| (w.max(s.0), h.max(s.1)));
    let gap = params
        .gap
        .unwrap_or(32.0 * spec::size_scale(lw, lh))
        .max(0.0);
    let (rects, (tw, th)) = compose_layout(&sizes, layout, gap)?;
    let scaled: Vec<RgbaImage> = images
        .iter()
        .zip(&rects)
        .map(|(img, r)| {
            let (w, h) = (
                r.width.round().max(1.0) as u32,
                r.height.round().max(1.0) as u32,
            );
            if img.dimensions() == (w, h) {
                img.clone()
            } else {
                imageops::resize(img, w, h, imageops::FilterType::Lanczos3)
            }
        })
        .collect();
    let (canvas_w, canvas_h) = (tw.ceil() as u32, th.ceil() as u32);
    let out = match &params.backdrop {
        None => {
            let mut canvas = RgbaImage::new(canvas_w, canvas_h);
            for (img, r) in scaled.iter().zip(&rects) {
                imageops::overlay(&mut canvas, img, r.x.round() as i64, r.y.round() as i64);
            }
            canvas
        }
        Some(spec) => {
            let mut pictures = std::collections::BTreeMap::new();
            let mut frame =
                spec::backdrop_with_images(spec, canvas_w, canvas_h, &mut |path: &Path| {
                    let id = pictures.len() as u64 + 1;
                    pictures.insert(id, std::sync::Arc::new(spec::load_backdrop_image(path)?));
                    Ok(id)
                })?;
            let pad = frame.padding.ceil() as u32;
            let mut canvas = RgbaImage::new(canvas_w + 2 * pad, canvas_h + 2 * pad);
            // Shadows first, then every image, so no shadow falls on a neighbor.
            let tiles: Vec<(RgbaImage, RgbaImage, u32)> = scaled
                .iter()
                .map(|img| framed_tile(img, frame.corner_radius, frame.shadow))
                .collect();
            for pass in 0..2 {
                for ((shadow, rounded, margin), r) in tiles.iter().zip(&rects) {
                    let x = r.x.round() as i64 + i64::from(pad) - i64::from(*margin);
                    let y = r.y.round() as i64 + i64::from(pad) - i64::from(*margin);
                    imageops::overlay(&mut canvas, if pass == 0 { shadow } else { rounded }, x, y);
                }
            }
            frame.padding = 0.0;
            frame.corner_radius = 0.0;
            frame.shadow = 0.0;
            frame.shadow_style = None;
            frame.inset = 0.0;
            frame.border = None;
            let mut doc = Document::new(canvas);
            doc.images = pictures;
            doc.state.backdrop = frame;
            snaptern_render::export(&doc)
        }
    };
    finish(&out, params.output.as_deref(), "composed", None, Vec::new())
}

/// The shadow and the rounded image of one compose tile, each on a transparent canvas
/// grown by the returned margin on every side.
fn framed_tile(img: &RgbaImage, radius: f32, shadow: f32) -> (RgbaImage, RgbaImage, u32) {
    let (w, h) = img.dimensions();
    // Mirrors the renderer's backdrop shadow blur so nothing is clipped.
    let sigma = (w.min(h) as f32 * 0.04).clamp(5.0, 32.0) * (0.7 + shadow * 0.55);
    let margin = if shadow > 0.0 {
        (sigma * 3.6).ceil() as u32
    } else {
        0
    };
    let render = |base: RgbaImage, shadow: f32| {
        let mut doc = Document::new(base);
        doc.state.backdrop = snaptern_core::Backdrop {
            enabled: true,
            background: Background::Solid {
                color: Color::TRANSPARENT,
            },
            padding: margin as f32,
            corner_radius: radius,
            shadow,
            aspect: None,
            ..Default::default()
        };
        snaptern_render::export(&doc)
    };
    let shadow_layer = if shadow > 0.0 {
        render(RgbaImage::new(w, h), shadow)
    } else {
        RgbaImage::new(w, h)
    };
    (shadow_layer, render(img.clone(), 0.0), margin)
}

/// Positions of images of `sizes` laid out as "row", "column" or "grid" with `gap`,
/// and the total size. Images are scaled to a common height (row) or width (column,
/// grid) without enlarging any of them.
pub fn compose_layout(
    sizes: &[(u32, u32)],
    layout: &str,
    gap: f32,
) -> anyhow::Result<(Vec<Rect>, (f32, f32))> {
    if sizes.iter().any(|(w, h)| *w == 0 || *h == 0) {
        bail!("cannot compose an empty image");
    }
    let min_h = sizes.iter().map(|s| s.1).min().unwrap_or(1) as f32;
    let min_w = sizes.iter().map(|s| s.0).min().unwrap_or(1) as f32;
    let fit_w = |&(w, h): &(u32, u32)| (min_w, (h as f32 * min_w / w as f32).round());
    let mut rects = Vec::with_capacity(sizes.len());
    match layout.trim().to_ascii_lowercase().as_str() {
        "row" | "" => {
            let mut x = 0.0;
            for &(w, h) in sizes {
                let sw = (w as f32 * min_h / h as f32).round();
                rects.push(Rect::new(x, 0.0, sw, min_h));
                x += sw + gap;
            }
            Ok((rects, (x - gap, min_h)))
        }
        "column" => {
            let mut y = 0.0;
            for s in sizes {
                let (w, h) = fit_w(s);
                rects.push(Rect::new(0.0, y, w, h));
                y += h + gap;
            }
            Ok((rects, (min_w, y - gap)))
        }
        "grid" => {
            let cols = (sizes.len() as f32).sqrt().ceil().max(1.0) as usize;
            let mut y = 0.0;
            for row in sizes.chunks(cols) {
                let row_h = row.iter().map(|s| fit_w(s).1).fold(0.0, f32::max);
                for (i, s) in row.iter().enumerate() {
                    let (w, h) = fit_w(s);
                    let x = i as f32 * (min_w + gap);
                    rects.push(Rect::new(x, y + ((row_h - h) / 2.0).round(), w, h));
                }
                y += row_h + gap;
            }
            let width = cols as f32 * min_w + (cols - 1) as f32 * gap;
            Ok((rects, (width, y - gap)))
        }
        other => bail!("unknown layout {other:?} (row, column or grid)"),
    }
}

// ----- analysis ------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TextBox {
    pub text: String,
    /// `[x, y, width, height]` in image pixels.
    pub rect: [f32; 4],
    pub confidence: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct OcrParams {
    pub input: PathBuf,
    /// Only lines containing this text (case-insensitive).
    #[serde(default)]
    pub find: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct OcrResult {
    pub text: String,
    pub lines: Vec<TextBox>,
}

pub fn ocr(params: &OcrParams) -> anyhow::Result<OcrResult> {
    let image = load_image(&params.input)?;
    let mut lines = recognize(&image)?;
    if let Some(find) = params.find.as_deref().map(str::to_lowercase) {
        lines.retain(|l| l.text.to_lowercase().contains(&find));
    }
    Ok(OcrResult {
        text: snaptern_ml::lines_to_text(&lines, true),
        lines: lines
            .iter()
            .map(|l| TextBox {
                text: l.text.clone(),
                rect: xywh(l.bbox),
                confidence: l.confidence,
            })
            .collect(),
    })
}

fn xywh(r: Rect) -> [f32; 4] {
    [r.x, r.y, r.width, r.height]
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RedactParams {
    pub input: PathBuf,
    /// Any of "email", "phone", "card", "iban", "ip", "url" (default: all but url).
    #[serde(default)]
    pub kinds: Option<Vec<String>>,
    /// Extra texts to hide (case-insensitive).
    #[serde(default)]
    pub texts: Vec<String>,
    /// Regular expressions; matching text found by OCR is hidden (case-insensitive).
    #[serde(default)]
    pub patterns: Vec<String>,
    /// Rectangles `[x, y, width, height]` (image pixels) to hide as they are.
    #[serde(default)]
    pub rects: Vec<[f32; 4]>,
    /// Also hide password fields (masked •••• text, or the value next to a Password label).
    #[serde(default)]
    pub passwords: bool,
    /// When set, only `texts`, `patterns`, `rects` and `passwords` are hidden (no automatic
    /// emails, phone numbers…). Default false.
    #[serde(default)]
    pub only_listed: bool,
    /// "blur", "pixelate" or "redact" (solid box, default).
    #[serde(default)]
    pub style: Option<String>,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RedactResult {
    #[serde(flatten)]
    pub image: ImageResult,
    pub hidden: Vec<TextBox>,
}

/// Finds and hides sensitive text (emails, phone and card numbers…).
pub fn redact(params: &RedactParams) -> anyhow::Result<RedactResult> {
    use snaptern_ml::SensitiveKind as K;
    let kinds: Vec<K> = match &params.kinds {
        None => vec![K::Email, K::Phone, K::CardNumber, K::Iban, K::IpAddress],
        Some(names) => names
            .iter()
            .map(|n| match n.trim().to_ascii_lowercase().as_str() {
                "email" => Ok(K::Email),
                "phone" => Ok(K::Phone),
                "card" => Ok(K::CardNumber),
                "iban" => Ok(K::Iban),
                "ip" => Ok(K::IpAddress),
                "url" => Ok(K::Url),
                other => Err(anyhow!(
                    "unknown kind {other:?} (email, phone, card, iban, ip or url)"
                )),
            })
            .collect::<anyhow::Result<_>>()?,
    };
    let style = params
        .style
        .as_deref()
        .unwrap_or("redact")
        .to_ascii_lowercase();
    if !matches!(style.as_str(), "blur" | "pixelate" | "redact") {
        bail!("unknown style {style:?} (blur, pixelate or redact)");
    }
    let patterns: Vec<regex::Regex> = params
        .patterns
        .iter()
        .filter(|p| !p.trim().is_empty())
        .map(|p| {
            regex::RegexBuilder::new(p)
                .case_insensitive(true)
                .build()
                .map_err(|e| anyhow!("invalid pattern {p:?}: {e}"))
        })
        .collect::<anyhow::Result<_>>()?;
    let image = load_image(&params.input)?;
    let needs_ocr =
        !params.only_listed || !params.texts.is_empty() || !patterns.is_empty() || params.passwords;
    let lines = if needs_ocr {
        recognize(&image)?
    } else {
        Vec::new()
    };
    let mut hidden: Vec<TextBox> = if params.only_listed {
        Vec::new()
    } else {
        snaptern_ml::find_sensitive(&lines)
            .into_iter()
            .filter(|m| kinds.contains(&m.kind))
            .map(|m| TextBox {
                text: m.text,
                rect: xywh(m.bbox),
                confidence: 1.0,
            })
            .collect()
    };
    for re in &patterns {
        for line in &lines {
            for m in re.find_iter(&line.text) {
                for rect in spec::find_text(std::slice::from_ref(line), m.as_str()) {
                    hidden.push(TextBox {
                        text: m.as_str().to_string(),
                        rect: xywh(rect),
                        confidence: line.confidence,
                    });
                }
            }
        }
    }
    if params.passwords {
        for rect in crate::agent::redact::password_boxes(&lines) {
            hidden.push(TextBox {
                text: "password".into(),
                rect: xywh(rect),
                confidence: 1.0,
            });
        }
    }
    for r in &params.rects {
        if r[2] > 0.0 && r[3] > 0.0 {
            hidden.push(TextBox {
                text: String::new(),
                rect: *r,
                confidence: 1.0,
            });
        }
    }
    for query in params.texts.iter().filter(|t| !t.trim().is_empty()) {
        for line in &lines {
            for rect in spec::find_text(std::slice::from_ref(line), query) {
                hidden.push(TextBox {
                    text: query.clone(),
                    rect: xywh(rect),
                    confidence: line.confidence,
                });
            }
        }
    }
    let (w, h) = image.dimensions();
    let s = spec::size_scale(w, h);
    let mut doc = Document::new(image);
    for b in &hidden {
        let [x, y, bw, bh] = b.rect;
        let rect = Rect::new(x, y, bw, bh).inflate((bh * 0.15).max(2.0 * s));
        let shape = match style.as_str() {
            "blur" => snaptern_core::Shape::Blur {
                rect,
                radius: (bh * 0.5).max(10.0 * s),
            },
            "pixelate" => snaptern_core::Shape::Pixelate {
                rect,
                block: (bh * 0.35).max(8.0 * s),
            },
            _ => snaptern_core::Shape::Redact { rect },
        };
        let style = snaptern_core::Style {
            stroke: Color::BLACK,
            fill: Some(Color::BLACK),
            shadow: false,
            ..snaptern_core::Style::default()
        };
        doc.add(shape, style);
    }
    let out = snaptern_render::export(&doc);
    let image = finish(&out, params.output.as_deref(), "redacted", None, Vec::new())?;
    Ok(RedactResult { image, hidden })
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RemoveBackgroundParams {
    pub input: PathBuf,
    /// "fast" (U²-Netp) or "quality" (BiRefNet when installed).
    #[serde(default)]
    pub quality: Option<String>,
    /// What goes behind the subject: remove (default; transparent PNG), blur, or a scene
    /// (backdrop, sunset, ocean, mint, graphite, white).
    #[serde(default)]
    pub behind: Option<String>,
    #[serde(default)]
    pub output: Option<PathBuf>,
}

pub fn remove_background(params: &RemoveBackgroundParams) -> anyhow::Result<ImageResult> {
    use snaptern_ml::BackgroundPreference as P;
    let preference = match params
        .quality
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        None | Some("quality") => P::Quality,
        Some("fast") => P::Fast,
        Some(other) => bail!("unknown quality {other:?} (fast or quality)"),
    };
    if !snaptern_ml::background_removal_available() || snaptern_ml::runtime_path().is_none() {
        bail!(
            "background removal models or ONNX Runtime are not installed (see scripts/fetch-models.sh)"
        );
    }
    let image = load_image(&params.input)?;
    let behind = params
        .behind
        .as_deref()
        .map(|b| b.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let scene = snaptern_core::Scene::ALL
        .into_iter()
        .find(|s| s.label().eq_ignore_ascii_case(&behind));
    let (out, suffix) = match (behind.as_str(), scene) {
        ("" | "remove", _) => (
            snaptern_ml::remove_background_with(&image, preference)?,
            "cutout",
        ),
        ("blur", _) => {
            let matte = snaptern_ml::subject_matte_with(&image, preference)?;
            let out = snaptern_render::put_behind(&image, &matte, snaptern_render::Behind::Blur);
            (out, "blurred")
        }
        (_, Some(scene)) => {
            let matte = snaptern_ml::subject_matte_with(&image, preference)?;
            let bg = scene.background(&snaptern_core::Backdrop::default().background);
            let (w, h) = image.dimensions();
            let images = snaptern_render::Images::new();
            let picture = snaptern_render::render_background(&bg, 0.0, w, h, &images);
            let behind = snaptern_render::Behind::Picture(&picture);
            (
                snaptern_render::put_behind(&image, &matte, behind),
                "replaced",
            )
        }
        (other, None) => bail!(
            "unknown background {other:?}: use remove, blur, backdrop, sunset, ocean, mint, graphite or white"
        ),
    };
    finish(&out, params.output.as_deref(), suffix, None, Vec::new())
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct QrResult {
    pub text: String,
    pub rect: [f32; 4],
}

pub fn decode_qr(input: &std::path::Path) -> anyhow::Result<Vec<QrResult>> {
    let image = load_image(input)?;
    Ok(snaptern_ml::decode_qr(&image)
        .into_iter()
        .map(|q| QrResult {
            text: q.text,
            rect: xywh(q.bbox),
        })
        .collect())
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ContrastResult {
    pub ratio: f32,
    pub wcag_aa: bool,
    pub wcag_aaa: bool,
    pub apca_lc: f32,
}

/// WCAG and APCA contrast of two `#RRGGBB` colors. A translucent foreground
/// (`#RRGGBBAA`) is blended over the background first.
pub fn contrast(foreground: &str, background: &str) -> anyhow::Result<ContrastResult> {
    let bg = spec::parse_color(background)?.with_alpha(255);
    let fg = spec::parse_color(foreground)?;
    let a = f32::from(fg.a) / 255.0;
    let mix = |f: u8, b: u8| (f32::from(f) * a + f32::from(b) * (1.0 - a)).round() as u8;
    let fg = Color::rgb(mix(fg.r, bg.r), mix(fg.g, bg.g), mix(fg.b, bg.b));
    let ratio = fg.contrast_ratio(bg);
    // Compare rounded to two decimals like WCAG checkers do (4.499 fails, 4.5 passes).
    let rounded = (ratio * 100.0).round() / 100.0;
    Ok(ContrastResult {
        ratio: rounded,
        wcag_aa: rounded >= 4.5,
        wcag_aaa: rounded >= 7.0,
        apca_lc: (fg.apca_contrast(bg) * 10.0).round() / 10.0,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ConvertParams {
    /// PNG, JPEG, WebP, AVIF, HEIC/HEIF, JPEG XL, BMP, GIF, TIFF or .snaptern.
    pub input: PathBuf,
    /// .png, .jpg, .webp, .avif, .heic, .jxl or .snaptern; the extension picks the format.
    pub output: PathBuf,
    /// jpg 1-100 (default 90), avif/heic (50), jxl (100 = lossless); png/webp are lossless.
    #[serde(default)]
    pub quality: Option<u8>,
    /// Longest side in px.
    #[serde(default)]
    pub max_size: Option<u32>,
    /// png, jpg, webp, avif, heic or jxl; adds the extension to an output without one.
    #[serde(default)]
    pub format: Option<String>,
}

/// `output` with the extension `format` names (added when missing; a different one is an
/// error).
fn with_format(output: &Path, format: Option<&str>) -> anyhow::Result<PathBuf> {
    let Some(name) = format else {
        return Ok(output.to_path_buf());
    };
    let format = ImageFormat::from_extension(name)
        .ok_or_else(|| anyhow!("unknown format {name:?} (png, jpg, webp, avif, heic or jxl)"))?;
    match output.extension().and_then(|e| e.to_str()) {
        None => Ok(output.with_extension(format.extension())),
        Some(ext) if ImageFormat::from_extension(ext) == Some(format) => Ok(output.to_path_buf()),
        Some(ext) => bail!(
            "the output extension .{ext} doesn't match the format {}",
            format.label()
        ),
    }
}

/// Converts images and renders `.snaptern` projects to images (and back).
pub fn convert(params: &ConvertParams) -> anyhow::Result<ImageResult> {
    let output = with_format(&params.output, params.format.as_deref())?;
    let params = &ConvertParams {
        output,
        ..params.clone()
    };
    let to_project = has_extension(&params.output, "snaptern");
    let resize = |img: RgbaImage| match params.max_size.filter(|m| *m > 0) {
        Some(max) if img.width().max(img.height()) > max => {
            let k = max as f32 / img.width().max(img.height()) as f32;
            let w = ((img.width() as f32 * k).round() as u32).max(1);
            let h = ((img.height() as f32 * k).round() as u32).max(1);
            imageops::resize(&img, w, h, imageops::FilterType::Lanczos3)
        }
        _ => img,
    };
    if to_project {
        let doc = if has_extension(&params.input, "snaptern") && params.max_size.is_none() {
            snaptern_core::project::load_project(&params.input)?
        } else {
            Document::new(resize(load_image(&params.input)?))
        };
        if let Some(dir) = params.output.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        snaptern_core::project::save_project(&doc, &params.output)
            .with_context(|| format!("cannot write {}", params.output.display()))?;
        let rendered = snaptern_render::export(&doc);
        return Ok(ImageResult {
            path: params.output.clone(),
            width: rendered.width(),
            height: rendered.height(),
            warnings: Vec::new(),
        });
    }
    let image = resize(load_image(&params.input)?);
    finish(
        &image,
        Some(&params.output),
        "converted",
        params.quality,
        Vec::new(),
    )
}

// ----- files ---------------------------------------------------------------------------

fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(ext))
}

/// Opens an image file, rendering `.snaptern` projects (annotations, crop, backdrop).
pub fn load_image(path: &Path) -> anyhow::Result<RgbaImage> {
    if has_extension(path, "snaptern") {
        let doc = snaptern_core::project::load_project(path)
            .with_context(|| format!("cannot open project {}", path.display()))?;
        return Ok(snaptern_render::export(&doc));
    }
    snaptern_media::image_codec::open_image(path)
        .with_context(|| format!("cannot open image {}", path.display()))
}

/// Saves by extension: .png (default when there is none; lossless), .jpg/.jpeg (quality
/// default 90; transparency flattened onto white), .webp (lossless), .avif (default 50),
/// .heic (default 50; flattened onto white) or .jxl (default 100 = lossless).
pub fn save_image(image: &RgbaImage, path: &Path, quality: Option<u8>) -> anyhow::Result<()> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_else(|| "png".into());
    let Some(format) = ImageFormat::from_extension(&ext) else {
        bail!("unsupported output format .{ext} (png, jpg, webp, avif, heic or jxl)");
    };
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let quality = quality.unwrap_or(format.default_quality()).clamp(1, 100);
    snaptern_media::image_codec::write_image(image, format, quality, path)
        .with_context(|| format!("cannot write {}", path.display()))
}

/// Saves `image` to `output` (or a new file named after `stem`) and describes it.
fn finish(
    image: &RgbaImage,
    output: Option<&Path>,
    stem: &str,
    quality: Option<u8>,
    warnings: Vec<String>,
) -> anyhow::Result<ImageResult> {
    let path = crate::output_path(output, stem, "png")?;
    save_image(image, &path, quality)?;
    Ok(ImageResult {
        path,
        width: image.width(),
        height: image.height(),
        warnings,
    })
}
