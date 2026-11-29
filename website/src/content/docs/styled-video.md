---
title: 'Styled video: backdrop, zoom and cursor'
sidebarLabel: Styled video
description: Turn a raw screen recording into a polished demo from the CLI or an agent, with backdrops, zooms, auto zoom, a styled cursor, speed, webcam and captions.
section: Automation and AI agents
order: 24
---

`edit_video` (and `video-edit`) can turn a raw screen recording into a polished demo.
All styling fields are optional; any of them makes the export compose every frame (no stream copy).

| Field | Meaning |
|---|---|
| `crop` | `[x, y, width, height]` of the recording to keep |
| `backdrop` | The same object as for images; lengths in video pixels |
| `zooms` | `[{ "start": 3.2, "end": 6, "scale": 2.5, "x": 0.4, "y": 0.3 }]`; omit `x`/`y` to follow the cursor, `"instant": true` to jump |
| `auto_zoom` | Zooms around clicks, or where the cursor rests when there are no clicks |
| `cursor` | `{ "mode": "styled", "size": 1.4, "smoothing": "smooth", "click": "ripple", "hide_when_idle": true }` |
| `motion_blur` | 0–1 (default 0.5) for zooms, pans and the cursor |
| `speed` | `[[10, 14, 2.0]]`: play 10–14 s at double speed |
| `camera` | Webcam bubble from `raw.camera.mp4` (shown by default when it exists): `{ "enabled": false }`, `"shape": "circle"`, `"size": 0.24`, `"corner": "bottom-right"` |
| `keystrokes` | Keyboard shortcuts from `raw.keys.json` (shown by default when it exists); `false` hides them |
| `captions` | `true` transcribes the speech with a local Whisper model and burns in captions |

Zooms that follow the cursor, `auto_zoom` and the styled cursor read the cursor track that Snaptern saves next to a recording (`raw.cursor.json` for `raw.mp4`).
Record with `cursor: "editable"` so the frames have no system cursor and the styled one is drawn smoothly instead; recordings with the cursor baked in keep it, and the result says so in `warnings`.
Without a track, cursor zooms aim at the center and `auto_zoom` is skipped with a warning.

```bash
snaptern-cli record --region 0,0,1440,900 --duration 25 --cursor editable -o raw.mp4
snaptern-cli frame raw.mp4 --time 6 --styled --preset sunset --padding 80 -o look.png
snaptern-cli video-edit raw.mp4 --start 2 --end 22 --preset sunset --padding 80 --radius 14 \
    --auto-zoom --cursor-size 1.4 --click-effect ripple --size 1080 -o demo.mp4
```

## Captions

Captions run fully offline but need a Whisper speech model that Snaptern doesn't ship (about 150 MB): put `encoder_model.onnx`, `decoder_model.onnx` and `vocab.json` of an English ONNX export (for example `onnx-community/whisper-tiny.en`) in a `whisper` folder of the models directory (`~/.local/share/snaptern/models/whisper` on Linux, or `SNAPTERN_MODELS`).

The output size is the cropped video plus its backdrop, scaled to `size`.
`extract_frame` with `styled: true` shows one composed frame, using the styling the video editor saved next to the video (`raw.snaptern-video.json`) plus any styling fields in the call.
