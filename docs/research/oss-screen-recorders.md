# Engineering notes on open-source screen recorders

Reviewed 2026-11-28. Source snapshots are [Cap][cap], [OpenScreen][os] (the maintained `getopenscreen/openscreen` desktop project), [Screenity][sy], and [Recordly][rl] (the current `webadderall/Recordly` upstream). The links pin the reviewed revisions. The upstream projects were inspected read-only. The only runtime probe used the system FFmpeg with synthetic video. The implementation proposals below are for Snaptern, with no upstream code or assets imported.

**Recommendation.** Reuse the still-image backdrop in a cached video stage. Make cursor provenance explicit at capture, then use the same deterministic camera and pointer evaluator for preview and export. Keep the current fast FFmpeg paths for plain edits and static framing. Use a bounded frame compositor for animated framing and effects. On Wayland, ship editable movement and manual zoom wherever the ScreenCast portal supports cursor metadata. Enable click-generated effects only when a separate button stream is available.

## 1. Capture and cursor provenance

### What the implementations do

| Project | Position, clicks and capture exclusion | Storage |
|---|---|---|
| Cap | Its custom cursor actor polls Rust `device_query` about every 16 ms, derives down/up transitions from button-state changes, and records the initial point, changed positions and shape changes. Its window mapping follows window geometry. Native ScreenCaptureKit and Windows Graphics Capture (WGC) use their cursor switches. X11 uses XFixes cursor images and optional pixel compositing. Studio disables its separate cursor actor on the Wayland portal path, which uses embedded or hidden. | Recording-epoch milliseconds as floats. Separate move and button arrays. Moves carry normalized target-relative coordinates and a cursor ID. Button edges carry the ID and button number, with location reconstructed from the move stream. Hash-deduped PNGs and hotspots are separate. Incremental data flushes about every five seconds. [Actor][cap-capture], [studio selection][cap-studio], [Linux capture][cap-linux], [macOS capture][cap-mac], [Windows capture][cap-win], [cursor data][cap-data] |
| OpenScreen | On macOS the Swift helper samples `NSEvent.mouseLocation` and uses a listen-only `CGEvent` tap for left down/up, with left-button polling and ScreenCaptureKit `showsCursor` control. Windows combines `GetCursorInfo` (including position), `WH_MOUSE_LL` with its own message pump, and a `GetAsyncKeyState` fallback. WGC sets and reads back cursor exclusion. X11 subscribes to XI2 raw left-button events and samples XFixes, adding the sprite to frames only in embedded mode. PipeWire negotiates cursor metadata and supports optional left-button evdev correlation. | Native helper messages use timestamped observations, typically requested at 33 ms. macOS and Windows helpers use wall-clock milliseconds at that interface, which the recording adapters convert to take time. The cursor sidecar stores take-relative ms, normalized positions, visibility, interaction types and asset references. On the X11 path raw events can be tagged with the sampled position for the current tick, so a hook is not automatically a precise click coordinate. [macOS helper][os-mac], [ScreenCaptureKit][os-sck], [Windows sampler][os-win], [WGC capture][os-wgc], [X11][os-x11], [PipeWire notes][os-pw-notes], [sidecar][os-side] |
| Recordly | Its native macOS helper combines a listen-only session tap for left/right/middle edges with pointer and cursor-shape sampling. ScreenCaptureKit and its Windows WGC helper explicitly turn off the cursor. Electron's telemetry samples screen position and can consume `uiohook` mouse events on the desktop paths. The Windows cursor monitor identifies standard Win32 cursor handles. Its Rust Wayland helper uses one portal/PipeWire stream for video and cursor, and can correlate permitted evdev button events with timestamped cursor observations, including right and middle buttons. | The Electron v2 sidecar stores normalized samples at a nominal 33 ms interval plus interaction records, cursor type and visibility when available. The Wayland click path aligns evdev observations to a monotonic clock. [macOS pointer][rl-mac], [ScreenCaptureKit][rl-sck], [WGC][rl-wgc], [Windows shape][rl-win], [interaction][rl-interact], [telemetry][rl-tele], [PipeWire entry][rl-pw], [evdev][rl-click] |
| Screenity | The browser content script listens for capture-phase DOM `mousedown`, rejects recorder UI, transforms viewport/region coordinates and posts the click to the extension. Its live cursor effects listen to DOM mouse motion and coalesce overlay updates with `requestAnimationFrame`. This is browser-surface telemetry, with cursor highlights/spotlight drawn as part of the captured page. It provides no native cross-app pointer feed or independent OS cursor layer in these paths. | Clicks carry `Date.now()` and coordinates. The background maps supported surfaces, flushes in two-second batches and caps storage at 5,000 clicks. Encoded-size correction also rescales click coordinates. [Click listener][sy-click], [background handlers][sy-handler], [cursor effects][sy-effects], [dimension mapping][sy-dims] |

### Snaptern platform implementation

Snaptern already has the useful baseline. [cursor.rs](../../crates/capture/src/record/cursor.rs) polls roughly at 60 Hz, stores a change or a one-second heartbeat, and writes `<stem>.cursor.json` v1 with capture dimensions and `{t,x,y,buttons}`. The time is in pause-excluded seconds and positions are in video pixels. It uses `CGEvent`/button-state polling on macOS, `GetCursorPos`/high-bit `GetAsyncKeyState` on Windows, X11 pointer state on Xorg, and no tracker on Wayland. [record/mod.rs](../../crates/capture/src/record/mod.rs) starts the tracker even when the grabber embeds a pointer. [recording.rs](../../crates/app/src/recording.rs) currently opts into the visible system cursor, so sidecar existence alone cannot authorize replacement rendering.

