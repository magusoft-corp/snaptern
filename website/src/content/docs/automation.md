---
title: Automation with the CLI and MCP server
sidebarLabel: Overview
description: Snaptern ships snaptern-cli and snaptern-mcp for scripts and AI agents. Where to find them, how to install them and which variables they read.
section: Automation and AI agents
order: 20
---

Snaptern ships two extra programs next to the app for scripts and AI agents:

- **`snaptern-cli`** runs every operation from a shell: screenshots, web page captures, annotations, backdrops, OCR, redaction, screen recording, and video trims, captions, music and exports.
- **`snaptern-mcp`** is a [Model Context Protocol](https://modelcontextprotocol.io) server over stdio.
  Claude Code, Claude Desktop, Cursor and other MCP clients can use it to make screenshots, marketing graphics, product videos and tutorials on their own.

Neither opens a window, and both work offline apart from two things you ask for: loading a web page, and replacing a voice, which uploads the speech to ElevenLabs with your own API key.
They read and write files; when no output path is given, results go to the Snaptern output folder: `$SNAPTERN_OUTPUT_DIR`, else `<Pictures>/Snaptern Agent`.

## Where to find them

The release packages contain both programs:

| Package | Where they are |
|---|---|
| macOS `.dmg` / `.zip` | `/Applications/Snaptern.app/Contents/MacOS/snaptern-cli` and `…/snaptern-mcp` |
| Windows `.msi` | `C:\Program Files\Snaptern\snaptern-cli.exe` and `snaptern-mcp.exe` |
| Windows portable `.zip` | next to `snaptern.exe` |
| Linux `.tar.gz` | next to `snaptern` in the extracted folder (recommended for automation) |
| Linux `.AppImage` | `Snaptern.AppImage mcp` and `Snaptern.AppImage cli …`; see below |
| Flatpak | `flatpak run --command=snaptern-mcp com.magusoft.snaptern` |

Programs inside an AppImage exist only while it runs, so agents start the image itself: `Snaptern.AppImage mcp` runs the MCP server and `Snaptern.AppImage cli displays` runs `snaptern-cli displays`.
To use the programs directly, extract the image once:

```bash
./Snaptern-*.AppImage --appimage-extract      # creates squashfs-root/
squashfs-root/usr/bin/snaptern-mcp --version
```

Keep the programs in the folder they came in: they find FFmpeg, ONNX Runtime and the OCR models next to themselves.
Put that folder on `PATH`, or use the full path in the MCP configuration.

## Build from source

```bash
cargo build --release -p snaptern-tools                # target/release/snaptern-cli, snaptern-mcp
scripts/fetch-models.sh lite target/release/models     # OCR and background-removal models
scripts/fetch-models.sh speech target/release/models   # optional: speech model for captions (670 MB)
```

FFmpeg must be on `PATH` (or set `SNAPTERN_FFMPEG`) for recording and video.
OCR needs ONNX Runtime (`scripts/fetch-onnxruntime.sh <target-triple> target/release`, or `ORT_DYLIB_PATH`).
Web page capture needs a local Chrome, Chromium, Edge or Brave (or `SNAPTERN_BROWSER`).

## Environment variables

| Variable | Effect |
|---|---|
| `SNAPTERN_OUTPUT_DIR` | Default folder for outputs |
| `SNAPTERN_FFMPEG` | FFmpeg binary to use when none is next to the program |
| `SNAPTERN_MODELS` | Extra folder with OCR, background-removal and speech models |
| `ORT_DYLIB_PATH` | ONNX Runtime library (file or folder) |
| `SNAPTERN_BROWSER` | Chrome, Chromium, Edge or Brave executable for web page capture |

The MCP server writes only protocol messages to stdout; logs go to stderr.

## Next steps

- [Set up the MCP server](../../docs/mcp-server/) in one click for Claude Code, Codex, Cursor and other agents.
- [CLI reference](../../docs/cli/) for scripts.
- [The spec format](../../docs/spec-format/) for annotations and backdrops.
- [Styled video](../../docs/styled-video/) for backdrops, zooms, a smooth cursor, captions, step notes and music.
- [Examples](../../docs/automation-examples/) for marketing graphics and demo clips.
