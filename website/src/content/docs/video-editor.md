---
title: Edit screen recordings
sidebarLabel: Video editor
description: Trim and cut recordings, add timed markups, backdrops, zooms, a smooth cursor, webcam bubble, captions and speed sections, then export MP4, WebM or GIF.
section: Using Snaptern
order: 15
---

![Video editor with a zoom, timed markups and the timeline](../../assets/screens/video-zoom.png)

When a recording stops, it opens in the video editor.

## Trim and cut

- Drag the yellow handles at the ends of the timeline to trim.
- Mark a range with **I** and **O** (or **Mark In** and **Mark Out**), then press **X** (**Cut**) to remove it.
- Plain trims save instantly without quality loss.

## Timed markups

Add arrows, rectangles, text, highlights, blur and numbered steps, then drag their bars on the timeline to set when they show.

## Styling

The inspector has four tabs:

| Tab | What it does |
|---|---|
| **Backdrop** | Wallpaper, gradient, color or picture behind the recording, with padding, corners and shadow. See [Backdrops](../../docs/backdrops/). |
| **Zoom** | Zooms on the zoom lane, each with a level, a focus that **follows the cursor** or a **fixed point**, and an optional instant cut. **Add Zooms from Clicks** creates them for you. |
| **Cursor** | **Recorded**, **Styled** or **Hidden** cursor, its size, smoothing (off, rapid, medium, smooth), click effect (none, ring, ripple), **Hide when idle** and **Always show the arrow**. |
| **Overlays** | Webcam bubble, keyboard shortcuts and captions. |

![Cursor inspector with styled cursor, smoothing and click effect](../../assets/screens/video-cursor.png)

A smooth styled cursor needs a recording made with the **Editable** mouse pointer (the default).

### Speed sections

The speed lane plays parts of the recording faster or slower, for example a long wait at 4×.

### Webcam, keyboard shortcuts and captions

- **Show camera** displays the webcam recorded with **Record camera** as a bubble you can move, resize or hide.
- **Show keyboard shortcuts** displays the shortcuts recorded with **Record keyboard shortcuts**.
- **Generate Captions** transcribes speech with a local Whisper model and shows captions.
  Snaptern doesn't ship this model (about 150 MB); see [Styled video](../../docs/styled-video/#captions) for where to put it.

## Export

![Export options: format and size](../../assets/screens/video-export-options.png)

**Export** (Cmd+E) saves **MP4**, **WebM** or **GIF** at the original size or smaller (4K, 1080p, 720p).

## Shortcuts

| Key | Action |
|---|---|
| Space | Play or pause |
| J K L | Backwards, pause, forwards (again: faster) |
| ← → | Previous or next frame (Shift: one second) |
| Home End | Go to the start or end of the trimmed clip |
| M | Turn preview sound on or off |
| I O | Mark the start and end of a range |
| X | Cut the marked range |
| Esc | Deselect; press again to clear the marks |
| V A R T H B N | Select, Arrow, Rectangle, Text, Highlight, Blur, Step tools |
| Delete | Delete the selected markup, zoom or speed section |
| Return | Open the selected zoom's settings |
| Cmd+Z / Shift+Cmd+Z | Undo, redo |
| Cmd+E | Export |

On Windows and Linux, use **Ctrl** instead of **Cmd**.
