# Snaptern — User Guide

Snaptern takes screenshots and screen recordings and lets you mark them up, read text from them and trim videos.
Everything runs on your computer; nothing is uploaded.

## Capture

| Shortcut (Ctrl on Windows/Linux) | What it does |
|---|---|
| **Cmd+Shift+4** | Capture an area. Drag a box; Shift keeps it square; arrow keys move the cursor by one pixel. Press **Space** to switch to window mode. |
| **Cmd+Shift+3** | Capture the full screen under the cursor. |
| **Cmd+Shift+6** | Capture a window (with a soft shadow, which you can turn off in Settings). |
| **Cmd+Shift+7** | Capture the last area again. |
| **Cmd+Shift+5** | Record the screen, an area or a window. |
| **Cmd+Shift+2** | Copy text from an area (OCR). |
| **Cmd+Shift+C** | Pick a color from the screen. |

You can also start captures from the menu-bar (tray) icon, the Home window, or the command line: `snaptern area`, `snaptern screen --delay 5`, `snaptern record`.
On Linux Wayland, bind these commands to keys in your desktop's keyboard settings.

While selecting, a magnifier shows the pixels under the cursor and the selection size.
After selecting, a small toolbar lets you draw quick marks, then **Copy** (Enter), **Save**, **Edit**, **Pin**, **Copy text** or **Record** that area.
**Scrolling capture** (Home or tray) captures a long page while you scroll it.

## Edit an image

Pick a tool from the toolbar or press its letter.

| Key | Tool | Key | Tool |
|---|---|---|---|
| V | Select / move | T | Text |
| A | Arrow (drag the middle handle to curve it) | N | Numbered step |
| L | Line | B / X | Blur / Pixelate |
| R / O | Rectangle / Ellipse | K | Redact (solid box) |
| P | Pen — hold still at the end to turn a rough shape into a clean one | S | Spotlight |
| H | Highlighter | M / U | Magnifier / Ruler |
| C | Crop | I | Color picker |

Shift keeps lines at 45° and shapes square.
The inspector on the right sets color, width, fill, opacity, line style, hand-drawn style and shadow.
**Backdrop** adds a gradient background, padding, rounded corners and a shadow.
**Color** shows the picked color as HEX, RGB, HSL and OKLCH and checks contrast (WCAG and APCA).
Paste or drop another image to combine screenshots on one canvas.

- **Copy text** recognizes text (English, European languages, and with the Full package Chinese, Japanese and Korean), finds QR codes, and can black out emails, phone numbers and card numbers for you.
- **Remove background** cuts out the subject.
- **Pin** keeps a screenshot floating above other windows. Scroll to resize it and press Esc to close it.

Cmd+Z undoes and Shift+Cmd+Z redoes.
Cmd+C copies the image and Cmd+S saves it.
Shift+Cmd+S saves a `.snaptern` project that stays editable later.

## Edit a recording

When a recording stops, it opens in the video editor.
Drag the yellow handles to trim the start and end.
Mark a range with **I** and **O**, then press **X** to cut it out.
Add arrows, boxes, text, highlights or blur and drag their bars on the timeline to set when they show.
**Export** saves MP4, WebM or GIF at the original size, 4K, 1080p or 720p.
Trims without markups are saved instantly without losing quality.

## Settings

Open Settings from the Home window or the tray to change:

- the save folder, file name template (for example `Snaptern {date} at {time}`) and image format;
- what happens after a capture: open the editor, copy only or save only;
- capture delay, cursor, window shadow and keyboard shortcuts;
- recording frame rate, microphone and system audio;
- text recognition languages.

Extra recognition models can be dropped into the `models` folder shown in Settings.

Snaptern is free software under the GNU GPL v3.
