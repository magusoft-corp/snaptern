---
title: 'Styled video: backdrop, zoom and cursor'
sidebarLabel: Styled video
description: Turn a raw screen recording into a polished demo or tutorial from the CLI or an agent, with backdrops, zooms, a styled cursor, webcam, captions, step notes and music.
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
| `zoom_scope` | `video` (default: only the video inside the backdrop zooms) or `frame` (the whole card zooms over the background) |
| `speed` | `[[10, 14, 2.0]]`: play 10–14 s at double speed |
| `camera` | Webcam bubble from `raw.camera.mp4` (shown by default when it exists): `{ "enabled": false }`, `"shape": "circle"` (also `squircle`, `rounded`, `square`), `"aspect": 1.78` (width over height, 0.5-2), `"size": 0.24`, `"corner": "bottom-right"` or `"position": [0.3, 0.25]` (centre as fractions of the video) |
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

## Captions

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
