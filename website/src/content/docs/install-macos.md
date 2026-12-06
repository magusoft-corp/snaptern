---
title: Install Snaptern on macOS
sidebarLabel: Install on macOS
description: Download and install Snaptern on macOS 13 or later, on Apple silicon and Intel Macs, and allow screen recording access.
section: Getting started
order: 2
---

Snaptern runs on **macOS 13 Ventura or later**, on Apple silicon and Intel Macs.

## Download

1. Open the [latest release](https://github.com/magusoft-corp/snaptern/releases/latest) on GitHub.
2. Download the `.dmg` for your Mac: `arm64` for Apple silicon, `x64` for Intel (a `.zip` of the app is there too).
3. Open the `.dmg` and drag **Snaptern** to **Applications**.

Start Snaptern from **Applications**, not from the disk image, so it can update itself later.

## First launch

The package is not yet notarized or signed with a paid Apple certificate, so macOS asks you to confirm the first launch.
On macOS 13 and 14, **right-click** Snaptern in Applications and choose **Open**, then confirm.
On macOS 15 and later, open Snaptern once, then click **Open Anyway** in **System Settings › Privacy & Security** and confirm.

The welcome window then asks for screen capture access.
Click **Allow…** and turn on Snaptern in **System Settings › Privacy & Security › Screen & System Audio Recording** (called **Screen Recording** on macOS 13 and 14).
macOS applies the change after a restart, so click **Quit & Reopen**.
The welcome window also lists the shortcuts and has an **Open at login** switch, on by default, which you can change later in **Settings › General**.

macOS asks for microphone access the first time you record your voice.

## Where things are saved

- Screenshots: the Desktop.
- Recordings: the Desktop.

You can change both folders in [Settings](../../docs/settings/).

## Updates

Snaptern updates itself: when a new version is ready, choose **Restart to Update** or **Install on Quit** (see [Settings](../../docs/settings/)).
Because the app isn't signed with a paid certificate, macOS may ask for screen recording access again after an update.

## Command-line tools

The app bundle also contains the automation tools:
`/Applications/Snaptern.app/Contents/MacOS/snaptern-cli` and `…/snaptern-mcp`.
See [Automation](../../docs/automation/).
