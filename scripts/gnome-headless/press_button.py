# Presses a button or tab (by accessible name) in Snaptern via AT-SPI.
import sys, time, gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi
name = sys.argv[1]
def walk(node, depth=0):
    if node is None or depth > 40:
        return None
    try:
        if node.get_name() == name and node.get_role() in (Atspi.Role.PUSH_BUTTON, Atspi.Role.BUTTON, Atspi.Role.PAGE_TAB):
            return node
        for i in range(node.get_child_count()):
            found = walk(node.get_child_at_index(i), depth + 1)
            if found:
                return found
    except Exception:
        return None
    return None
for attempt in range(30):
    desktop = Atspi.get_desktop(0)
    for i in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(i)
        if app and "snaptern" in (app.get_name() or "").lower():
            btn = walk(app)
            if btn:
                act = btn.get_action_iface()
                act.do_action(0)
                print("pressed", name, flush=True)
                sys.exit(0)
    time.sleep(0.5)
print("button not found:", name, flush=True)
