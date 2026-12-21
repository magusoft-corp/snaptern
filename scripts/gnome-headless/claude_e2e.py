#!/usr/bin/python3
# A real, fresh Claude Code session (`claude -p`, Bash sandbox on) drives Snaptern through the
# MCP server that `snaptern mcp install` registered, with nobody at the keyboard. Meanwhile a
# "user" clicks the Chrome test window three times during the recording. Then the files,
# the video, the click rings and the time from each tool call to its answer are checked.
# Usage: claude_e2e.py BIN OUT TITLE CLAUDE (inside scenario-claude.sh)
import json, os, subprocess, sys, threading, time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from agent_e2e import Pointer, amber_centroid, check, frame_at, FAILED  # noqa: E402

BIN, OUT, TITLE, CLAUDE = sys.argv[1:5]
SHOT = os.path.join(OUT, "claude-window.png")
VIDEO = os.path.join(OUT, "claude-chrome.mp4")

PROMPT = f"""You are testing a screen-capture tool. Use only the snaptern MCP tools (no shell).
1. Call list_targets and find the window whose title contains "{TITLE}".
2. Call screenshot with target window:"{TITLE}" and out "{SHOT}".
3. Call record_start with target window:"{TITLE}", out "{VIDEO}", fps 30, show_clicks true, max_secs 15.
4. The recording stops by itself after 15 s: call record_status every 4 s until it no longer shows rec as recording.
5. Call record_stop with the id from step 3.
Finally print one line of JSON: {{"screenshot": <path>, "video": <path>, "duration": <seconds>}}."""


def cli_json(*args):
    p = subprocess.run([BIN, *args, "--json"], capture_output=True, text=True, timeout=30)
    try:
        return json.loads(p.stdout.strip().splitlines()[-1])
    except (json.JSONDecodeError, IndexError):
        return {}


def window_bounds():
    for w in cli_json("targets").get("windows", []):
        if TITLE.lower() in w.get("title", "").lower():
            return w["bounds"]
    return None


def user_clicks(bounds, clicks, stop):
    """Waits for the agent's recording, then clicks the three buttons at +3, +7 and +11 s."""
    ptr = Pointer()
    t0 = None
    while not stop.is_set() and t0 is None:
        for r in cli_json("record", "status").get("recordings", []):
            if r.get("state") == "recording":
                t0 = time.monotonic() - float(r.get("elapsed", 0))
        time.sleep(0.1)
    if t0 is None:
        return
    x, y, w, h = bounds
    for i, fx in enumerate((1 / 6, 1 / 2, 5 / 6)):
        while time.monotonic() - t0 < 3 + 4 * i:
            time.sleep(0.02)
        px, py = int(x + w * fx), int(y + h * 0.5)
        ptr.move_to(px, py)
        clicks.append((time.monotonic() - t0, px - x, py - y))
        ptr.click()
    ptr.stop()


def run_claude():
    """Runs the session; returns stream-json events stamped with their arrival time."""
    settings = {"sandbox": {"enabled": True, "autoAllowBashIfSandboxed": True}}
    cmd = [CLAUDE, "-p", PROMPT, "--output-format", "stream-json", "--verbose",
           "--settings", json.dumps(settings),
           "--allowedTools", "mcp__snaptern__list_targets,mcp__snaptern__screenshot,"
           "mcp__snaptern__record_start,mcp__snaptern__record_stop,mcp__snaptern__record_status"]
    events = []
    with open(os.path.join(OUT, "claude-stream.jsonl"), "w") as log, \
            open(os.path.join(OUT, "claude-stderr.log"), "w") as err:
        p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=err, stdin=subprocess.DEVNULL,
                             text=True, cwd=os.path.join(OUT, "work"))
        for line in p.stdout:
            t = time.monotonic()
            log.write(line)
            log.flush()
            try:
                events.append((t, json.loads(line)))
            except json.JSONDecodeError:
                pass
        p.wait(timeout=60)
    return p.returncode, events


