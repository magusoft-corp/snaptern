---
title: Annotate images
sidebarLabel: Image editor
description: Mark up screenshots in Snaptern with arrows, shapes, text, numbered steps, blur, pixelate, redact, spotlight, magnifier and ruler, then copy, save, share or pin them.
section: Using Snaptern
order: 11
---

![Snaptern image editor with arrows, steps, highlighter and the inspector](../../assets/screens/editor-annotated.png)

Pick a tool from the toolbar or press its letter.
Hover a tool for a description; keep hovering for an animated preview.
In a narrow window, tools that don't fit move into the **More Tools** menu.

## Tools

| Key | Tool | Key | Tool |
|---|---|---|---|
| V | Select (move and resize annotations, or select text in the image) | T | Text (double-click text to edit it) |
| A | Arrow (drag the middle handle to curve it) | N | Step (1, 2, 3…) |
| L | Line | B / X | Blur / Pixelate |
| R / O | Rectangle / Ellipse | K | Redact (solid box) |
| P | Pen (hold still at the end to snap to a clean line, rectangle or ellipse) | S | Spotlight |
| H | Highlighter | M / U | Magnifier / Ruler |
| C | Crop | I | Color Picker |

Shift keeps lines at 45° and shapes square.
Arrows, lines, shapes and pen strokes start red and 8 px wide, rectangles have rounded corners, and long arrows get bigger heads.
Handles sit just outside the selected shape; drag a corner past the opposite edge to flip the shape.
With a drawing tool, dragging the selected shape of that kind moves it, while the pen, highlighter and step tools always draw.
With **Select**, drag across text in the image to copy it; see [Text recognition](../../docs/text-recognition/).

## Smart guides and grid

While you move, draw or resize a shape, it snaps to the centre and the edges of the image and to the edges and centres of the other shapes, and a pink guide line shows what it lines up with.
Hold **Alt** while dragging to place it freely.

![A rectangle snapped to the centre of the image, with pink guide lines](../../assets/screens/editor-guides.png)

**Show Grid** in the **More** menu or the right-click menu (**Cmd+'**) draws a grid laid out from the centre of the image and snaps shapes to it; it is only a guide and never ends up in the exported image.

## Inspector

The inspector on the right styles the selected tool or annotation: color (a swatch or a **Custom** hex value), **Width**, **Opacity**, **Line** (solid, dashed, dotted), **Fill**, **Hand-drawn** and **Shadow**.
Text adds **Size**, **Align**, **Bold** and **Background**; blur, pixelate, spotlight and magnifier have **Blur radius**, **Pixel size**, **Dim** and **Zoom**.
For a crop, it sets the **Aspect** (Free, Original, 1:1, 16:9, 4:3), an exact **Size** and **Rotate**; press **Return** to apply.
On a high-resolution screen, **Measure** shows ruler lengths in points or physical pixels.
**Backdrop** frames the image; see [Backdrops](../../docs/backdrops/).

## Color tools

![Color inspector with HEX, RGB, HSL, OKLCH and a contrast check](../../assets/screens/editor-color.png)

Click with the **Color Picker** to copy a pixel's color as HEX; Shift-click picks the background color for the contrast check.
Drag over an area, such as a button with text, for its **Average** color and its **Text (darkest)** color.
**Color** shows the color as HEX, RGB, HSL and OKLCH, each with a copy button.
**Contrast** checks text against background with WCAG (**AA**, **AAA**, **AA Large**) and **APCA**; the swap button swaps the two colors.
To pick a color anywhere on screen, press **Alt+Shift+C** (⌥⇧C) and click.

## Combine images

**Insert Image…** in the **More** menu (…), pasting an image or dropping an image file adds it to the right of the screenshot, and the canvas grows to fit.
Drop a `.snaptern` project to open it.

## Remove background

**Remove Background** in the **More** menu cuts out the main subject with a model that runs on your computer and makes the rest transparent; **Cmd+Z** undoes it.
It uses U²-Netp, or BiRefNet Lite for higher quality when `birefnet-lite.onnx` is in the models folder (**Settings › Text & Models**).
PNG, WebP, AVIF and JPEG XL keep the transparency; JPEG and HEIC fill it with white.

## Image viewer

Snaptern is also an image viewer: open an image from your file manager or with **Open…** on Home, and use **←** / **→**, or the arrows in the toolbar, to step through the other images in its folder.
Open several images at once to step through just those.
Edits to the images you step away from are kept, and closing the window asks whether to save them.
Snaptern opens PNG, JPEG, WebP, AVIF, HEIC, JPEG XL, GIF, BMP and TIFF files, and shows phone photos upright.

## Share and pin

**Share Nearby** sends the image to a phone or computer nearby; see [Share with nearby devices](../../docs/sharing/).
**Pin to Screen** (Shift+Cmd+P) keeps the image floating above other windows: Esc closes it, scrolling resizes it.

## Save and copy

| Shortcut | Action |
|---|---|
| Cmd+Z / Shift+Cmd+Z | Undo / redo |
| Cmd+C | Copy the selected text or annotation, or else the image |
| Cmd+V | Paste an image, or a copied annotation |
| Cmd+S | Save over the open file; a new capture is saved to your screenshots folder |
| Shift+Cmd+S | Save a `.snaptern` project that stays editable |
| Shift+Cmd+E | **Export As…** PNG, JPEG, WebP, AVIF, HEIC or JPEG XL, with quality and file size |
| Cmd+D | Duplicate the selected annotation |
| Cmd+[ / Cmd+] | Send to back / bring to front |
| Delete or Backspace | Delete the selected annotation |
| Cmd+R / Shift+Cmd+R | Rotate right / left |
| Cmd+= / Cmd+- / Cmd+0 / Cmd+9 | Zoom in / out / to actual size / to fit |

Arrow keys nudge the selected annotation by 1 px (Shift: 10 px); hold Space and drag to pan.
The **Copy** button copies the whole image; with **Close the editor after copying** on (**Settings › Capture**), it also closes the editor.
On Windows and Linux, use **Ctrl** instead of **Cmd**.
Closing an editor with unsaved changes asks whether to save them.
**Reopen last screenshot** on Home brings back the last image you closed, with its annotations still editable.
