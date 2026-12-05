# Select first, capture on confirm

**Question.** Can the area capture let the user make (and adjust) a selection first, and only create the screenshot when they choose to — the way the system tools do?

**Status.** Option A shipped: **Adjust the area before capturing** (Settings › Capture, on by default).

**Short answer.** Yes, and most of it is cheap.
There are two separate things hiding in "capture on confirm":

1. **When the screenshot is *made*** (saved, copied, opened): today a mouse release in Area mode creates it immediately, unless *Quick markup* is chosen in Settings.
   Moving that to an explicit confirm is a small change to the overlay (option A).
2. **When the pixels are *taken***: today the screen is frozen when the overlay opens (`capture_all_displays` runs before the overlay windows exist).
   Taking them at confirm time instead is possible (options B and C), but costs latency, a second portal call on Wayland, and some platform work.

GNOME — the tool this was compared to — does (1) but not (2): it grabs the screen when Print Screen is pressed and only *saves* when you press the round Capture button.
So option A alone gives the GNOME behaviour.

## What the built-in tools do

| Tool | Pixels taken | Screenshot made | Notes |
|---|---|---|---|
| GNOME Shell (42+) | When Print Screen is pressed (frozen) | On the round **Capture** button, Enter or Space | Selection stays adjustable; popup menus are already in the image (source comment in the UI scaffolding commit); tooltips that vanish on focus loss are lost (gnome-shell#4546). |
| KDE Spectacle, Rectangular Region | When the region UI opens (frozen) | On Enter or double-click inside the selection | "Accept on click-and-release" is an opt-in setting that captures on release instead (bugs.kde.org 392310, 470618). |
| macOS ⌘⇧4 | On release (live) | On release | No adjusting. |
| macOS ⌘⇧5 | On **Capture** (live) | On **Capture** | Toolbar at the bottom; selection is remembered. |
| Windows Snipping Tool (Win+Shift+S) | When the overlay opens (dimmed, frozen) | On release | Closes after one snip. |
| Snaptern today | When the overlay opens (frozen) | On release (Notify, Open Editor, Copy Only, Save Only); on **Copy** etc. with Quick markup | The remembered last area is pre-selected and waits for Return. |

## Options

### A. Confirm step, frozen pixels (recommended)

Releasing the mouse keeps the selection with its handles, the action HUD and the bottom bar; nothing is created yet.
The screenshot is made by **Enter**, **double-click inside the selection**, or the primary HUD button (**Capture**, which runs the chosen After Capture action — notify, editor, copy only, save only).
The HUD's other buttons (Copy, Save, Edit, Pin, Copy Text, Record) stay as shortcuts.

- Matches GNOME and Spectacle exactly; the new selection UI (redraw anywhere, corner handles, move grip, Screen/Window in the bar) was built for this.
- The plumbing exists: `Session::selection_done` already keeps the HUD up for Quick markup, Record and Scroll; Area/Notify just skips it.
- Window mode can stay instant (a click on a window is already an explicit choice), or highlight the window and wait for Enter like GNOME — a detail to decide.
- Setting: **Settings › General › After Selecting an Area: Capture right away / Let me adjust first**, Spectacle-style.
  Default to *Let me adjust first* for new installs; existing users keep *Capture right away* so a habit doesn't break silently.
- Cost: one extra key press or click per screenshot for people who liked release-to-capture — which is why it is a setting.
- Size: roughly a setting, a branch in `selection_done`, a HUD label and double-click handling; a day including tests and screenshots.

### B. Live overlay (macOS ⌘⇧5 style)

The overlay becomes a transparent window over the live desktop (dimming and the selection are drawn on top); the screen is grabbed only on confirm, after the overlay is hidden or excluded from capture.

- Pro: what is captured is what is on screen at that moment — a playing video's current frame, a progress bar, a clock.
- Con: the magnifier and colour readout need pixels; they would have to sample the live screen continuously (expensive, and impossible on Wayland without a screencast session) or be dropped.
- Con: opening the overlay still takes focus, so menus and tooltips close anyway — the main thing people hope "live" will catch. The delay timer already covers that.
- Con: on Wayland, confirm means a portal screenshot after the overlay is unmapped: an extra round trip (typically a few hundred ms) and whatever feedback the compositor shows for a portal screenshot. On X11 without a compositor, transparent windows don't work at all.
- Con: breaks a key decision in `AGENTS.md` (the region overlay shows the frozen screenshot, so the selection is pixel-exact) and the < 150 ms shortcut-to-editor budget.
- Platform notes: transparent borderless windows already work (the recording HUD); macOS and Windows can exclude our own window from capture (Windows `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`, 10 2004+; macOS `NSWindow.sharingType = .none`, to verify with the capture API xcap uses) so no hide/repaint wait is needed there.

### C. Frozen to select, fresh pixels on confirm (hybrid)

Keep the frozen overlay for selecting (pixel-exact, magnifier), but on confirm re-capture just the selected rectangle from the live screen — the trick Window mode already uses (`capture_window_after_overlay` grabs the real window 150 ms after the overlay closes, with the frozen crop as fallback).

- Pro: catches changes made since the overlay opened without losing the magnifier.
- Con: the result can differ from what the user saw and framed (a popup moved, a video advanced) — surprising for a tool sold on pixel-exactness.
- Con: same Wayland round trip as B, plus the hide/repaint wait on Linux.
- Fits best as an opt-in ("Capture what's on screen when I confirm") rather than a default.

## Recommendation

1. Build **A** now, with the setting above. It is the behaviour people know from GNOME and Spectacle, it is cheap, and it reuses the new overlay.
2. Don't build **B**: it loses the magnifier and Wayland reliability for a benefit (menus, tooltips) it can't actually deliver because the overlay takes focus.
3. Keep **C** as a possible later opt-in if someone asks to capture moving content; measure the Wayland portal round trip on GNOME and KDE first.

## Sources

- GNOME Shell screenshot UI scaffolding (menus captured, closed before the grab): <https://mail.gnome.org/archives/commits-list/2022-January/msg10191.html>
- gnome-shell#4546, tooltips lost on focus loss: <https://gitlab.gnome.org/GNOME/gnome-shell/-/issues/4546>
- GNOME screenshot UI and its Capture button: <https://docs.rockylinux.org/desktop/gnome/screenshot/>
- Spectacle confirm by Enter / double-click inside: <https://bugs.kde.org/show_bug.cgi?id=392310>
- Spectacle "Accept on click-and-release": <https://bugs.kde.org/show_bug.cgi?id=470618>
- Apple, screenshots and the ⌘⇧5 toolbar: <https://support.apple.com/en-ke/guide/mac-help/-mh26782/mac>
- Microsoft, Snipping Tool: <https://support.microsoft.com/en-us/windows/use-snipping-tool-to-capture-screenshots-00246869-1843-655f-f220-97299b865f6b>
