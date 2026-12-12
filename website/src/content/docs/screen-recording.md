---
title: Record your screen
sidebarLabel: Screen recording
description: Record the screen, a window or an area with Snaptern, with microphone, system audio, webcam, clicks and keyboard shortcuts, then pause, resume or delete.
section: Using Snaptern
order: 14
---

![Choosing an area to record](../../assets/screens/overlay-record.png)

Press **Alt+Shift+5** (⌥⇧5), or choose **Record Screen** in the tray menu or on the Home window, then drag an area, click a window, or press Return for the full screen.
Esc cancels.
During any area capture, the **Record** switch in the bottom bar turns the selection into a recording.

Before you select, the bottom bar shows whether the microphone, system audio and webcam are on (**Mic On**, **Sound On**, **Camera On**); click one to switch it off or on.
Under a selection, the same switches sit next to **Show Clicks**, with **Full Screen** to record the whole display and **Record** (Return) to record the area.
Your choices are kept for the next recording.

A 3-second countdown follows; press Esc or click it to cancel.
Started from the Home window, the countdown uses the **Delay** chosen there, and **Off** starts at once; `snaptern record --delay 0` skips it too.
With the camera on, recording starts as soon as the webcam is ready.

## While recording

![Recording controls with time, pause and stop](../../assets/screens/recording-hud.png)

The recording controls show the elapsed time and let you **Pause**, **Resume**, **Stop and Edit** or **Delete Recording**.
Delete asks first; choose **Delete** to throw the recording away or **Keep** to go on.
Pressing **Alt+Shift+5** again or choosing **Stop Recording** in the tray menu also stops.
When you stop, the recording opens in the [video editor](../../docs/video-editor/).

On macOS and Windows the controls are kept out of the recording itself.
On Linux they sit next to the recorded area or on another display, and stay hidden when they would end up in the video; the countdown then tells you how to stop.

Recordings are saved as MP4 in the recordings folder: `Videos/Screencasts` on Linux, `Videos\Screen Recordings` on Windows, the Desktop on macOS.
The folder and the file name are set in **Settings › Saving**.

## Recording settings

![Recording settings: frame rate, mouse pointer, camera, audio](../../assets/screens/settings-recording.png)

Set these in **Settings › Recording**:

| Setting | Options |
|---|---|
| **Frame rate** | 30 or 60 fps |
| **Mouse pointer** | **Editable** (recorded separately, so the editor can restyle, smooth or hide it), **In video** or **Hidden** |
| **Show mouse clicks** | Draws a ripple where you click; you can turn it on or off for each video in the editor |
| **Record camera** | Records your webcam too; the editor shows it as a bubble you can move, resize or hide. Shown when a webcam is found |
| **Record keyboard shortcuts** | Shows shortcuts like Ctrl+S on screen; only key combinations and keys like Return are kept, never what you type |
| **Default look** | The backdrop, cursor and motion new recordings open with, saved with **Use for New Recordings** in the video editor; **Remove** clears it |
| **Microphone** | Records your voice |
| **System audio** | Records the sound played by this computer |

Some of these depend on the system:

- **System audio** uses PipeWire or PulseAudio on Linux, ScreenCaptureKit on macOS, and WASAPI on Windows. When both audio sources are enabled, the recording keeps a mix for playback and an individual track for each source.
- **Microphone** asks for permission on macOS and Windows the first time. If the system gives Snaptern only silence, a message during the recording tells you where to allow it.
- **Record keyboard shortcuts** works on Linux with X11.
- On Wayland, your desktop asks which screen to share, windows can't be picked, and the recording controls stay hidden; stop with the shortcut or the tray icon.
- On Wayland, **Editable** needs a desktop that reports the pointer separately; otherwise the pointer is drawn into the video.
  Clicks are recorded only then, and only if your account may read the mouse (usually through the `input` group); the **Show mouse clicks** switch isn't shown there.

Recording needs FFmpeg, which is bundled with the release packages.
