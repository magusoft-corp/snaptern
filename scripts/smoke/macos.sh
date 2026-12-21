#!/bin/bash
# Smoke test of the macOS package (run on a GitHub macOS runner with Snaptern.app copied
# to /Applications). Exercises first launch, launch at login, Finder "Open With" and
# capture → clipboard → corner card → editor (when the runner allows screen capture).
set -u
out=${RUNNER_TEMP:-/tmp}/smoke
mkdir -p "$out"
app=/Applications/Snaptern.app
exe=$app/Contents/MacOS/snaptern
log=$out/snaptern.log
export SNAPTERN_LOG=$log SNAPTERN_CONFIG_DIR=$out/config SNAPTERN_DATA_DIR=$out/data SNAPTERN_CACHE_DIR=$out/cache
envs=(--env "SNAPTERN_LOG=$log" --env "SNAPTERN_CONFIG_DIR=$out/config" --env "SNAPTERN_DATA_DIR=$out/data" --env "SNAPTERN_CACHE_DIR=$out/cache")
failures=()

check() { if [ "$1" = 0 ]; then echo "PASS  $2"; else echo "FAIL  $2"; failures+=("$2"); fi; }
wait_log() { for _ in $(seq 1 ${2:-120}); do grep -E "$1" "$log" 2>/dev/null | tail -1 | grep . && return 0; sleep 0.25; done; return 1; }
shot() { screencapture -x "$out/$1.png" 2>/dev/null || true; }
windows() { osascript -e 'tell application "System Events" to get name of every window of (every process whose name is "snaptern")' 2>/dev/null; }
click_at() { cliclick "c:$1,$2"; }

