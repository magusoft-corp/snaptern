# Screen Studio parity: research, gap analysis and implementation spec

Date: 2026-11-28.
Scope: what Screen Studio does, how open-source alternatives implement the same things, what Snaptern lacks, and a work-package plan that fits Snaptern's architecture.

## 0. Summary

Screen Studio is a macOS-only recorder whose value is in post-processing: a styled canvas (wallpaper, padding, rounded corners, shadow), automatic zoom on clicks, a re-drawn smoothed cursor, and motion blur.
Snaptern today has a basic backdrop for images only (solid colour or two-stop linear gradient, padding, radius, shadow strength, three aspect ratios in the UI) and nothing of this kind for video.
Snaptern already records a 60 Hz cursor track next to every recording (`<stem>.cursor.json`) on X11, macOS and Windows, but nothing reads it yet.
The recommended design keeps the project's "canvas on CPU" decision: backgrounds are generated procedurally by `snaptern-render`, and styled video is composed frame by frame in Rust between a streaming ffmpeg decoder and a streaming ffmpeg encoder.
No image assets need to be bundled, so there is no licence risk; every open-source alternative that bundles wallpapers ships Apple's macOS wallpapers, which a GPL project should not copy.
The work splits into one short contract commit and eight packages that touch disjoint files.

Confidence notes.
Screen Studio's guide pages were read directly and are quoted in section 1.
The Screen Studio changelog page is rendered client-side and could not be read; release facts for 4.0 and 4.1 come from third-party headlines and are marked "unverified".
The home page was read through a summarising fetcher, so items that appear only there are marked "home page".
Spring and timing numbers in section 4 are starting values to tune by eye, not measurements of Screen Studio.

## 1. Screen Studio feature inventory

Legend for the last column: P0 = the backdrop request itself, P1 = the core "Screen Studio look" for video, P2 = valuable follow-up, P3 = large or optional, Out = conflicts with offline/GPL/cross-platform goals.

### 1.1 Background and frame

| Feature | Screen Studio behaviour | Snaptern today | Priority |
|---|---|---|---|
| Wallpaper | "Choose from a selection of wallpapers, including macOS native options" | None | P0 (procedural) |
| Gradient | "Generate a wallpaper with a gradient based on your chosen color" | 8 fixed two-stop linear gradients | P0 |
| Color | Plain single colour | 2 solid presets, no picker in the backdrop panel | P0 |
| Image | Upload your own image | None | P0 |
| Unsplash photo | Online picker (home page) | None | Out (offline) |
| Background blur | Blur slider for image backgrounds (seen in reviews and in every clone) | None | P0 |
| Padding | Space around the recording; minimum value means no background | Yes (pixels) | Done, add percent UI |
| Rounded corners | Degree of rounding | Yes | Done |
| Inset | "Additional space, or frame, within your main video" | None | P0 |
| Shadow | Drop shadow on/off; home page mentions angle, distance and softness | One strength value | P0 (advanced controls) |
| Aspect ratio | Auto, Wide 16:9, Vertical 9:16, Square 1:1, Classic 4:3, Tall 3:4 | Images: Auto, 16:9, 4:3, 1:1 in UI; any ratio via CLI | P0 |
| "Always keep zoomed in" | Visible area is cropped to the ratio and follows the cursor | None | P2 |
| Reel mode | Preview with Instagram/TikTok interface overlays (home page) | None | P3 |
| Device frames | iPhone/iPad mockup around device recordings | None | P3 |

### 1.2 Zoom

| Feature | Screen Studio behaviour | Snaptern today | Priority |
|---|---|---|---|
| Auto zoom | "Automatically detects the click positions and zooms in on those areas"; all zooms are created from clicks by default | None | P1 |
| Zoom track | Click the zoom timeline to add; purple blocks; drag edges to change length | None | P1 |
| Zoom level | Per-zoom level setting | None | P1 |
| Auto or Manual per zoom | Manual shows a dot you move to the target area | None | P1 |
| Instant animation | Per-zoom toggle that removes the animation | None | P1 |
| Disable / remove | Right-click a zoom | None | P1 |
| Screen animation style | "Focused" (settles quickly, readable text) or "Smooth" | None | P1 |
| Loupe zoom | A magnifier-style zoom as an alternative to the classic one (home page) | Magnifier annotation exists for images and timed markups | P2 |
| ML upscaler | "6.5x real-time upscaler" for sharp close-ups (home page) | None | P3 (record at physical resolution instead) |

### 1.3 Cursor

| Feature | Screen Studio behaviour | Snaptern today | Priority |
|---|---|---|---|
| Smooth movement | Raw path is smoothed; can be disabled | Cursor is baked into frames | P1 |
| Cursor animation style | Smooth, Medium, Rapid, None | None | P1 |
| Size | Adjustable after recording | None | P1 |
| Hide cursor | Whole recording, or specific sections | Record-time only (`show_cursor`) | P1 |
| Hide if not moving | Fades when idle | None | P1 |
| Click effects | Circle or ripple on click (home page) | `record_show_clicks` setting exists but is not used anywhere | P1 |
| Cursor type | macOS or Touch style | None | P2 |
| Always use default cursor | No shape changes | None | P1 (trivial once styled) |
| Loop cursor position | Returns to its start near the end for seamless loops | None | P2 |
| Rotate while moving | Slight tilt | None | P2 |
| Stop movement at end | No stray movement to the stop button | None | P2 |
| Remove cursor shakes | Filters jitter | None | P1 (part of smoothing) |
| Optimize cursor types | Suppresses rapid shape flicker | None | P2 |
| High-resolution system cursors | Sharp when enlarged | None | P1 (vector cursors) |
| Click sound | Optional sound per click | None | P3 |

### 1.4 Motion blur

| Feature | Screen Studio behaviour | Snaptern today | Priority |
|---|---|---|---|
| Strength slider | One slider | None | P1 |
| Advanced | Separate amounts for cursor movement, screen zooming, screen moving | None | P1 |

### 1.5 Camera, audio, captions, keys

