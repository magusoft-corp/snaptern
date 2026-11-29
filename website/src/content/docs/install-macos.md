---
title: Install Snaptern on macOS
sidebarLabel: Install on macOS
description: Download and install Snaptern on macOS 13 or later, on Apple silicon and Intel Macs, and allow Screen Recording access.
section: Getting started
order: 2
---

Snaptern runs on **macOS 13 Ventura or later**, on Apple silicon and Intel Macs.

## Download

1. Open the [latest release](https://github.com/magusoft-corp/snaptern/releases/latest) on GitHub.
2. Download the `.dmg` for your Mac: `arm64` for Apple silicon, `x64` for Intel (a `.zip` of the app is there too).
3. Open the `.dmg` and drag **Snaptern** to **Applications**.

## First launch

The package is not yet notarized or signed with a paid Apple certificate.
The first time, **right-click** Snaptern in Applications and choose **Open**, then confirm.

Snaptern then asks for **Screen Recording** access.
Allow it in **System Settings › Privacy & Security › Screen Recording**; macOS may ask you to restart Snaptern afterwards.
The first launch also turns on **Open at login**, which you can change in Settings.

## Where things are saved

- Screenshots: `Pictures/Screenshots`.
- Recordings: the Desktop.

You can change both folders in [Settings](../../docs/settings/).

## Command-line tools

The app bundle also contains the automation tools:
`/Applications/Snaptern.app/Contents/MacOS/snaptern-cli` and `…/snaptern-mcp`.
See [Automation](../../docs/automation/).
