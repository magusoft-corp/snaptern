# Focused Wayland app: prints the clipboard's formats once it has focus.
import gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gtk, GLib
app = Gtk.Application(application_id="org.example.ReadClip")
def activate(app):
    win = Gtk.ApplicationWindow(application=app, title="reader"); win.maximize(); win.present()
    n = {"i": 0}
    def tick():
        n["i"] += 1
        if win.is_active():
            f = win.get_clipboard().get_formats()
            print("focused; clipboard mime types:", f.get_mime_types(), "local:", win.get_clipboard().is_local(), flush=True)
            return False
        return n["i"] < 60
    GLib.timeout_add(200, tick); app.hold()
app.connect("activate", activate); app.run([])