| OS | Recommended collection | Clean capture and fallback |
|---|---|---|
| macOS | Start a listen-only `CGEventTap` at session scope on a thread with a CFRunLoop. Record the event's position and monotonic time for down/up, and coalesce motion to ~60 Hz. Handle disabled-tap notifications and keep existing `CGEvent` polling as fallback when the tap or Input Monitoring access is unavailable. An `NSEvent` global monitor can supplement observation but misses events sent to the app itself, which need a local path if relevant. AppKit global mouse positions use a different Y convention from the existing Core Graphics mapping, so convert before applying the current window/region origin and backing scale. | Existing AVFoundation `-capture_cursor 0 -capture_mouse_clicks 0`. If switching to native ScreenCaptureKit, set `showsCursor=false` and leave any click rendering disabled. Polling fallback can miss presses shorter than its interval. [Event tap][apple-tap], [Input Monitoring API][apple-listen], [ScreenCaptureKit][apple-sck], [FFmpeg devices][ff-devices] |
| Windows | Reuse `GetCursorPos` or `GetCursorInfo.ptScreenPos` on a per-monitor-v2 DPI-aware thread for regular samples. Use a lightweight `WH_MOUSE_LL` observer for button edges and `MSLLHOOKSTRUCT.pt` for their positions. Run a message loop, forward via `CallNextHookEx`, and enqueue only; keep polling as an explicitly lower-confidence fallback. Use physical virtual-desktop coordinates, including negative origins and the current capture window rectangle. | `ddagrab=...:draw_mouse=0` or `gdigrab -draw_mouse 0`. Verify the chosen Windows backend: Desktop Duplication can deliver a cursor that is already drawn into its image, and applications can draw their own cursor into content. Where cursor-free capture is required and duplication fails verification, prefer supported WGC with `IsCursorCaptureEnabled(false)` or a verified GDI path. [Low-level hook][ms-hook], [cursor info][ms-cursor], [Desktop Duplication][ms-dda], [FFmpeg ddagrab][ff-dda] |
| Linux X11 | Use current pointer polling or XFixes for position. Subscribe to XI2 raw button press/release on the root with a single appropriate device selection to avoid duplicate master/slave edges. Raw events provide time and button detail, without an absolute desktop point; correlate with the nearest timestamped pointer sample or query immediately on receipt. Track root-to-window/region coordinates as geometry moves. Treat scroll-wheel buttons separately from click buttons. | Use `x11grab -draw_mouse 0`, or omit XFixes painting in a native capture. Use XFixes cursor serial/notifications to avoid fetching and decoding unchanged images. A painted in-app cursor stays part of the scene. [XI2 protocol][xinput], [OpenScreen X11][os-x11], [FFmpeg devices][ff-devices] |
| Linux Wayland | One existing ScreenCast session should provide both frames and cursor. Check `AvailableCursorModes`, then select metadata (4) where offered. PipeWire position/sprite updates work within the selected capture geometry. Outside that stream Wayland has no general desktop-wide pointer listener for a normal client. XWayland coordinates and events cover X clients and cannot stand in for global Wayland input. | Metadata mode yields cursor-free pixels plus cursor metadata. For a visible cursor with no metadata support, use advertised embedded mode (2). For an explicitly hidden cursor, use hidden mode (1) where supported. Leave manual zoom available in every mode. The ScreenCast protocol carries no click events. [Portal XML][portal], [SPA metadata][spa], [Recordly negotiation][rl-pw], [OpenScreen PipeWire][os-pw-notes] |

**PipeWire details.** In [wayland_cast.rs](../../crates/capture/src/record/wayland_cast.rs), advertise `SPA_PARAM_Meta` for `SPA_META_Cursor` on format negotiation (include a bounded header-plus-bitmap size range), and read metadata before rejecting a zero-byte image. Some producers send cursor-only buffers. Consume it while the buffer is dequeued and copy any bitmap before requeue. Validate `spa_meta::size`, the nested offsets, format, width, height, stride and checked total byte length. The SPA header specifies ID 0 as no new cursor data and `bitmap_offset=0` as no new bitmap. Retain the prior position for a no-update header and retain known shape/hotspot for position-only updates. Preserve observed invisibility separately, including out-of-bounds updates. Compositor-specific hidden sentinels and bitmap-clear behavior need fixtures, especially for window capture. Map the stream pixel position and any buffer crop to the pixels FFmpeg receives. Portal `position`/`size` describe compositor coordinates and may differ from pixel dimensions. [SPA ABI][spa], [OpenScreen negotiation and parser][os-pw-shim], [Recordly parser][rl-pw-parser]

**Wayland buttons.** For the ordinary build, expose position and shape without guessing clicks from dwell. A separately opt-in pointer-only evdev source can be evaluated later on installations with device access. OpenScreen's implementation reads left press and Recordly's handles additional mouse buttons and touchpad cases. Kernel physical events may differ from compositor gestures or logical button remapping. Avoid requiring the broad `input` group or privileged helpers for normal recordings. The RemoteDesktop portal forwards input to the session as a control API. It does not expose a general passive click observer. [OpenScreen evdev notes][os-pw-notes], [Recordly click handling][rl-click], [RemoteDesktop API][remote]

**Clock and storage.** Use a monotonic host clock for observer events and map each retained recording part onto source time, with zero at the first presented video frame. Where available, relate native frame PTS to capture time. For the FFmpeg grabbers, calibrate the first-frame anchor and reconcile finalized part durations after pause/resume. A wall-time stopwatch can diverge from the encoded timeline. On Wayland the rawvideo writer can repeat or drop frames when pacing the output; record its start/frame-count mapping and preserve cursor-only observations between written frames. Store integer microseconds end-to-end in new motion data, with visible/outside states and button edges independent of the position sample rate. Capture the first/resume sample, shape/visibility changes and stationary heartbeats. Carry event ordering for same-timestamp edges. Keep session metadata across FFmpeg fallback and publish the sidecar atomically after the corresponding video is finalized.

## 2. Zoom generation and camera motion

### Upstream models and algorithms

