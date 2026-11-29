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

## Wayland

On GNOME and KDE (Wayland) the desktop asks once to allow screenshots and to confirm the global shortcuts.
Confirm while Snaptern is in front.
If the shortcuts don't work, use **Set Up Shortcuts** or **Open System Settings** in **Settings › Shortcuts**.

Scrolling capture is not available on Wayland.

## Where things are saved

- Screenshots: `Pictures/Screenshots`.
- Recordings: `Videos/Screencasts`.

You can change both folders in [Settings](../../docs/settings/).

## Build from source

```bash
# install the dependencies listed in scripts/install-linux-deps.sh first
cargo run -p snaptern --release
scripts/fetch-models.sh lite          # optional: OCR and background-removal models
```

FFmpeg must be on `PATH` (or next to the binary) for recording and video export.
