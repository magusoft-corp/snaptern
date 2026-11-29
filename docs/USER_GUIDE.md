# Snaptern — User Guide

Snaptern takes screenshots and screen recordings, lets you mark them up, read text from them and trim videos — all on your computer, nothing is uploaded.

## Capture

| Shortcut (⌥ Option on macOS) | What it does |
|---|---|
| **Alt+Shift+4** | Capture an area. Drag a box; Shift keeps it square; arrow keys move the cursor by one pixel. Press **Space** to switch to window mode. |
| **Alt+Shift+3** | Capture the full screen under the cursor. |
| **Alt+Shift+6** | Capture a window (with a soft shadow, which you can turn off in Settings). |
| **Alt+Shift+7** | Capture the last area again. |
| **Alt+Shift+5** | Record the screen, an area or a window. |
| **Alt+Shift+2** | Copy text from an area (OCR). |
| **Alt+Shift+C** | Pick a color from the screen. |

Every screenshot is copied to the clipboard and announced: click the notice to edit it, or use **Copy**, **Pin** or **Save** (unsaved ones stay in **Recent** for a day).
Saved screenshots go to `Pictures/Screenshots` and recordings to `Videos/Screencasts` (Windows: `Videos/Screen Recordings`, macOS: Desktop).
First launch asks for capture access and turns on **Open at login**.

You can also start captures from the menu-bar (tray) icon, the Home window, or the command line: `snaptern area`, `snaptern screen --delay 5`, `snaptern record`.
On GNOME and KDE (Wayland) the desktop asks once to allow screenshots and to confirm the shortcuts: confirm while Snaptern is in front.
If shortcuts don't work there, use **Set Up Shortcuts** or **Open System Settings** in **Settings › Shortcuts**.
The Home window shows an image you copied elsewhere: click **Edit** or press **Ctrl+V** (⌘V) to mark it up, or run `snaptern paste`.
Quit from the tray or with **Ctrl+Q** (⌘Q).

While selecting, a magnifier shows the pixels under the cursor and the selection size. With **Quick markup** chosen in Settings, a toolbar then lets you draw quick marks (Cmd+Z undoes) and **Copy** (Enter), **Save**, **Edit**, **Pin**, **Copy text** or **Record** that area.
**Scrolling capture** (Home or tray, not on Wayland) captures a long page while you scroll it.

## Edit an image

Pick a tool from the toolbar or press its letter; hover a tool for a description, keep hovering for an animated preview.
Text in the image is recognized automatically: drag over it to select and copy it, double-click a line to edit it.
Snaptern is also an image viewer: open one or more images and use ← / → to move through them and the rest of the folder.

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
**Backdrop** adds a wallpaper, gradient, color or picture background, padding, corners, inset and shadow.
**Color** shows the picked color as HEX, RGB, HSL and OKLCH and checks contrast (WCAG and APCA).
Paste or drop another image to combine screenshots on one canvas.

- **Copy text** recognizes text (English and European languages; Chinese, Japanese and Korean with extra models), finds QR codes, and can black out emails, phone numbers and card numbers for you.
- **Remove background** cuts out the subject.
- **Pin** keeps a screenshot floating above other windows. Scroll to resize it and press Esc to close it.

Cmd+Z undoes, Cmd+C copies, Cmd+S saves, and Shift+Cmd+S saves a `.snaptern` project that stays editable later.

## Edit a recording

When a recording stops, it opens in the video editor.
Drag the yellow handles to trim it.
Mark a range with **I** and **O**, then press **X** to cut it out.
Add arrows, boxes, text or blur and drag their timeline bars to set when they show.
The inspector adds a **Backdrop**, **Zoom** (on the zoom lane, or **Add zooms from clicks**) and a smooth **Cursor** with click effects.
**Export** saves MP4, WebM or GIF at the original size or smaller (4K, 1080p, 720p).
Plain trims save instantly without quality loss.

## Nearby sharing

Snaptern sends and receives files over your Wi-Fi network with Google's **Quick Share**, so it works with Android phones and tablets, Chromebooks and Windows PCs that have Quick Share.
Nothing goes through the internet and no account is needed.

**Send.** Click **Share Nearby** in the editor toolbar, **Share…** after a video export, or the share button on a recent capture in Home.
Devices appear as they are found.
Click one, check that both screens show the same PIN, and wait for the other person to accept.
The other device must be on the same Wi-Fi network and visible: on Android, open Quick Share (swipe down, Quick Share, or choose Quick Share in any share menu) and set it to *Everyone*.
Snaptern can't wake a phone over Bluetooth yet, so a phone whose Quick Share screen is closed may not appear.

**Receive.** Turn on **Receive from Nearby Devices** in the tray menu, or choose **10 Minutes** or **Always** in Settings › Sharing.
"10 Minutes" turns itself off; "Always" stays on while Snaptern runs.
When someone sends you files, a small window shows who it is, the file names and sizes, and a PIN to compare.
Accepted files go to Downloads (or the folder set in Settings › Sharing), and images and videos open in Snaptern if **Open received images and videos** is on.
Only people on your network can see this computer, and nobody can send anything without your Accept.

**AirDrop.**
On a Mac, **AirDrop…** in the Share Nearby window opens the system's AirDrop window; files sent to your Mac arrive in Downloads as usual.
On Linux, AirDrop needs [OpenDrop](https://github.com/seemoo-lab/opendrop) and the OWL driver on a Wi-Fi card that supports monitor mode and frame injection; when both are running, Apple devices appear in the Share Nearby list.
On Windows AirDrop isn't possible.

## Settings

Settings (Home window or tray) set folders, file names, image format, what happens after a capture, delay, cursor, shadow, shortcuts, recording, OCR languages, nearby sharing and the daily check for a new version (never installed automatically).
Extra recognition models go into the `models` folder shown there.
Snaptern is free software under the GNU GPL v3.
