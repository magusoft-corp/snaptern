---
title: Capture screenshots
sidebarLabel: Capture
description: Capture an area, a freeform shape, a window, the full screen or a scrolling page with Snaptern, then copy, save, pin, mark up or OCR it right away.
section: Using Snaptern
order: 10
---

![Selecting an area with Snaptern's magnifier and size label](../../assets/screens/overlay-select.png)

## Shortcuts

| Shortcut (⌥ Option on macOS) | What it does |
|---|---|
| **Alt+Shift+4** | Capture an area. Drag a box or click a window, adjust it, then press **Return**. |
| **Alt+Shift+3** | Capture the full screen under the cursor. |
| **Alt+Shift+6** | Capture a window (with a soft shadow, which you can turn off in **Settings › Capture**). |
| **Alt+Shift+7** | Capture the last area again, without selecting it. |
| **Alt+Shift+5** | Record the screen, an area or a window; press it again to stop. |
| **Alt+Shift+2** | Copy text from an area (OCR). |
| **Alt+Shift+C** | Pick a color from the screen and copy its hex code. |

You can change every shortcut in **Settings › Shortcuts**; Snaptern warns you when a shortcut is already taken.
On Windows and Linux, use **Ctrl** wherever this page says **Cmd**.

You can also start captures from the menu-bar (tray) icon, the Home window, or the command line:

```bash
snaptern area
snaptern screen --delay 5
snaptern record
```

## Delay

To get the screen ready first, choose a **Delay** of 3, 5 or 10 s at the top of the Home window, or the same **Default delay** in **Settings › Capture**.
A countdown appears before the capture; press Esc or click it to cancel.
Copying text and picking a color start without a countdown.

## Choosing what to capture

The bar at the bottom of the screen switches between **Area**, **Screen** (click a display to capture all of it), **Window** (click a window, or press Space) and **Freeform** (draw any shape, or press L).
Its **Screenshot** and **Record** switch turns the same selection into a [recording](../../docs/screen-recording/); a freeform shape can't be recorded.
Right-click clears the selection, and Esc or the **×** button cancels.
On Wayland, Snaptern can't see other windows, so window capture becomes an area selection.

## Selecting precisely

While selecting, a magnifier shows the pixels under the cursor with their hex color and position, and a label shows the size of the selection.
Arrow keys move the cursor by one pixel, and Shift keeps the box square.

When you let go, the selection waits so you can fix it.
Drag its handles, drag the grip in the middle to move it, or nudge it with the arrow keys (Shift moves 10 pixels).
Then press **Return**, double-click inside it, or click **Capture**.
A window you clicked is captured as the window itself, with its soft shadow, unless you change the selection.

To capture as soon as you let go, turn off **Adjust the area before capturing** in **Settings › Capture**.
With **Remember the last area** on, the next area capture starts with the previous selection, so Return captures it again.

## After a capture

By default every screenshot is copied to the clipboard and announced with a notification.
Click the notification to open the screenshot in the editor.
On macOS and Windows its buttons copy, pin or save the screenshot; on Linux the notification offers **Edit** and **Save**.
Unsaved screenshots stay in **Recent** on the Home window for a day.

Saved screenshots go to the Desktop on macOS and to `Pictures/Screenshots` on Windows and Linux.
Choose what happens after a capture (**Show notification**, **Open editor**, **Quick markup**, **Copy only** or **Save only**) in **Settings › General**, and the folder, file name and image format in **Settings › Saving** (see [Settings](../../docs/settings/)).

## Quick markup

![Quick markup toolbar under a selected area](../../assets/screens/overlay-markup.png)

A toolbar appears under the selection while it waits.
Draw arrows (A), rectangles (R), pen strokes (P), text (T), numbered steps (N) and blur (B) right on the frozen screen, and click the color dot to change the color.
Cmd+Z undoes, and Backspace removes the last mark.
Then **Copy Text**, **Pin**, **Record Area**, **Open in Editor** or **Save** that area, or click **Capture** (Return) to run your after-capture action.
Cmd+C copies and Cmd+S saves right away.

With **Quick markup** as the default action in Settings, the selection always waits, and the main button is **Copy**.

## Scrolling capture

**Scrolling capture** (the **Scrolling** tile on Home, or the tray menu) captures a long page while you scroll it, and stitches it into one image.
Select the area that scrolls and click **Start Scrolling Capture**.
Scroll slowly, then click **Done** or press Return; Esc cancels.
It is not available on Wayland.

## Paste to edit

The Home window shows an image you copied anywhere else.
Click **Edit** or press **Cmd+V** to open it in the editor, or run `snaptern paste`.
To open a file, click **Open…** or drop an image or video onto the Home window.

## Pin

![A pinned screenshot floating above other windows](../../assets/screens/pin.png)

**Pin** keeps a screenshot floating above other windows.
Drag to move it, scroll to resize it, and Alt+scroll to change its opacity.
Right-click it for **Copy**, **Save**, **Open in Editor** and **Close**.
Double-click it or press Esc to close it.

## Quit

Quit with **Quit Snaptern** in the tray menu, the power button at the bottom of Settings, or **Cmd+Q**.
