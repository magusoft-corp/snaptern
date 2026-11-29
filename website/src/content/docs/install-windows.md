---
title: Install Snaptern on Windows
sidebarLabel: Install on Windows
description: Download and install Snaptern on Windows 10 22H2 or Windows 11, on x64 and ARM64, with the MSI installer or the portable zip.
section: Getting started
order: 3
---

Snaptern runs on **Windows 10 22H2** and **Windows 11**, on x64 and ARM64.

## Download

Open the [latest release](https://github.com/magusoft-corp/snaptern/releases/latest) on GitHub and pick a package for your processor (`x64` or `arm64`):

| Package | Use it when |
|---|---|
| `.msi` installer | You want Snaptern in the Start menu, installed to `C:\Program Files\Snaptern`. |
| Portable `.zip` | You want to run Snaptern from any folder without installing it. |

## First launch

The packages are not yet signed with a paid certificate, so Windows SmartScreen may warn you.
Choose **More info › Run anyway**.
The first launch turns on **Open at login**, which you can change in Settings.

## Where things are saved

- Screenshots: `Pictures\Screenshots`.
- Recordings: `Videos\Screen Recordings`.

You can change both folders in [Settings](../../docs/settings/).

## Command-line tools

`snaptern-cli.exe` and `snaptern-mcp.exe` are in `C:\Program Files\Snaptern` (MSI) or next to `snaptern.exe` (portable zip).
See [Automation](../../docs/automation/).
