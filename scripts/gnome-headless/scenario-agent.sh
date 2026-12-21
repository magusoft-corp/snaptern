# AI agents without a human at the keyboard (GNOME Wayland):
# 1. the user runs `snaptern grant` once (installs the GNOME Shell helper) and logs in again;
# 2. an agent (MCP over stdio, like Claude Code, plus the CLI) screenshots a named Chrome
#    window and records it for 15 s with click highlights, with no dialog and no click by
#    anyone; every answer is a JSON path within 2 s of finishing.
pipewire > "$S/pipewire.log" 2>&1 &
wireplumber > "$S/wireplumber.log" 2>&1 &
sleep 2
export SNAPTERN_OUTPUT_DIR="$S/out" SNAPTERN_NO_GLOBAL_SHORTCUTS=1
mkdir -p "$S/out"
unset DISPLAY XAUTHORITY

# PIDs of processes named NAME started in this test session (its own XDG_RUNTIME_DIR), so
# nothing of the real desktop is ever touched.
ours() {
    for pid in $(pgrep -x "$1"); do
        tr '\0' '\n' < "/proc/$pid/environ" 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && echo "$pid"
    done
}
stop_ours() { for pid in $(ours "$1"); do kill "$pid"; done; sleep 1; }

restart_shell() {
    stop_ours gnome-shell; sleep 1
    gnome-shell --headless --wayland --virtual-monitor 1280x800 --wayland-display wayland-snap > "$S/shell2.log" 2>&1 &
    for i in $(seq 1 40); do [ -S "$XDG_RUNTIME_DIR/wayland-snap" ] && break; sleep 0.5; done; sleep 4
    gdbus call --session -d org.gnome.Shell -o /org/gnome/Shell -m org.freedesktop.DBus.Properties.Set org.gnome.Shell OverviewActive "<false>" >/dev/null
}

# Before the grant an agent gets a fast, explained refusal instead of a dialog.
start=$(date +%s.%N)
out=$("$BIN" window --target 'window:"anything"' --json); code=$?
took=$(echo "$(date +%s.%N) - $start" | bc)
echo "before grant: exit $code $out (${took}s)"
[ "$code" = 3 ] && echo "$out" | grep -q permission_required && echo "PASS no grant → permission_required, exit 3"

# The one user grant.
"$BIN" grant | tee "$S/grant.out"
grep -q "log out and back in" "$S/grant.out" && echo "PASS grant installs the GNOME Shell helper (needs a new login)"
stop_ours snaptern
restart_shell                                   # = logging out and back in
stop_ours snaptern
"$BIN" doctor | grep -E "wayland access|running app"

cat > "$S/page.html" <<'HTML'
<!doctype html><title>Snaptern E2E Test</title>
<style>body{margin:0;height:100vh;display:flex;flex-direction:column;justify-content:center;
background:#f4f6fb;font:24px sans-serif}.row{display:flex;justify-content:space-around}
button{width:22%;height:120px;font-size:24px;border-radius:14px;border:0;background:#3366ff;color:#fff}
p{text-align:center}</style>
<div class="row"><button>One</button><button>Two</button><button>Three</button></div>
<p>Password <input type="password" value="hunter2hunter2"></p>
<script>
let clicks = 0, pos = "";
const show = () => document.title = `Snaptern E2E Test · ${clicks} clicks · ${pos}`;
document.onmousemove = e => { pos = `${e.clientX},${e.clientY}`; show(); };
for (const b of document.querySelectorAll("button"))
  b.onclick = () => { clicks++; b.textContent = "Clicked"; show(); };
</script>
HTML
google-chrome --ozone-platform=wayland --user-data-dir="$S/chrome" --no-first-run \
    --no-default-browser-check --password-store=basic --disable-gpu --window-size=1000,640 \
    --app="file://$S/page.html" > "$S/chrome.log" 2>&1 &
CHROME=$!
sleep 6

/usr/bin/python3 "$HERE/agent_e2e.py" "$BIN" "$S/out" "Snaptern E2E" 2>&1 | tee "$S/agent.out"

f=$(find "$S/home" -name agent-audit.jsonl | head -1); grep -c "record_start" "$f" 2>/dev/null \
    | grep -q '^[1-9]' && echo "PASS audit log records agent captures"
"$BIN" revoke --json
"$BIN" window --target 'window:"Snaptern E2E"' --json; echo "after revoke: exit $?"
kill $CHROME
stop_ours snaptern
stop_ours pipewire; stop_ours wireplumber
echo "artifacts: $S"