- **Cap** stores `ZoomSegment { start, end, amount, mode, glide_direction, glide_speed, instant_animation, edge_snap_ratio }`. Times are timeline seconds. The mode is automatic or manual normalized `{x,y}`. Current v1 generation takes both down and up from every button, adds 300 ms before and 2,500 ms after, ignores edges in the last second, caps the initial padded end at duration minus 800 ms, and joins padded ranges separated by up to 2,500 ms. Placement works in floored ms with a 100 ms minimum and defaults to 2×. That temporal pass uses click times. In the current renderer, the separate spatial pass uses **all cursor moves** within a segment, greedily clustering points inside boxes no larger than 50% of the zoomed viewport width and 70% of its height. It aims at each box midpoint and remaps through source crop. Center parameters represent permitted travel across each axis. Auto applies edge snap (default band 0.25) before mapping to travel. For zoom `z` and travel `q`, visible source starts at `q*(1-1/z)` with extent `1/z`, guaranteeing coverage. [Model][cap-config], [auto generation][cap-auto], [focus timeline][cap-zoom-spring], [framing][cap-zoom]
- **Cap camera** simulates scale, center and zoom activity on a deterministic 8 ms grid. Its analytic damped spring carries velocity across retargets and caches samples for seek/export. At identity it pre-aims the center. During exit it holds the last framing. The new-project constants are `k=205, c=33.3, m=1.5` (about 317 ms to 90% and 500 ms to 99%, per the source), while the compatibility defaults are `200, 40, 2.25`. Optional early zoom starts 350 ms ahead. Instant segments snap. [Config][cap-config], [zoom spring][cap-zoom-spring], [solver][cap-spring]
- **OpenScreen** uses full-strength hold regions with separate ramps, clip association, scale/depth and normalized focus. It plans shots only from observed, visible click interactions and reserves 2.5 s wide at opening, 1 s at closing and 1.5 s of wide between shots (ramps excluded). Presses less than 3 s apart can share a shot if the bounding box fits at a permitted depth. It chooses the deepest of 1.25×, 1.5× or 1.8× that can show the box with margins of 12% per side in its fit test. It plans 500 ms fully zoomed before the click, 1,500 ms after it and a minimum 1,800 ms hold, subject to available space. It avoids reserved edits and cuts. Native transitions use a finite, normalized critically damped rise `[1-(1+7u)e^(-7u)]/[1-8e^(-7)]` for clamped progress `u`, with duration `0.6 + 0.55 ln(z)` seconds. Scale interpolation is geometric in the native transition math. Manual focus is used directly, while auto focus takes the smoothed cursor in crop coordinates and pans only when it leaves an inner zone. The compositor clamps the resulting viewport origin into the source crop. The older steep Bézier `(0.16,1,0.3,1)` is still present as a separate helper. [Planner][os-planner], [scene][os-scene], [native envelope and focus][os-regions], [viewport clamp][os-geometry], [math][os-math]
- **Recordly** defaults to a 2,500 ms cluster gap measured from the previous press's end, with 500 ms of padding on either side. It derives focus from the strongest interaction, tries to center the requested default duration on it, fits to free timeline space, and respects existing regions and clip boundaries. Its candidate pass can use explicit events and heuristic interactions when needed. Its transition profiler samples an ease-out Bézier `(0.16,1,0.3,1)` followed by a spring at 240 Hz, ending after the requested target duration and settlement to 0.999 progress. It normalizes and caches the finite profile. The baseline zoom spring is `k=100/s, c=21, m=s` for the clamped speed-derived scale `s`; the cinematic tuning increases mass and scales damping. Live cursor-follow holds the last focus while the cursor is invisible or on exit, and shifts the clamped focus when the pointer leaves its safe zone. [Suggestions][rl-plan], [transition][rl-transition], [Bézier][rl-math], [spring][rl-spring], [cursor follow][rl-follow]
- **Screenity** provides a live page transform via CSS `scale()` and `transform-origin` tied to the pointer, with a 1.5× increment and a 500 ms CSS transform transition. Its cloud recorder hands off corrected click coordinates for auto-zoom. The inspected extension path does not expose a comparable native post-production camera solver. [Page zoom][sy-zoom], [cloud handoff][sy-cloud]

### Proposed Snaptern parameters

Use explicit source-time half-open intervals `[start_us,end_us)`. For generated regions, `start_us` starts the entrance, the padded body holds, and `end_us` starts the exit. Run over each span from `VideoProject::segments()` independently. Use observed button downs (primary and optionally right), drop recorder-HUD and outside events, coalesce nearby double-clicks (start with 250 ms and 2% of frame diagonal), and discard clicks in the final 400 ms if the backend cannot identify the recorder's Stop controls. Start with 300 ms lead, 1,000 ms tail, 1,200 ms minimum active region, and a maximum 1,250 ms inter-click gap. Merge only if points fit inside the central 76% of the intended viewport along both axes. Try requested scale first, then a shallower scale down to 1.25×, then split. Use the fit box midpoint and start at 1.8×. Fit the padded region around manual regions, keep at least 450 ms of neutral space between independent auto zooms where possible, and discard candidates where the remaining duration cannot show the interaction. Save generated regions for subsequent editing. Generate no regions from movement-only recordings.

Use a critically damped camera. For a viewport of aspect `a` and a cropped source of `W×H`, obtain base viewport `bw=min(W,H*a)`, `bh=bw/a`. The common contain-style layout fits the screen card to the source aspect so `(bw,bh)=(W,H)` at identity. At zoom `z >= 1`, set `w=bw/z, h=bh/z` and `left=clamp(cx-w/2,0,W-w)`, `top=clamp(cy-h/2,0,H-h)`, with focus in cropped-source pixels. A normalized logarithmic zoom channel `q=ln(z)` gives a geometric scale ramp via `z=exp(q)`. During a generated shot, retain the click target while the pointer stays within a dead zone around it. As the pointer approaches the viewport edge (start at 12% inset), re-aim only enough to recover that margin. If data is absent or becomes hidden, hold the last valid target. After zoom-out starts, hold its framing until identity. Apply the same transform to screen-relative markup and cursor hit positions.

Implement `m*x'' + c*x' + k*(x-target)=0` as a closed-form critical spring for a piecewise-constant target. For step `dt`, let `u=x-target`, `w=sqrt(k/m)`, `b=v+w*u`. Then `x_next=target+(u+b*dt)*exp(-w*dt)` and `v_next=(v-w*b*dt)*exp(-w*dt)`. Start with `m=1, k=144, c=24`, about 325 ms to 90% and 553 ms to 99% after a step. Sample targets on an 8 ms grid and interpolate for render times. Carry spring velocity across ordinary target changes and reset at removed ranges/cut boundaries. At identity pre-aim an upcoming target. A transition cut may seed the active zoom already settled at its intended focus. Clamp final crop every frame. Cache sparse checkpoints (for example, every second) plus the current dense window so preview seek, playback and export agree without permanently keeping a dense track for an hours-long recording. A duration-based critically damped easing is useful later for exact keyframe timing. The proposed first release needs only one camera model.

## 3. Cursor smoothing and rendering

Cap resamples to 60 Hz, uses a spring with lead approximately `c/k` seconds to offset steady-state lag, and keeps shape at the original event time. It has a click-specific preset, a short click approach window, and interaction anchors for presses, drags, releases, shape transitions and optional video-derived hover changes. Its default `Mellow` cursor spring is `k=470, c=70, m=3`; the faster preset is `380, 30, 1`. It scales down to 0.8 around clicks using about 130 ms transition windows, and supports a separate GPU click-ripple layer with a default 600 ms duration when enabled. OpenScreen builds an offline 240 Hz linearly resampled track with semi-implicit Euler spring smoothing, splitting into visible runs; Recordly applies tunable spring and click animation, and draws ripple, burst and other effects in Pixi and Canvas. [Cap smoothing][cap-smooth], [presets][cap-config], [cursor draw][cap-cursor-layer], [ripple][cap-ripple], [OpenScreen smoothing][os-smooth], [Recordly dynamics][rl-spring], [click rendering][rl-effects]

**Separate position, shape and button state.** Keep the raw telemetry and smooth only the visible position path. Start at a 120 Hz simulation grid with a critical spring around `m=1, k=625, c=50`, short look-ahead up to 50 ms, and linear resampling of short gaps. Hold the last point through stationary gaps. Reset on off-screen, pause/resume discontinuities and cuts. Use the original path while dragging for the first pass, and constrain the spring in a short window before/after button edges so the pointer hits the original coordinate at a click. Blend the correction with a smooth envelope to avoid a one-frame snap. Use the latest shape at or before render time. Avoid applying motion blur across resets and shape changes. Offer Raw alongside Smooth so text selections, signatures and pixel-precision demos can preserve their input.

