---
title: Annotate images
sidebarLabel: Image editor
description: Mark up screenshots in Snaptern with arrows, shapes, text, numbered steps, blur, pixelate, redact, spotlight, magnifier and ruler, then copy or save.
section: Using Snaptern
order: 11
---

![Snaptern image editor with arrows, steps, highlighter and the inspector](../../assets/screens/editor-annotated.png)

Pick a tool from the toolbar or press its letter.
Hover a tool for a description; keep hovering for an animated preview.

## Tools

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

## Inspector

The inspector on the right sets color, width, fill, opacity, line style (solid, dashed, dotted), hand-drawn style and shadow for the selected tool or annotation.
**Backdrop** frames the image; see [Backdrops](../../docs/backdrops/).

## Color tools

![Color inspector with HEX, RGB, HSL, OKLCH and a contrast check](../../assets/screens/editor-color.png)

**Color** shows the picked color as HEX, RGB, HSL and OKLCH, and checks the contrast of two colors with WCAG and APCA.

## Combine images

Paste or drop another image to combine several screenshots on one canvas.
Drop a `.snaptern` project to open it.

## Remove background

**Remove background** cuts out the main subject with an on-device model (U²-Netp; BiRefNet-lite when installed).

## Image viewer

Snaptern is also an image viewer: open one or more images and use **←** / **→** to move through them and the rest of the folder.

## Save and copy

| Shortcut | Action |
|---|---|
| Cmd+Z / Shift+Cmd+Z | Undo / redo |
| Cmd+C | Copy the image |
| Cmd+S | Save as PNG, JPEG or WebP |
| Shift+Cmd+S | Save a `.snaptern` project that stays editable |
| Cmd+D | Duplicate the selected annotation |
| Cmd+[ / Cmd+] | Send backward / bring forward |
| Backspace | Delete the selected annotation |

On Windows and Linux, use **Ctrl** instead of **Cmd**.
Closing an editor with unsaved changes asks whether to save them.
