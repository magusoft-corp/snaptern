// Snaptern Capture Helper: a small D-Bus service inside GNOME Shell that gives Snaptern
// what GNOME Wayland keeps from ordinary apps: the window list, window and area
// screenshots without a dialog, and the pointer's buttons (for click highlights).
// Only processes whose executable is Snaptern's may call it.

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Shell from 'gi://Shell';
import Clutter from 'gi://Clutter';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const BUS_NAME = 'com.magusoft.snaptern.Shell';
const OBJECT_PATH = '/com/magusoft/snaptern/Shell';
const API_VERSION = 1;
const ALLOWED_EXES = ['snaptern', 'snaptern-cli', 'snaptern-mcp'];
// Click tracking runs only while Snaptern keeps asking (recording with clicks). Mutter hands
// clicks on app windows to the app before later event filters run, so the button state is
// polled; an event filter adds clicks on the Shell itself that polling can miss.
const POINTER_POLL_MS = 8;
const CLICK_BITS = {1: 1, 3: 2, 2: 4};
const POINTER_IDLE_US = 3_000_000;
const MAX_EDGES = 256;

const IFACE = `
<node>
  <interface name="com.magusoft.snaptern.Shell">
    <method name="ListWindows">
      <arg name="json" type="s" direction="out"/>
    </method>
    <method name="ScreenshotWindow">
      <arg name="id" type="t" direction="in"/>
      <arg name="include_frame" type="b" direction="in"/>
      <arg name="path" type="s" direction="in"/>
      <arg name="json" type="s" direction="out"/>
    </method>
    <method name="ScreenshotArea">
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
      <arg name="width" type="i" direction="in"/>
      <arg name="height" type="i" direction="in"/>
      <arg name="path" type="s" direction="in"/>
      <arg name="json" type="s" direction="out"/>
    </method>
    <method name="Screenshot">
      <arg name="path" type="s" direction="in"/>
      <arg name="json" type="s" direction="out"/>
    </method>
    <method name="Pointer">
      <arg name="json" type="s" direction="out"/>
    </method>
    <property name="Version" type="u" access="read"/>
  </interface>
</node>`;

const BUTTON_BITS = [
    [Clutter.ModifierType.BUTTON1_MASK, 1],
    [Clutter.ModifierType.BUTTON3_MASK, 2],
    [Clutter.ModifierType.BUTTON2_MASK, 4],
];

function buttonsOf(mods) {
    let bits = 0;
    for (const [mask, bit] of BUTTON_BITS) {
        if (mods & mask)
            bits |= bit;
    }
    return bits;
}

function callerExe(connection, sender) {
    return new Promise((resolve, reject) => {
        connection.call(
            'org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
            'GetConnectionUnixProcessID', new GLib.Variant('(s)', [sender]),
            new GLib.VariantType('(u)'), Gio.DBusCallFlags.NONE, -1, null,
            (conn, res) => {
                try {
                    const [pid] = conn.call_finish(res).deep_unpack();
                    const exe = GLib.file_read_link(`/proc/${pid}/exe`);
                    resolve(GLib.path_get_basename(exe.replace(/ \(deleted\)$/, '')));
                } catch (e) {
                    reject(e);
                }
            });
    });
}

function writeStream(path) {
    const file = Gio.File.new_for_path(path);
    return file.replace(null, false, Gio.FileCreateFlags.REPLACE_DESTINATION, null);
}

function compositeToStream(texture, x, y, w, h, stream) {
    return new Promise((resolve, reject) => {
        Shell.Screenshot.composite_to_stream(texture, x, y, w, h, 1, null, 0, 0, 1, stream,
            (_o, res) => {
                try {
                    resolve(Shell.Screenshot.composite_to_stream_finish(res));
                } catch (e) {
                    reject(e);
                }
            });
    });
}

class Service {
    constructor() {
        this._edges = [];
        this._buttons = 0;
        this._pollId = 0;
        this._filterId = 0;
        this._lastAsked = 0;
    }

    get Version() {
        return API_VERSION;
    }

    _windows() {
        const tracker = Shell.WindowTracker.get_default();
        const focus = global.display.get_focus_window();
        const out = [];
        for (const actor of global.get_window_actors()) {
            const w = actor.meta_window;
            if (!w || w.is_override_redirect() || w.skip_taskbar)
                continue;
            const app = tracker.get_window_app(w);
            const r = w.get_frame_rect();
            const b = w.get_buffer_rect();
            out.push({
                id: w.get_id(),
                title: w.get_title() ?? '',
                app_id: app?.get_id() ?? '',
                app_name: app?.get_name() ?? '',
                wm_class: w.get_wm_class() ?? '',
                sandboxed_app_id: w.get_sandboxed_app_id?.() ?? '',
                pid: w.get_pid(),
                x: r.x,
                y: r.y,
                width: r.width,
                height: r.height,
                buffer_x: b.x,
                buffer_y: b.y,
                buffer_width: b.width,
                buffer_height: b.height,
                monitor: w.get_monitor(),
                focused: w === focus,
                minimized: w.minimized,
                stacking: w.get_user_time?.() ?? 0,
            });
        }
        // get_window_actors is bottom-to-top; callers want front-to-back.
        return out.reverse();
    }

    _find(id) {
        for (const actor of global.get_window_actors()) {
            if (actor.meta_window?.get_id() === id)
                return actor;
        }
        return null;
    }

    async ListWindowsAsync(_params, invocation) {
        await this._guard(invocation, () => JSON.stringify(this._windows()));
    }