**Sprites and hotspots.** For the initial release an original vector arrow and I-beam with known hotspots cover clean capture reliably. Add native sprites where available. Cap's macOS path extracts the system `NSCursor` image and hotspot, compares a cheap fingerprint before building a full image, and hashes pixels plus hotspot before saving. Treat system cursor access as best-effort across OS versions. On Windows, `GetCursorInfo` exposes visibility and handle; `GetIconInfo` supplies hotspot plus color/mask bitmaps. Handle alpha, monochrome AND/XOR and masked-color cursors explicitly, and fall back to an original semantic cursor for modes whose XOR behavior cannot be represented by ordinary RGBA. Release copied bitmap/handle resources according to the Win32 API. XFixes reports premultiplied ARGB pixels, cursor serial and hotspot; PipeWire provides bitmap and hotspot only when a shape is included. Convert all sources to one premultiplied working representation and deduplicate by pixels, pixel hotspot and scale metadata. Cache rasterized sprites by shape and output size. [Cap native image paths][cap-capture], [OpenScreen X11][os-x11], [OpenScreen macOS][os-mac], [Win32 GetIconInfo][ms-icon], [SPA metadata][spa]

**Render order and presentation.** Map the smoothed hotspot through the current camera, then draw the sprite at `mapped_hotspot - scaled_asset_hotspot`. Base size can be 24 px at 1080p with a user multiplier (start at 1.3×). Keep cursor size in output-relative units by default so size does not balloon as the camera zooms. Optionally tie it to the screen scale later. Clip sprite and effects to the rounded screen card. Anchor the ripple to the original click point in source coordinates, move it with the camera, and draw it behind the sprite. Initial ripple parameters could use 360 ms, radius 8→38 px at 1080p with `1-(1-u)^3` easing and opacity `0.55*(1-u)^2`; optionally add a brief hotspot-centered press dip to 0.87 scale. Emit one ripple per valid down. A hardware or app-drawn baked cursor stays in the video, but a verified button stream can still drive zoom and rings over that video.

## 4. Motion blur

- **Cap** computes per-layer blur from motion and runs it in shaders. The screen compositing shader switches between a 21-tap directional kernel and a 13-tap, dithered radial kernel about the zoom center. It accumulates premultiplied color and alpha, applying rounded coverage per tap so the animated card edge can smear coherently. Zero motion takes the sharp path. The cursor has its own velocity-derived blur. The user amount scales kernel length. [Screen shader][cap-blur], [cursor layer][cap-cursor-layer]
- **OpenScreen** constructs current and previous transforms, supports separate screen and cursor blur weights, and maps inspector strength to up to 16 screen taps. Its compositor can account for motion of the screen box and its transformations; privacy tests cover spill from the blurred trail. **Recordly** uses Pixi directional/radial blur, with a radial shader that follows the zoom center and sample-count and strength uniforms. [OpenScreen geometry][os-geometry], [OpenScreen shader][os-shader], [Recordly filter][rl-blur]

**CPU proposal.** Cursor blur first. Draw 3–5 weighted, premultiplied sprite taps along the displacement measured over a 1/120 s exposure, with a configurable strength and a length cap around 14 px at 1080p. For optional screen blur, use 3–5 camera samples in the same shutter window and inverse-map each destination pixel to source with each transform. Sample the **same decoded screen frame** at every tap, so only editorial pan and zoom smear. For preview, use 3 taps or skip screen blur when over budget. This produces directional blur for pan and naturally radial blur for scale. Skip the multi-tap path below ~0.5 px motion, on cuts, or at pause/seek discontinuities. Keep the backdrop and static webcam sharp. Reuse row/tile scratch, and apply source privacy masks before sampling so unredacted pixels cannot escape through motion blur. FFmpeg `tmix` averages adjacent decoded frames in screen space, which ghosts moving UI and crosses cuts without segmentation. It is a poor proxy for editorial camera motion. [FFmpeg tmix][ff-tmix]

## 5. Compositing and export

### Upstream pipeline

| Project | Frame path |
|---|---|
| Cap | Native decoder paths feed a Rust/wgpu render session. Cached image/wallpaper layers, shadow and rounded screen geometry, camera picture, cursor and other overlays are drawn in GPU passes. MP4 uses GPU RGB→NV12 and reuses surfaces/buffers. macOS supports IOSurface/CVPixelBuffer input to VideoToolbox without full frame readback. CPU readback and software encoding remain available where the hardware path fails. Separate screen and camera media remain editable. [Composition][cap-composite], [background cache][cap-background], [camera layer][cap-camera], [frame pipeline][cap-pipeline], [MP4 export][cap-export], [recording metadata][cap-meta] |
| OpenScreen | Native scene model drives preview and export, including wallpaper, rounded screen, effects, a separate webcam track, and cursor. Backends use Metal on macOS, D3D11 on Windows and Vulkan on Linux. The documented Windows fast path keeps frames on one device through decode, shader composition, NV12 and encode. Linux has GPU composition with hardware interop where supported and CPU readback/encode paths. [Scene][os-scene], [architecture notes][os-native], [geometry][os-geometry], [Linux export][os-linux-export] |
| Recordly | The desktop renderer uses Pixi scene rendering and Canvas for some overlays, with a forward streaming WebCodecs decode path and bounded queues. Export can use WebCodecs or pipe frames to FFmpeg, with separate audio muxing and fallback paths. Webcam and wallpaper participate in the scene as independently configurable layers. [Frame renderer][rl-render], [streaming decoder][rl-decoder], [fallback/export flow][rl-export] |
| Screenity | Live DOM/canvas effects become part of the recording. Editor media operations use browser-side media utilities including Mediabunny. The cloud recording code is useful for mapping click time/coordinates and for its bounded capture path, but is a weaker model for a single reusable native editing/export renderer. [Effects][sy-effects], [recorder][sy-rec], [editor media][sy-editor] |

### Snaptern options and cost

The existing [media export](../../crates/media/src/export.rs) stream-copies eligible trims and uses a single FFmpeg filtergraph for ordinary cuts, scaling and timed markup. That implementation renders **one transparent PNG per distinct active markup set**, trims it to occupied bounds, and repeats it via time-enabled FFmpeg overlays. This differs from a full raw RGBA pipe per frame. [Video preview](../../crates/app/src/video.rs) composites markup in Rust. [Image backdrop rendering](../../crates/render/src/backdrop.rs) already supports padding, aspect, gradient, rounded coverage, and a soft shadow. Generalize this geometry for both editors and pre-bake the static background, shadow and edge mask at preview/export size.