| Feature | Screen Studio behaviour | Snaptern today | Priority |
|---|---|---|---|
| Webcam overlay | Position, size, roundness, mirror, hide, scale during zoom | None | P3 |
| Layout track | Fullscreen camera, camera plus screen, hidden; split and cutout on the home page | None | P3 |
| Camera extras | Background removal, face tracking, looks, hide during silence | U²-Net background removal exists for images | P3 |
| Microphone, system audio | Yes | Microphone yes; system audio on Linux only | P2 (other platforms) |
| Volume | Per-project volume | Mute only | P2 |
| Audio enhancement | Noise reduction, "Podcast" mode | None | P2 (ffmpeg `afftdn`) |
| Background music | Looped under the voice | None | P3 |
| Keyboard shortcuts overlay | Auto-detected, label size, single-key toggle, per-shortcut disable on a timeline | None | P3 |
| Captions | Local Whisper (Base, Small, Medium), language, prompt, size, edit, export | None | P3 |
| Transcript editing, filler removal | 4.0, unverified | None | P3 |
| AI voiceover | Cloud | None | Out |

### 1.6 Editing, presets, export, sharing

| Feature | Screen Studio behaviour | Snaptern today | Priority |
|---|---|---|---|
| Trim, cut | Yes | Yes | Done |
| Speed | Per-fragment speed; auto speed-up of typing | None | P2 |
| Crop | Crop the recording | None for video | P1 (needed for layout) |
| Masks and highlights | Timed blur mask or dimming highlight; static position | Timed markups incl. blur, pixelate, spotlight (blur needs an ffmpeg pre-pass in tools) | Mostly done; simplify via compositor |
| Presets | Save, apply and share a look | None | P2 |
| Copy current frame | Frame as image | `frame` tool exists; add styled frame | P2 |
| Export | MP4 up to 4K 60 fps, GIF, quality levels; ProRes in 4.1 (unverified) | MP4, WebM, GIF, height, fps | Done; add canvas size |
| Copy video to clipboard | Yes | Verify | P2 |
| Shareable links, comments, project sharing | Cloud | None | Out |
| iPhone/iPad recording | USB, macOS only | None | Out |
| Speaker notes, countdown, pause/resume, recording flag | Yes | Countdown and pause exist | P3 |

## 2. How open-source projects implement it

### 2.1 Projects and licences

| Project | Licence | Stack | Use for Snaptern |
|---|---|---|---|
| Cap (CapSoftware/Cap) | AGPL-3.0 (camera and `scap-*` crates MIT) | Rust, Tauri/GPUI, wgpu shaders | Ideas only; AGPL code must not be copied into a GPL-3.0 codebase |
| Recordly (webadderallorg/Recordly) | AGPL-3.0 | Electron, TypeScript, small Rust helper for Wayland | Ideas only |
| OpenScreen (siddharthvaddem/openscreen) | MIT | Electron, TypeScript, PixiJS | Ideas and, with attribution, code are both allowed |
| ScreenCraft (MarshallNickolauson/ScreenCraft) | MIT | Rust | Closest in spirit: procedural wallpapers and vector cursors in Rust |
| Screenity (alyssaxuu/screenity) | GPL-3.0 | Chrome extension | Click highlight, simple zoom; little to learn for desktop |
| Kap (wulkano/Kap) | MIT | Electron, macOS only | No zoom, backdrop or cursor post-processing; only click highlighting through the capture library |
| Screenize (syi0808/screenize) | Apache-2.0 | Swift, development paused | Licence is compatible, but the code is macOS-only Swift |

### 2.2 Data captured while recording

Cap records the screen without the system cursor and writes a cursor event file next to the video.
A sampling thread polls the mouse about every 16 ms through the `device_query` crate and stores two lists: moves (time in ms, position normalised to the display, a cursor image id) and clicks (time, button number, down or up).
The cursor shape is sampled less often than the position (every 33 ms while the pointer is still, every 250 ms once it has settled) and each distinct cursor image is stored once, with its hotspot, under an id that the move events refer to.
Events are flushed to disk incrementally so a crash keeps the data.
Keyboard presses are recorded by the same thread for the shortcut overlay.

OpenScreen has a native helper per platform: a Swift helper on macOS (ScreenCaptureKit plus cursor sampling) and a C++ sampler beside Windows Graphics Capture.
On Linux it records through the browser pipeline and only gets the cursor position, so cursor themes and click effects are disabled there.

Recordly solves Wayland with a small Rust helper.
It asks the ScreenCast portal for `CursorMode::Metadata`, which keeps the cursor out of the video frames and delivers position, hotspot and bitmap as PipeWire stream metadata.
It classifies the bitmap into a named shape by comparing it with the user's Xcursor theme.
Clicks are not available from the portal, so it reads `/dev/input/event*` when the user is in the `input` group and degrades gracefully when not.
On Windows Recordly hides the system cursor by calling `ShowCursor(false)` in a loop, which is fragile; the capture APIs' own flags are the better route.

Hiding the system cursor in the capture is a capture flag on every platform Snaptern supports: `-draw_mouse 0` (x11grab, gdigrab), `-capture_cursor 0` (avfoundation), `draw_mouse=0` (ddagrab) and `CursorMode::HIDDEN` or `METADATA` (portal).
Snaptern's recorder already passes all four from one `cursor: bool`.

### 2.3 Zoom model and auto-generation

Cap's zoom segment is `{ start, end, amount, mode: Auto | Manual { x, y }, instant_animation, edge_snap_ratio }`.
Its current auto-zoom rule is short and works well: every button press and release opens a range from 0.3 s before to 2.5 s after the event, ranges whose gap is 2.5 s or less are merged, clicks in the final second are ignored, ranges stop 0.8 s before the end, and the default amount is 2.0.
Inside an Auto segment the camera does not follow every pointer movement.
Clicks are grouped greedily into clusters whose bounding box stays within 50 % of the zoomed viewport's width and 70 % of its height, and the camera aims at the cluster, so framing is stable until the action moves elsewhere.
A focus point within the outer 25 % of the frame is snapped so the viewport sits flush with that edge, and the viewport is always clamped inside the recording.

OpenScreen does not use clicks for suggestions; it detects dwell.
A run of samples where consecutive positions differ by less than 2 % of the frame and that lasts between 450 ms and 2.6 s is a candidate; candidates are ranked by duration and kept at least 1.8 s apart.
This is the right fallback wherever clicks are unavailable (Wayland without `input` group).
OpenScreen also chains zooms: when two regions are less than 1.5 s apart the camera pans from one to the other without zooming out.

ScreenCraft adds typing bursts as a second trigger and starts each region before the action so the zoom has landed when the click happens.

### 2.4 Camera interpolation

