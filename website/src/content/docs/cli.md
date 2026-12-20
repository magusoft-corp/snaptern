---
title: snaptern-cli reference
sidebarLabel: CLI reference
description: Every snaptern-cli command with examples, for screenshots, web pages, annotation, backdrops, OCR, redaction, recording, video editing, captions and music.
section: Automation and AI agents
order: 22
---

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
| `remove-bg IN` | `snaptern-cli remove-bg product.jpg -o product.png` |
| `qr IN` | `snaptern-cli qr poster.png` |
| `contrast FG BG` | `snaptern-cli contrast '#FFFFFF' '#7C3AED'` |
| `convert IN OUT` | `snaptern-cli convert hero.png hero.avif --quality 60 --max-size 1600` |
| `record` | `snaptern-cli record --duration 20 --fps 30 --cursor editable -o demo-raw.mp4` |
| `video-info IN` | `snaptern-cli video-info demo-raw.mp4` |
| `video-edit IN` | `snaptern-cli video-edit demo-raw.mp4 --start 2 --end 17 --cut 6-8 --overlays callouts.json -o demo.mp4` |
| `video-edit IN` (styled) | `snaptern-cli video-edit demo-raw.mp4 --preset sunset --padding 80 --auto-zoom --cursor-size 1.4 -o demo.mp4` |
| `video-edit IN` (tutorial) | `snaptern-cli video-edit demo-raw.mp4 --captions --notes notes.json --music bed.mp3 --loudness --subtitles -o tutorial.mp4` |
| `frame IN --time T` | `snaptern-cli frame demo.mp4 --time 3.2 -o poster.png` (`--styled` for the composed frame) |
| `schema [NAME]` | `snaptern-cli schema spec` |
| `mcp` | `snaptern-cli mcp` (same as `snaptern-mcp`) |
| `agents list\|register\|unregister` | `snaptern-cli agents register --all` ([one-click setup](../../docs/mcp-server/#one-click-settings--ai-agents)) |

Backdrop options for `beautify`, `compose`, `video-edit` and `frame`: `--preset`, `--colors c1,c2` (add `--mesh` and `--seed N` for a mesh), `--backdrop-image FILE`, `--backdrop-blur`, `--angle`, `--padding`, `--radius`, `--corners round|continuous`, `--inset`, `--inset-color`, `--border WIDTH[,#COLOR]`, `--aspect`, `--no-shadow`, `--shadow-opacity`, `--shadow-blur`, `--shadow-distance`.
`video-edit` also takes `--format mp4|webm|gif`, `--size source|2160|1080|720|480` (output height), `--fps` and `--mute`.
Styling options for `video-edit` and `frame`: `--crop X,Y,W,H`, `--backdrop` (default look), `--zoom A-B[@X,Y][xSCALE]` (repeatable, e.g. `--zoom 3.2-6@0.4,0.3x2.5`; without `@X,Y` the zoom follows the cursor), `--auto-zoom`, `--cursor styled|recorded|hidden`, `--cursor-size`, `--cursor-smoothing off|rapid|medium|smooth`, `--click-effect none|ring|ripple`, `--motion-blur 0-1`, `--zoom-scope video|frame`, `--speed A-BxRATE`.
Overlay options for `video-edit`: `--no-camera`, `--camera-shape circle|squircle|rounded|square`, `--camera-aspect 16:9` (width over height, 0.5-2), `--camera-size 0.1-0.5`, `--camera-corner top-left|top-right|bottom-left|bottom-right`, `--camera-position X,Y` (centre as fractions of the video, in place of a corner), `--no-keystrokes`, `--captions`, `--caption-rules standard|bbc|short`, `--notes NOTES`, `--notes-position top|bottom`, `--subtitles`.
Audio options for `video-edit`: `--music FILE` (with `--music-volume`, `--music-licence`, `--music-title`, `--music-artist`), `--no-ducking`, `--ducking-db` (default 14), `--voice-gain` (−12 to 12 dB), `--denoise`, `--loudness [LUFS]` (−14 without a value), `--music-captions` and `--sound SOUND`.
`record` takes `--cursor editable|baked|hidden`, `--mic` and `--system-audio`.
Run `snaptern-cli help <command>` for every option.
