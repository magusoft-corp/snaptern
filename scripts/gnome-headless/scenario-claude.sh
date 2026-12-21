# A real Claude Code session, fresh and sandboxed, uses Snaptern with nobody at the keyboard
# (GNOME Wayland). Needs CLAUDE_BIN (the `claude` binary) and CLAUDE_CREDENTIALS (a
# .credentials.json that is signed in); only its sign-in is copied, and deleted at the end.
# 1. the user runs `snaptern grant` once and logs in again; `snaptern mcp install` registers
#    the server in the new Claude profile;
# 2. `claude -p` lists the windows, screenshots the Chrome test window and records it for
#    15 s with click highlights while a "user" clicks it three times; claude_e2e.py checks
#    the files, the click rings and that each answer came within 2 s.
pipewire > "$S/pipewire.log" 2>&1 &
wireplumber > "$S/wireplumber.log" 2>&1 &
sleep 2
export SNAPTERN_OUTPUT_DIR="$S/out" SNAPTERN_NO_GLOBAL_SHORTCUTS=1 DISABLE_AUTOUPDATER=1
mkdir -p "$S/out"
unset DISPLAY XAUTHORITY

ours() {
    for pid in $(pgrep -x "$1"); do
        tr '\0' '\n' < "/proc/$pid/environ" 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" && echo "$pid"
    done
}
stop_ours() { for pid in $(ours "$1"); do kill "$pid"; done; sleep 1; }

# A brand-new Claude Code profile with nothing but the sign-in.
export CLAUDE_CONFIG_DIR="$S/claude"
mkdir -p "$CLAUDE_CONFIG_DIR"; chmod 700 "$CLAUDE_CONFIG_DIR"
(umask 077; /usr/bin/python3 -c 'import json,sys; d=json.load(open(sys.argv[1]));
json.dump({"claudeAiOauth": d["claudeAiOauth"]}, open(sys.argv[2], "w"))' \
    "$CLAUDE_CREDENTIALS" "$CLAUDE_CONFIG_DIR/.credentials.json")
trap 'rm -f "$CLAUDE_CONFIG_DIR/.credentials.json"' EXIT

# The one user grant, then a new login.
"$BIN" grant | tee "$S/grant.out"
stop_ours snaptern
stop_ours gnome-shell; sleep 1
gnome-shell --headless --wayland --virtual-monitor 1280x800 --wayland-display wayland-snap > "$S/shell2.log" 2>&1 &
for i in $(seq 1 40); do [ -S "$XDG_RUNTIME_DIR/wayland-snap" ] && break; sleep 0.5; done; sleep 4
gdbus call --session -d org.gnome.Shell -o /org/gnome/Shell -m org.freedesktop.DBus.Properties.Set org.gnome.Shell OverviewActive "<false>" >/dev/null

"$BIN" mcp install | tee "$S/install.out"
grep -q "$CLAUDE_CONFIG_DIR" "$S/install.out" && echo "PASS mcp install wrote to the CLAUDE_CONFIG_DIR profile"

cat > "$S/page.html" <<'HTML'
<!doctype html><title>Snaptern E2E Test</title>
<style>body{margin:0;height:100vh;display:flex;flex-direction:column;justify-content:center;
background:#f4f6fb;font:24px sans-serif}.row{display:flex;justify-content:space-around}
button{width:22%;height:120px;font-size:24px;border-radius:14px;border:0;background:#3366ff;color:#fff}
p{text-align:center}</style>
<div class="row"><button>One</button><button>Two</button><button>Three</button></div>
<p>Password <input type="password" value="hunter2hunter2"></p>
<script>
let clicks = 0;
for (const b of document.querySelectorAll("button"))
  b.onclick = () => { clicks++; b.textContent = "Clicked"; document.title = `Snaptern E2E Test · ${clicks} clicks`; };
</script>
HTML
google-chrome --ozone-platform=wayland --user-data-dir="$S/chrome" --no-first-run \
    --no-default-browser-check --password-store=basic --disable-gpu --window-size=1000,640 \
    --app="file://$S/page.html" > "$S/chrome.log" 2>&1 &
CHROME=$!
sleep 6

/usr/bin/python3 "$HERE/claude_e2e.py" "$BIN" "$S/out" "Snaptern E2E" "$CLAUDE_BIN" 2>&1 | tee "$S/claude.out"
"$BIN" targets --json | grep -o '"title":"Snaptern E2E[^"]*"'

# The CLI from a sandboxed shell, as Claude Code's Linux sandbox runs it (read-only system,
# no network, only the output folder writable; unix sockets allowed by the user's setting).
out=$(bwrap --ro-bind / / --dev /dev --proc /proc --bind "$S/out" "$S/out" --unshare-net --unshare-pid \
    "$BIN" window --target 'window:"Snaptern E2E"' --out "$S/out/sandboxed.png" --no-editor --json); code=$?
[ "$code" = 0 ] && [ -s "$S/out/sandboxed.png" ] && echo "PASS the CLI works from a sandboxed shell" \
    || echo "FAIL the CLI from a sandboxed shell: exit $code $out"

rm -f "$CLAUDE_CONFIG_DIR/.credentials.json"
kill $CHROME
stop_ours snaptern
stop_ours pipewire; stop_ours wireplumber
echo "artifacts: $S"