Cap replaced fixed-duration easing with a spring simulation.
Three channels (zoom amount, 2D centre, a 0-to-1 "zoom active" value used to shrink the webcam) each chase a step-function target with an analytic spring-mass-damper, velocity is carried across retargets, and the whole timeline is precomputed at a fixed 8 ms step and sampled with a lerp.
Because the result is a pure function of segments, cursor events and spring settings, playback, seeking and export produce identical transforms.
Its default screen spring is stiffness 200, damping 40, mass 2.25, which is a damping ratio of about 0.94 and settles in roughly 0.7 s.
While the zoom amount is 1 the centre channel jumps straight to its next target, so a zoom-in scales directly towards its focus instead of drifting.

OpenScreen keeps an eased target (an ease-out curve over a transition window) and lets a spring (stiffness 320, damping 40, mass 0.92) chase it, snapping to the target when a step would overshoot.
This is simpler but depends on stepping frame by frame, so seeking needs a reset.

### 2.5 Cursor smoothing

Cap runs a 2D spring that chases the recorded position at a fixed 60 Hz step; the default is tension 470, mass 3, friction 70, with named presets (Slow, Smooth, Mellow, Fast).
Four details make it look right and are worth reproducing as ideas.
First, a spring chasing a moving target trails it by friction divided by tension seconds, so the target is sampled that far ahead and the smoothed cursor does not lag behind the video.
Second, the cursor must sit exactly on the recorded point when something visible happens: the target snaps to the press position up to 500 ms ahead, a stiffer spring (530/1/40) takes over 175 ms before a press, and samples inside a drag are followed exactly.
Third, shake removal drops reversals smaller than 1.5 % of the frame inside 100 ms, and moves are thinned to 60 Hz with a minimum distance of 1/1920 of the width.
Fourth, the cursor can tilt slightly while moving and can be told to stop moving in the last seconds.

OpenScreen maps one "smoothing" slider to spring parameters (from stiffness 760, damping 34, mass 0.55 at the light end to 160/80/1.35 at the heavy end).
Recordly adds idle hiding (fade in over 150 ms, tolerance measured against a 1920x1080 reference), a click "bounce" scale, ring and burst click effects, and loop-to-start (freeze about 670 ms, glide back in 20 steps, settle 120 ms).
Cap's idle delay defaults to 2 s and its click ripple to 0.6 s.

### 2.6 Motion blur

Cap and Recordly both blur on the GPU from the camera's per-frame motion rather than from pixels.
For a pan the shader takes several samples along the velocity vector; for a zoom it takes them along the ray from the zoom centre; the strength is scaled by frame rate so 30 and 60 fps look alike.
Recordly uses a 13-tap directional kernel and a longer virtual shutter for zooms than for pans.
The cursor gets its own blur vector from its screen-space travel, capped so a teleport does not smear across the frame.

### 2.7 Wallpapers and backgrounds

Cap's background is `Wallpaper { path } | Image { path } | Color | Gradient { from, to, angle, noise } | AnimatedGradient`, with blur, padding, rounding, corner style (rounded or squircle), inset, shadow (size, opacity, blur), border and optional window chrome frames.
Cap bundles 53 JPEG wallpapers: colour families (blue, dark, orange, purple), city photos, and 18 in a `macOS` folder (Sonoma, Sequoia and others).
OpenScreen bundles 18 JPEGs.
Recordly bundles Apple wallpapers (Ventura, Sonoma, Sequoia, Tahoe), a Windows 11 wallpaper and a video wallpaper.
None of the three documents the provenance or licence of these files, and Apple's and Microsoft's wallpapers are not redistributable under the GPL.
Recordly and a Cap pull request offer the user's own current desktop wallpaper as a background, which avoids redistribution entirely.
ScreenCraft ships no images: each wallpaper is a base gradient plus three soft colour blobs computed per pixel, and its cursors are vector shapes rasterised into an atlas.

### 2.8 Compositing and export

Cap renders every frame with wgpu: layers for background, blur, display (the recording with rounded corners, shadow and zoom transform), cursor, click ripple, camera, captions, masks and text, then converts to NV12 and feeds hardware encoders.
OpenScreen and Recordly render in the browser with WebGL/Canvas and encode with WebCodecs or a native encoder.
All of them decode one frame, compose it, encode it and move on, so memory stays flat; none of them express zoom as ffmpeg filters.

## 3. Gap analysis against Snaptern's code

### 3.1 What exists

`crates/core/src/document.rs` defines `Background::{Solid, Gradient { from, to, angle }}` with ten presets and `Backdrop { enabled, background, padding, corner_radius, shadow, aspect }`.
`crates/render/src/backdrop.rs` draws it at export: canvas grows by the padding, optionally to an aspect ratio, a soft rounded rectangle is the shadow, and the image is blended through a rounded-corner coverage mask.
The image editor does not use that renderer for its preview; `crates/app/ui/editor.slint` draws a Slint `@linear-gradient` and a Slint drop shadow, so preview and export already differ slightly.
`crates/tools/src/spec.rs` has `BackdropSpec { preset, colors, angle, padding, radius, shadow, aspect }` for images and repeats the layout maths in `backdrop_size`.
`crates/core/src/video.rs` has `VideoProject { source, duration, width, height, trim_start, trim_end, cuts, markups }` and `ExportOptions { format, height, fps, gif_high_quality, mute }`.
`crates/media/src/export.rs` stream-copies plain trims and otherwise builds one ffmpeg filter graph, burning markups in as PNG overlays with `enable` intervals.
`crates/media/src/frames.rs` has `FrameReader`, a bounded-memory RGBA frame stream at a fixed rate, which the editor preview uses.
`crates/capture/src/record/cursor.rs` writes a `CursorTrack { version, width, height, samples: [{ t, x, y, buttons }] }` at about 60 Hz on X11, macOS and Windows.

### 3.2 What is missing

1. Background kinds: no multi-colour or mesh gradients, no wallpapers, no custom image, no blur.
2. Frame controls: no inset, no shadow softness/offset, no border, no continuous corners, few aspect ratios in the UI.
3. Preview fidelity: the editor preview cannot show anything that Slint cannot draw natively.
4. Video styling: `VideoProject` has no backdrop, crop, zoom, cursor or speed data, and `export.rs` has no way to compose frames.
5. Cursor: the recorded track is unused; the cursor is baked into the frames, so it cannot be smoothed, resized or hidden afterwards.
6. Wayland: `Tracker::start` returns `None`, so there is no track at all; the portal is asked for `EMBEDDED` or `HIDDEN`, never `METADATA`.
7. Clicks: buttons are polled at 60 Hz, so a press and release between two polls is lost; cursor shape is not recorded.
8. Tools: `EditParams` cannot style a video; with three or more `colors` only the first and last are used.
9. Persistence: the video editor does not appear to save its project (no serialisation call in `crates/app/src/video.rs`), so zooms and style would be lost on close; confirm and add a sidecar.
10. Dead setting: `Settings::record_show_clicks` is only referenced in `settings_window.rs`.

