---
title: Automation with the CLI and MCP server
sidebarLabel: Overview
description: Snaptern ships snaptern-cli and snaptern-mcp for scripts and AI agents. Where to find them, how to install them and which variables they read.
section: Automation and AI agents
order: 20
---

Snaptern ships two extra programs next to the app for scripts and AI agents:

- **`snaptern-cli`** runs every operation from a shell: screenshots, web page captures, annotations, backdrops, OCR, redaction, video trims and exports.
- **`snaptern-mcp`** is a [Model Context Protocol](https://modelcontextprotocol.io) server over stdio.
  Claude Code, Claude Desktop, Cursor and other MCP clients can use it to make screenshots, marketing graphics and product videos on their own.

Both run fully offline and never open a window.
They read and write files; when no output path is given, results go to the Snaptern output folder: `$SNAPTERN_OUTPUT_DIR`, else `<Pictures>/Snaptern Agent`.

## Where to find them

The release packages contain both programs:

| Package | Where they are |
|---|---|
| macOS `.dmg` / `.zip` | `/Applications/Snaptern.app/Contents/MacOS/snaptern-cli` and `…/snaptern-mcp` |
| Windows `.msi` | `C:\Program Files\Snaptern\snaptern-cli.exe` and `snaptern-mcp.exe` |
| Windows portable `.zip` | next to `snaptern.exe` |
| Linux `.tar.gz` | next to `snaptern` in the extracted folder (recommended for automation) |
| Linux `.AppImage` | inside the image under `usr/bin`; see below |
| Flatpak | `flatpak run --command=snaptern-mcp com.magusoft.snaptern` |

An AppImage starts only its main program, so `Snaptern.AppImage snaptern-mcp` does not work.
Use the `.tar.gz` for automation, or extract the AppImage once:

```bash
./Snaptern-*.AppImage --appimage-extract      # creates squashfs-root/
squashfs-root/usr/bin/snaptern-mcp --version
```

Keep the programs in the folder they came in: they find FFmpeg, ONNX Runtime and the OCR models next to themselves.
Put that folder on `PATH`, or use the full path in the MCP configuration.

## Build from source

```bash
cargo build --release -p snaptern-tools       # target/release/snaptern-cli, snaptern-mcp
scripts/fetch-models.sh lite                  # OCR and background-removal models
```

FFmpeg must be on `PATH` (or set `SNAPTERN_FFMPEG`) for recording and video.
OCR needs ONNX Runtime (`scripts/fetch-onnxruntime.sh`, or `ORT_DYLIB_PATH`).
Web page capture needs a local Chrome, Chromium or Edge.

## Environment variables

| Variable | Effect |
|---|---|
| `SNAPTERN_OUTPUT_DIR` | Default folder for outputs |
| `SNAPTERN_FFMPEG` | FFmpeg binary to use when none is next to the program |
| `SNAPTERN_MODELS` | Extra folder with OCR and background-removal models |
| `ORT_DYLIB_PATH` | ONNX Runtime library (file or folder) |

The MCP server writes only protocol messages to stdout; logs go to stderr.

## Next steps

- [Set up the MCP server](../../docs/mcp-server/) for Claude Code, Claude Desktop, Cursor and other agents.
- [CLI reference](../../docs/cli/) for scripts.
- [The spec format](../../docs/spec-format/) for annotations and backdrops.
- [Styled video](../../docs/styled-video/) for backdrops, zooms and a smooth cursor.
- [Examples](../../docs/automation-examples/) for marketing graphics and demo clips.
