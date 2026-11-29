---
title: Record your screen
sidebarLabel: Screen recording
description: Record the screen, a window or an area with Snaptern, with microphone, system audio, webcam and keyboard shortcuts, then pause, resume or discard.
section: Using Snaptern
order: 14
---

![Choosing an area to record](../../assets/screens/overlay-record.png)

Press **Alt+Shift+5** (⌥⇧5), then drag an area, click a window, or press Return for the full screen.
Esc cancels.

## While recording

![Recording controls with time, pause and stop](../../assets/screens/recording-hud.png)

The recording controls show the elapsed time and let you **pause**, **resume**, **stop** or **delete** the recording.
The controls are kept out of the recording itself.
When you stop, the recording opens in the [video editor](../../docs/video-editor/).

Recordings are saved as MP4 in the recordings folder: `Videos/Screencasts` on Linux, `Videos/Screen Recordings` on Windows, the Desktop on macOS.

## Recording settings

![Recording settings: frame rate, mouse pointer, camera, audio](../../assets/screens/settings-recording.png)

Set these in **Settings › Recording**:

| Setting | Options |
|---|---|
| **Frame rate** | 30 or 60 fps |
| **Mouse pointer** | **Editable** (recorded separately, so the editor can restyle, smooth or hide it), **In video** or **Hidden** |
| **Record camera** | Records your webcam too; the editor shows it as a bubble you can move, resize or hide |
| **Record keyboard shortcuts** | Shows shortcuts like Ctrl+S on screen; only key combinations and keys like Return are kept, never what you type |
| **Microphone** | Records your voice |
| **System audio** | Records the sound played by this computer |

Recording needs FFmpeg, which is bundled with the release packages.
