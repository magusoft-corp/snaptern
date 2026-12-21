#!/bin/bash
# The agent flow of scenario-agent.sh on X11: a private Xvfb (no window manager needed), a
# private D-Bus and HOME, Chrome's test window, the MCP + CLI checks of agent_e2e.py with
# clicks through XTEST. Usage: x11-agent.sh BIN (set SNAPTERN_FFMPEG etc. as for the others).
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
BIN=$(realpath "$1")
S=${OUT:-$(mktemp -d /tmp/snaptern-x11.XXXX)}; mkdir -p "$S/home" "$S/out"
R=$(mktemp -d /tmp/snrt.XXXX)
export S BIN HERE
exec env -u WAYLAND_DISPLAY -u XAUTHORITY -u DISPLAY HOME="$S/home" XDG_RUNTIME_DIR="$R" \
    XDG_CONFIG_HOME="$S/home/.config" XDG_DATA_HOME="$S/home/.local/share" XDG_CACHE_HOME="$S/home/.cache" \
    XDG_SESSION_TYPE=x11 XDG_CURRENT_DESKTOP=X-Generic \
    dbus-run-session -- bash -c '
        chmod 700 "$XDG_RUNTIME_DIR"
        mkdir -p "$HOME/.config/snaptern"
        echo "{\"version\":2,\"onboarded\":true}" > "$HOME/.config/snaptern/settings.json"
        for n in $(seq 90 120); do [ -e /tmp/.X11-unix/X$n ] || break; done
        Xvfb :$n -screen 0 1280x800x24 -nolisten tcp > "$S/xvfb.log" 2>&1 &
        XVFB=$!
        export DISPLAY=:$n
        for i in $(seq 1 40); do [ -e /tmp/.X11-unix/X$n ] && break; sleep 0.25; done
        export SNAPTERN_LOG="$S/app.log" SNAPTERN_LOG_LEVEL=debug SNAPTERN_OUTPUT_DIR="$S/out" SNAPTERN_NO_GLOBAL_SHORTCUTS=1
        cat > "$S/page.html" <<HTML
<!doctype html><title>Snaptern E2E Test</title>
<style>body{margin:0;height:100vh;display:flex;flex-direction:column;justify-content:center;
background:#f4f6fb;font:24px sans-serif}.row{display:flex;justify-content:space-around}
button{width:22%;height:120px;font-size:24px;border-radius:14px;border:0;background:#3366ff;color:#fff}
p{text-align:center}</style>
<div class="row"><button>One</button><button>Two</button><button>Three</button></div>
<p>Password <input type="password" value="hunter2hunter2"></p>
<script>
let clicks = 0, pos = "";
const show = () => document.title = \`Snaptern E2E Test · \${clicks} clicks · \${pos}\`;
document.onmousemove = e => { pos = \`\${e.clientX},\${e.clientY}\`; show(); };
for (const b of document.querySelectorAll("button"))
  b.onclick = () => { clicks++; b.textContent = "Clicked"; show(); };
</script>
HTML
        google-chrome --ozone-platform=x11 --user-data-dir="$S/chrome" --no-first-run \
            --no-default-browser-check --password-store=basic --disable-gpu \
            --window-position=100,80 --window-size=1000,640 \
            --app="file://$S/page.html" > "$S/chrome.log" 2>&1 &
        CHROME=$!
        sleep 6
        /usr/bin/python3 "$HERE/agent_e2e.py" "$BIN" "$S/out" "Snaptern E2E" 2>&1 | tee "$S/agent.out"
        f=$(find "$HOME" -name agent-audit.jsonl | head -1)
        grep -q record_start "$f" 2>/dev/null && echo "PASS audit log records agent captures"
        kill $CHROME
        for pid in $(pgrep -x snaptern); do
            tr "\\0" "\\n" < /proc/$pid/environ 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && kill $pid
        done
        sleep 1
        pkill -P $$; kill $XVFB 2>/dev/null; true
        echo "artifacts: $S"
    '