mkdir -p "$out/images"
python3 - "$out/images" <<'PY'
import sys, zlib, struct
def png(path, shade):
    w, h = 640, 400
    raw = b"".join(b"\0" + bytes([shade, 255 - shade, 200]) * w for _ in range(h))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
    open(path, "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))
for i in (1, 2):
    png(f"{sys.argv[1]}/image{i}.png", 60 * i)
PY

# --- 1. Bundle declares image documents.
/usr/libexec/PlistBuddy -c 'Print :CFBundleDocumentTypes:0:LSItemContentTypes' "$app/Contents/Info.plist" | grep -q public.png
check $? "Info.plist registers PNG documents"
for key in NSCameraUsageDescription NSMicrophoneUsageDescription NSScreenCaptureUsageDescription; do
    /usr/libexec/PlistBuddy -c "Print :$key" "$app/Contents/Info.plist" >/dev/null 2>&1
    check $? "Info.plist has $key"
done

# --- 2. First launch: welcome window; Get Started registers the launch agent.
rm -f ~/Library/LaunchAgents/Snaptern.plist
open -n "${envs[@]}" "$app"
line=$(wait_log 'welcome window shown')
check $? "welcome window shown on first launch ($line)"
sleep 2; shot 1-welcome
# "welcome window shown at X,Y size WxH" (logical points; frame origin, 28 pt title bar).
# Press the button through accessibility; fall back to a click at its position.
if ! osascript -e 'tell application "System Events" to tell process "snaptern" to click button "Get Started" of window 1' 2>"$out/ax.err"; then
    echo "NOTE  accessibility click unavailable ($(cat "$out/ax.err")); clicking by position"
    read -r x y w h <<<"$(sed -E 's/.*at (-?[0-9.]+),(-?[0-9.]+) size ([0-9.]+)x([0-9.]+).*/\1 \2 \3 \4/' <<<"$line")"
    click_at "$(printf '%.0f' "$(echo "$x + $w - 75" | bc)")" "$(printf '%.0f' "$(echo "$y + 28 + $h - 34" | bc)")"
fi
wait_log 'login item registered' 40 >/dev/null
check $? "Get Started registered the login item"
test -f ~/Library/LaunchAgents/Snaptern.plist
check $? "launch agent plist exists"
grep -q '"onboarded": true' "$out/config/settings.json"; check $? "settings: onboarded"
grep -q '"launch_at_login": true' "$out/config/settings.json"; check $? "settings: launch at login"
grep -q '"capture_area": "Alt+Shift+4"' "$out/config/settings.json"; check $? "settings: Alt+Shift shortcuts"
grep -q "\"save_dir\": \"$HOME/Desktop\"" "$out/config/settings.json"; check $? "settings: screenshots on the Desktop"
sleep 1; shot 2-home

# --- 3. Finder: open an image with Snaptern (Apple Event, not argv).
open -a "$app" "$out/images/image1.png"
wait_log 'Finder asked to open 1 file' >/dev/null
check $? "Finder open event received"
wait_log 'opening 1 file\(s\)' >/dev/null
check $? "image opened in the viewer"
sleep 3; shot 3-viewer
echo "windows: $(windows)"

# --- 4. Capture → clipboard → card → editor.
"$exe" screen
if card=$(wait_log 'capture card shown' 40); then
    check 0 "capture card shown ($card)"
    sleep 1; shot 4-capture-card
    osascript -e 'clipboard info' | grep -q PNGf
    check $? "screenshot is on the clipboard"
    read -r cx cy cw ch <<<"$(sed -E 's/.*at (-?[0-9.]+),(-?[0-9.]+) size ([0-9.]+)x([0-9.]+).*/\1 \2 \3 \4/' <<<"$card")"
    click_at "$(printf '%.0f' "$(echo "$cx + 60" | bc)")" "$(printf '%.0f' "$(echo "$cy + $ch / 2" | bc)")"
    wait_log 'notification [0-9]+ activated: default' >/dev/null
    check $? "card click opened the editor"
    sleep 2; shot 5-editor-from-card
    echo "windows: $(windows)"
else
    echo "NOTE  capture did not run (screen-recording permission is not granted on this runner)"
    grep -i "capture failed\|permission" "$log" | tail -3
    shot 4-permission
fi

# --- 5. AI agents: CLI and MCP against the viewer window, no dialog, JSON paths. Without
# screen-recording permission they must fail fast with permission_required instead.
agent() {
    local t0; t0=$(python3 -c 'import time; print(time.time())')
    "$exe" "$@" > "$out/agent.out" 2>/dev/null; code=$?
    secs=$(python3 -c "import time; print(round(time.time() - $t0, 2))")
    body=$(tail -1 "$out/agent.out")
}
field() { python3 -c "import json,sys; d=json.loads(sys.argv[1] or '{}'); print(eval(sys.argv[2], {}, {'d': d}))" "$body" "$1" 2>/dev/null; }
# Agents never capture Snaptern's own windows: use a Finder window of the test folder.
open "$out/images"; sleep 2
agent targets --json
bounds=$(field "next((w['bounds'] for w in d.get('windows', []) if w['title'] == 'images'), '')")
agent window --target 'window:^images$' --out "$out/agent-window.png" --no-editor --json
if [ "$code" = 3 ]; then
    check $([ "$(field "d['error']['code']")" = permission_required ] && python3 -c "exit($secs >= 2)"; echo $?) \
        "agent: no screen-recording permission → permission_required in $secs s ($body)"
else
    check $([ -n "$bounds" ]; echo $?) "agent: targets lists the Finder window"
    check $([ "$code" = 0 ] && [ -s "$out/agent-window.png" ]; echo $?) "agent: window screenshot ($body)"
    check $(python3 -c "exit($secs >= 2)"; echo $?) "agent: screenshot returned in $secs s"
    agent record start --target 'window:^images$' --out "$out/agent.mp4" --fps 30 --show-clicks --max 8s --json
    check $([ "$code" = 0 ]; echo $?) "agent: record start ($body)"
    check $(python3 -c "exit($secs >= 2)"; echo $?) "agent: record start returned in $secs s"
    if [ -n "$bounds" ]; then
        read -r bx by bw bh <<<"$(tr -d '[],' <<<"$bounds")"
        sleep 2; cliclick "c:$((bx + bw * 3 / 10)),$((by + bh * 6 / 10))"
        sleep 3; cliclick "c:$((bx + bw * 7 / 10)),$((by + bh * 6 / 10))"
    fi
    sleep 5
    agent record stop --json
    check $([ "$code" = 0 ] && [ -s "$out/agent.mp4" ]; echo $?) "agent: record stop ($body)"
    check $(python3 -c "exit($secs >= 2)"; echo $?) "agent: record stop returned in $secs s"
    dur=$(field "d['duration']")
    check $(python3 -c "exit(not 7 <= $dur <= 9)"; echo $?) "agent: recording is $dur s (max 8 s)"
fi
agent window --target "window:no such window 123" --json
check $([ "$code" = 4 ] || [ "$code" = 3 ]; echo $?) "agent: unknown window fails at once (exit $code)"
tools=$(printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"1"}}}' \
    '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' | "$exe" mcp 2>/dev/null | tail -1)
grep -q '"record_start"' <<<"$tools"; check $? "agent: snaptern mcp lists the agent tools"

pkill -x snaptern
echo "--- log"; cat "$log"
if [ ${#failures[@]} -gt 0 ]; then printf 'FAILED: %s\n' "${failures[@]}"; exit 1; fi
