# Prints the AT-SPI tree (apps, windows, buttons, labels) of the session; optional app-name filter.
import sys, gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi
SHOW = {"frame", "dialog", "window", "push button", "button", "label", "toggle button", "page tab"}
def walk(node, depth):
    if node is None or depth > 25:
        return
    try:
        role = node.get_role_name()
        name = node.get_name() or ""
        if depth <= 1 or role in SHOW:
            active = node.get_state_set().contains(Atspi.StateType.ACTIVE)
            print("  " * depth + f"{role}: {name!r}" + (" [active]" if active else ""))
        for i in range(node.get_child_count()):
            walk(node.get_child_at_index(i), depth + 1)
    except Exception as e:
        print("  " * depth + f"! {e}")
desktop = Atspi.get_desktop(0)
for i in range(desktop.get_child_count()):
    app = desktop.get_child_at_index(i)
    if app and (len(sys.argv) < 2 or sys.argv[1].lower() in (app.get_name() or "").lower()):
        walk(app, 0)
