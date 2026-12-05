# Snaptern

Fast, private screenshots and screen recordings with a built-in editor — on macOS, Windows and Linux.

![Snaptern image editor](docs/screenshots/editor-annotated.png)

Snaptern combines Shottr-level image markup, Snipping-Tool-style video trimming and OCR in one native app.
Everything runs offline on your device; the only network request is an optional daily update check. It is free and open source under the GNU GPL v3.

**[Download the latest release](https://github.com/magusoft-corp/snaptern/releases/latest)** · **[User guide (1 page)](docs/USER_GUIDE.md)** ([PDF](docs/USER_GUIDE.pdf)) · **[Website and docs](website/)**

## Features

- **Capture** an area, window, full screen or scrolling page, with a delay timer, repeat-last-area, magnifier loupe and pixel-precise selection.
- **Quick markup** right on the frozen screen, then copy, save, pin, OCR or record that area.
- **Annotate** with arrows (straight or curved), lines, shapes, pen with shape recognition, highlighter, text, numbered steps, blur, pixelate, redact, spotlight, magnifier and ruler; hand-drawn style, shadows and line styles.
- **Backdrops** with gradients, padding, rounded corners and shadow; combine several screenshots on one canvas.
- **Notify, don't interrupt**: captures go to the clipboard and a notification; click it to edit.
- **Live Text**: text in every screenshot is selectable and copyable; double-click a line to edit it.
- **Paste to edit**: the Home window shows an image you copied anywhere; click **Edit** or press Ctrl+V (⌘V) to open it in the editor.
- **Image viewer**: open several images (or a folder's worth) and flip through them with the arrow keys.
- **Text recognition (OCR)** for English, European languages, Chinese, Japanese and Korean (PaddleOCR PP-OCRv5); QR codes; automatic redaction of emails, phone and card numbers.
- **Color tools**: picker with HEX/RGB/HSL/OKLCH, average and text color, WCAG and APCA contrast checker.
- **Background removal** (U²-Netp, BiRefNet-lite).
- **Pin** screenshots as floating always-on-top windows.
- **Record** the screen, a window or an area with microphone and system audio, pause and resume.
- **Edit video**: lossless trims, cuts, timed markups, zooms and a styled cursor; offline captions in 25 European languages with step notes for the silent parts, SRT/VTT subtitles and YouTube chapters; free music you may use in monetized videos, with credits, ducking under speech and YouTube loudness; export to MP4, WebM or GIF.
- **Modern formats**: open and save JPEG XL, HEIC/HEIF and AVIF next to PNG, JPEG and WebP; AVIF and HEIC screenshots are often 80–95% smaller than PNG.
- **Nearby sharing**: send to and receive from Android phones, Chromebooks and Windows PCs with Quick Share over your Wi-Fi (nearby phones are woken over Bluetooth on Linux); any phone, iPhone or Mac by QR code; AirDrop on macOS.
- **AI agents**: one click in Settings › AI Agents lets Claude Code, Claude Desktop, Codex, Gemini CLI, Grok CLI, Cursor, VS Code and more use Snaptern through its MCP server.
- **Projects** (`.snaptern`) keep every annotation editable.
- **In-app updates**: a daily check, then Update Now → verified download → Restart to Update (AppImage, tar.gz/zip folders, macOS app, Windows MSI; Flatpak and read-only installs get the download page). Never restarts on its own; can be turned off.
- Global shortcuts (Alt+Shift+4 area, +3 screen, +5 record), a menu-bar/tray icon and a command line (`snaptern area`, `snaptern record`).

## Screens

| | |
|---|---|
| ![Home with a copied image](docs/screenshots/home-clipboard.png) | ![Area selection](docs/screenshots/overlay-select.png) |
| ![Quick markup](docs/screenshots/overlay-markup.png) | ![Backdrop](docs/screenshots/editor-backdrop.png) |
| ![OCR](docs/screenshots/editor-ocr.png) | ![Color tools](docs/screenshots/editor-color.png) |
| ![Video editor](docs/screenshots/video.png) | ![Export](docs/screenshots/video-export.png) |
| ![Recording](docs/screenshots/recording-hud.png) | ![Settings](docs/screenshots/settings-general.png) |

Every screen is in [docs/screenshots](docs/screenshots).
They are generated headlessly with `snaptern --screenshots docs/screenshots`.

## Install

| Platform | Package |
|---|---|
| macOS 13+ (Apple silicon, Intel) | `.dmg` — on first launch allow Screen Recording in System Settings › Privacy & Security |
| Windows 10 22H2 / 11 (x64, ARM64) | `.msi` installer or portable `.zip` |
| Linux, glibc 2.35+ (x64, aarch64) | `.AppImage` or `.tar.gz` |

The packages are not notarized or code-signed with a paid certificate yet.
On macOS right-click the app and choose **Open** the first time; on Windows choose **More info › Run anyway**.

## Automation and AI agents

Every package also contains `snaptern-cli` and `snaptern-mcp`.
The CLI runs captures, web page screenshots, annotations, backdrops, OCR, redaction and video edits from scripts (`snaptern-cli annotate shot.png --spec hero.json`).
The MCP server lets Claude Code, Codex, Cursor, VS Code and other agents make screenshots, marketing graphics and demo videos.
Set it up in one click in **Settings › AI Agents**, or with `snaptern-cli agents register --all`.
See [docs/AUTOMATION.md](docs/AUTOMATION.md) for setup, the spec format and examples.

## Build from source

```bash
# Linux: install the dependencies listed in scripts/install-linux-deps.sh first
cargo run -p snaptern --release
scripts/fetch-models.sh lite          # optional: OCR and background-removal models
```

FFmpeg must be on `PATH` (or next to the binary) for recording and video export.
See [AGENTS.md](AGENTS.md) for the architecture, crate boundaries, test commands and performance budgets.

| Crate | Purpose |
|---|---|
| `crates/core` | Document model, annotations, undo/redo, project files, settings |
| `crates/render` | CPU renderer for annotations, effects, text and backdrops |
| `crates/ml` | OCR, QR, sensitive-text detection, background removal (ONNX Runtime) |
| `crates/media` | FFmpeg-based probing, trimming, markup burn-in and export |
| `crates/capture` | Screenshots, window list, scrolling stitch, screen recording |
| `crates/app` | Slint UI (Cupertino style), capture flows, hotkeys, tray |
| `crates/tools` | `snaptern-cli` and `snaptern-mcp` for scripts and AI agents |
| `crates/agents` | Registers `snaptern-mcp` in local AI agents' settings files |

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
Bundled third-party components (Inter font, Lucide icons, FFmpeg, ONNX Runtime, PaddleOCR and U²-Net models) keep their own licenses, listed in `THIRD_PARTY_LICENSES` inside each package.
Captions use NVIDIA's Parakeet TDT 0.6B v3 speech model (CC BY 4.0), downloaded on first use from Hugging Face (ONNX export by istupakov).
The free music search is made using Openverse, but not endorsed by it.
