---
title: Settings
description: Snaptern settings for after-capture actions, updates, capture, recording, folders, file names, image formats, shortcuts, text recognition, AI agents and sharing.
section: Using Snaptern
order: 16
---

![Settings window, General page](../../assets/screens/settings-general.png)

Open Settings from the Home window, the tray menu (**Settings…**) or with `snaptern settings`.
To find a setting, type in the search field at the top of the sidebar (**Cmd+F**, or **Ctrl+F** on Windows and Linux); Return opens the first result.

| Page | What you set there |
|---|---|
| **General** | What happens after a capture (**Show notification**, **Open editor**, **Quick markup**, **Copy only** or **Save only**), **Copy automatically**, **Save automatically**, **Appearance** (System, Light, Dark), **Open at login** and updates |
| **Capture** | **Default delay** (Off, 3, 5 or 10 s), **Include the mouse pointer**, **Window shadow**, **Adjust the area before capturing**, **Remember the last area**, **Show sizes in** points or pixels, **Close the editor after copying** and the **Default backdrop** |
| **Recording** | Frame rate, mouse pointer, mouse clicks, camera, keyboard shortcuts, the **Default look** of new recordings, microphone and system audio (see [Screen recording](../../docs/screen-recording/)) |
| **Saving** | The **Screenshots** and **Recordings** folders, the file name, and the image **Format** and **Quality** |
| **Shortcuts** | Global shortcuts, with conflict warnings and **Restore Defaults**; on Wayland, **Set Up Shortcuts…** and **Open System Settings** |
| **Text & Models** | OCR languages, **Join lines when copying text**, the background removal model and the **Models folder** |
| **AI Agents** | **Set Up** Snaptern in the AI agents found on this computer (see [MCP server](../../docs/mcp-server/)) |
| **Sharing** | Receiving files from nearby devices: **Visible to nearby devices**, **Device name**, **Save received files to** and **Receive with a QR code** (see [Nearby sharing](../../docs/sharing/)) |

The version at the bottom of the sidebar opens **About**, with the license, **GitHub** and **Third-Party Licenses**; a dot on it means an update is waiting.
The power button next to it quits Snaptern.

## File names

![Saving settings with the folders, the file name and the image format](../../assets/screens/settings-saving.png)

In **Settings › Saving**, click **Edit** next to the example names to change the file name template; the examples update as you type.
**Date**, **Time**, **Counter** and the **Insert token** menu add tokens.
The default, `Snaptern {date} at {time}`, gives names like `Snaptern 2026-11-27 at 14.05.09.png`.
Other tokens are `{year}`, `{month}`, `{day}`, `{hour}`, `{minute}`, `{second}`, `{counter}` (001, 002…), `{kind}` (Screenshot or Recording), `{width}` and `{height}`.
When a file with that name exists, Snaptern adds ` (2)`, ` (3)` and so on.

## Image format

**Format** offers PNG, JPEG, WebP, AVIF, HEIC and JPEG XL, with a note on file size and where each opens.
JPEG, AVIF, HEIC and JPEG XL also have a **Quality** slider; JPEG XL is lossless at 100.
JPEG and HEIC don't keep transparency.

## Updates

Snaptern checks GitHub for a new release about 30 seconds after it starts and then once a day.
With **Download automatically** on, it downloads the new version in the background, checks it against the release's SHA-256 checksums and tells you when it is ready.
Then choose **Restart to Update**, or **Install on Quit** to update the next time you quit.
With it off, Snaptern only tells you about the new version: **Update Now** in **Settings › General** or on the Home window downloads it, and **Skip This Version** hides it until a newer one comes out.
**Check Now** checks right away, and **Check automatically** turns the check off.
A copy that can't replace itself, for example in a folder your account can't change, offers **Download** instead.
In a terminal, `snaptern update` installs the latest version, and `snaptern update --check` only checks.

## Models

To add a language or a better background removal model, put its model files into the **Models folder** shown in **Settings › Text & Models** and reopen Snaptern.
See [Text recognition](../../docs/text-recognition/) for the languages.