    async ScreenshotWindowAsync([id, includeFrame, path], invocation) {
        await this._guard(invocation, async () => {
            const actor = this._find(id);
            if (!actor)
                throw new Error(`window ${id} not found`);
            const win = actor.meta_window;
            if (win.minimized)
                throw new Error('window is minimized');
            const content = actor.paint_to_content(null);
            const texture = content.get_texture();
            const scale = actor.get_resource_scale();
            const buf = win.get_buffer_rect();
            const rect = includeFrame ? buf : win.get_frame_rect();
            const x = Math.round((rect.x - buf.x) * scale);
            const y = Math.round((rect.y - buf.y) * scale);
            const w = Math.round(rect.width * scale);
            const h = Math.round(rect.height * scale);
            const stream = writeStream(path);
            await compositeToStream(texture, x, y, w, h, stream);
            stream.close(null);
            return JSON.stringify({path, x: rect.x, y: rect.y, width: w, height: h, scale});
        });
    }

    async ScreenshotAreaAsync([x, y, width, height, path], invocation) {
        await this._guard(invocation, async () => {
            const shooter = new Shell.Screenshot();
            const stream = writeStream(path);
            await new Promise((resolve, reject) => {
                shooter.screenshot_area(x, y, width, height, stream, (o, res) => {
                    try {
                        resolve(o.screenshot_area_finish(res));
                    } catch (e) {
                        reject(e);
                    }
                });
            });
            stream.close(null);
            return JSON.stringify({path, x, y, width, height});
        });
    }

    async ScreenshotAsync([path], invocation) {
        await this._guard(invocation, async () => {
            const shooter = new Shell.Screenshot();
            const stream = writeStream(path);
            await new Promise((resolve, reject) => {
                shooter.screenshot(false, stream, (o, res) => {
                    try {
                        resolve(o.screenshot_finish(res));
                    } catch (e) {
                        reject(e);
                    }
                });
            });
            stream.close(null);
            return JSON.stringify({path, width: global.screen_width, height: global.screen_height});
        });
    }

    async PointerAsync(_params, invocation) {
        await this._guard(invocation, () => {
            this._lastAsked = GLib.get_monotonic_time();
            this._track();
            const [x, y, mods] = global.get_pointer();
            const edges = this._edges;
            this._edges = [];
            return JSON.stringify({x, y, buttons: buttonsOf(mods), edges,
                now_us: GLib.get_monotonic_time()});
        });
    }

    _track() {
        if (this._pollId)
            return;
        this._buttons = buttonsOf(global.get_pointer()[2]);
        const filter = typeof Clutter.Event.add_filter === 'function';
        if (filter) {
            this._filterId = Clutter.Event.add_filter(global.stage, event => {
                const type = event.type();
                if (type === Clutter.EventType.BUTTON_PRESS ||
                    type === Clutter.EventType.BUTTON_RELEASE) {
                    const bit = CLICK_BITS[event.get_button()];
                    if (bit && this._edges.length < MAX_EDGES) {
                        const [x, y] = event.get_coords();
                        this._edges.push({bit, down: type === Clutter.EventType.BUTTON_PRESS,
                            x: Math.round(x), y: Math.round(y), t_us: GLib.get_monotonic_time()});
                    }
                }
                return Clutter.EVENT_PROPAGATE;
            });
        }
        this._pollId = GLib.timeout_add(GLib.PRIORITY_HIGH, POINTER_POLL_MS,
            () => this._poll());
    }

    _untrack() {
        if (this._pollId)
            GLib.source_remove(this._pollId);
        this._pollId = 0;
        if (this._filterId)
            Clutter.Event.remove_filter(this._filterId);
        this._filterId = 0;
        this._edges = [];
    }

    _poll() {
        const now = GLib.get_monotonic_time();
        if (now - this._lastAsked > POINTER_IDLE_US) {
            this._pollId = 0;
            if (this._filterId)
                Clutter.Event.remove_filter(this._filterId);
            this._filterId = 0;
            this._edges = [];
            return GLib.SOURCE_REMOVE;
        }
        const [x, y, mods] = global.get_pointer();
        const buttons = buttonsOf(mods);
        const changed = buttons ^ this._buttons;
        if (changed) {
            for (const [, bit] of BUTTON_BITS) {
                const down = (buttons & bit) !== 0;
                // The filter may have seen this one already.
                const seen = this._edges.some(e => e.bit === bit && e.down === down &&
                    now - e.t_us < 100_000);
                if (changed & bit && !seen && this._edges.length < MAX_EDGES)
                    this._edges.push({bit, down, x, y, t_us: now});
            }
            this._buttons = buttons;
        }
        return GLib.SOURCE_CONTINUE;
    }

    async _guard(invocation, body) {
        try {
            const exe = await callerExe(invocation.get_connection(), invocation.get_sender());
            if (!ALLOWED_EXES.includes(exe)) {
                invocation.return_dbus_error('org.freedesktop.DBus.Error.AccessDenied',
                    `only Snaptern may call this (caller: ${exe})`);
                return;
            }
            const json = await body();
            invocation.return_value(new GLib.Variant('(s)', [json]));
        } catch (e) {
            invocation.return_dbus_error('com.magusoft.snaptern.Shell.Error.Failed',
                String(e?.message ?? e));
        }
    }

    destroy() {
        this._untrack();
    }
}

export default class SnapternExtension extends Extension {
    enable() {
        this._service = new Service();
        this._dbus = Gio.DBusExportedObject.wrapJSObject(IFACE, this._service);
        this._dbus.export(Gio.DBus.session, OBJECT_PATH);
        this._owner = Gio.bus_own_name_on_connection(Gio.DBus.session, BUS_NAME,
            Gio.BusNameOwnerFlags.REPLACE, null, null);
    }

    disable() {
        if (this._owner)
            Gio.bus_unown_name(this._owner);
        this._owner = 0;
        this._dbus?.unexport();
        this._dbus = null;
        this._service?.destroy();
        this._service = null;
    }
}
