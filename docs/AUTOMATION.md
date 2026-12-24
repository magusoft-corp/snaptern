# Snaptern automation: CLI and MCP server

Snaptern ships two extra programs next to the app for scripts and AI agents:

- **`snaptern-cli`** runs every operation from a shell: screenshots, web page captures, annotations, backdrops, OCR, redaction, screen recording, and video trims, captions, music and exports.
- **`snaptern-mcp`** is a [Model Context Protocol](https://modelcontextprotocol.io) server over stdio.
  Claude Code, Claude Desktop, Cursor and other MCP clients can use it to make screenshots, marketing graphics, product videos and tutorials on their own.

Neither opens a window, and both work offline apart from two things you ask for: loading a web page, and replacing a voice, which uploads the speech to ElevenLabs with your own API key.
They read and write files; when no output path is given, results go to the Snaptern output folder: `$SNAPTERN_OUTPUT_DIR`, else `<Pictures>/Snaptern Agent`.

## Install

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

### Build from source

```bash
cargo build --release -p snaptern-tools                # target/release/snaptern-cli, snaptern-mcp
scripts/fetch-models.sh lite target/release/models     # OCR and background-removal models
scripts/fetch-models.sh speech target/release/models   # optional: speech model for captions (670 MB)
```

FFmpeg must be on `PATH` (or set `SNAPTERN_FFMPEG`) for recording and video.
OCR needs ONNX Runtime (`scripts/fetch-onnxruntime.sh <target-triple> target/release`, or `ORT_DYLIB_PATH`).
Web page capture needs a local Chrome, Chromium, Edge or Brave (or `SNAPTERN_BROWSER`).

## MCP setup

### One click: Settings › AI Agents

Snaptern finds the AI agents installed on your computer and adds itself to their MCP settings with one click.
Open **Settings › AI Agents** and click **Set Up** next to an agent, or **Set Up All**.
The first-run welcome offers the same for the agents it finds, and Home suggests it once when you install a new agent.
Nothing is changed until you click.

Snaptern edits each agent's own settings file and keeps everything else in it: other servers, comments and layout.
Before it first changes a file it saves a copy next to it as `<file>.snaptern-backup`.
A file it can't read is left alone and the pane says which one.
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

### Claude Code

```bash
claude mcp add snaptern -- snaptern-mcp
# or with a full path and a fixed output folder:
claude mcp add snaptern -e SNAPTERN_OUTPUT_DIR="$HOME/Marketing/snaptern" -- /opt/snaptern/snaptern-mcp
```

### Claude Desktop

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

### Cursor and other clients

Cursor reads `.cursor/mcp.json` in a project (or `~/.cursor/mcp.json`); most clients use the same shape:

```json
{
  "mcpServers": {
    "snaptern": { "command": "snaptern-mcp", "args": [] }
  }
}
```

`snaptern-cli mcp` starts the same server, for clients where only one program can be configured.

### Permissions

Screen capture and recording need a graphical session.
On macOS the app that starts the server (Terminal, Claude, Cursor) needs **Screen Recording** permission in System Settings › Privacy & Security.
On Wayland, `take_screenshot` and `record_screen` go through the desktop's portal, which may ask for confirmation; agents that must never wait for a person use the commands below.
Everything else (web pages, annotation, OCR, video editing) works headless, also over SSH and in CI.

## Capture without anyone at the keyboard

An agent can screenshot and record named windows with no dialog and no click, after one grant by the user.
These commands go to the running Snaptern (started in the tray when needed) over a local socket, so no second window opens, and they answer with one JSON object.

```bash
snaptern grant                                    # once, by you (GNOME: log out and back in once)
snaptern targets --json                           # screens and windows, each with a ready `target`
snaptern window --target 'window:"Pull request"' --out /tmp/pr.png --no-editor --json
snaptern record start --target app:chrome --out /tmp/demo.mp4 --fps 30 --show-clicks --max 120s --json
snaptern record status --json
snaptern record stop --id rec-1 --json           # → {"path", "duration", "size", …}
snaptern evidence --steps steps.json --out ./evidence --json
snaptern export /tmp/demo.mp4 --format gif --start 2 --end 9 --speed 1.5 --width 720 --json
```

Targets: `screen` or `screen:N`, `window:"<title regex>"` (case-insensitive), `window-id:N`, `app:<name>` and `rect:x,y,w,h` (desktop pixels).
`screen`, `window` and `area` with `--target` (or `--json`, `--out`, `--no-editor`) never open the editor.

Errors are JSON too, `{"error": {"code", "message", "hint"}}`, with a matching exit code:

| Code | Exit | Meaning |
|---|---|---|
| `invalid_argument` | 2 | A target, path or option is wrong |
| `permission_required` | 3 | The user must act first; `hint` is one line to show them (usually `snaptern grant`) |
| `target_not_found` | 4 | No such screen or window; the message lists the open windows |
| `busy` | 5 | An agent recording is already running |
| `denied` | 6 | The user's policy forbids this window or app |
| `not_running` | 7 | Snaptern could not be started |
| `version_mismatch` | 8 | The running Snaptern is older than the command |
| `failed` | 1 | Anything else |

**Wayland.**
On GNOME, `snaptern grant` installs a small GNOME Shell extension (Snaptern Capture Helper) that only Snaptern may call.
It lists windows and takes window and screen pictures without the portal, and Mutter records windows without a dialog; GNOME loads a new extension at the next login.
On other Wayland desktops `grant` asks the screen-sharing portal once and keeps its answer (restore token, persist mode 2).
While an agent records, a red indicator with a **Stop** button shows who records what.
**Settings › AI Agents › Revoke Access** (or `snaptern revoke`) takes the grant back.

**Safety.**
Agents never capture the apps and windows in the deny list (password managers and online banking by default); an allow list, when set, limits them further.
Both live in the settings file under `agents.deny` and `agents.allow` as `app:<name>`, `window:<title regex>` or plain text; **Settings › AI Agents › Never capture › Edit…** opens it.
Password fields are blurred in agents' screenshots and recordings (found by OCR; a recording is checked every 1.5 s and each field is blurred for as long as it was seen).
Every agent capture is logged with client, time, target and path in `agent-audit.jsonl` in Snaptern's data folder (**Show Log**).
Snaptern uploads no screenshots or videos for agents: they write local files and people decide what to post.
Only `replace_voice` uploads anything: with `confirm_upload: true` it sends the speech in a recording to ElevenLabs.
Results, including preview images, go to the agent, which may send them to its AI provider.

**Setup and health.**
`snaptern mcp install` registers the MCP server in every Claude Code profile (also `CLAUDE_CONFIG_DIR` profiles such as `~/.claude-config/orgs/*/claude`), Codex home and other agent it finds, and prints each file it wrote.
The registration names the version it was written for (`snaptern mcp --expect 0.15.0`); `snaptern doctor` says when an agent would start an older Snaptern and offers `snaptern update`.
The AppImage installs `~/.local/bin/snaptern`, which runs it without FUSE (extract-and-run) where FUSE is missing, for example in sandboxes.
Claude Code starts MCP servers outside its sandbox, so the MCP tools need nothing more.
Its Bash sandbox on Linux blocks unix sockets, so `snaptern …` commands from a sandboxed shell fail at once with `permission_required` (never by starting a second Snaptern); to use them there, set `"sandbox": {"network": {"allowAllUnixSockets": true}}` or add `"snaptern *"` to `sandbox.excludedCommands`.

**Evidence for a ticket.**
`evidence` (CLI and MCP) takes `{"title": "…", "steps": [{"title", "screenshot" | "recording", "note"}]}` and writes `01-….png`, `02-….mp4`, `clip.mp4` (every step in one video) and `summary.md`, Markdown to paste under a Jira or GitHub issue.

## MCP tools

| Tool | What it does |
|---|---|
| `list_targets` | Screens and windows agents may capture, each with a `target` string |
| `screenshot` | A screen, window (title regex, app, id) or rectangle, no dialog; password fields blurred |
| `record_start`, `record_stop`, `record_status` | Recording that returns at once with `{id, path}`; `show_clicks` rings every click; stop returns `{path, duration, size}` |
| `annotate`, `redact` | Short names of `annotate_image` and `redact_sensitive`; `redact` also takes `rects`, regex `patterns`, `passwords` and `only_listed` |
| `export` | MP4, WebM, GIF or animated WebP with trim, speed, width and fps |
| `evidence` | Numbered screenshots and recordings, `clip.mp4` and `summary.md` for a ticket |
| `list_displays`, `list_windows` | Displays and windows with ids and bounds |
| `take_screenshot` | Screen, all displays, a window or a region; optional spec applied |
| `capture_webpage` | URL in headless Chrome at a viewport and scale (default 2x); optional spec |
| `annotate_image` | Applies a [spec](#the-spec-format): annotations, crop, backdrop, scale |
| `beautify_image` | Backdrop (gradient, wallpaper, mesh or picture), padding, corners, inset, shadow, border, aspect ratio |
| `list_backdrop_presets` | Preset names: `presets` (all), `gradients`, `wallpapers` |
| `compose_images` | Several images in a row, column or grid |
| `ocr_image` | Text with line boxes; `find` looks for one text |
| `redact_sensitive` | Hides emails, phone, card, IBAN numbers, IPs (URLs on request) and given texts |
| `remove_background` | Transparent PNG of the main subject, or its background blurred or replaced (`behind`: `blur`, `sunset`, `ocean`, `mint`, `graphite`, `white`, `backdrop`) |
| `decode_qr` | QR code contents |
| `color_contrast` | WCAG ratio (AA/AAA) and APCA Lc of two colors |
| `convert_image` | PNG/JPG/WebP/AVIF/HEIC/JPEG XL conversion (`format`, `quality`), `.snaptern` projects |
| `record_screen` | MP4 of the screen, a window or a region for a fixed duration, optionally with microphone and system audio; `cursor: "editable"` saves a cursor track for styling |
| `video_info` | Duration, size, fps, codec, audio |
| `edit_video` | Trim, cut, timed overlays, resize, export MP4/WebM/GIF; [styling](#styled-video-backdrop-zoom-cursor): crop, backdrop, zooms, auto zoom, zoom scope, styled cursor, motion blur, speed, webcam, keyboard shortcuts; [tutorials](#tutorial-videos-music-subtitles-and-sound): captions, step notes, music, voice level, denoise, loudness, subtitles |
| `extract_frame` | One frame as an image; `styled: true` returns the composed frame |
| `list_voices` | The voices on the user's ElevenLabs account, with the plan and credits left |
| `replace_voice` | The narration in another voice ([details](#a-new-voice-elevenlabs)); without `confirm_upload: true` it only says what would be uploaded and cost |

Every result is JSON (in `structuredContent` and as text).
Results that are images, and videos, also include a PNG preview of at most 1024 px so the agent can see what it made.
Failures, including unknown fields, come back as tool results with `isError: true` and a message that says what to change.
Each call runs in its own worker process, so a failing operation never takes the server down.
`snaptern-cli schema NAME` prints the input schema of any tool (by tool or command name) and of the spec types `spec`, `backdrop`, `annotation`, `overlays`, `notes` and `sound`.

## CLI reference

```text
snaptern-cli [--json] <COMMAND>
```

By default the CLI prints short human-readable lines (output path and size); `--json` prints the result as JSON.
Exit codes: `0` success, `1` error (message on stderr), `2` invalid usage.
`SPEC`, `OVERLAYS`, `NOTES` and `SOUND` arguments accept a file path, inline JSON, or `-` to read stdin.
Times accept seconds (`12.5`) or `[HH:]MM:SS` (`1:05.5`).

| Command | Example |
|---|---|
| `displays`, `windows` | `snaptern-cli --json displays` |
| `screenshot [screen\|all\|window\|region]` | `snaptern-cli screenshot --region 0,0,1440,900 --delay 2 -o shot.png` |
| `webpage URL` | `snaptern-cli webpage https://example.com --width 1440 --height 900 --scale 2 -o page.png` |
| `annotate IN --spec SPEC` | `snaptern-cli annotate page.png --spec hero.json -o hero.png` |
| `beautify IN` | `snaptern-cli beautify shot.png --preset sunset --padding 80 --radius 14 --aspect 16:9` |
| `beautify IN` (picture) | `snaptern-cli beautify shot.png --backdrop-image photo.jpg --backdrop-blur 24 --inset 8` |
| `presets` | `snaptern-cli presets` |
| `compose IN…` | `snaptern-cli compose before.png after.png --layout row --gap 48 --colors '#0F172A,#334155'` |
| `ocr IN` | `snaptern-cli ocr page.png --find "Start free trial"` |
| `redact IN` | `snaptern-cli redact shot.png --kinds email,phone --text "Example Corp" --style blur` |
| `remove-bg IN` | `snaptern-cli remove-bg product.jpg -o product.png`, `snaptern-cli remove-bg portrait.jpg --behind blur` |
| `qr IN` | `snaptern-cli qr poster.png` |
| `contrast FG BG` | `snaptern-cli contrast '#FFFFFF' '#7C3AED'` |
| `convert IN OUT` | `snaptern-cli convert hero.png hero.avif --quality 60 --max-size 1600` |
| `record` | `snaptern-cli record --duration 20 --fps 30 --cursor editable -o demo-raw.mp4` |
| `video-info IN` | `snaptern-cli video-info demo-raw.mp4` |
| `video-edit IN` | `snaptern-cli video-edit demo-raw.mp4 --start 2 --end 17 --cut 6-8 --overlays callouts.json -o demo.mp4` |
| `video-edit IN` (styled) | `snaptern-cli video-edit demo-raw.mp4 --preset sunset --padding 80 --auto-zoom --cursor-size 1.4 -o demo.mp4` |
| `video-edit IN` (tutorial) | `snaptern-cli video-edit demo-raw.mp4 --captions --notes notes.json --music bed.mp3 --loudness --subtitles -o tutorial.mp4` |
| `frame IN --time T` | `snaptern-cli frame demo.mp4 --time 3.2 -o poster.png` (`--styled` for the composed frame) |
| `voices` | `snaptern-cli voices` |
| `replace-voice IN --voice NAME` | `snaptern-cli replace-voice demo.mp4 --voice Roger` (estimate), add `--yes` to upload and convert |
| `schema [NAME]` | `snaptern-cli schema spec` |
| `mcp` | `snaptern-cli mcp` (same as `snaptern-mcp`) |
| `agents list\|register\|unregister` | `snaptern-cli agents register --all` ([one-click setup](#one-click-settings--ai-agents)) |

Backdrop options for `beautify`, `compose`, `video-edit` and `frame`: `--preset`, `--colors c1,c2` (add `--mesh` and `--seed N` for a mesh), `--backdrop-image FILE`, `--backdrop-blur`, `--angle`, `--padding`, `--radius`, `--corners round|continuous`, `--inset`, `--inset-color`, `--border WIDTH[,#COLOR]`, `--aspect`, `--no-shadow`, `--shadow-opacity`, `--shadow-blur`, `--shadow-distance`.
`video-edit` also takes `--format mp4|webm|gif`, `--size source|2160|1080|720|480` (output height), `--fps` and `--mute`.
Styling options for `video-edit` and `frame`: `--crop X,Y,W,H`, `--backdrop` (default look), `--zoom A-B[@X,Y][xSCALE]` (repeatable, e.g. `--zoom 3.2-6@0.4,0.3x2.5`; without `@X,Y` the zoom follows the cursor), `--auto-zoom`, `--cursor styled|recorded|hidden`, `--cursor-size`, `--cursor-smoothing off|rapid|medium|smooth`, `--click-effect none|ring|ripple`, `--motion-blur 0-1`, `--zoom-scope video|frame`, `--speed A-BxRATE`.
Overlay options for `video-edit`: `--no-camera`, `--camera-shape circle|squircle|rounded|square`, `--camera-aspect 16:9` (width over height, 0.5-2), `--camera-size 0.1-0.5`, `--camera-corner top-left|top-right|bottom-left|bottom-right`, `--camera-position X,Y` (centre as fractions of the video, in place of a corner), `--no-keystrokes`, `--captions`, `--caption-rules standard|bbc|short`, `--notes NOTES`, `--notes-position top|bottom`, `--subtitles`.
Audio options for `video-edit`: `--music FILE` (with `--music-volume`, `--music-licence`, `--music-title`, `--music-artist`), `--no-ducking`, `--ducking-db` (default 14), `--voice-gain` (−12 to 12 dB), `--denoise`, `--loudness [LUFS]` (−14 without a value), `--music-captions` and `--sound SOUND`.
`record` takes `--cursor editable|baked|hidden`, `--mic` and `--system-audio`.
Run `snaptern-cli help <command>` for every option.

## The spec format

A spec describes everything applied to one image, in this order: annotations, crop, backdrop, scale.
`snaptern-cli schema spec` prints its full JSON Schema.

```json
{
  "annotations": [ { "type": "arrow", "from": [1200, 200], "to": { "text": "Pricing" } } ],
  "crop": [0, 0, 1440, 900],
  "backdrop": { "preset": "sunset", "padding": 64, "radius": 14, "shadow": true, "aspect": "16:9" },
  "scale": 1.0
}
```

**Coordinates** are pixels of the input image, origin top-left.
A point is `[x, y]`; a rectangle is `[x, y, width, height]`.

**Text targets** replace coordinates: `{ "text": "Start free trial" }` finds that text with OCR (case-insensitive, also inside a longer line) and uses its box, or its center for points.
Add `"index": 1` for the second match in reading order.
Rectangles around text targets accept `"padding"`.
A target that is not found is skipped and reported in the result's `warnings`.

**Colors** are `#RRGGBB` or `#RRGGBBAA`.
Style fields shared by the drawing annotations, all optional: `color`, `width` (stroke px), `fill`, `opacity` (0–1), `line` (`solid`, `dashed`, `dotted`), `sketch` (hand-drawn look), `shadow`.

| `type` | Fields |
|---|---|
| `arrow` | `from`, `to` (points), `curve` (0 straight, ±0.1–0.5 curved), `double_headed` |
| `line` | `from`, `to` |
| `rect` | `rect`, `radius`, `padding` |
| `ellipse` | `rect`, `padding` |
| `highlight` | `rect` (semi-transparent marker) |
| `freehand` | `points` (list of `[x, y]`) |
| `text` | `at`, `text`, `size`, `bold`, `background` (pill color) |
| `step` | `at`, `number` (counts up when omitted), `radius` |
| `blur` | `rect`, `radius`, `padding` |
| `pixelate` | `rect`, `block`, `padding` |
| `redact` | `rect`, `padding` (solid box) |
| `spotlight` | `rect`, `dim` (0–1, default 0.55), `padding` |
| `magnify` | `source` (point to enlarge), `at` (where the loupe goes), `radius`, `zoom` |
| `image` | `path`, `rect` (logo or second screenshot) |

**Backdrop**: the background is one of `preset` (a gradient or a procedural wallpaper, see `presets`), `colors` (one for a solid color, two or more for a gradient; with `"style": "mesh"` 2–6 colors blend into a smooth mesh placed by `seed`) or `image` (a picture file, scaled to cover; `blur` softens it).
The frame: `padding`, `radius` (image corners), `corners` (`"round"` or `"continuous"`), `inset` (px between the image and its frame) with `inset_color` (default: the image edge color), `border` (`{"width": 2, "color": "#FFFFFF66"}`), `aspect` (`"16:9"`, `"1:1"`, `"4:5"`…; padding grows to fit).
Shadow: `shadow: false` turns it off; `shadow_opacity`, `shadow_blur` and `shadow_distance` set it explicitly.
`angle` (default 135) applies to gradients.

```json
{ "annotations": [],
  "backdrop": { "colors": ["#0F172A", "#7C3AED", "#DB2777"], "style": "mesh", "seed": 4,
                "padding": 96, "radius": 18, "inset": 10, "inset_color": "#FFFFFF",
                "shadow_opacity": 0.45, "shadow_blur": 40, "shadow_distance": 24 } }
```

**Video overlays** are annotations with a time range in seconds of the source video:

```json
[
  { "start": 1.0, "end": 4.0, "type": "text", "at": [80, 60], "text": "Connect your repo", "size": 44, "bold": true, "color": "#FFFFFF", "background": "#111827" },
  { "start": 2.0, "end": 4.0, "type": "arrow", "from": [900, 520], "to": [640, 360] }
]
```

The CLI's `--overlays` also accepts the list wrapped as `{"overlays": [...]}`, and `--notes` accepts `{"notes": [...]}`.
Points and rectangles are pixels of the video, or text targets found by OCR in the frame at the overlay's `start`; check them with `extract_frame` and `ocr_image`.

## Styled video: backdrop, zoom, cursor

`edit_video` (and `video-edit`) can turn a raw screen recording into a polished demo in the style of Screen Studio.
All styling fields are optional; any of them makes the export compose every frame (no stream copy).

| Field | Meaning |
|---|---|
| `crop` | `[x, y, width, height]` of the recording to keep |
| `backdrop` | The same object as for images; lengths in video pixels |
| `zooms` | `[{ "start": 3.2, "end": 6, "scale": 2.5, "x": 0.4, "y": 0.3 }]`; omit `x`/`y` to follow the cursor, `"instant": true` to jump |
| `auto_zoom` | Zooms around clicks, or where the cursor rests when there are no clicks |
| `cursor` | `{ "mode": "styled", "size": 1.4, "smoothing": "smooth", "click": "ripple", "hide_when_idle": true }` |
| `motion_blur` | 0–1 (default 0.5) for zooms, pans and the cursor |
| `zoom_scope` | `video` (default: only the video inside the backdrop zooms) or `frame` (the whole card zooms over the background) |
| `speed` | `[[10, 14, 2.0]]`: play 10–14 s at double speed |
| `camera` | Webcam bubble from `raw.camera.mp4` (shown by default when it exists): `{ "enabled": false }`, `"shape": "circle"` (also `squircle`, `rounded`, `square`), `"aspect": 1.78` (width over height, 0.5-2), `"size": 0.24`, `"corner": "bottom-right"` or `"position": [0.3, 0.25]` (centre as fractions of the video), `"background": "blur"`, `"remove"` (cut the person out of the room) or `"replace"` with `"scene": "sunset"` (also `backdrop`, `ocean`, `mint`, `graphite`, `white`), `"auto_center": true` (keep the person centred); background and auto-centre need `rvm.onnx` in the models folder |
| `keystrokes` | Keyboard shortcuts from `raw.keys.json` (shown by default when it exists); `false` hides them |
| `captions` | `true` transcribes the speech on this computer and burns in captions laid out by subtitle rules |
| `caption_rules` | `standard` (default: up to two lines of 42 characters at a comfortable reading speed), `bbc` (two lines of 37) or `short` (one line, for vertical videos) |
| `notes` | Step notes for the parts nobody narrates: `[{ "start": 6, "end": 9, "text": "Click Export" }]` |
| `notes_position` | `top` (default: a blue banner) or `bottom` (stacked above the captions) |

Zooms that follow the cursor, `auto_zoom` and the styled cursor read the cursor track that Snaptern saves next to a recording (`raw.cursor.json` for `raw.mp4`).
Record with `cursor: "editable"` so the frames have no system cursor and the styled one is drawn smoothly instead; recordings with the cursor baked in keep it, and the result says so in `warnings`.
Without a track, cursor zooms aim at the center and `auto_zoom` is skipped with a warning.

```bash
snaptern-cli record --region 0,0,1440,900 --duration 25 --cursor editable -o raw.mp4
snaptern-cli frame raw.mp4 --time 6 --styled --preset sunset --padding 80 -o look.png
snaptern-cli video-edit raw.mp4 --start 2 --end 22 --preset sunset --padding 80 --radius 14 \
    --auto-zoom --cursor-size 1.4 --click-effect ripple --size 1080 -o demo.mp4
```

Captions run fully offline with a speech model that Snaptern downloads once, when you click **Download Model** in the video editor (Overlays › Captions): NVIDIA's Parakeet TDT 0.6B v3 (CC BY 4.0, about 670 MB), which understands 25 European languages.
Without the app, put the files of `istupakov/parakeet-tdt-0.6b-v3-onnx` on Hugging Face in a `parakeet-tdt-0.6b-v3` folder of the models directory (`~/.local/share/snaptern/models/` on Linux, or `SNAPTERN_MODELS`).
An English Whisper export (`encoder_model.onnx`, `decoder_model.onnx` and `vocab.json` in a `whisper` folder) still works as a fallback.
Voice detection finds the speech first, so silence is never transcribed and the parts nobody narrates are known: that is where step notes go.

The output size is the cropped video plus its backdrop, scaled to `size`.
`extract_frame` with `styled: true` shows one composed frame, using the styling the video editor saved next to the video (`raw.snaptern-video.json`) plus any styling fields in the call.

## Tutorial videos: music, subtitles and sound

`edit_video` (and `video-edit`) can also finish a tutorial for YouTube in the same pass.

| Field | Meaning |
|---|---|
| `music` | `[{ "path": "bed.mp3", "start": 0, "volume_db": -10, "licence": "by", "title": "…", "artist": "…" }]`; a track loops to the end unless it has a `length` or `"loop": false` |
| `ducking` | Lower the music while someone speaks (default `true`); `ducking_db` sets by how much (default 14) |
| `voice_gain_db` | Raise or lower the voice, −12 to 12 dB |
| `denoise` | Reduce steady background noise in the voice |
| `loudness` | Normalise to this many LUFS; YouTube plays at −14 |
| `music_captions` | Caption the music where nobody speaks (“♪ Music ♪”) |
| `subtitles` | Also write `.srt` and `.vtt` next to the output and add a subtitle track viewers can turn on (MP4, WebM) |

A track's licence comes from `licence` (`cc0`, `pdm`, `by`, `by-sa`, `by-nc`, `by-nd`, `by-nc-sa`, `by-nc-nd`, `library`, `youtube`, `own`) or from the `<track>.licence.json` that the video editor saves for music found with **Free Music**.
The result lists the `credits` that the licences ask for and YouTube `chapters` made from the step notes, both ready for the video description, and `warnings` when a licence doesn't allow monetized videos or a credit names no artist.

```bash
snaptern-cli video-edit raw.mp4 --preset sunset --padding 80 --auto-zoom \
    --captions --caption-rules standard --notes notes.json \
    --music bed.mp3 --music-licence by --music-artist "Ann Example" --loudness --subtitles \
    -o tutorial.mp4
```

`--music-title` and `--music-artist` fill in the credit.
`--sound` takes the whole sound object (file, inline JSON or `-`; see `snaptern-cli schema sound`) for several tracks or per-track fades.

## A new voice (ElevenLabs)

`replace_voice` (and `replace-voice`) speaks the narration of a recording in a voice from the user's own ElevenLabs account and writes the video with it (`<name>-voice.mp4`).
Only the speech is uploaded, piece by piece; the computer's sound, clicks and pauses keep their recorded sound.
If a recording has one mixed sound track, computer sound that plays during speech is uploaded with it.
Without `confirm_upload: true` (`--yes`) no speech is sent: the result says how many seconds of speech would be uploaded and about how many credits that costs, so an agent can ask the user first.
That estimate and `list_voices` contact ElevenLabs with the key, but send no audio.
Converted pieces are kept in `<name>.voice/` next to the recording, so running it again only converts what is new.
The API key is never a parameter: it comes from `SNAPTERN_ELEVENLABS_API_KEY` (or `ELEVENLABS_API_KEY`), else from the key saved in Snaptern's **Settings › Voice**.
The result's `warning` says when the account is on the free plan, which doesn't allow commercial use.

```bash
snaptern-cli voices
snaptern-cli replace-voice demo.mp4 --voice Roger            # estimate only
snaptern-cli replace-voice demo.mp4 --voice Roger --yes -o demo-roger.mp4
```

## Marketing example: a hero image

Goal: a 16:9 launch graphic of the sign-up page with the call to action spotlighted, an arrow pointing at it, a headline and a gradient background.

1. Capture a crisp source without desktop clutter:

   ```bash
   snaptern-cli webpage https://example.com/signup --width 1440 --height 900 --scale 2 -o signup.png
   ```

2. Check that the text you want to point at is visible:

   ```bash
   snaptern-cli ocr signup.png --find "Start free trial"
   ```

3. Apply the spec ([examples/agents/hero-screenshot.json](../examples/agents/hero-screenshot.json)):

   ```json
   {
     "annotations": [
       { "type": "spotlight", "rect": { "text": "Start free trial" }, "padding": 18, "dim": 0.5 },
       { "type": "arrow", "from": [2300, 360], "to": { "text": "Start free trial" },
         "curve": 0.25, "color": "#FF3B30", "width": 10, "shadow": true },
       { "type": "text", "at": [120, 110], "text": "Ship your first deploy in 2 minutes",
         "size": 84, "bold": true, "color": "#FFFFFF", "background": "#111827E6" }
     ],
     "backdrop": { "colors": ["#7C3AED", "#DB2777"], "angle": 135, "padding": 120,
                   "radius": 24, "shadow": true, "aspect": "16:9" },
     "scale": 0.5
   }
   ```

   ```bash
   snaptern-cli annotate signup.png --spec examples/agents/hero-screenshot.json -o hero.png
   snaptern-cli convert hero.png hero.avif --quality 60
   ```

The capture is at 2x (2880×1800), so coordinates are in those pixels; `scale: 0.5` exports a 1x-sized image.
An agent does the same with `capture_webpage`, `ocr_image` and `annotate_image`, looking at each preview before the next step.

## Marketing example: a 15-second demo clip

Goal: a 15 s product demo with timed callouts, as MP4 for the website and as a GIF for the README.

1. Record a bit longer than needed (the tool blocks until done):

   ```bash
   snaptern-cli record --region 0,0,1280,720 --duration 20 -o raw.mp4
   ```

2. Find the moments and positions: `snaptern-cli frame raw.mp4 --time 6 -o at6.png`, then `snaptern-cli ocr at6.png --find "Deploy"`.

3. Keep 2–18 s, cut a pause at 9–10 s and add callouts ([examples/agents/demo-overlays.json](../examples/agents/demo-overlays.json); times are in the source video):

   ```bash
   snaptern-cli video-edit raw.mp4 --start 2 --end 18 --cut 9-10 \
       --overlays examples/agents/demo-overlays.json --size 1080 -o demo.mp4
   snaptern-cli video-edit demo.mp4 --format gif --size 480 --fps 12 -o demo.gif
   snaptern-cli frame demo.mp4 --time 0.5 -o poster.png
   ```

The first export burns in the overlays, so the GIF made from `demo.mp4` has them too.

## Tips for agents

- Prefer `capture_webpage` over desktop screenshots for product graphics: no notifications, no other windows, retina sharpness.
- Use text targets for anything with a label; run `ocr_image` with `find` first when unsure.
- Always annotate from the original capture, not from a previous output, so changes do not stack.
- Look at the preview after every step; fix overlaps, spelling and contrast before moving on.
- One message per image: a spotlight or box, one arrow, one short headline. Numbered steps for flows.
- Check headline colors with `color_contrast`; aim for WCAG AA (4.5:1) or APCA Lc 60+.
- Run `redact_sensitive` on real data before anything leaves the machine.
- Aspect ratios: `16:9` for websites, slides and YouTube; `1:1` or `4:5` for social posts; `1.91:1` for link previews.
- Name outputs (`output`) when the user will look for them; otherwise read the returned `path`.
- Videos: record longer than needed, then trim; keep GIFs short (under 15 s), 10–15 fps, 480–720 px high.
- Tutorials: record with `microphone: true`, add `captions` and step `notes` for the silent parts, and put the returned `credits` and `chapters` in the video description.

A ready-made prompt for a launch graphic is in [examples/agents/launch-graphic-prompt.md](../examples/agents/launch-graphic-prompt.md).

## Environment variables

| Variable | Effect |
|---|---|
| `SNAPTERN_OUTPUT_DIR` | Default folder for outputs |
| `SNAPTERN_FFMPEG` | FFmpeg binary to use when none is next to the program |
| `SNAPTERN_MODELS` | Extra folder with OCR, background-removal and speech models |
| `ORT_DYLIB_PATH` | ONNX Runtime library (file or folder) |
| `SNAPTERN_BROWSER` | Chrome, Chromium, Edge or Brave executable for web page capture |
| `SNAPTERN_ELEVENLABS_API_KEY`, `ELEVENLABS_API_KEY` | ElevenLabs API key for `list_voices` and `replace_voice`, used before the key saved in Settings › Voice |
| `SNAPTERN_AGENT_SOCKET` | Socket (or Windows pipe) of the running Snaptern for agent commands |
| `SNAPTERN_CLIENT` | Name of the caller in the audit log (detected for Claude Code and Codex) |
| `SNAPTERN_NO_AUTOSTART` | Agent commands fail with `not_running` instead of starting Snaptern |

The MCP server writes only protocol messages to stdout; logs go to stderr.