| Technique | Use and tradeoff |
|---|---|
| Existing stream copy | Keep for compatible trim-only output. A visible backdrop, zoom, editable cursor draw or webcam layout requires encoding. A dormant effect or an effect entirely outside the kept range need not disable eligible stream copy. |
| Static FFmpeg graph | Likely fastest CPU path for plain framing. Let Rust emit one opaque backdrop/shadow texture plus a rounded alpha mask. FFmpeg fits the screen card with `scale`, combines the mask using `alphamerge`, and overlays at fixed coordinates, then encodes. Apply current source-space markups before the mask. Match colors/range and mask coverage against the CPU path before enabling the optimization. This avoids two raw-frame IPC transfers. |
| FFmpeg animated crop | `crop` evaluates x/y every frame. Width and height evaluate at setup or when updated by commands. `scale=...:eval=frame` or a scale command can change dimensions, but downstream reconfiguration, pixel/chroma rounding and hardware filter support complicate variable zoom. `sendcmd=f=...` can target named filters with scheduled values; drive it on output PTS and measure reconfiguration. `zoompan` supplies fixed-size output from `z/x/y` expressions; normalize input cadence and use `d=1:s=...:fps=...` for one result per input frame. Its crop grid can shimmer during slow moves, especially in 4:2:0. Because `zoompan` exposes no run-time filter commands for the trajectory, a long per-frame path requires generated expressions or a different transport. Useful as a benchmark or a restricted pan/zoom fast path. |
| CPU scene compositor with FFmpeg CLI | Recommended general path. FFmpeg decodes to a bounded pipe, Rust inverse-maps and blends the scene, then writes rawvideo to the encoder. The same geometry, cursor, masks and spring code drive Slint preview. A shared plan covers variable webcam layout, motion blur, styled edges, crop and effects. Copy the cached background once or fill only outside the card, use fast rectangular interior rows, and reserve per-pixel coverage for rounded edges. Keep frame buffers, decoded sprites, stage cache and webcam window bounded. |

[FFmpeg crop][ff-crop], [scale][ff-scale], [zoompan][ff-zoom], [sendcmd][ff-cmd], [overlay][ff-overlay], [alphamerge][ff-alpha]

A 1920×1080 RGBA frame is 8.29 MB (7.91 MiB). Each full-frame RGBA pipe moves ~249 MB/s at 30 fps or ~498 MB/s at 60 fps. Decode plus encode pipes move ~498 MB/s or ~995 MB/s respectively, before working-buffer reads/writes. NV12 is 3.11 MB/frame (187 MB/s per direction at 60 fps), but a CPU NV12 path only pays if conversion and color behavior are measured. An 8.29 MB copy costs roughly 0.28–0.55 ms at an effective 15–30 GB/s before IPC. A packed 1080p bilinear pass conceptually reads up to four 4-byte pixels and writes one per output pixel (~41 MB total before cache reuse), so a scalar per-pixel implementation can exhaust the 60 fps budget even though arithmetic alone looks cheap.

| 1080p stage | Planning range on a modern laptop CPU |
|---|---|
| Cached backdrop, opaque copy or fixed simple scale, mask at edges | Roughly 1–4 ms/frame with tight rows and an optimized scaler |
| One bilinear screen transform, cached backdrop, cursor/ring, small webcam | Roughly 3–9 ms/frame with SIMD or parallel rows and reused buffers |
| Screen motion blur, 3–5 taps over most of the card | Roughly 9–30 ms on moving frames. Gate by velocity and offer a reduced preview quality. |
| Dual RGBA pipe transport and pixel format conversions | Budget another ~2–8 ms/frame combined at 1080p under ordinary load. Decode and encode proper are additional, codec/preset/hardware-dependent, and can overlap. |

The ranges are design estimates, not Snaptern measurements. One host sanity check used installed FFmpeg 8.0.1 on Ryzen 7 PRO 8840HS, synthetic `testsrc2=size=1920x1080:rate=60`, 240 YUV frames per run, three wall-clock repetitions to `-f null -`, with no decoding of a compressed file or real video encoding. Median total milliseconds per frame with one filter thread were 0.977 for `null`, 1.369 for a variable-x 1440×810 crop with bilinear upscale, and 1.664 for constant 1.333× `zoompan` with variable x and `d=1`. With four filter threads the medians were 0.970, 0.968 and 1.686. The ~zero fixed-scale delta in the latter run is within timing noise. These results isolate simple filters on one host. They cannot predict the CPU compositor or end-to-end encoding. Benchmark resize-only, markup-only, backdrop, moving zoom, webcam, and blur on 1080p/4K, 30/60 fps. Record p50/p95 stage time, CPU, peak RSS, bytes/sec and output A/V sync. 60 fps has a 16.7 ms frame budget and 30 fps has 33.3 ms. Export can run slower without sacrificing correctness.

**Streaming details.** Normalize the composed path to an explicit rational output CFR. Drive frame `i` from `i*den/num` on the output clock, look up its kept source span and PTS, and seek/decode ahead sequentially using bounded buffers. Rawvideo carries pixels only. Pair frame indices with the exact CFR schedule, or use a separate bounded, machine-readable timestamp mechanism if the decoder preserves VFR. For CFR, define a single half-open keep/PTS rounding convention and use it for video, cursor and audio. Extend the existing `FrameReader` rather than opening a new decoder per frame. It already decodes to CFR RGBA on stdout and synthesizes time from the index. Make the export deadline, rational FPS, and seek/trim origin explicit instead of assuming that a fresh per-span FPS filter preserves the global frame grid. Decode with seek/preroll and discard frames preceding each keep boundary. Avoid restarting FFmpeg per frame. Feed screen audio through existing trim/concat filters or first create a temporary audio-only stream; use the same span schedule and truncate/pad explicitly to the composed duration. Capture webcam as a synchronized independent track without duplicating mic audio; decode the latest webcam frame at/before its mapped time, hiding the overlay before the track starts and outside its usable range. Render webcam in output coordinates with independent aspect-preserving crop, mirror, rounded/circle mask and shadow. Put timed screen markups in source coordinates and overlay the webcam after the zoomed card so the webcam is stable across screen zoom. Use process backpressure, drain stderr/progress concurrently, close pipe endpoints to unblock workers on failure or cancellation, join/reap all children, and commit only completed output. GIF can encode the composed pixels to a disk-backed temporary lossless clip for palette generation and application, or replay the deterministic composition, then delete the temporary. Avoid a one-pass full-clip FFmpeg split where a palette produced at EOF can cause buffering of the other branch.

**Webcam capture.** Start with 720p/30 fps from a selected FFmpeg video device (AVFoundation on macOS, DirectShow on Windows, V4L2 on Linux), using the same record/stop lifecycle as screen media. A single FFmpeg process can map two separately encoded outputs where it can open both inputs cleanly. A separate webcam child also fits the existing Wayland rawvideo writer and isolates camera startup failure. Persist per-part first-frame offsets and measured durations from a shared monotonic clock; separate device clocks can drift over a long take, so estimate a rate correction from timestamp pairs when needed. Commit screen media if optional webcam capture fails, and avoid burning the live camera preview into the screen source. [FFmpeg devices][ff-devices], [existing frame reader](../../crates/media/src/frames.rs)

## 6. Wallpaper and asset provenance

