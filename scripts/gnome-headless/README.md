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
- `atspi_dump.py [APP]` — prints the accessibility tree (windows, buttons, labels), e.g.
  `atspi_dump.py global-shortcuts-provider` for GNOME's "Add Keyboard Shortcuts" dialog.

Scenarios (each prints `PASS`/`FAIL` lines; run with `2>/dev/null` to hide session noise):

| Scenario | Checks |
|---|---|
| `scenario-paste.sh` | Ctrl+V on Home opens a copied image |
| `scenario-shortcuts-fresh.sh` | nothing approved: Home opens GNOME's dialog, Alt+A adds, Alt+Shift+4 fires |
| `scenario-shortcuts-approved.sh` | approved in dconf, `--background`: binds with no dialog, Alt+Shift+4 fires |
| `scenario-shortcuts-settings.sh` | `--background` + `snaptern settings`: cancel, status line, Set Up Shortcuts…, Add |
| `scenario-shortcuts-cancel.sh` | after a cancel the dialog doesn't come back by itself, only via Set Up |
| `scenario-shortcuts-conflict.sh` | GNOME's screenshot shortcut takes Alt+Shift+4: warning in log and Settings, Free Shortcut rebinds without restart or dialog |
| `scenario-shortcuts-conflict-freed.sh` | the colliding GNOME binding is reset while Snaptern runs: it binds again, Alt+Shift+4 fires |
| `scenario-update.sh` | a local fake release feed with a newer version: the check finds it and a desktop notification is sent |
| `scenario-update-install.sh` | (`OTA_TARBALL=<release tar.gz>`) an installed tar.gz folder downloads 9.9.9 in the background, Restart to Update swaps the folder and opens the new version |

Notes: the shell starts in the Activities overview (closed by `run.sh`); a window only
has keyboard focus while a virtual keyboard exists (hence the persistent `rd.py`);
GNOME's access dialogs default to Deny (Tab, Enter to allow). GNOME's global-shortcuts
dialog comes from `gnome-control-center-global-shortcuts-provider` (GTK): Alt+A adds,
Alt+C cancels; it is shown only while the requesting app has focus.
