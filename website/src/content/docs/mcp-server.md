---
title: MCP server for AI agents
sidebarLabel: MCP server
description: Connect Claude Code, Claude Desktop, Cursor and other MCP clients to snaptern-mcp to take screenshots, annotate images, run OCR and edit videos offline.
section: Automation and AI agents
order: 21
---

`snaptern-mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server over stdio.
Agents use it to make screenshots, marketing graphics and product videos on their own, fully offline.

## Claude Code

```bash
claude mcp add snaptern -- snaptern-mcp
# or with a full path and a fixed output folder:
claude mcp add snaptern -e SNAPTERN_OUTPUT_DIR="$HOME/Marketing/snaptern" -- /opt/snaptern/snaptern-mcp
```

## Claude Desktop

Add to `claude_desktop_config.json` (Settings › Developer › Edit Config):

```json
{
  "mcpServers": {
    "snaptern": {
      "command": "/Applications/Snaptern.app/Contents/MacOS/snaptern-mcp",
      "env": { "SNAPTERN_OUTPUT_DIR": "/Users/me/Pictures/Snaptern Agent" }
    }
  }
}
```

On Windows use `"command": "C:\\Program Files\\Snaptern\\snaptern-mcp.exe"`.

## Cursor and other clients

Cursor reads `.cursor/mcp.json` in a project (or `~/.cursor/mcp.json`); most clients use the same shape:

```json
{
  "mcpServers": {
    "snaptern": { "command": "snaptern-mcp", "args": [] }
  }
}
```

`snaptern-cli mcp` starts the same server, for clients where only one program can be configured.

## Permissions

Screen capture and recording need a graphical session.
On macOS the app that starts the server (Terminal, Claude, Cursor) needs **Screen Recording** permission in System Settings › Privacy & Security.
On Wayland, the desktop asks for confirmation through its screenshot portal and window lists are not available.
Everything else (web pages, annotation, OCR, video editing) works headless, also over SSH and in CI.

## Tools

| Tool | What it does |
|---|---|
| `list_displays`, `list_windows` | Displays and windows with ids and bounds |
| `take_screenshot` | Screen, all displays, a window or a region; optional spec applied |
| `capture_webpage` | URL in headless Chrome at a viewport and scale (default 2x); optional spec |
| `annotate_image` | Applies a [spec](../../docs/spec-format/): annotations, crop, backdrop, scale |
| `beautify_image` | Backdrop (gradient, wallpaper, mesh or picture), padding, corners, inset, shadow, border, aspect ratio |
| `list_backdrop_presets` | Preset names: `presets` (all), `gradients`, `wallpapers` |
| `compose_images` | Several images in a row, column or grid |
| `ocr_image` | Text with line boxes; `find` looks for one text |
| `redact_sensitive` | Hides emails, phone, card, IBAN numbers, IPs and given texts |
| `remove_background` | Transparent PNG of the main subject |
| `decode_qr` | QR code contents |
| `color_contrast` | WCAG ratio (AA/AAA) and APCA Lc of two colors |
| `convert_image` | PNG/JPG/WebP conversion, `.snaptern` projects |
| `record_screen` | MP4 of the screen, a window or a region for a fixed duration; `cursor: "editable"` saves a cursor track for styling |
| `video_info` | Duration, size, fps, codec, audio |
| `edit_video` | Trim, cut, timed overlays, resize, export MP4/WebM/GIF; [styling](../../docs/styled-video/): crop, backdrop, zooms, auto zoom, styled cursor, motion blur, speed |
| `extract_frame` | One frame as an image; `styled: true` returns the composed frame |

Every result is JSON (in `structuredContent` and as text).
Results that are images, and videos, also include a PNG preview of at most 1024 px so the agent can see what it made.
Failures come back as tool results with `isError: true` and a message that says what to change.
Each call runs in its own worker process, so a failing operation never takes the server down.
`snaptern-cli schema NAME` prints the input schema of any tool.