| Source | Observed assets and licensing implications |
|---|---|
| Cap | The GPUI catalog lists 53 wallpapers, with JPEGs and thumbnails across color/city themes plus macOS-named Sonoma, Sequoia, Tahoe and Ventura files. The top-level license gives the camera/scap crate families an MIT exception, preserves third-party terms, and applies AGPLv3 to other covered content. No per-image rights declaration was found in the checked wallpaper tree. Treat OS-looking art and photos as having unresolved redistribution rights for Snaptern. [Catalog][cap-wall-list], [assets][cap-wall], [license][cap-license] |
| OpenScreen | 18 numbered JPEG wallpapers plus thumbnails at the pinned revision. The project has an MIT license and third-party notices, with no per-wallpaper attribution found in those notices. MIT project code is not evidence that each pictured work has a documented redistribution grant. [Wallpapers][os-wall], [MIT license][os-license], [notices][os-notice] |
| Recordly | 32 tracked entries in `public/wallpapers` at this revision, including Apple/Windows-named backgrounds, numbered JPGs, stills and a looping `wispysky.mp4`. The project is AGPLv3 and documents separately licensed cursor sets; wallpaper entries lack a verified per-file grant in the inspected notices. [Assets][rl-wall], [license][rl-license], [notices][rl-notice] |
| Screenity | Six numbered WebP background choices plus a blur preview are shipped in the extension's background-effects UI. The project license is GPLv3, and the inspected asset directory does not identify a per-image source/license. These assets serve webcam background effects and offer little reuse value for Snaptern's stage. [WebPs][sy-wall], [effect picker][sy-picker], [license][sy-license] |

Ship original presets defined by stable IDs and parameters: linear gradients, overlapped radial fields (3–5 stops), a subtle deterministic noise layer, or soft vector shapes. Render at target size on demand, cache the scaled wallpaper, and optionally persist the seed and palette so old projects retain their look. Reuse the current screenshot gradient choices. Let users import a local image and choose cover fit with focal point. Deduplicate imported media inside a portable project, preserve original bytes and orientation, respect decode dimension limits, and store only bounded display/export caches. If photo presets are added later, keep per-file author, source and redistribution terms in the project tree. Build original pointer assets or use explicitly compatible assets with their required notices. Runtime-extracted OS cursor images can be scoped to that recording/project.

## 7. Recommended Snaptern design and contracts

**Delivery order.** (1) Share backdrop geometry and render static background/rounded screen/shadow for stills and videos, with original presets and manual zoom. (2) Add cursor provenance plus editable recording tracks, then enable smoothing, fixed-size replacement, ripple and auto zoom from observed clicks. Release Wayland position-only independently of privileged clicks. (3) Add an independent webcam recording track and compositor layout. (4) Add velocity-gated screen motion blur and evaluate export optimizations against the measured stage budget. Avoid duplicating entire frames between editor undo states: save settings and track references in the project, and share prepared assets/caches via reference counting.

### Serde model

The sketch shows new types and fields. Keep the existing source, width/height, trim/cuts and markup fields. Existing `f64` times continue at the project boundary; convert to/from `MediaTimeUs` using one checked rounding routine. Source motion data uses encoded-card coordinates and absolute source time. Output time comes from the keep map. All sizes/colors below can use existing core geometry and `Color` types.

```rust
pub type MediaTimeUs = u64;
pub type AssetId = String;  // Project-local ID, resolved by an asset store.

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoStyle {
    pub backdrop: Backdrop,
    pub zooms: Vec<ZoomSegment>,
    pub cursor: CursorStyle,
    pub webcam: Option<WebcamStyle>,
    pub motion_blur: MotionBlurStyle,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ZoomSegment {
    pub id: u64,
    pub start_us: MediaTimeUs,
    pub end_us: MediaTimeUs,
    pub scale: f32,
    pub target: ZoomTarget,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ZoomTarget {
    Fixed { focus_uv: [f32; 2] },
    ClickFollow { focus_uv: [f32; 2] },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorPixels {
    #[default]
    Unknown,
    Baked,
    Excluded,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CursorTrackRef {
    pub asset: AssetId,
    pub source_pixels: CursorPixels,
    pub button_events: ButtonCoverage, // unavailable | sampled | observed
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CursorTrackV2 {
    pub version: u32,
    pub width: u32,
    pub height: u32,
    pub positions: Vec<PointerSample>,
    pub buttons: Vec<ButtonEvent>,
    pub sprites: BTreeMap<u32, CursorSpriteRef>,
}

// PointerSample: { time_us, position_px: Option<[f32; 2]>, shape_id: Option<u32> }
// ButtonEvent:   { time_us, position_px: Option<[f32; 2]>, button, pressed }
// CursorSpriteRef: { asset, hotspot_px: [f32; 2], pixel_scale: f32 }
// CursorStyle:  { visible, mode: raw | smooth, size, ripple }
// WebcamRef:    { asset, source_offset_us: i64, rate_correction_ppm: i32 }
// WebcamStyle:  { rect_uv: [f32; 4], crop_uv, mirror, shape, shadow }
// MotionBlurStyle: { cursor_strength, screen_strength, shutter_ms }
```

Add `#[serde(default)]` fields `style: VideoStyle`, `pointer: Option<CursorTrackRef>`, and `webcam: Option<WebcamRef>` to `VideoProject`. Default to no style effects for legacy projects. Add tagged `Background::Preset { id, seed }` and `Background::Image { asset, focus_uv }` variants, preserving the current solid and gradient tags. Extend the still manifest's existing asset machinery to resolve wallpaper IDs independently of placed annotation images, with an appropriate format bump and legacy reads. Today its ZIP API handles still `Document` plus PNGs. For video, start with a versioned manifest in a directory or a sidecar with relative asset references. If adding a portable ZIP later, stream media entries to disk, never use the still PNG `read_to_end` pattern for video. Validate sorted time ranges, finite coordinates, scales, asset sizes and relative paths; bound all derived buffer sizes.

Keep reading v1 `<stem>.cursor.json`. Convert its button mask transitions to sampled edges without inferring precise event times. In the absence of new provenance, mark source pixels unknown and default replacement off. Allow zoom generation from explicitly identified sampled clicks, with their accuracy reflected by the mode. Write v2 separately or version the dispatcher, and keep the current public v1 type/read API available for existing callers. In a new take with several backends or partial telemetry, record provenance per span or conservatively mark a mixed take unknown. Capture failure after requesting cursor exclusion needs a visible degradation path such as a fallback to embedded before useful frames begin, or a cursor-free take with manual zoom available.

### Crate interfaces

Signatures are proposed additions to the existing contracts. The callable frame interface lives in media, so media never imports render. App binds the concrete CPU renderer.

