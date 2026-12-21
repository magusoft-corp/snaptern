#!/usr/bin/python3
# The agent flow of an AI coding agent against a Chrome test window, with nobody at the
# keyboard: MCP over stdio (like Claude Code) and the CLI. Prints PASS/FAIL lines; exit 1
# on any failure. Run inside the headless session (see scenario-agent.sh).
import json, os, subprocess, sys, threading, time
from gi.repository import Gio, GLib
import numpy as np

BIN, OUT, TITLE = (sys.argv[1:4] + ["", "", ""])[:3]
FFMPEG = os.environ.get("SNAPTERN_FFMPEG", "ffmpeg")
FAILED = []


def check(ok, what, detail=""):
    print(("PASS " if ok else "FAIL ") + what + (f" — {detail}" if detail else ""), flush=True)
    if not ok:
        FAILED.append(what)
    return ok


class Mcp:
    def __init__(self):
        self.p = subprocess.Popen([BIN, "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=open(os.path.join(OUT, "mcp.log"), "w"), text=True)
        self.n = 0

    def rpc(self, method, params=None):
        self.n += 1
        msg = {"jsonrpc": "2.0", "id": self.n, "method": method, "params": params or {}}
        self.p.stdin.write(json.dumps(msg) + "\n")
        self.p.stdin.flush()
        while True:
            line = self.p.stdout.readline()
            if not line:
                raise RuntimeError("MCP server closed stdout")
            reply = json.loads(line)
            if reply.get("id") == self.n:
                return reply

    def tool(self, name, args):
        t = time.monotonic()
        r = self.rpc("tools/call", {"name": name, "arguments": args})["result"]
        took = time.monotonic() - t
        text = r["content"][0]["text"]
        return r.get("isError", False), (r.get("structuredContent") or {"text": text}), took

    def close(self):
        self.p.stdin.close()
        self.p.wait(10)


class XPointer:
    """A virtual pointer on X11 through the XTEST extension."""

    def __init__(self):
        import ctypes
        self.x11 = ctypes.CDLL("libX11.so.6")
        self.xtst = ctypes.CDLL("libXtst.so.6")
        self.x11.XOpenDisplay.restype = ctypes.c_void_p
        self.d = ctypes.c_void_p(self.x11.XOpenDisplay(None))

    def move_to(self, x, y):
        for k in (0.6, 0.85, 1.0):
            self.xtst.XTestFakeMotionEvent(self.d, -1, int(x - (1 - k) * 80), int(y), 0)
            self.x11.XFlush(self.d)
            time.sleep(0.05)
        time.sleep(0.25)

    def click(self):
        for down in (1, 0):
            self.xtst.XTestFakeButtonEvent(self.d, 1, down, 0)
            self.x11.XFlush(self.d)
            time.sleep(0.12 if down else 0.1)

    def stop(self):
        self.x11.XCloseDisplay(self.d)


class MutterPointer:
    """A virtual pointer through Mutter's RemoteDesktop API (what a user's mouse would do).
    Absolute positions need a screen-cast stream of the monitor tied to the session."""

    def __init__(self):
        self.bus = Gio.bus_get_sync(Gio.BusType.SESSION)
        self.s = self.bus.call_sync("org.gnome.Mutter.RemoteDesktop", "/org/gnome/Mutter/RemoteDesktop",
                                    "org.gnome.Mutter.RemoteDesktop", "CreateSession", None,
                                    GLib.VariantType("(o)"), 0, -1, None).unpack()[0]
        sid = self.bus.call_sync("org.gnome.Mutter.RemoteDesktop", self.s, "org.freedesktop.DBus.Properties",
                                 "Get", GLib.Variant("(ss)", ("org.gnome.Mutter.RemoteDesktop.Session",
                                                              "SessionId")),
                                 None, 0, -1, None).unpack()[0]
        sc = self.bus.call_sync("org.gnome.Mutter.ScreenCast", "/org/gnome/Mutter/ScreenCast",
                                "org.gnome.Mutter.ScreenCast", "CreateSession",
                                GLib.Variant("(a{sv})", ({"remote-desktop-session-id": GLib.Variant("s", sid)},)),
                                GLib.VariantType("(o)"), 0, -1, None).unpack()[0]
        self.stream = self.bus.call_sync("org.gnome.Mutter.ScreenCast", sc,
                                         "org.gnome.Mutter.ScreenCast.Session", "RecordMonitor",
                                         GLib.Variant("(sa{sv})", ("", {})), GLib.VariantType("(o)"),
                                         0, -1, None).unpack()[0]
        self.call("Start")
        time.sleep(0.5)

    def call(self, m, args=None):
        return self.bus.call_sync("org.gnome.Mutter.RemoteDesktop", self.s,
                                  "org.gnome.Mutter.RemoteDesktop.Session", m, args, None, 0, -1, None)

    def move_to(self, x, y):
        # Arrive with a short glide, like a hand would, so the page sees the pointer enter.
        for k in (0.6, 0.85, 1.0):
            self.call("NotifyPointerMotionAbsolute",
                      GLib.Variant("(sdd)", (self.stream, float(x) - (1 - k) * 80, float(y))))
            time.sleep(0.05)
        time.sleep(0.25)

    def click(self):
        BTN_LEFT = 0x110
        self.call("NotifyPointerButton", GLib.Variant("(ib)", (BTN_LEFT, True)))
        time.sleep(0.12)
        self.call("NotifyPointerButton", GLib.Variant("(ib)", (BTN_LEFT, False)))
        time.sleep(0.1)

    def stop(self):
        self.call("Stop")


def Pointer():
    return XPointer() if os.environ.get("XDG_SESSION_TYPE") == "x11" else MutterPointer()


def cli(*args):
    t = time.monotonic()
    p = subprocess.run([BIN, *args], capture_output=True, text=True, timeout=120)
    took = time.monotonic() - t
    try:
        body = json.loads(p.stdout.strip().splitlines()[-1]) if p.stdout.strip() else {}
    except json.JSONDecodeError:
        body = {"raw": p.stdout}
    return p.returncode, body, took, p.stderr


def frame_at(video, t, w, h):
    raw = subprocess.run([FFMPEG, "-v", "error", "-ss", f"{t:.2f}", "-i", video, "-frames:v", "1",
                          "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{w}x{h}", "-"],
                         capture_output=True).stdout
    if len(raw) < w * h * 3:
        return None
    return np.frombuffer(raw[: w * h * 3], dtype=np.uint8).reshape(h, w, 3)


def amber_centroid(frame):
    f = frame.astype(int)
    m = (f[:, :, 0] > 180) & (f[:, :, 1] > 110) & (f[:, :, 1] < 225) & (f[:, :, 0] - f[:, :, 2] > 110)
    ys, xs = np.nonzero(m)
    if len(xs) < 40:
        return None
    return float(xs.mean()), float(ys.mean())


def amber_near(frame, x, y, r=60):
    h, w, _ = frame.shape
    x0, x1, y0, y1 = max(0, x - r), min(w, x + r), max(0, y - r), min(h, y + r)
    box = frame[y0:y1, x0:x1].astype(int)
    m = (box[:, :, 0] > 200) & (box[:, :, 1] > 120) & (box[:, :, 1] < 220) & (box[:, :, 2] < 90)
    return int(m.sum())


def main():
    mcp = Mcp()
    init = mcp.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                  "clientInfo": {"name": "claude-code", "version": "e2e"}})
    mcp.p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
    mcp.p.stdin.flush()
    check("result" in init, "MCP initialize")
    names = {t["name"] for t in mcp.rpc("tools/list")["result"]["tools"]}
    want = {"list_targets", "screenshot", "record_start", "record_stop", "record_status",
            "annotate", "export", "redact", "evidence"}
    check(want <= names, "MCP lists the agent tools", ", ".join(sorted(want - names)))

    # The window may need a moment to map; the first call also starts Snaptern in the tray.
    target, bounds = None, None
    for _ in range(40):
        err, body, took = mcp.tool("list_targets", {})
        if not err:
            for w in body.get("windows", []):
                if TITLE.lower() in w.get("title", "").lower():
                    target, bounds = w["target"], w["bounds"]
        if target:
            break
        time.sleep(0.5)
    check(target is not None, "list_targets finds the Chrome test window", json.dumps(body)[:400])
    if not target:
        return

    # (1) Screenshot of a named window.
    shot = os.path.join(OUT, "window.png")
    err, body, took = mcp.tool("screenshot", {"target": f'window:"{TITLE}"', "out": shot})
    check(not err and body.get("path") == shot and os.path.getsize(shot) > 1000,
          "screenshot of a named window saved", json.dumps(body)[:300])
    check(took < 2.0, f"screenshot answered in {took:.2f} s (< 2 s)")
    check(os.path.isabs(body.get("path", "")), "screenshot path is absolute")
    if not any("OCR" in w for w in body.get("warnings", [])):
        check(body.get("redacted_passwords", 0) >= 1, "the password field is blurred by default",
              f"redacted_passwords={body.get('redacted_passwords')}")

    # The CLI as an agent's shell would call it.
    cshot = os.path.join(OUT, "cli-window.png")
    code, cbody, took, err_text = cli("window", "--target", f'window:"{TITLE}"', "--out", cshot,
                                      "--no-editor", "--json")
    check(code == 0 and cbody.get("path") == cshot and os.path.exists(cshot),
          "CLI `snaptern window --target … --json`", f"exit {code} {cbody} {err_text[-300:]}")
    check(took < 2.0, f"CLI screenshot returned in {took:.2f} s (< 2 s)")

    code, ebody, _, _ = cli("window", "--target", 'window:"no such window 123"', "--json")
    check(code == 4 and ebody.get("error", {}).get("code") == "target_not_found",
          "unknown window → target_not_found, exit 4", f"exit {code} {ebody}")

    # Give the window focus first (a click on empty page area), as a user would have.
    ptr = Pointer()
    bx, by, bw, bh = bounds
    ptr.move_to(bx + bw * 0.5, by + bh * 0.85)
    ptr.click()
    time.sleep(0.5)

    # (2) Record 15 s of the Chrome window with click highlights.
    video = os.path.join(OUT, "chrome.mp4")
    err, rec, took = mcp.tool("record_start", {"target": f'window:"{TITLE}"', "out": video,
                                              "fps": 30, "show_clicks": True, "max_secs": 60})
    check(not err and rec.get("id") and rec.get("path") == video, "record_start → {id, path}",
          json.dumps(rec)[:300])
    check(took < 2.0, f"record_start answered in {took:.2f} s (< 2 s)")
    if err:
        return
    started = time.monotonic()
    err, st, _ = mcp.tool("record_status", {})
    check(not err and any(r.get("id") == rec["id"] for r in st.get("recordings", [])),
          "record_status lists the recording")

    x, y, w, h = bounds
    # The test page has three buttons in a row across the middle (centres at 1/6, 1/2, 5/6).
    def title():
        e, b, _ = mcp.tool("list_targets", {})
        return next((w["title"] for w in b.get("windows", []) if TITLE.lower() in w["title"].lower()), "?")

    clicks = []
    for i, fx in enumerate((1 / 6, 1 / 2, 5 / 6)):
        while time.monotonic() - started < 3 + 4 * i:
            time.sleep(0.05)
        px, py = int(x + w * fx), int(y + h * 0.5)
        ptr.move_to(px, py)
        pressed = time.monotonic() - started
        ptr.click()
        clicks.append((pressed, px - x, py - y))
        print(f"  click {i + 1} at ({px},{py}); page title: {title()}", flush=True)
    ptr.stop()
    while time.monotonic() - started < 15.0:
        time.sleep(0.05)
    t = time.monotonic()
    err, stop, _ = mcp.tool("record_stop", {"id": rec["id"]})
    took = time.monotonic() - t
    check(not err and stop.get("path") == video and stop.get("size", 0) > 10000,
          "record_stop → {path, duration, size}", json.dumps(stop)[:300])
    check(took < 2.0, f"record_stop returned the file in {took:.2f} s after the stop (< 2 s)")
    check(stop.get("redacted_passwords", 0) >= 1, "the password field is blurred in the video",
          f"redacted_passwords={stop.get('redacted_passwords')}")
    dur = stop.get("duration", 0)
    check(14.0 <= dur <= 16.5, f"recording is {dur:.1f} s (asked for 15 s)")

    # Click rings: amber pixels around each click shortly after it, none before the first.
    vw, vh = stop.get("width") or w, stop.get("height") or h
    sx, sy = vw / w, vh / h
    before = frame_at(video, 1.0, vw, vh)
    if before is not None:
        first = clicks[0]
        check(amber_near(before, int(first[1] * sx), int(first[2] * sy)) < 20,
              "no ring before the first click")
    for t_click, cx, cy in clicks:
        found = None
        for dt in (0.1, 0.2, 0.3):
            f = frame_at(video, t_click + dt, vw, vh)
            c = amber_centroid(f) if f is not None else None
            if c:
                found = c
                break
        ex, ey = cx * sx, cy * sy
        ok = found is not None and abs(found[0] - ex) < 12 and abs(found[1] - ey) < 12
        check(ok, f"click ring at {t_click:.1f} s where the click was ({ex:.0f},{ey:.0f})",
              f"ring centre {found}")
    check((vw, vh) == ((w & ~1), (h & ~1)), f"video is the window's size {vw}x{vh} (window {w}x{h})")

    # The page counted the clicks: the window really got them.
    after = os.path.join(OUT, "after.png")
    err, body, _ = mcp.tool("screenshot", {"target": f'window:"{TITLE}"', "out": after})
    check(not err, "screenshot after the clicks")
    t = title()
    check("· 3 clicks" in t, "the window received the three clicks", t)

    # Ticket evidence from both captures.
    steps = {"title": "Checkout buttons", "steps": [
        {"title": "Before", "screenshot": shot},
        {"title": "Clicking through", "recording": video, "note": "three clicks"},
        {"title": "After", "screenshot": after}]}
    err, ev, _ = mcp.tool("evidence", {"steps": steps, "out": os.path.join(OUT, "evidence"), "still_secs": 1})
    check(not err and os.path.exists(os.path.join(OUT, "evidence", "summary.md")),
          "evidence: numbered files + summary.md", json.dumps(ev)[:300])

    gif = os.path.join(OUT, "chrome.gif")
    err, ex, _ = mcp.tool("export", {"input": video, "format": "gif", "start": 2, "end": 6,
                                     "speed": 2, "width": 480, "output": gif})
    check(not err and os.path.exists(gif), "export: trimmed, 2x, 480 px GIF", json.dumps(ex)[:300])

    mcp.close()


if __name__ == "__main__":
    try:
        main()
    except Exception as e:  # noqa: BLE001
        check(False, "agent flow", repr(e))
    print("RESULT", "FAIL" if FAILED else "PASS", flush=True)
    sys.exit(1 if FAILED else 0)
