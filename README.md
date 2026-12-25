# Snaptern

Fast, private screenshots and screen recordings with a built-in editor — on macOS, Windows and Linux.

![Snaptern image editor](docs/screenshots/editor-annotated.png)

Snaptern combines Shottr-level image markup, a video editor for polished demos and tutorials, and OCR in one native app.
Your captures are edited on your device, and screenshots are never uploaded.
On its own, Snaptern only checks GitHub for updates and downloads them; the speech model download and the free music search go online only when you ask.
A new voice from your own ElevenLabs account is the one feature that uploads part of a recording: it sends the speech, and only when you ask.
It is free and open source under the GNU GPL v3.

**[Download the latest release](https://github.com/magusoft-corp/snaptern/releases/latest)** · **[User guide](docs/USER_GUIDE.md)** ([PDF](docs/USER_GUIDE.pdf)) · **[Website and docs](website/)**

## Features

- **Capture** an area, a freeform shape, a window, the full screen or a scrolling page, with a delay timer, repeat-last-area, magnifier loupe and pixel-precise selection.
- **Quick markup** right on the frozen screen, then copy, save, pin, OCR or record that area.
- **Annotate** with arrows (straight or curved), lines, shapes, pen with shape recognition, highlighter, text, numbered steps, blur, pixelate, redact, spotlight, magnifier and ruler; hand-drawn style, shadows and line styles; smart guides and an optional grid line shapes up with the centre and with each other.
- **Backdrops** with wallpapers, gradients, colors or your own pictures, padding, rounded corners, shadow and aspect ratios; combine several screenshots on one canvas.
- **Notify, don't interrupt**: captures go to the clipboard and a notification; click it to edit.
- **Live Text**: text in every screenshot is selectable and copyable; double-click a line to edit it.
- **Paste to edit**: the Home window shows an image you copied anywhere; click **Edit** or press Ctrl+V (⌘V) to open it in the editor.
- **Image viewer**: open several images (or a folder's worth) and flip through them with the arrow keys.
- **Text recognition (OCR)** for English, European languages, Chinese, Japanese and Korean (PaddleOCR PP-OCRv5); QR codes; automatic redaction of emails, phone and card numbers, IBANs, IP addresses and links.
- **Color tools**: picker with HEX/RGB/HSL/OKLCH, average and text color, WCAG and APCA contrast checker.
- **Background removal** (U²-Netp, BiRefNet-lite).
- **Pin** screenshots as floating always-on-top windows.
- **Record** the screen, a window or an area with microphone, system audio, webcam and mouse clicks (keyboard shortcuts on Linux). Pause, resume or delete recordings. With both audio sources enabled, the recording keeps a mix and a track for each source.
- **Edit video**: lossless trims, cuts, timed markups that snap to guides and a grid, zooms, speed sections, a styled cursor and a webcam bubble; offline captions in 25 European languages with step notes for the silent parts, SRT/VTT subtitles and YouTube chapters; free music you may use in monetized videos, with credits, ducking under speech and YouTube loudness; your narration in another voice with your own ElevenLabs API key (only the speech is uploaded, the original stays one switch away); export to MP4, WebM or GIF.
- **Modern formats**: open and save JPEG XL, HEIC/HEIF and AVIF next to PNG, JPEG and WebP; AVIF and HEIC screenshots are often 80–95% smaller than PNG.
- **Nearby sharing**: send to and receive from Android phones, Chromebooks and Windows PCs with Quick Share over your Wi-Fi (nearby phones are woken over Bluetooth on Linux); any phone, iPhone or Mac by QR code; AirDrop on macOS.
- **AI agents**: one click in Settings › AI Agents lets Claude Code, Claude Desktop, Codex, Gemini CLI, Grok CLI, Cursor, VS Code and more use Snaptern through its MCP server.
- **Projects** (`.snaptern`) keep every annotation editable.
- **In-app updates**: a daily check downloads the new version in the background and verifies it, then **Restart to Update** or **Install on Quit** (AppImage, tar.gz/zip folders, macOS app, Windows MSI; Flatpak and read-only installs get the download page). Never restarts on its own; can be turned off.
- Global shortcuts (Alt+Shift+4 area, +3 screen, +5 record), a menu-bar/tray icon and a command line (`snaptern area`, `snaptern record`).

## Screens

| | |
|---|---|
| ![Home with a copied image](docs/screenshots/home-clipboard.png) | ![Area selection](docs/screenshots/overlay-select.png) |
| ![Quick markup](docs/screenshots/overlay-markup.png) | ![Backdrop](docs/screenshots/editor-backdrop.png) |
| ![OCR](docs/screenshots/editor-ocr.png) | ![Color tools](docs/screenshots/editor-color.png) |
| ![Video editor](docs/screenshots/video.png) | ![Export](docs/screenshots/video-export.png) |
| ![Captions and step notes](docs/screenshots/video-captions.png) | ![Music and sound](docs/screenshots/video-audio.png) |
| ![Recording](docs/screenshots/recording-hud.png) | ![Settings](docs/screenshots/settings-general.png) |

Every screen is in [docs/screenshots](docs/screenshots).
They are generated headlessly with `snaptern --screenshots docs/screenshots`.

## Install

| Platform | Package |
|---|---|
| macOS 13+ (Apple silicon) | `.dmg` — on first launch allow Screen Recording in System Settings › Privacy & Security |
| Windows 10 22H2 / 11 (x64, ARM64) | `.msi` installer or portable `.zip` |
| Linux, glibc 2.35+ (x64, aarch64) | `.AppImage` or `.tar.gz` |

The packages are not notarized or code-signed with a paid certificate yet.
On macOS 13 and 14 right-click the app and choose **Open** the first time; on macOS 15 and later open it once, then click **Open Anyway** in System Settings › Privacy & Security.
On Windows choose **More info › Run anyway**.

## Automation and AI agents

Every package also contains `snaptern-cli` and `snaptern-mcp`.
The CLI runs captures, web page screenshots, annotations, backdrops, OCR, redaction, screen recordings and video edits from scripts (`snaptern-cli annotate shot.png --spec hero.json`).
The MCP server lets Claude Code, Codex, Cursor, VS Code and other agents make screenshots, marketing graphics, demo videos and tutorials with captions and music.
Set it up in one click in **Settings › AI Agents**, or with `snaptern mcp install`.
After one `snaptern grant`, agents screenshot and record named windows with click highlights without any dialog (`snaptern window --target 'window:"…"' --json`, `snaptern record start|stop`), behind a deny list, password blurring and an audit log.
See [docs/AUTOMATION.md](docs/AUTOMATION.md) for setup, the spec format and examples.

## Build from source

```bash
# Linux: install the dependencies listed in scripts/install-linux-deps.sh first
scripts/fetch-models.sh lite target/release/models     # optional: OCR and background-removal models
scripts/fetch-onnxruntime.sh "$(rustc -vV | sed -n 's/^host: //p')" target/release   # ONNX Runtime for the models
cargo run -p snaptern --release
```

The video editor downloads the speech model for captions when you first ask for it; `scripts/fetch-models.sh speech target/release/models` fetches it ahead of time.

FFmpeg must be on `PATH` (or next to the binary) for recording and video export.
See [AGENTS.md](AGENTS.md) for the architecture, crate boundaries, test commands and performance budgets.

| Crate | Purpose |
|---|---|
| `crates/core` | Document model, annotations, undo/redo, project files, settings, video model (captions, subtitles, music licences) |
| `crates/render` | CPU renderer for annotations, effects, text and backdrops |
| `crates/ml` | OCR, QR, sensitive-text detection, background removal, speech recognition for captions (ONNX Runtime) |
| `crates/media` | FFmpeg-based probing, trimming, markup burn-in, music mixing and loudness, subtitle tracks and export; AVIF, HEIC and JPEG XL codecs |
| `crates/capture` | Screenshots, window list, scrolling stitch, screen recording with webcam, cursor track and keystrokes |
| `crates/app` | Slint UI (Cupertino style), capture flows, hotkeys, tray |
| `crates/ui` | The Rust code generated from the Slint files in `crates/app/ui` |
| `crates/tools` | `snaptern-cli` and `snaptern-mcp` for scripts and AI agents |
| `crates/agents` | Registers `snaptern-mcp` in local AI agents' settings files |
| `crates/share` | Nearby sharing: Quick Share on the local network, QR code pages, AirDrop hand-off |
| `crates/voice` | A new voice for the narration with the user's ElevenLabs account; the API key in the system credential store |
| `crates/bench` | `snaptern-bench`: time and memory of the window-free hot paths, each in its own process |

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
Bundled third-party components (Inter font, Lucide icons, FFmpeg, ONNX Runtime, PaddleOCR and U²-Net models) keep their own licenses, listed in `THIRD_PARTY_LICENSES` inside each package.
Captions use NVIDIA's Parakeet TDT 0.6B v3 speech model (CC BY 4.0), downloaded on first use from Hugging Face (ONNX export by istupakov).
The free music search is made using Openverse, but not endorsed by it.
