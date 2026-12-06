---
title: Install Snaptern on Linux
sidebarLabel: Install on Linux
description: Download and run Snaptern on Linux (glibc 2.35 or later, x64 and aarch64) as an AppImage or tar.gz, on X11 and on GNOME or KDE Wayland.
section: Getting started
order: 4
---

Snaptern runs on Linux distributions with **glibc 2.35 or later**, on x64 and aarch64, under X11 and Wayland.

## Download

Open the [latest release](https://github.com/magusoft-corp/snaptern/releases/latest) on GitHub and pick a package for your processor (`x64` or `arm64`):

| Package | Use it when |
|---|---|
| `.AppImage` | You want a single file to download and run. |
| `.tar.gz` | You want a plain folder, for example to use the [command-line tools](../../docs/automation/). |

To run the AppImage, make it executable and start it:

```bash
chmod +x Snaptern-*.AppImage
./Snaptern-*.AppImage
```

The welcome window lists the shortcuts and has an **Open at login** switch, on by default, which you can change later in **Settings › General**.

Snaptern lives in the system tray.
GNOME shows tray icons only with an AppIndicator extension; without one, start Snaptern again to open its Home window, and quit from the power button in Settings.

## Wayland

On GNOME and KDE (Wayland) the desktop asks once to allow screenshots and to confirm the global shortcuts.
Confirm while a Snaptern window is in front.
If the shortcuts don't work, use **Set Up Shortcuts…** or **Open System Settings** in **Settings › Shortcuts**.
Desktops without global shortcuts for apps, such as GNOME before version 48, need custom shortcuts that run commands like `snaptern area`.
**Manual setup** in **Settings › Shortcuts** lists them, and on GNOME **Add as Custom Shortcuts** creates them for you.

Wayland limits what apps can see and where they can place windows, so some features are missing there:

- Scrolling capture and window capture.
- The mouse pointer in screenshots, and keyboard shortcuts in recordings.
- Visible recording controls; stop a recording with the shortcut or the tray icon.

Full-screen captures use the primary display, and your desktop asks which screen to share when you record.
An editable pointer and clicks in recordings need a desktop that reports the pointer separately, and clicks also need read access to the mouse (usually through the `input` group).

## Where things are saved

- Screenshots: `Pictures/Screenshots`.
- Recordings: `Videos/Screencasts`.

You can change both folders in [Settings](../../docs/settings/).

## Updates

Snaptern updates itself: when a new version is ready, choose **Restart to Update** or **Install on Quit** (see [Settings](../../docs/settings/)).
The AppImage file or the tar.gz folder is replaced, so keep it where your account can change it.

## Build from source

```bash
# install the dependencies listed in scripts/install-linux-deps.sh first
scripts/fetch-models.sh lite ~/.local/share/snaptern/models              # optional: OCR and background removal
scripts/fetch-onnxruntime.sh "$(uname -m)-unknown-linux-gnu" ~/.local/share/snaptern/onnxruntime   # needed by the models
cargo run -p snaptern --release
```

The models and ONNX Runtime go into Snaptern's data folder, where every build finds them.
FFmpeg must be on `PATH` (or next to the binary) for recording and video export.