def main():
    os.makedirs(os.path.join(OUT, "work"), exist_ok=True)
    bounds = None
    for _ in range(40):
        bounds = window_bounds()
        if bounds:
            break
        time.sleep(0.5)
    if not check(bounds is not None, "the Chrome test window is listed"):
        return
    # Focus the window as a user would have, before the agent starts.
    ptr = Pointer()
    ptr.move_to(bounds[0] + bounds[2] * 0.5, bounds[1] + bounds[3] * 0.85)
    ptr.click()
    ptr.stop()
    time.sleep(0.5)

    clicks, stop = [], threading.Event()
    clicker = threading.Thread(target=user_clicks, args=(bounds, clicks, stop), daemon=True)
    clicker.start()
    code, events = run_claude()
    stop.set()
    clicker.join(5)
    check(code == 0, f"claude -p finished (exit {code})")

    init = next((e for _, e in events if e.get("type") == "system" and e.get("subtype") == "init"), {})
    servers = {s.get("name"): s.get("status") for s in init.get("mcp_servers", [])}
    check(servers.get("snaptern") == "connected", "Claude Code connected the installed snaptern server",
          json.dumps(servers))

    # Tool calls and their answers, with the time between them as Claude saw it.
    uses, results = {}, {}
    for t, e in events:
        for c in (e.get("message") or {}).get("content", []) if isinstance((e.get("message") or {}).get("content"), list) else []:
            if c.get("type") == "tool_use":
                uses[c["id"]] = (t, c["name"], c.get("input", {}))
            elif c.get("type") == "tool_result":
                results[c["tool_use_id"]] = (t, c.get("content"), c.get("is_error", False))
    denied = [d for _, e in events if e.get("type") == "result" for d in e.get("permission_denials", [])]
    check(not denied, "no permission was denied or asked for", json.dumps(denied)[:300])
    called = {}
    for uid, (t, name, inp) in uses.items():
        rt, content, is_err = results.get(uid, (None, None, True))
        text = content if isinstance(content, str) else json.dumps(content)
        short = name.replace("mcp__snaptern__", "")
        print(f"  {short}: {json.dumps(inp)[:160]} → {text[:200]!s}", flush=True)
        if name.startswith("mcp__snaptern__"):
            called[short] = (rt - t if rt else None, text, is_err)
    for name in ("list_targets", "screenshot", "record_start", "record_stop"):
        took, text, is_err = called.get(name, (None, "", True))
        check(took is not None and not is_err, f"agent called {name}", (text or "")[:200])
        if took is not None:
            check(took < 2.0, f"{name} answered in {took:.2f} s (< 2 s)")
    for name, want in (("screenshot", SHOT), ("record_start", VIDEO), ("record_stop", VIDEO)):
        text = called.get(name, (0, "", True))[1] or ""
        check(json.dumps(want)[1:-1] in text, f"{name} returned the absolute path {want}")

    check(os.path.exists(SHOT) and os.path.getsize(SHOT) > 1000, "the window screenshot exists")
    stop_text = called.get("record_stop", (0, "{}", True))[1]
    try:
        body = json.loads(json.loads(stop_text)[0]["text"]) if stop_text.startswith("[") else json.loads(stop_text)
    except (json.JSONDecodeError, KeyError, IndexError, TypeError):
        body = {}
    dur = float(body.get("duration", 0))
    check(14.0 <= dur <= 16.0, f"the recording is {dur:.2f} s (asked for 15 s)")
    vw, vh = body.get("width") or bounds[2], body.get("height") or bounds[3]
    sx, sy = vw / bounds[2], vh / bounds[3]
    check(len(clicks) == 3, f"the user clicked {len(clicks)} times during the recording")
    for t_click, cx, cy in clicks:
        found = None
        for dt in (0.1, 0.2, 0.3, 0.45):
            f = frame_at(VIDEO, t_click + dt, vw, vh)
            found = amber_centroid(f) if f is not None else None
            if found:
                break
        ex, ey = cx * sx, cy * sy
        ok = found is not None and abs(found[0] - ex) < 12 and abs(found[1] - ey) < 12
        check(ok, f"click ring at {t_click:.1f} s where the click was ({ex:.0f},{ey:.0f})",
              f"ring centre {found}")
    final = next((e.get("result", "") for _, e in events if e.get("type") == "result"), "")
    print("  claude's answer:", final.strip()[-300:], flush=True)


if __name__ == "__main__":
    try:
        main()
    except Exception as e:  # noqa: BLE001
        check(False, "claude flow", repr(e))
    print("RESULT", "FAIL" if FAILED else "PASS", flush=True)
    sys.exit(1 if FAILED else 0)
