# AGENTS.md — Snaptern

Snaptern is a GPLv3, offline-first screenshot and screen-recording tool with a built-in image and video editor.
The only automatic network traffic is the update check against GitHub; anything else online (the speech model download, the free music search, a new voice through the user's own ElevenLabs key) starts only when the user asks for it.
It runs on macOS (Apple silicon), Windows and Linux (x64 and ARM64) and looks like a native macOS app on every platform.

## Workspace layout and boundaries

| Crate | Path | Purpose | May depend on |
|---|---|---|---|
| `snaptern-core` | `crates/core` | Document model, annotations, undo/redo, `.snaptern` project files, settings, filename templates, video model (cursor, motion, captions and subtitles, soundtrack and music licences) | nothing in-workspace |
| `snaptern-render` | `crates/render` | CPU vector rendering of annotations, effects (blur, pixelate, spotlight, magnifier), backdrops, text | core |
| `snaptern-ml` | `crates/ml` | OCR (PaddleOCR PP-OCRv5 via ONNX Runtime), QR decoding, sensitive-text detection, background removal, speech recognition for captions (Parakeet, voice detection) | core |
| `snaptern-media` | `crates/media` | FFmpeg subprocess: probe, frames, thumbnails, trim/cut, markup burn-in, audio mixing (music, ducking, loudness), subtitle tracks, MP4/WebM/GIF export; image codecs (AVIF, HEIC, JPEG XL) | core |
| `snaptern-capture` | `crates/capture` | Displays, windows, screenshots, scrolling-capture stitching, screen recording (webcam, cursor track, keystrokes) | core, media |
| `snaptern-agents` | `crates/agents` | Registers the MCP server in AI agents' config files (JSONC/TOML editing that keeps other content) | nothing in-workspace |
| `snaptern-share` | `crates/share` | Nearby sharing: Quick Share send/receive on the local network, QR code pages, AirDrop hand-off | nothing in-workspace |
| `snaptern-voice` | `crates/voice` | Voice replacement with the user's ElevenLabs account: API key in the system credential store (Keychain, Credential Manager, Secret Service), voice changer client, converting and assembling the new voice track | core, media |
| `snaptern-tools` | `crates/tools` | `snaptern-cli` and `snaptern-mcp` for scripts and AI agents | all libraries except share |
| `snaptern-bench` | `crates/bench` | `snaptern-bench`: time and memory of the window-free hot paths, each in its own process | core, render, ml, media, capture |
| `snaptern-ui` | `crates/ui` | The Rust code Slint generates from `crates/app/ui`, in its own crate because it takes longer to compile than all of the app: a change to the app alone does not rebuild it, and CI caches it | nothing in-workspace |
| `snaptern-raster` | `crates/raster` | One call into Slint's software renderer for the headless screenshots, in its own crate so that the dev profile can optimize it | nothing in-workspace |
| `snaptern` (app) | `crates/app` | Slint UI, windows, capture flows, hotkeys, tray, clipboard | all |

`render`, `ml` and `media` never depend on each other or on Slint.
Everything below `app` must be testable without a window or GPU.

Each library's `src/lib.rs` starts with a **CONTRACT** section: those public signatures are what the app codes against.
Keep them stable; you may add functions and fields, but do not remove or rename without updating every caller.

## Key decisions (v1)

- **Canvas on CPU.** Annotations are rasterized by `snaptern-render` (vello_cpu / own code) into RGBA buffers shown as `slint::Image`.
  Slint's wgpu interop is unstable and pinned to exact wgpu versions; CPU rendering also gives deterministic reference-image tests in CI.
  The editor keeps the scaled base image cached and only re-renders annotations.
- **FFmpeg as a bundled CLI binary** (not `ffmpeg-next`), located next to the executable, via `SNAPTERN_FFMPEG`, or on `PATH`.
  Avoids cross-compiling FFmpeg for five targets. GIFs use `palettegen`/`paletteuse` (no AGPL gifski).
  Recording writes fragmented MP4 (`-movflags +frag_keyframe+empty_moov`) and stops by sending `q` on stdin.
- **Capture:** `xcap` for displays/windows/screenshots; recording via FFmpeg grabbers (`x11grab`, `avfoundation`, `ddagrab`); on Wayland the xdg-desktop-portal ScreenCast + PipeWire frames piped to ffmpeg as rawvideo.
  The region overlay is an opaque fullscreen window showing the frozen screenshot (works on Wayland too).
- **ML:** `ort` with `load-dynamic`; `libonnxruntime` ships next to the binary (`ORT_DYLIB_PATH` is set at startup). Models load lazily and are released after idle.
  Lite bundle: PP-OCRv5 mobile detection + English and Latin recognition + U²-Netp. Extra models can be dropped into `<data_dir>/models`.
  The speech model for captions (Parakeet TDT 0.6B v3, about 670 MB) is not bundled: the video editor downloads it into `<data_dir>/models` when the user asks and checks every file's SHA-256 (`scripts/fetch-models.sh speech` for development).
- **Packaging:** hand-written GitHub Actions on native runners (no cross-compiling): `.dmg` (macOS arm64), MSI + portable zip (Windows x64/arm64), AppImage + tar.gz (Linux x64/aarch64).
- **Slint:** `~1.19`, Cupertino style set in `crates/ui/build.rs`, winit backend with femtovg (GL) renderer on Windows and Linux and Skia (Metal) on macOS, software renderer as fallback and for headless screenshots.

## Pinned versions and API notes

- Rust stable (edition 2024, MSRV 1.95). `slint = "~1.19"`, `image = "0.25"`, `ort = "=2.0.0-rc.15"`, `xcap = "0.9"`.
- Slint 1.19: properties are `in`/`out`/`in-out`; use `export component X inherits Window`; images from Rust via `slint::Image::from_rgba8(SharedPixelBuffer)`.
  `Window` has no `color` property — use `background`. Built-in widgets come from `std-widgets.slint` (Button, Slider, Switch, CheckBox, ComboBox, LineEdit, SpinBox, ScrollView, ListView, TabWidget…).
  Pointer events: `TouchArea { pointer-event(ev) => {...}; moved => {...} }` with `self.mouse-x/y`; keyboard via `FocusScope { key-pressed(ev) => { ... accept } }`.
  Read the real API in `~/.cargo/registry/src/*/slint-1.19*/` and `i-slint-*` crates when unsure — your training data lags.
- Design system: **always** use `crates/app/ui/theme.slint` (`Theme` tokens, `ToolButton`, `PillButton`, `Segmented`, `ColorSwatch`, `GroupBox`, `FormRow`, `HudPanel`, `Toast`).
  Icons: Lucide SVGs in `crates/app/ui/icons/` (stroke icons, colorize with `Theme.text`). Add more from `https://unpkg.com/lucide-static@0.460.0/icons/<name>.svg`.
- Every window sets `default-font-family: Theme.font-family;` (bundled Inter; system font on macOS).
- Window chrome: on Windows and Linux windows are frameless (`no-frame: WindowChrome.custom`, `resize-border-width`) and draw their own controls in the theme's colors.
  All content sits in one `WindowFrame` (background, hairline, rounded corners on Linux, where the window's `background` is `transparent`).
  A window with a toolbar puts `TitleBarDrag` behind it and `WindowControls` at its right end; a window without one ends with `OverlayTitleBar`.
  Call `chrome::install(&window)` right after creating it. macOS keeps the native traffic lights.
- Each window module exposes `pub fn shots(app, shot)` that renders its demo states for `--screenshots` (see `shots.rs`, `shots::demo_image`).
  Use it to look at your UI: `SNAPTERN_SHOTS_ONLY=editor cargo run -p snaptern -- --screenshots /tmp/x` then view the PNGs.
- **Never launch the GUI on the desktop** (`cargo run -p snaptern` without `--screenshots`) — a human is using this machine. Headless screenshots and tests only.
- macOS conventions everywhere: unified toolbar, inspector on the right, sheets for dialogs, `Cmd` shortcuts mapped to `Ctrl` on Windows/Linux (`CmdOrCtrl`).

## UI ownership (avoid editing files you don't own)

| Area | Files |
|---|---|
| Lead | `app.rs`, `main.rs`, `cli.rs`, `imaging.rs`, `shots.rs`, `ui/app.slint`, `ui/theme.slint` (others may *add* components at the end of theme.slint) |
| Editor | `editor.rs`, `ui/editor.slint` (+ any `ui/editor-*.slint`) |
| Capture UX | `overlay.rs`, `pin.rs`, `recording.rs`, `capture_flow.rs`, `clipboard.rs`, `hotkeys.rs`, `tray.rs`, `ui/overlay.slint`, `ui/pin.slint`, `ui/recording.slint` |
| Home/Settings/Video | `home.rs`, `settings_window.rs`, `video.rs`, `ui/home.slint`, `ui/settings.slint`, `ui/video.slint` |

Window controllers expose plain functions (`open`, `open_image`, `pin_image`…) taking `&Rc<App>`.
Windows are kept alive by the owning module (e.g. a `thread_local!` registry), not by `App`.

## Build, test, memory

```bash
export CARGO_BUILD_JOBS=6          # this machine is shared by many agents — never more than 6
cargo test -p snaptern-core        # fast, pure
cargo test -p snaptern-render      # reference images in crates/render/tests/reference/
UPDATE_REFERENCE=1 cargo test -p snaptern-render   # regenerate reference images, then inspect them
cargo run -p snaptern -- area      # run the app
cargo run -p snaptern -- --screenshots docs/screenshots   # headless PNG of every screen
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

- Use your own `CARGO_TARGET_DIR` when told to, so parallel agents don't block each other.
- Never run more than one cargo build at a time per agent. Don't use `--release` locally unless needed.
- Commit only the paths you own: `git add <your paths> && git commit -m "feat(render): ..."` (conventional commits). Never `git add -A`, never force-push, never rewrite history.

## Performance budgets (CI fails on regressions)

| Metric | Target |
|---|---|
| Cold start to usable window | < 200 ms |
| Idle memory, no file open | 30–60 MB |
| Annotation redraw while dragging | < 8 ms per frame |
| Screenshot from shortcut to editor | < 150 ms |
| OCR on a 1080p screenshot | < 1 s on a 2022 laptop CPU |

Rules: load models, FFmpeg and fonts lazily; never decode a whole video into memory; release ML models when idle; keep one full-resolution copy of each image and store edits as layers.