## 4. Design

### 4.1 Principles

One layout function and one background renderer serve images, video, previews, thumbnails and the tools.
Everything is deterministic for a given project, so reference-image tests cover it and preview equals export.
No bundled bitmaps: wallpapers are generated; photos come from the user (file, desktop wallpaper, or a `<data_dir>/backdrops` folder).
Video frames stream: decode one frame, compose, write to the encoder; nothing holds more than a couple of frames.
Old `.snaptern` files and old cursor tracks keep loading: new fields use `#[serde(default)]`, new enum variants are additive.

### 4.2 Backgrounds

```rust
// crates/core/src/document.rs
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Background {
    Solid { color: Color },
    Gradient { from: Color, to: Color, angle: f32 },          // unchanged
    Mesh { colors: Vec<Color>, #[serde(default)] seed: u32 }, // 2–6 colours
    Wallpaper { name: String },                               // built-in, procedural
    Image { image: ImageId },                                 // Document::images / VideoProject::images
}

#[serde(default)]                       // add: old files lack the new fields
pub struct Backdrop {
    pub enabled: bool,
    pub background: Background,
    pub padding: f32,
    pub corner_radius: f32,
    pub shadow: f32,
    pub aspect: Option<f32>,
    pub background_blur: f32,            // Gaussian sigma in canvas px, 0 = off
    pub inset: f32,                      // px between image and rounded frame
    pub inset_color: Option<Color>,      // None = average colour of the image edge
    pub shadow_style: Option<ShadowStyle>, // None = derived from `shadow` as today
    pub border: Option<Border>,
    pub corner_style: CornerStyle,       // Round (default) | Continuous
}
pub struct ShadowStyle { pub opacity: f32, pub blur: f32, pub distance: f32, pub angle: f32 }
pub struct Border { pub width: f32, pub color: Color }
pub struct BackdropLayout { pub canvas: Size, pub frame: Rect, pub content: Rect }
impl Backdrop { pub fn layout(&self, width: u32, height: u32) -> BackdropLayout { … } }
```

`Backdrop::layout` is the maths now duplicated in `render/backdrop.rs`, `app/editor/mod.rs` and `tools/spec.rs::backdrop_size`; all three call it afterwards.
An unknown wallpaper name falls back to the default preset and never fails to load.
`FORMAT_VERSION` in `core/project.rs` stays 1 because the change is additive for new readers; old builds reject unknown `kind` values with a JSON error, which is acceptable for a pre-release format but should be mentioned in the release notes.

Rendering lives in a new `crates/render/src/background.rs`.

- Mesh: each colour gets a seeded anchor point and radius; a pixel's colour is the Gaussian-weighted average of the colours in OKLab, on top of a first-to-last linear base. The field is smooth, so it is evaluated at one eighth resolution and upsampled bilinearly, then dithered.
- Wallpaper families, each a small parametrised generator with four to six named presets in light and dark variants (about 24 in total): soft blobs (mesh presets), ribbons (stacked translucent Bézier bands drawn with `vello_cpu`, lightly blurred), aurora (domain-warped value noise through a palette), dunes (layered sine ridges with gradient fills), spotlight (radial glows with vignette) and grid (dots or lines on a dark base for developer content).
- Image: scale to cover with the existing resampler, then blur.
- Blur: downscale by a factor chosen from sigma, three box-blur passes, upscale; cost is independent of sigma.
- Dither: add ordered (blue-noise or 8x8 Bayer) noise of ±0.5 LSB before quantising every generated background; smooth 8-bit gradients band visibly after H.264.

Preset names must be original (no "Sonoma", "Sequoia", "Bloom").
Stable lowercase names are part of the tools contract, as `BACKDROP_PRESETS` is today.

New public functions in `snaptern-render` (additions to the CONTRACT):

```rust
pub type Images = BTreeMap<ImageId, Arc<RgbaImage>>;
pub fn render_background(bg: &Background, blur: f32, width: u32, height: u32, images: &Images) -> RgbaImage;
pub fn background_thumbnail(bg: &Background, width: u32, height: u32, images: &Images) -> RgbaImage;
/// Background, shadow, inset and border for a canvas of `width × height` with the frame at `frame`;
/// the content area is left for the caller. Used by the editor preview and the video compositor.
pub fn backdrop_layer(backdrop: &Backdrop, width: u32, height: u32, frame: Rect, images: &Images) -> RgbaImage;
```

Optional photo sources, if bundled photos are ever wanted: only CC0 or public-domain material with a recorded source URL (Openverse filtered to CC0, Wikimedia Commons public domain, The Met and Smithsonian Open Access, NASA imagery).
Unsplash and Pexels use their own licences and are not safe to redistribute inside a GPL application.
The recommendation is not to bundle any.

### 4.3 Video model

```rust
// crates/core/src/video.rs — every new field #[serde(default)]
pub struct VideoProject {
    /* existing fields */
    pub crop: Option<Rect>,                 // source pixels
    pub backdrop: Backdrop,                 // enabled = false by default; px are source pixels
    pub images: BTreeMap<ImageId, PathBuf>, // background pictures, loaded lazily
    pub zooms: Vec<ZoomSegment>,
    pub cursor: CursorStyle,
    pub motion: MotionStyle,
    pub speeds: Vec<SpeedSegment>,          // P2
}
pub struct ZoomSegment { pub id: u64, pub start: f64, pub end: f64, pub scale: f32,
                         pub target: ZoomTarget, pub instant: bool, pub disabled: bool }
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ZoomTarget { Cursor, Point { x: f32, y: f32 } }   // x, y in 0..1 of the cropped source
pub enum CursorMode { Recorded, Styled, Hidden }           // Recorded = whatever is in the frames
pub enum CursorSmoothing { Off, Rapid, Medium, Smooth }
pub enum ClickEffect { None, Ring, Ripple }
pub struct CursorStyle { pub mode: CursorMode, pub size: f32, pub smoothing: CursorSmoothing,
    pub hide_when_idle: bool, pub idle_delay: f32, pub click_effect: ClickEffect, pub click_color: Color,
    pub press_scale: bool, pub tilt: bool, pub always_arrow: bool, pub loop_to_start: bool }
pub enum ZoomMotion { Focused, Smooth }
pub struct MotionStyle { pub zoom: ZoomMotion, pub blur: f32, pub blur_cursor: f32, pub blur_zoom: f32, pub blur_pan: f32 }
pub struct SpeedSegment { pub start: f64, pub end: f64, pub rate: f32 }
impl VideoProject { pub fn is_styled(&self) -> bool { … } }   // any of the above active
```

