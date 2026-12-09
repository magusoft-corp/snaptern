---
title: Edit screen recordings
sidebarLabel: Video editor
description: Trim and cut recordings, add timed markups, backdrops, zooms, a smooth cursor, webcam, captions, step notes, music and speed sections, then export MP4, WebM or GIF.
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
Markups snap to the centre and edges of the video and to the other markups showing at that moment, with a guide line while you drag; hold **Alt** to place one freely.
The **Show Grid** button in the toolbar (**Cmd+'**) adds a grid to snap to, which is never exported.

## Styling

The inspector has five tabs:

| Tab | What it does |
|---|---|
| **Backdrop** | Wallpaper, gradient, color or picture behind the recording, with padding, corners and shadow. See [Backdrops](../../docs/backdrops/). |
| **Zoom** | Zooms on the zoom lane, each with a level, a focus that **follows the cursor** or a **fixed point**, and an optional instant cut. **Add Zooms from Clicks** creates them for you. |
| **Cursor** | **Recorded**, **Styled** or **Hidden** cursor, its size, smoothing (off, rapid, medium, smooth), click effect (none, ring, ripple), **Hide when idle** and **Always show the arrow**. |
| **Overlays** | Webcam bubble, keyboard shortcuts, captions, step notes and subtitles. |
| **Audio** | Background music, lowering it under speech, your voice level and loudness for YouTube. |

![Cursor inspector with styled cursor, smoothing and click effect](../../assets/screens/video-cursor.png)

A smooth styled cursor needs a recording made with the **Editable** mouse pointer (the default).

### Speed sections

The speed lane plays parts of the recording faster or slower, for example a long wait at 4×.

### Webcam and keyboard shortcuts

- **Show camera** displays the webcam recorded with **Record camera** as a bubble you can move, resize or hide.
- **Show keyboard shortcuts** displays the shortcuts recorded with **Record keyboard shortcuts**.

## Captions and step notes

![Captions, step notes and subtitles in the Overlays tab](../../assets/screens/video-captions.png)

**Overlays › Captions** turns the speech into captions on your computer; nothing is uploaded.
The first time, **Download Model** fetches the speech model (about 670 MB, NVIDIA's Parakeet); it understands 25 European languages, including English, Slovak, Czech and German.
Captions follow subtitle standards: up to two lines of 42 characters, each shown long enough to read and broken at natural places.
**Line rules** switch to **BBC** (shorter lines) or **Short** (one line, for vertical videos), and the captions are laid out again without transcribing.
Fix a misheard word by editing its line, or use **Find** and **Replace** for a name that comes up often; Snaptern remembers the fix for the next transcripts.

**Step notes** explain what happens where nobody speaks, such as “Click “Export””.
**Suggest Notes** writes one for each click and shortcut in a quiet stretch, reading the button's label from the screen.
Notes show as blue banners at the top, or stacked with the captions.
The captions lane under the timeline shows every caption: quiet stretches are shaded, and clicking one adds a note there.
Drag a caption to move it, drag its ends to change when it shows, and press Delete to remove it.

**Save SRT & VTT** writes subtitle files that YouTube takes as closed captions, and **Copy YouTube Chapters** turns the notes into a chapter list for the description.

## Music and sound

![Music lane under the timeline and the Audio tab](../../assets/screens/video-audio.png)

**Audio › Free Music** searches [Openverse](https://openverse.org) for music you may use in monetized videos: CC0, public domain, or CC BY when you credit the artist.
Snaptern asks before it goes online; searching sends only your search words, and the editor works offline without it.
**Add File** adds music you already have; set its **Licence** under **Selected Music**, and Snaptern warns when a licence doesn't allow monetized videos.
Music loops under the whole video with a fade in and out, and **Lower music under speech** turns it down while you talk.
The music lane under the timeline shows each track; shaded parts are where the music is lowered.
**Voice** raises or lowers your voice and can reduce background noise.
**Normalize for YouTube** evens out the export at −14 LUFS, the level YouTube plays at.
**Copy Credits** copies the credit lines that the licences ask for, ready to paste into the video description.

## Export

![Export options: format, size and subtitles](../../assets/screens/video-export-options.png)

**Export** (Cmd+E) saves **MP4**, **WebM** or **GIF** at the original size or smaller (4K, 1080p, 720p).
Turn on **Subtitles** to save `.srt` and `.vtt` files next to the video and add a subtitle track that viewers can switch on.

## Shortcuts

| Key | Action |
|---|---|
| Space | Play or pause |
| J K L | Backwards, pause, forwards (again: faster, up to 4×) |
| ← → | Previous or next frame (Shift: one second) |
| Home End | Go to the start or end of the trimmed clip |
| M | Turn preview sound on or off |
| I O | Mark the start and end of a range |
| X | Cut the marked range |
| Esc | Deselect; press again to clear the marks |
| V A R T H B N | Select, Arrow, Rectangle, Text, Highlight, Blur, Step tools |
| Delete | Delete the selected markup, zoom, speed section, caption or music |
| Return | Open the selected zoom's settings |
| ? | Show the keyboard shortcuts |
| Cmd+Z / Shift+Cmd+Z | Undo, redo |
| Cmd+E | Export |

On Windows and Linux, use **Ctrl** instead of **Cmd**.
