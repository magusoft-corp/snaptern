# Headless GNOME test harness

Runs a real GNOME Shell (headless, virtual monitor) with its own D-Bus session, home
folder and xdg-desktop-portal, so Wayland-only behaviour (portal permissions, global
shortcuts, clipboard) can be tested without touching the desktop you work on.

```bash
scripts/gnome-headless/run.sh target/debug/snaptern scripts/gnome-headless/scenario-paste.sh
```

- `run.sh BIN SCENARIO` starts the session and runs `SCENARIO` inside it with `BIN`,
  `S` (output dir), `press` (key chords via a persistent Mutter RemoteDesktop keyboard)
  and `PERM` (permission-store lookup) available.
- `rd.py` — persistent virtual keyboard (evdev keycodes from a FIFO); `keys.py` one-shot.
- `press_button.py NAME` — presses a Snaptern button through AT-SPI (accessibility).
- `gtkread.py` — focused GTK 4 app printing the clipboard's mime types.

Notes: the shell starts in the Activities overview (closed by `run.sh`); a window only
has keyboard focus while a virtual keyboard exists (hence the persistent `rd.py`);
GNOME's access dialogs default to Deny (Tab, Enter to allow).
