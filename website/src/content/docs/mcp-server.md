---
title: MCP server for AI agents
sidebarLabel: MCP server
description: Set up snaptern-mcp in Claude Code, Codex, Cursor and other AI agents with one click, then take screenshots, annotate images, run OCR and edit videos offline.
section: Automation and AI agents
order: 21
---

`snaptern-mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server over stdio.
Agents use it to make screenshots, marketing graphics, product videos and tutorials on their own.
The work happens on your computer. Only `replace_voice` uploads anything: it sends the speech in a recording to ElevenLabs with your own API key.
Results, including preview images, go to the agent, which may send them to its AI provider.

## One click: Settings › AI Agents

Snaptern finds the AI agents installed on your computer and adds itself to their MCP settings with one click.
Open **Settings › AI Agents** and click **Set Up** next to an agent, or **Set Up All**.
The first-run welcome offers the same for the agents it finds, and Home suggests it once when you install a new agent.

Snaptern edits each agent's own settings file and keeps everything else in it: other servers, comments and layout.
Before it first changes a file it saves a copy next to it as `<file>.snaptern-backup`.
When you move Snaptern or replace its AppImage, the agents you set up from the app are pointed at the new location the next time Snaptern starts.
Restart an agent after setting it up.

The same works from a terminal:

```bash
snaptern-cli agents list                       # agent, id, installed, registered, command
snaptern-cli agents register --all             # every installed agent
snaptern-cli agents register claude-code codex # just these
snaptern-cli agents unregister cursor
```

| Agent | Id | Settings file |
|---|---|---|
| Claude Code | `claude-code` | `~/.claude.json` (`$CLAUDE_CONFIG_DIR/.claude.json`) |
| Claude Desktop | `claude-desktop` | `claude_desktop_config.json` in `~/Library/Application Support/Claude`, `%APPDATA%\Claude` or `~/.config/Claude` |
| Codex | `codex` | `~/.codex/config.toml` (`$CODEX_HOME`) |
| Gemini CLI | `gemini` | `~/.gemini/settings.json` (`$GEMINI_CLI_HOME/.gemini/settings.json`) |
| Cursor | `cursor` | `~/.cursor/mcp.json` |
| VS Code, VS Code Insiders | `vscode`, `vscode-insiders` | `Code/User/mcp.json` in the user settings folder |
| GitHub Copilot CLI | `copilot` | `~/.copilot/mcp-config.json` (`$COPILOT_HOME`) |
| Windsurf | `windsurf` | `~/.codeium/windsurf/mcp_config.json` |
| Zed | `zed` | `~/.config/zed/settings.json` (`%APPDATA%\Zed` on Windows) |
| opencode | `opencode` | `~/.config/opencode/opencode.json` |
| Grok CLI | `grok` | `~/.grok/user-settings.json` |
| Qwen Code | `qwen` | `~/.qwen/settings.json` (`$QWEN_HOME`) |
| Cline | `cline` | `~/.cline/data/settings/cline_mcp_settings.json` (`$CLINE_DIR`) |
| Kiro | `kiro` | `~/.kiro/settings/mcp.json` |
| LM Studio | `lmstudio` | `~/.lmstudio/mcp.json` |

The registered command is the `snaptern-mcp` next to the app (an absolute path), `Snaptern.AppImage mcp` for the AppImage, and `flatpak run --command=snaptern-mcp com.magusoft.snaptern` for the Flatpak.
The Flatpak sandbox can't change other apps' settings, so there the pane shows the snippet to add by hand.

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
| `redact_sensitive` | Hides emails, phone, card, IBAN numbers, IPs (URLs on request) and given texts |
| `remove_background` | Transparent PNG of the main subject |
| `decode_qr` | QR code contents |
| `color_contrast` | WCAG ratio (AA/AAA) and APCA Lc of two colors |
| `convert_image` | PNG/JPG/WebP/AVIF/HEIC/JPEG XL conversion (`format`, `quality`), `.snaptern` projects |
| `record_screen` | MP4 of the screen, a window or a region for a fixed duration, optionally with microphone and system audio; `cursor: "editable"` saves a cursor track for styling |
| `video_info` | Duration, size, fps, codec, audio |
| `edit_video` | Trim, cut, timed overlays, resize, export MP4/WebM/GIF; [styling](../../docs/styled-video/): crop, backdrop, zooms, auto zoom, zoom scope, styled cursor, motion blur, speed, webcam, keyboard shortcuts; [tutorials](../../docs/styled-video/#tutorial-videos-music-subtitles-and-sound): captions, step notes, music, voice level, denoise, loudness, subtitles |
| `extract_frame` | One frame as an image; `styled: true` returns the composed frame |

Every result is JSON (in `structuredContent` and as text).
Results that are images, and videos, also include a PNG preview of at most 1024 px so the agent can see what it made.
Failures, including unknown fields, come back as tool results with `isError: true` and a message that says what to change.
Each call runs in its own worker process, so a failing operation never takes the server down.
`snaptern-cli schema NAME` prints the input schema of any tool (by tool or command name) and of the spec types `spec`, `backdrop`, `annotation`, `overlays`, `notes` and `sound`.