| Crate | Files and interfaces |
|---|---|
| `core` | `video.rs` adds project fields and types, `video/time.rs` exposes `KeepMap::from_project(&VideoProject) -> KeepMap` and `KeepMap::source_time(MediaTimeUs) -> Option<MediaTimeUs>`. `video/motion.rs` exposes `suggest_zooms(project: &VideoProject, track: &CursorTrackV2, options: &AutoZoomOptions) -> Vec<ZoomSegment>`, `MotionEvaluator::new(project: &VideoProject, track: Option<&CursorTrackV2>) -> Result<Self, MotionError>` and `sample(&mut self, source_us: MediaTimeUs, span: KeepSpan) -> FrameMotion`. `FrameMotion` contains viewport/focus, cursor sample, recent click data and blur poses. Motion is pure with respect to input and bounded cache state. |
| `capture` | `record/cursor.rs` adds a bounded, batched pointer writer and backend observer. Internally `PointerTracker::start(config: PointerCaptureConfig, clock: Arc<Clock>) -> Result<Self, CaptureError>` and `finish(self) -> Result<CursorTrackRef, CaptureError>`. `record/wayland_cast.rs` feeds the same writer from its PipeWire callback through a bounded queue. An additive `Recorder::stop_with_assets(self) -> Result<RecordingArtifacts, CaptureError>` finalizes screen/webcam and returns relative sidecars plus capture capabilities. Keep existing `stop()` by mapping the new result to its screen path. |
| `render` | `backdrop.rs` extracts shared layout and cache initialization. `video.rs` exposes `VideoSceneRenderer::prepare(spec: SceneSpec, assets: &SceneAssets) -> Result<Self, RenderError>` and `render_into(&mut self, input: SceneFrame<'_>, motion: &FrameMotion, dst: &mut RgbaImage) -> Result<(), RenderError>`. `SceneFrame` borrows screen/webcam frames and source-space markup data. `PreparedBackdrop` owns the sized wallpaper, shadow and edge mask. Cache overlays keyed by active markup set and apply any source-space obscuration before scene motion. This stays headless and shares the image editor's backdrop through the same primitive. |
| `media` | `export.rs` adds `export_composed(project: &VideoProject, options: &ExportOptions, render: &mut dyn FrameCompositor, output: &Path, progress: &mut ProgressFn) -> Result<(), MediaError>` or the existing equivalent progress type. `FrameCompositor::compose(&mut self, input: DecodedFrameSet<'_>, timing: FrameTiming, dst: &mut RgbaImage) -> Result<(), MediaError>`. `FrameTiming` supplies output and source time and the keep span. Media manages seek, PTS, backpressure, encoding, mux and cleanup. Keep existing `export`/overlay fast paths, extending method selection to account for actual scene effects. |
| `app` | `video.rs` loads sidecars by provenance and binds timeline zoom edit/undo. Add `prepare_video_scene(project: &VideoProject, size: OutputSize, assets: &ProjectAssets) -> Result<PreparedVideoScene, VideoError>` and `PreparedVideoScene::render(&mut self, frames: SceneFrame<'_>, timing: FrameTiming, dst: &mut RgbaImage) -> Result<(), VideoError>`. Call these from `render_preview` and the export compositor adapter. Let preview reuse a scaled decode and a stage cache keyed by scene size and style. Use a background render worker with a bounded/latest-wins preview request; only the UI thread sets the Slint image. `recording.rs` chooses the cursor mode and passes `RecordingArtifacts` to the editor. Settings/inspectors expose Backdrop, Zoom, Cursor and Webcam with controls driven by the actual capture capabilities. |

**Verification priorities.** Use fixtures for two monitors with negative origins and mixed density, moved windows, embedded vs separate cursor and missing tap/access, and PipeWire shape-only/motion-only or malformed metadata and cursor-leaves-window. Check click-to-pointer error, start/resume/stop, a long pause followed by concatenation, VFR input on a CFR output schedule, and trim/cut inside a zoom. Assert clamp coverage and preview/export sample equality regardless of seek order. Compare static-graph and CPU output for colors, mask edges and scale, and verify that privacy markup stays opaque during camera motion. Stress cancellation with blocked pipes and webcam EOF, and measure long-duration RSS with a fixed frame-queue budget. These checks target the parts that can regress independently of look and feel.

[cap]: https://github.com/CapSoftware/Cap/tree/efe94b1d3c9c3f70d6a658011113f6217fcc522c
[cap-capture]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/recording/src/cursor.rs
[cap-studio]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/recording/src/studio_recording.rs
[cap-linux]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/recording/src/sources/screen_capture/linux.rs
[cap-mac]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/recording/src/sources/screen_capture/macos.rs
[cap-win]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/recording/src/sources/screen_capture/windows.rs
[cap-data]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/project/src/cursor.rs
[cap-config]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/project/src/configuration.rs
[cap-auto]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/project/src/auto_zoom.rs
[cap-zoom-spring]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/rendering/src/zoom_spring.rs
[cap-zoom]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/rendering/src/zoom.rs
[cap-spring]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/rendering/src/spring_mass_damper.rs
[cap-smooth]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/rendering/src/cursor_interpolation.rs
[cap-cursor-layer]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/rendering/src/layers/cursor.rs
[cap-ripple]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/rendering/src/layers/click_ripple.rs
[cap-blur]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/rendering/src/shaders/composite-video-frame.wgsl
[cap-composite]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/rendering/src/composite_frame.rs
[cap-background]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/rendering/src/layers/background.rs
[cap-camera]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/rendering/src/layers/camera.rs
[cap-pipeline]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/rendering/src/frame_pipeline.rs
[cap-export]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/export/src/mp4.rs
[cap-meta]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/crates/project/src/meta.rs
[cap-wall-list]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/apps/desktop-gpui/src/editor_sidebar.rs
[cap-wall]: https://github.com/CapSoftware/Cap/tree/efe94b1d3c9c3f70d6a658011113f6217fcc522c/apps/desktop-gpui/assets/backgrounds
[cap-license]: https://github.com/CapSoftware/Cap/blob/efe94b1d3c9c3f70d6a658011113f6217fcc522c/LICENSE

[os]: https://github.com/getopenscreen/openscreen/tree/96e3cd327e572eb13b19e4f040e689db9fdad0b4
[os-mac]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/electron/native/screencapturekit/Sources/OpenScreenMacOSCursorHelper/main.swift
[os-sck]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/electron/native/screencapturekit/Sources/OpenScreenScreenCaptureKitHelper/ScreenCaptureRecorder.swift
[os-win]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/electron/native/wgc-capture/src/cursor-sampler.cpp
[os-wgc]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/electron/native/wgc-capture/src/wgc_session.cpp
[os-x11]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/electron/native/pipewire-capture/src/x11.rs
[os-pw-notes]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/electron/native/README.md
[os-side]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/electron/media/cursorSidecar.ts
[os-pw-shim]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/electron/native/pipewire-capture/csrc/pw_shim.c
[os-planner]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/src/lib/ai-edition/timeline/zoom-suggestions.ts
[os-scene]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/crates/compositor/src/scene.rs
[os-regions]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/crates/compositor/src/regions.rs
[os-math]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/src/lib/zoomMath/mathUtils.ts
[os-smooth]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/src/lib/cursor/cursorPathSmoothing.ts
[os-geometry]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/crates/compositor/src/frame_geometry.rs
[os-shader]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/crates/compositor/src/vk_shaders/layer.wgsl
[os-native]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/crates/README.md
[os-linux-export]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/crates/compositor/src/pipeline_linux.rs
[os-wall]: https://github.com/getopenscreen/openscreen/tree/96e3cd327e572eb13b19e4f040e689db9fdad0b4/public/wallpapers
[os-license]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/LICENSE
[os-notice]: https://github.com/getopenscreen/openscreen/blob/96e3cd327e572eb13b19e4f040e689db9fdad0b4/THIRD-PARTY-NOTICES.md

