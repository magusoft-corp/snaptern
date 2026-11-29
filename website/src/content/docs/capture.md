---
title: Capture screenshots
sidebarLabel: Capture
description: Capture an area, a window, the full screen or a scrolling page with Snaptern, then copy, save, pin, mark up or OCR it right away.
section: Using Snaptern
order: 10
---

![Selecting an area with Snaptern's magnifier and size label](../../assets/screens/overlay-select.png)

## Shortcuts

| Shortcut (⌥ Option on macOS) | What it does |
|---|---|
| **Alt+Shift+4** | Capture an area. Drag a box; Shift keeps it square; arrow keys move the cursor by one pixel. Press **Space** to switch to window mode. |
| **Alt+Shift+3** | Capture the full screen under the cursor. |
| **Alt+Shift+6** | Capture a window (with a soft shadow, which you can turn off in Settings). |
| **Alt+Shift+7** | Capture the last area again. |
| **Alt+Shift+5** | Record the screen, an area or a window. |
| **Alt+Shift+2** | Copy text from an area (OCR). |
| **Alt+Shift+C** | Pick a color from the screen. |

You can change every shortcut in **Settings › Shortcuts**; Snaptern warns you when a shortcut is already taken.

You can also start captures from the menu-bar (tray) icon, the Home window, or the command line:

```bash
snaptern area
snaptern screen --delay 5
snaptern record
```

## After a capture

Every screenshot is copied to the clipboard and announced with a notification.
Click the notification to edit it, or use **Copy**, **Pin** or **Save**.
Unsaved screenshots stay in **Recent** on the Home window for a day.

Saved screenshots go to `Pictures/Screenshots`.
What happens after a capture, the file name and the image format are set in [Settings](../../docs/settings/).

## Selecting precisely

While selecting, a magnifier shows the pixels under the cursor and the size of the selection.
Arrow keys move the cursor by one pixel, and Shift keeps the box square.

## Quick markup

![Quick markup toolbar under a selected area](../../assets/screens/overlay-markup.png)

With **Quick markup** chosen in Settings, a toolbar appears under the selection.
Draw arrows, boxes, pen strokes, text, numbered steps and blur right on the frozen screen (Cmd+Z undoes), then **Copy** (Return), **Save**, **Edit**, **Pin**, **Copy text** or **Record** that area.

## Scrolling capture

**Scrolling capture** (from Home or the tray) captures a long page while you scroll it, and stitches it into one image.
It is not available on Wayland.

## Paste to edit

The Home window shows an image you copied anywhere else.
Click **Edit** or press **Ctrl+V** (⌘V) to open it in the editor, or run `snaptern paste`.

## Pin

![A pinned screenshot floating above other windows](../../assets/screens/pin.png)

**Pin** keeps a screenshot floating above other windows.
Drag to move it, scroll to resize it, Alt+scroll to change its opacity, right-click for more, and press Esc to close it.

## Quit

Quit from the tray icon or with **Ctrl+Q** (⌘Q).
