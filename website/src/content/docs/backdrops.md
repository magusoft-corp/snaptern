---
title: Backdrops for screenshots and recordings
sidebarLabel: Backdrops
description: Frame screenshots and screen recordings in Snaptern with wallpapers, gradients, colors or pictures, plus padding, rounded corners, inset, shadow and aspect ratio.
section: Using Snaptern
order: 13
---

![Backdrop inspector with wallpaper presets, padding, corners and shadow](../../assets/screens/editor-backdrop-wallpaper.png)

A backdrop turns a plain screenshot into a polished graphic for docs, slides or social posts.
Turn on **Backdrop** in the image editor's inspector, or in the **Backdrop** tab of the video editor.

## Background

| Tab | What it is |
|---|---|
| **Wallpaper** | 24 built-in wallpapers in six styles, light and dark |
| **Gradient** | Two-color gradients and mesh gradients; **Shuffle** rearranges a mesh gradient |
| **Color** | One of 12 solid colors |
| **Image** | A picture of your own (**Choose…**) or your desktop wallpaper (**Desktop**), scaled to cover |

Pictures you choose are kept in the Backdrops folder and stay in the **Image** tab.

## Frame

- **Padding** around the screenshot; in a recording, as a percentage of its shorter side.
- **Corners** rounds the screenshot.
- **Inset** adds a margin in the screenshot's edge color between it and its rounded frame.
- **Shadow** sets the strength of the drop shadow; **Shadow options** adds its **Softness** and **Distance**.
- **Blur** softens a wallpaper or picture background.
- **Aspect** extends the background to a fixed ratio: 16:9, 9:16, 1:1, 4:3, 3:4, 4:5 or 3:2 (**Auto** keeps the screenshot's own).

In a recording, zooms magnify only the video and keep the backdrop still; set **Zoom into** to **Whole frame** in the **Zoom** tab to zoom the backdrop too.

**Use for New Screenshots** (or **Use for New Recordings** in the video editor) makes the current look the default; for recordings, the default also keeps the cursor and motion settings.
A picture background can't be the default yet.
To go back to no default, click **Remove** next to **Default backdrop** in **Settings › Capture** or **Default look** in **Settings › Recording**.

The same backdrops are available from the command line and to AI agents; see [the spec format](../../docs/spec-format/).
