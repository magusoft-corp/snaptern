# Press a key chord in the (headless) GNOME session through Mutter's RemoteDesktop API.
import sys, time
from gi.repository import Gio, GLib
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
rd = bus.call_sync("org.gnome.Mutter.RemoteDesktop", "/org/gnome/Mutter/RemoteDesktop", "org.gnome.Mutter.RemoteDesktop", "CreateSession", None, GLib.VariantType("(o)"), 0, -1, None).unpack()[0]
def call(m, args=None):
    return bus.call_sync("org.gnome.Mutter.RemoteDesktop", rd, "org.gnome.Mutter.RemoteDesktop.Session", m, args, None, 0, -1, None)
call("Start")
time.sleep(0.5)
# evdev keycodes, like a physical keyboard: KEY_LEFTALT=56, KEY_LEFTSHIFT=42, KEY_4=5
codes = [int(k, 0) for k in sys.argv[1:]]
for k in codes:
    call("NotifyKeyboardKeycode", GLib.Variant("(ub)", (k, True))); time.sleep(0.08)
for k in reversed(codes):
    call("NotifyKeyboardKeycode", GLib.Variant("(ub)", (k, False))); time.sleep(0.08)
time.sleep(0.3)
call("Stop")
print("pressed", sys.argv[1:])