[rl]: https://github.com/webadderall/Recordly/tree/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b
[rl-mac]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/electron/native/NativeCursorMonitor.swift
[rl-sck]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/electron/native/ScreenCaptureKitRecorder.swift
[rl-wgc]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/electron/native/wgc-capture/src/wgc_session.cpp
[rl-win]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/electron/native/cursor-monitor/src/main.cpp
[rl-interact]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/electron/ipc/cursor/interaction.ts
[rl-tele]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/electron/ipc/cursor/telemetry.ts
[rl-pw]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/electron/native/portal-cursor/src/main.rs
[rl-click]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/electron/native/portal-cursor/src/clicks.rs
[rl-pw-parser]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/electron/native/portal-cursor/src/pipewire_capture.rs
[rl-follow]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/src/components/video-editor/videoPlayback/cursorFollowCamera.ts
[rl-plan]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/src/components/video-editor/timeline/zoomSuggestionUtils.ts
[rl-transition]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/src/components/video-editor/videoPlayback/zoomTransition.ts
[rl-math]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/src/components/video-editor/videoPlayback/mathUtils.ts
[rl-spring]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/src/components/video-editor/videoPlayback/motionSmoothing.ts
[rl-effects]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/src/components/video-editor/videoPlayback/cursorClickEffects.ts
[rl-blur]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/src/lib/exporter/zoomBlurFilter.ts
[rl-render]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/src/lib/exporter/modernFrameRenderer.ts
[rl-decoder]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/src/lib/exporter/streamingDecoder.ts
[rl-export]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/src/lib/exporter/modernExportPipeline.ts
[rl-wall]: https://github.com/webadderall/Recordly/tree/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/public/wallpapers
[rl-license]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/LICENSE.md
[rl-notice]: https://github.com/webadderall/Recordly/blob/e17a6f7021eee9f9144737ce12b1cd2a1e6da58b/THIRD_PARTY_NOTICES.md

[sy]: https://github.com/alyssaxuu/screenity/tree/e9abefcaa486b4d8e530a3bd12f9b6deecbf42bf
[sy-click]: https://github.com/alyssaxuu/screenity/blob/e9abefcaa486b4d8e530a3bd12f9b6deecbf42bf/src/pages/Content/cursor/trackClicks.js
[sy-handler]: https://github.com/alyssaxuu/screenity/blob/e9abefcaa486b4d8e530a3bd12f9b6deecbf42bf/src/pages/Background/messaging/handlers.js
[sy-effects]: https://github.com/alyssaxuu/screenity/blob/e9abefcaa486b4d8e530a3bd12f9b6deecbf42bf/src/pages/Content/utils/CursorModes.jsx
[sy-dims]: https://github.com/alyssaxuu/screenity/blob/e9abefcaa486b4d8e530a3bd12f9b6deecbf42bf/src/pages/CloudRecorder/encodedDims.js
[sy-zoom]: https://github.com/alyssaxuu/screenity/blob/e9abefcaa486b4d8e530a3bd12f9b6deecbf42bf/src/pages/Content/utils/ZoomContainer.jsx
[sy-cloud]: https://github.com/alyssaxuu/screenity/blob/e9abefcaa486b4d8e530a3bd12f9b6deecbf42bf/src/pages/CloudRecorder/CloudRecorder.jsx
[sy-rec]: https://github.com/alyssaxuu/screenity/blob/e9abefcaa486b4d8e530a3bd12f9b6deecbf42bf/src/pages/Recorder/Recorder.jsx
[sy-editor]: https://github.com/alyssaxuu/screenity/tree/e9abefcaa486b4d8e530a3bd12f9b6deecbf42bf/src/pages/Editor/mediabunny/lib
[sy-wall]: https://github.com/alyssaxuu/screenity/tree/e9abefcaa486b4d8e530a3bd12f9b6deecbf42bf/src/assets/backgrounds
[sy-picker]: https://github.com/alyssaxuu/screenity/blob/e9abefcaa486b4d8e530a3bd12f9b6deecbf42bf/src/pages/Content/popup/components/BackgroundEffects.jsx
[sy-license]: https://github.com/alyssaxuu/screenity/blob/e9abefcaa486b4d8e530a3bd12f9b6deecbf42bf/LICENSE

[apple-tap]: https://developer.apple.com/documentation/coregraphics/cgevent/tapcreate%28tap%3Aplace%3Aoptions%3Aeventsofinterest%3Acallback%3Auserinfo%3A%29
[apple-listen]: https://developer.apple.com/documentation/coregraphics/cgpreflightlisteneventaccess%28%29
[apple-sck]: https://developer.apple.com/documentation/screencapturekit/scstreamconfiguration/showscursor
[ms-hook]: https://learn.microsoft.com/en-us/windows/win32/winmsg/lowlevelmouseproc
[ms-cursor]: https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getcursorinfo
[ms-icon]: https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-geticoninfo
[ms-dda]: https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/desktop-dup-api#updating-the-desktop-pointer
[xinput]: https://xorg.freedesktop.org/archive/current/doc/inputproto/XI2proto.txt
[portal]: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html
[remote]: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html
[spa]: https://github.com/PipeWire/pipewire/blob/master/spa/include/spa/buffer/meta.h
[ff-devices]: https://ffmpeg.org/ffmpeg-devices.html
[ff-dda]: https://ffmpeg.org/ffmpeg-filters.html#ddagrab
[ff-tmix]: https://ffmpeg.org/ffmpeg-filters.html#tmix
[ff-crop]: https://ffmpeg.org/ffmpeg-filters.html#crop
[ff-scale]: https://ffmpeg.org/ffmpeg-filters.html#scale
[ff-zoom]: https://ffmpeg.org/ffmpeg-filters.html#zoompan
[ff-cmd]: https://ffmpeg.org/ffmpeg-filters.html#sendcmd_002c-asendcmd
[ff-overlay]: https://ffmpeg.org/ffmpeg-filters.html#overlay
[ff-alpha]: https://ffmpeg.org/ffmpeg-filters.html#alphamerge
