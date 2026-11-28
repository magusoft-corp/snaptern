#!/bin/bash
# Usage: run.sh BIN SCENARIO — see README.md.
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
BIN=$(realpath "$1"); SCENARIO=$(realpath "$2")
S=${OUT:-$(mktemp -d /tmp/snaptern-gnome.XXXX)}; mkdir -p "$S/home"
R=$(mktemp -d /tmp/snrt.XXXX)   # short: Wayland socket paths are limited to 108 bytes
export S BIN HERE
exec env -u DISPLAY -u WAYLAND_DISPLAY -u XAUTHORITY HOME="$S/home" XDG_RUNTIME_DIR="$R" \
    XDG_CONFIG_HOME="$S/home/.config" XDG_DATA_HOME="$S/home/.local/share" XDG_CACHE_HOME="$S/home/.cache" \
    XDG_CURRENT_DESKTOP=GNOME XDG_SESSION_TYPE=wayland \
    dbus-run-session -- bash -c '
        chmod 700 "$XDG_RUNTIME_DIR"
        mkdir -p "$HOME/.config/snaptern"
        echo "{\"version\":2,\"onboarded\":true}" > "$HOME/.config/snaptern/settings.json"
        gnome-shell --headless --wayland --virtual-monitor 1280x800 --wayland-display wayland-snap > "$S/shell.log" 2>&1 &
        for i in $(seq 1 40); do [ -S "$XDG_RUNTIME_DIR/wayland-snap" ] && break; sleep 0.5; done; sleep 4
        gdbus call --session -d org.gnome.Shell -o /org/gnome/Shell -m org.freedesktop.DBus.Properties.Set org.gnome.Shell OverviewActive "<false>" >/dev/null
        gsettings set org.gnome.desktop.interface toolkit-accessibility true
        export WAYLAND_DISPLAY=wayland-snap
        export DISPLAY=$(grep -o "Using public X11 display :[0-9]*" "$S/shell.log" | grep -o ":[0-9]*" | head -1)
        export XAUTHORITY=$(ls "$XDG_RUNTIME_DIR"/.mutter-Xwaylandauth.* 2>/dev/null | head -1)
        mkfifo "$S/rd.fifo"; (/usr/bin/python3 "$HERE/rd.py" "$S/rd.fifo" > "$S/rd.log" 2>&1 &); exec 7>"$S/rd.fifo"; sleep 1
        press() { echo "$*" >&7; sleep 0.6; }
        PERM() { gdbus call --session -d org.freedesktop.impl.portal.PermissionStore -o /org/freedesktop/impl/portal/PermissionStore -m org.freedesktop.impl.portal.PermissionStore.Lookup "$1" "$1" 2>&1; }
        export -f press PERM
        export SNAPTERN_LOG="$S/app.log" SNAPTERN_LOG_LEVEL=debug SNAPTERN_WRITE_DESKTOP_ENTRY=1 USER=snaptern-headless
        source "$0"
        echo quit >&7
        pkill -P $$; true
    ' "$SCENARIO"
