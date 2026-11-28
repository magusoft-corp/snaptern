# Persistent virtual keyboard for the headless GNOME session: reads "56 15" style keycode
# chords (one per line) from a FIFO and presses them; "quit" ends.
import sys, time
from gi.repository import Gio, GLib
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
rd = bus.call_sync("org.gnome.Mutter.RemoteDesktop", "/org/gnome/Mutter/RemoteDesktop", "org.gnome.Mutter.RemoteDesktop", "CreateSession", None, GLib.VariantType("(o)"), 0, -1, None).unpack()[0]
call = lambda m, a=None: bus.call_sync("org.gnome.Mutter.RemoteDesktop", rd, "org.gnome.Mutter.RemoteDesktop.Session", m, a, None, 0, -1, None)
call("Start")
print("rd ready", flush=True)
for line in open(sys.argv[1]):
    line = line.strip()
    if line == "quit":
        break
    codes = [int(c) for c in line.split()]
    for k in codes:
        call("NotifyKeyboardKeycode", GLib.Variant("(ub)", (k, True))); time.sleep(0.08)
    for k in reversed(codes):
        call("NotifyKeyboardKeycode", GLib.Variant("(ub)", (k, False))); time.sleep(0.08)
    print("pressed", codes, flush=True)
call("Stop")