All times stay in source seconds, like markups.
For video the backdrop layout is computed for the cropped source size and then scaled uniformly to the output height, so images and video share one definition of padding, radius and inset.
The video inspector shows padding as a percentage of the shorter side and stores pixels.
The project is saved as `<stem>.snaptern-video.json` next to the source on every committed edit and loaded when the video is opened.

`CursorTrack` and `CursorSample` move to a new `crates/core/src/cursor.rs` and are re-exported from `snaptern-capture` so the capture contract is unchanged.
Version 2 adds `#[serde(default)] pub shape: u8` to each sample (0 arrow, 1 pointer, 2 text, 3 crosshair, 4 grab, 5 grabbing, 6 resize-h, 7 resize-v, 8 not-allowed, 9 wait) and `#[serde(default)] pub cursor_in_video: bool` to the track.
`cursor_in_video` defaults to `true` for version 1 files, which makes `CursorMode::Styled` unavailable for old recordings and avoids a double cursor.

### 4.4 Motion maths (`crates/core/src/motion.rs`, pure)

Spring.
`Spring { response: f32, damping_ratio: f32 }` with a closed-form step for the under-, critically and over-damped cases, so the step size does not affect stability.
Starting presets: zoom Focused 0.55 s / 1.0, zoom Smooth 0.9 s / 0.9, cursor Rapid 0.15 s / 1.0, Medium 0.28 s / 1.0, Smooth 0.45 s / 0.9.

Time mapping.
`output_to_source(project, t)` and `source_to_output` account for trim, cuts and speed segments.
Camera and cursor timelines are simulated along output time so motion stays continuous across cuts.

Camera.
`Camera { scale, cx, cy }` where the visible part of the source is a rectangle of size `1/scale` centred on `(cx, cy)`, clamped inside the source.
`CameraTrack::build(project, cursor_track)` steps at 120 Hz: the target is `(1, centre)` outside segments and `(segment.scale, focus)` inside; scale and centre are separate spring channels; while scale is within 0.0005 of 1 the centre channel jumps to its target; `instant` segments bypass the spring.
For `ZoomTarget::Cursor` the focus is the centre of the current click cluster (bounding box at most 50 % by 70 % of the zoomed viewport), falling back to the smoothed cursor position when a segment has no clicks, with edge snapping at 25 %.
`CameraTrack::at(t)` is a lerp between samples, so seeking, playback and export agree exactly.

Auto zoom.
`auto_zooms(track, duration, scale)` uses clicks when the track has any: each press opens `[t - 0.3, t + 2.5]`, gaps of 2.5 s or less merge, clicks in the last second are ignored, segments end at least 0.8 s before the end.
Without clicks it uses dwell detection: movement under 2 % of the frame for 0.45 to 2.6 s, ranked by duration, at least 1.8 s apart.
Generated segments are ordinary `ZoomSegment`s with `target: Cursor` that the user can edit or delete.

Cursor.
`CursorPath::build(track, style, project)` filters shakes (reversals under 1.5 % inside 100 ms), runs the spring with lag compensation (sample the target `2 * damping_ratio / omega` seconds ahead), and blends back to the raw position around button transitions (±150 ms) and for the whole of a drag so the tip is exact when it matters.
`CursorPath::at(t)` returns `CursorState { x, y, opacity, scale, tilt, shape, click: Option<(f32 /*progress*/, u8 /*button*/)> }`.
Idle hiding fades out after `idle_delay` (default 2 s) without movement and back in over 150 ms.
Press scale shrinks the cursor to 0.85 for 150 ms on press.
Loop-to-start glides to the first position over the final 0.7 s.

### 4.5 Compositor (`crates/render/src/compose.rs`)

```rust
pub struct ComposeSpec { pub source: (u32, u32), pub crop: Option<Rect>, pub backdrop: Backdrop,
                         pub output: (u32, u32), pub images: Images }
pub struct FrameState { pub camera: Camera, pub prev_camera: Option<Camera>,
                        pub cursor: Option<CursorState>, pub prev_cursor: Option<CursorState>,
                        pub blur: MotionStyle, pub fast: bool }
pub struct Compositor { /* cached background, shadow alpha, corner mask, cursor atlas */ }
impl Compositor {
    pub fn new(spec: ComposeSpec) -> Self;
    pub fn output_size(&self) -> (u32, u32);
    pub fn frame_into(&mut self, source: &RgbaImage, state: &FrameState, out: &mut [u8]);
    pub fn frame(&mut self, source: &RgbaImage, state: &FrameState) -> &RgbaImage;
}
```

The zoom transforms the whole card (content, rounded corners, inset, shadow) over a static background, as Screen Studio and Cap do, so padding disappears as the view zooms in.
At rest the cached background-plus-shadow is copied and the source is scaled into the content rectangle through the corner mask.
While zoomed the shadow alpha and the card are resampled with one affine transform; bicubic (Catmull-Rom) is used for export upscaling and bilinear when `fast` is set for preview.
Rows are processed in bands on `std::thread::scope` threads, capped at six, with no new dependency.
Markups, including blur, pixelate and spotlight, are applied to the decoded source frame before the transform so they zoom with the content; this also removes the need for the lossless ffmpeg pre-pass in `tools::video_ops`.

Motion blur is done by accumulation, which treats pan and zoom uniformly and needs no vector fields.
When the largest corner displacement between the previous and current camera exceeds one pixel, each band is resampled K times with cameras interpolated across the shutter interval and averaged, with K = clamp(displacement / 2, 2, 12) scaled by the blur amount and by 30 / fps.
The cursor is drawn K times along its sub-frame path at 1/K alpha, with the travel capped so a jump does not smear.
Accumulation uses a per-band 16-bit buffer, so no extra full-frame buffer exists.

Cursors are original vector shapes (kurbo paths, white outline, dark fill, soft shadow) in a new `crates/render/src/cursor.rs`, rasterised on demand at the requested size and cached per (shape, size).
Do not copy Apple's or Microsoft's cursor artwork.
If more themes are wanted later, Bibata and Breeze are GPL-licensed cursor themes worth checking; verify the licence text before bundling.

Memory at 1080p is about 8 MB background, 2 MB shadow alpha and 8 MB output; at 4K four times that.

### 4.6 Export and preview

`snaptern-media` cannot depend on `snaptern-render`, so the app and the tools pass a closure, as they do for `OverlayFn` today.

```rust
// crates/media — additions to the CONTRACT
/// Called once per output frame with the decoded source frame; fills `out` (canvas RGBA).
pub type ComposeFn<'a> = &'a mut dyn FnMut(f64 /*source t*/, f64 /*output t*/, RgbaImage, &mut [u8]);
pub fn export_composed(project: &VideoProject, options: &ExportOptions, canvas: (u32, u32),
                       compose: ComposeFn, output: &Path, progress: ProgressFn) -> Result<(), MediaError>;
```

`export_composed` opens one `FrameReader` per kept segment (reader fps = output fps divided by the segment's speed), calls `compose`, and writes the result to the encoder's stdin as `-f rawvideo -pix_fmt rgba -s WxH -r fps -i pipe:0`.
Audio comes from a second input of the same ffmpeg process with the existing trim/concat graph, plus `atempo` for speed segments.
GIF needs the frames twice for `palettegen`/`paletteuse`; a single graph with `split` would buffer the whole clip inside ffmpeg, so composed frames go to a lossless temporary file first (the same settings `tools::video_ops::apply_effects` already uses) and the palette passes read that.
`export_method` returns `Reencode` whenever `project.is_styled()`.
The bundled ffmpeg additionally needs the `rawvideo` demuxer and decoder (already used by Wayland recording) and the `atempo` filter; add both to the list at the top of `crates/media/src/lib.rs`.

The editor preview calls the same compositor with `fast: true` on the frames the existing decoder already delivers at up to 1280x800.
Target: 6 ms per preview frame at rest and 12 ms while zoomed without blur; export at 1080p at least real time on a 2022 laptop.

### 4.7 Recording

A new setting `record_cursor: Editable | Baked | Hidden` replaces the boolean for recordings (`show_cursor` stays for screenshots).
Editable records with the cursor flag off, keeps the tracker running and writes `cursor_in_video: false`.
On Wayland, Editable requests `CursorMode::METADATA` when `available_cursor_modes` offers it and reads position and bitmap from the PipeWire `SPA_META_Cursor` metadata in `wayland_cast.rs`; otherwise it falls back to `EMBEDDED` and writes `cursor_in_video: true`.
Clicks on Wayland stay unavailable in v1; auto zoom uses dwell detection there.
Cursor shape: XFixes cursor name on X11, `GetCursorInfo` handle compared with the `IDC_*` system cursors on Windows, `NSCursor.currentSystem` compared with the standard cursors on macOS, and bitmap-hotspot heuristics on Wayland; unknown shapes map to arrow.
Missed short clicks: on macOS compare `CGEventSource::counterForEventType` between polls, on Windows use the "pressed since last call" bit of `GetAsyncKeyState`, on X11 select XInput2 raw button events.
`record_show_clicks` becomes the default for `CursorStyle::click_effect` of new recordings.

### 4.8 UI

One shared panel, `crates/app/ui/backdrop-panel.slint`, is used by the image editor inspector and the video inspector.

```slint
export struct BackdropTile { image: image, label: string, selected: bool }
export struct BackdropModel { enabled: bool, tab: int, padding: float, radius: float, inset: float,
    shadow: float, shadow-blur: float, shadow-distance: float, blur: float, aspect: int,
    can-blur: bool, padding-percent: bool }
export component BackdropPanel {
    in property <BackdropModel> model;
    in property <[BackdropTile]> wallpapers;   // tab 0
    in property <[BackdropTile]> gradients;    // tab 1
    in property <[BackdropTile]> images;       // tab 3: recent, desktop, folder
    in property <[color]> mesh-colors;
    callback edit(string /*key*/, float /*value*/);
    callback pick(int /*tab*/, int /*index*/);
    callback pick-color(color);
    callback choose-image();
    callback use-desktop-wallpaper();
    callback shuffle();                        // new seed for Mesh
}
```

Layout follows macOS inspectors: a `GroupBox` titled Backdrop with a `Switch`, a `Segmented` control (Wallpaper, Gradient, Color, Image), a four-column grid of 44 px rounded thumbnails with a 2 px `Theme.accent` ring on the selection, then `FormRow` sliders for Padding, Corners, Inset, Shadow and Blur, a disclosure "Shadow options" with Softness and Distance, and an aspect `ComboBox` (Auto, 16:9, 9:16, 1:1, 4:3, 3:4, 4:5, 3:2).
All colours, radii and fonts come from `Theme`.
Thumbnails are rendered once by `background_thumbnail` at 2x and cached.
`crates/app/src/backdrop_ui.rs` owns the mapping: `model(&Backdrop)`, `tiles()`, and `apply(&mut Backdrop, key, value)`.
The image editor preview replaces the Slint gradient rectangle with an `Image` showing `backdrop_layer` at view size; while a slider is dragged it renders at half resolution and refines on release.

The video editor gains a right inspector with three tabs (Backdrop, Zoom, Cursor) and a zoom lane in the timeline.
Zoom lane: click to add a segment, drag edges to resize, drag the body to move, double-click or Enter to open its settings, Delete to remove, a wand button "Add zooms from clicks".
Zoom tab for the selected segment: Level slider (1.2x to 5x), Follow cursor or Fixed position (a draggable dot over the preview), Instant switch, and project-wide Animation (Focused, Smooth) and Motion blur sliders.
Cursor tab: Cursor (Recorded, Styled, Hidden), Size, Smoothing (`Segmented`: Off, Rapid, Medium, Smooth), Hide when idle, Click effect, Always arrow.
Styled is disabled with an explanatory caption when the recording has the cursor baked in.

### 4.9 Tools (CLI and MCP)

`BackdropSpec` keeps every existing field and adds optional ones: `image` (path), `style` ("linear" or "mesh" for `colors`), `seed`, `blur`, `inset`, `inset_color`, `shadow_opacity`, `shadow_blur`, `shadow_distance`, `border`.
`preset` accepts the gradient names and the wallpaper names; `image_ops::backdrop_presets` returns both with a `kind`.
`EditParams` adds `crop`, `backdrop: Option<BackdropSpec>`, `zooms: Vec<ZoomSpec { start, end, scale, x, y }>` (omit x and y to follow the cursor), `auto_zoom: bool`, `cursor: Option<CursorSpec>`, `motion_blur: Option<f32>` and `speed: Vec<[f64; 3]>`.
`RecordParams` adds `cursor: Option<String>` ("editable", "baked", "hidden"); `show_cursor` keeps working.
`FrameParams` adds `styled: bool` to return the composed frame.
The CLI mirrors these as flags on `beautify`, `annotate`, `compose`, `record`, `video-edit` and `frame` (`--backdrop-image`, `--backdrop-blur`, `--inset`, `--zoom 3.2-6.0@0.4,0.3x2.5`, `--auto-zoom`, `--cursor-size`, `--motion-blur`), next to the existing backdrop flags.

## 5. Work packages

Phase 0 is one short commit by the lead that lets everything else proceed in parallel.
It adds the types of sections 4.2 and 4.3 with defaults, moves `CursorTrack` to `core/cursor.rs` with a re-export from capture, adds empty `core/motion.rs` signatures, `mod background; mod compose; mod cursor;` with `todo!()` bodies behind the new public signatures in `render/lib.rs`, the `export_composed` signature in `media/lib.rs`, `mod backdrop_ui;` in `main.rs`, and the `BackdropPanel` skeleton.
After Phase 0 no package touches `lib.rs` registration lines, `main.rs`, `app.rs`, `shots.rs` or `theme.slint`.

Dependencies: WP6 needs WP2's functions, WP7 needs WP3 and WP4, WP8 needs WP2 to WP4; each can start against the Phase 0 stubs.
Suggested staffing for six implementers: one person takes WP1 then WP8, one takes WP2 then WP6, and WP3, WP4, WP5 and WP7 have one person each.
With four implementers: WP1 then WP8, WP2 then WP6, WP3 then WP7, WP4 then WP5.

### WP1 — Core model and motion maths

- Files: `crates/core/src/document.rs`, `video.rs`, `cursor.rs`, `motion.rs`.
- Model: everything in 4.2, 4.3 and 4.4; `Backdrop::layout`; `VideoProject::is_styled`; `is_plain_trim` returns false when styled.
- Tests: old `document.json` and version 1 cursor tracks deserialize unchanged; layout matches the current renderer for the existing reference case; spring converges and is step-size independent; `CameraTrack::at` is identical for sequential and random access; viewport never leaves the source; auto-zoom cases (single click, merge, trailing click, no clicks → dwell); cursor tip within 2 px of the raw position at every press.
- Acceptance: `cargo test -p snaptern-core` passes; no in-workspace dependency added; a 10-minute track builds camera and cursor timelines in under 50 ms.

### WP2 — Backgrounds and backdrop v2 (render)

- Files: new `crates/render/src/background.rs`, `backdrop.rs`, `crates/render/tests/references.rs`, new reference PNGs.
- Work: mesh, six wallpaper families with about 24 presets, image cover, blur, dither, inset, advanced shadow, border, continuous corners; `render_background`, `background_thumbnail`, `backdrop_layer`; `backdrop::apply` rebuilt on `Backdrop::layout` and `backdrop_layer`.
- Tests: reference images `backdrop-mesh`, `backdrop-wallpapers` (contact sheet of every preset), `backdrop-image-blur`, `backdrop-inset-shadow`; the existing `backdrop.png` stays byte-identical; determinism across runs and tile boundaries.
- Acceptance: a 1920x1200 wallpaper renders in under 60 ms and a 96x60 thumbnail in under 2 ms; no bitmap assets added to the repository; no visible banding in a dark two-colour mesh at 4K.

### WP3 — Video compositor and cursor rendering (render)

- Files: new `crates/render/src/compose.rs`, new `crates/render/src/cursor.rs`, new `crates/render/tests/compose.rs`, new reference PNGs.
- Work: `Compositor` as in 4.5, affine resampling (bilinear and Catmull-Rom), band threading, accumulation motion blur, ten vector cursor shapes, ring and ripple click effects, markups applied in source space.
- Tests: reference images `compose-rest`, `compose-zoom-2x`, `compose-zoom-corner`, `compose-cursor-shapes`, `compose-click-ripple`, `compose-motion-blur`; at scale 1 with the backdrop disabled the output equals the source exactly; timing test with generous bounds.
- Acceptance: 1080p at rest under 4 ms, zoomed under 8 ms, blurred transition frame under 30 ms on six threads; no allocation per frame after warm-up.

### WP4 — Composed export (media)

- Files: new `crates/media/src/compose_export.rs`, `export.rs` (stream-copy guard only), `frames.rs` if the reader needs a speed option, `crates/media/tests/`.
- Work: `export_composed` for MP4, WebM and GIF, audio mapping with cuts and `atempo`, progress and cancellation, partial-file cleanup, updated ffmpeg requirements comment.
- Tests: with an identity closure the output has the expected size, frame count and duration, and audio stays in sync within one frame after two cuts; cancel leaves no file; GIF export of a 60 s clip keeps peak memory flat.
- Acceptance: peak RSS during a 5-minute 1080p export stays under 300 MB; plain trims of unstyled projects are still stream-copied.

### WP5 — Capture: editable cursor and track v2

- Files: `crates/capture/src/record/cursor.rs`, `mod.rs`, `wayland_cast.rs`, `args.rs`, `x11.rs`, `lib.rs` (`RecordConfig.cursor`), `crates/core/src/settings.rs`, `crates/app/src/settings_window.rs`, `crates/app/ui/settings.slint`, `crates/app/src/recording.rs`.
- Work: `record_cursor` setting and migration from `show_cursor`, shape ids per platform, missed-click fixes, Wayland `METADATA` cursor with fallback, `cursor_in_video` flag.
- Tests: argument tests for each grabber with the cursor off; track round-trip for v1 and v2; X11 integration test extended to assert shape and click samples; Wayland metadata parsing unit-tested on recorded buffers.
- Acceptance: an Editable recording on X11, macOS and Windows contains no system cursor and a track with clicks; on GNOME and KDE Wayland the track has positions, or the fallback is recorded with a warning.

### WP6 — Image editor backdrop UI (app)

- Files: `crates/app/ui/backdrop-panel.slint`, `crates/app/src/backdrop_ui.rs`, new `crates/app/src/desktop_wallpaper.rs`, `crates/app/src/editor/mod.rs`, `editor/demo.rs`, `ui/editor-inspector.slint`, `ui/editor.slint`.
- Work: shared panel, thumbnail cache, image picker through `rfd`, `<data_dir>/backdrops` folder, current desktop wallpaper (NSWorkspace, `SPI_GETDESKWALLPAPER`, GNOME and KDE settings), preview through `backdrop_layer`, undo coalescing per key as today.
- Tests: `apply` unit tests for every key; `--screenshots` states `editor-backdrop-wallpaper`, `editor-backdrop-image`, `editor-backdrop-inset`.
- Acceptance: preview and exported PNG match within one grey level at 100 % zoom; slider drags stay under 8 ms per frame; old projects open with their backdrop unchanged.

### WP7 — Video editor styling UI (app)

- Files: `crates/app/src/video.rs`, `video/model.rs`, `video/decoder.rs`, new `video/style.rs`, `video/demo.rs`, `ui/video.slint`, `ui/video-timeline.slint`, new `ui/video-inspector.slint`.
- Work: inspector with Backdrop (shared panel), Zoom and Cursor tabs, zoom lane, auto-zoom on first open of a recording that has a track, preview through `Compositor`, export through `export_composed`, project sidecar save and load, canvas size in the export sheet.
- Tests: model tests for zoom lane editing (add, resize, overlap rejection, undo); export test with backdrop and one zoom checks output size and a sampled pixel; `--screenshots` states `video-backdrop`, `video-zoom`, `video-cursor`.
- Acceptance: scrubbing shows the same frame the export produces; playback of a zoomed 1080p recording holds 30 fps in preview; closing and reopening restores zooms and style.

WP7 imports the panel and `backdrop_ui` that Phase 0 stubbed and WP6 fills, and builds its Zoom and Cursor tabs first.

### WP8 — Tools, CLI, MCP and docs

- Files: `crates/tools/src/spec.rs`, `image_ops.rs`, `video_ops.rs`, `bin/cli.rs`, `mcp/tools.rs`, `crates/tools/tests/`, `docs/AUTOMATION.md`, `docs/USER_GUIDE.md`.
- Work: everything in 4.9; `backdrop_size` delegates to `Backdrop::layout`; video `edit` uses the compositor path when styled and drops the effects pre-pass.
- Tests: every preset name resolves; old JSON specs give byte-identical images; `edit` with `backdrop` and `auto_zoom` on a fixture recording with a track; schema snapshot for MCP.
- Acceptance: `snaptern-cli beautify` with a wallpaper preset and `snaptern-cli video-edit` with a backdrop and `--auto-zoom` both work offline; `snaptern-cli presets` lists gradients and wallpapers; MCP `tools/list` shows the new fields with descriptions.

## 6. Later packages (not in this round)

- Speed segments UI and typing speed-up (model and export support land in WP1 and WP4).
- Better click capture and keyboard capture on Wayland through evdev for users in the `input` group.
- Style presets: save, apply and import a `VideoStyle`/`Backdrop` as a small JSON file.
- Loupe zoom, "always keep zoomed in", loop-to-start UI, click sounds.
- Audio: volume, `afftdn` noise reduction, system audio on macOS and Windows.
- Keyboard shortcut overlay: needs key capture (Input Monitoring permission on macOS, XInput2 on X11, a hook on Windows, not possible through portals) and must record only modifier chords by default.
- Webcam overlay and layout track: second recording file, picture-in-picture in the compositor.
- Captions with a local Whisper model through ONNX Runtime; large model download, so opt-in via `<data_dir>/models`.
- Static-backdrop fast path: when a project has a backdrop but no zoom, cursor styling or blur, ffmpeg can do `pad` plus one `overlay` of a frame PNG with a transparent rounded hole; only worth adding if export speed of such projects becomes a complaint.

## 7. Sources

- Screen Studio home page and guide: <https://screen.studio/>, <https://screen.studio/guide>, and the guide pages `background`, `cursor`, `auto-zoom`, `adding-editing-zooms`, `manual-zoom`, `instant-zoom`, `animations`, `aspect-ratio`, `camera`, `camera-settings`, `dynamic-camera-layouts-`, `shortcuts`, `captions`, `adding-a-mask-and-highlight`, `speeding-up-the-video`, `explanation-of-export-settings`.
- Screen Studio 3.0, 4.0 and 4.1 headlines (unverified detail): <https://alternativeto.net/news/2024/12/screen-studio-3-0-launched-with-shareable-links-dynamic-layouts-command-menu-and-more>, <https://alternativeto.net/news/2026/10/screen-studio-4-0-adds-transcript-editing-a-camera-cutout-tool-and-more-mouse-effects/>, <https://alternativeto.net/news/2026/10/screen-studio-4-1-introduces-privacy-features-prores-export-and-faster-mp4-and-gif-exports/>.
- Cap: <https://github.com/CapSoftware/Cap> — `crates/project/src/configuration.rs`, `crates/project/src/auto_zoom.rs`, `crates/rendering/src/zoom.rs`, `zoom_spring.rs`, `spring_mass_damper.rs`, `cursor_interpolation.rs`, `layers/`, `shaders/composite-video-frame.wgsl`, `crates/recording/src/cursor.rs`.
- OpenScreen: <https://github.com/siddharthvaddem/openscreen> — `src/components/video-editor/timeline/zoomSuggestionUtils.ts`, `videoPlayback/zoomSpring.ts`, `motionSmoothing.ts`, `zoomRegionUtils.ts`, `src/lib/wallpaper.ts`, README platform notes.
- Recordly: <https://github.com/webadderallorg/Recordly> — `electron/native/portal-cursor/`, `electron/cursorHider.ts`, `electron/desktopWallpaper.ts`, `src/components/video-editor/videoPlayback/cameraMotionBlur.ts`, `cursorIdleVisibility.ts`, `cursorLoopTelemetry.ts`, `cursorMotionPresets.ts`.
- ScreenCraft: <https://github.com/MarshallNickolauson/ScreenCraft> — `crates/render/src/wallpapers.rs`, `cursors.rs`, `crates/core/src/zoom.rs`, `spring.rs`.
- Screenity: <https://github.com/alyssaxuu/screenity>; Kap: <https://github.com/wulkano/Kap>; Screenize: <https://github.com/syi0808/screenize>.
