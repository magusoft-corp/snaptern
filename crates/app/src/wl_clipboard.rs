//! Reading the Wayland clipboard on compositors without the data-control protocol (GNOME).
//!
//! GNOME hands the clipboard only to the focused client and doesn't pass a Wayland app's
//! clipboard to X11 clients that aren't focused, so `arboard` (data-control, else X11)
//! sees nothing there. This module listens on the app's own Wayland connection (the one
//! winit uses for our windows): a `wl_data_device` created on it receives the current
//! selection whenever one of our windows has keyboard focus, which is exactly when the
//! user presses Ctrl+V. Writing still goes through `arboard` (X11 → Wayland works).

use std::collections::HashMap;
use std::io::Read;
use std::os::fd::AsFd;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::protocol::{
    wl_data_device, wl_data_device_manager, wl_data_offer, wl_registry, wl_seat,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, event_created_child};

#[derive(Default)]
struct State {
    seat: Option<wl_seat::WlSeat>,
    manager: Option<wl_data_device_manager::WlDataDeviceManager>,
    _device: Option<wl_data_device::WlDataDevice>,
    offers: HashMap<ObjectId, Vec<String>>,
    /// Current clipboard selection and its mime types.
    selection: Option<(wl_data_offer::WlDataOffer, Vec<String>)>,
    /// Bumped on every selection change.
    generation: u64,
}

struct Worker {
    conn: Connection,
    state: Arc<Mutex<State>>,
}

static WORKER: OnceLock<Option<Worker>> = OnceLock::new();

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_seat" if state.seat.is_none() => {
                    state.seat = Some(registry.bind(name, version.min(5), qh, ()));
                }
                "wl_data_device_manager" if state.manager.is_none() => {
                    state.manager = Some(registry.bind(name, version.min(3), qh, ()));
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        log::debug!("wl_seat event: {event:?}");
    }
}

impl Dispatch<wl_data_device_manager::WlDataDeviceManager, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_data_device_manager::WlDataDeviceManager,
        _: wl_data_device_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_data_device::WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        log::debug!("wl_data_device event: {event:?}");
        match event {
            wl_data_device::Event::DataOffer { id } => {
                state.offers.insert(id.id(), Vec::new());
            }
            wl_data_device::Event::Selection { id } => {
                state.generation += 1;
                if let Some((old, _)) = state.selection.take() {
                    old.destroy();
                }
                state.selection = id.map(|offer| {
                    let mimes = state.offers.remove(&offer.id()).unwrap_or_default();
                    (offer, mimes)
                });
                log::debug!(
                    "clipboard selection changed: {:?}",
                    state.selection.as_ref().map(|(_, m)| m.len())
                );
            }
            _ => {}
        }
    }

    event_created_child!(State, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for State {
    fn event(
        state: &mut Self,
        offer: &wl_data_offer::WlDataOffer,
        event: wl_data_offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        log::debug!("wl_data_offer event: {event:?}");
        if let wl_data_offer::Event::Offer { mime_type } = event {
            if let Some(list) = state.offers.get_mut(&offer.id()) {
                list.push(mime_type);
            } else if let Some((sel, list)) = state.selection.as_mut()
                && sel.id() == offer.id()
            {
                list.push(mime_type);
            }
        }
    }
}

/// Starts listening on the Wayland connection of `window` (once per process; a no-op
/// on other platforms and X11).
pub fn attach(window: &slint::Window) {
    use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
    if WORKER.get().is_some() {
        return;
    }
    let handle = window.window_handle();
    let display = match handle.display_handle() {
        Ok(d) => d,
        Err(e) => {
            log::debug!("wayland clipboard: no display handle yet ({e})");
            return;
        }
    };
    let RawDisplayHandle::Wayland(wl) = display.as_raw() else {
        log::debug!("wayland clipboard: not a Wayland window");
        return;
    };
    let ptr = wl.display.as_ptr();
    WORKER.get_or_init(|| {
        start(ptr.cast())
            .map_err(|e| log::warn!("wayland clipboard: {e}"))
            .ok()
    });
}

fn start(display: *mut wayland_sys::client::wl_display) -> anyhow::Result<Worker> {
    // SAFETY: the display belongs to winit and outlives the process' windows; a foreign
    // backend only adds our own event queue to it.
    let backend = unsafe { Backend::from_foreign_display(display) };
    let conn = Connection::from_backend(backend);
    let mut queue: EventQueue<State> = conn.new_event_queue();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut local = State::default();
    queue.roundtrip(&mut local)?;
    let (Some(seat), Some(manager)) = (local.seat.as_ref(), local.manager.as_ref()) else {
        anyhow::bail!("no seat or data device manager");
    };
    local._device = Some(manager.get_data_device(seat, &qh, ()));
    queue.roundtrip(&mut local)?;
    let state = Arc::new(Mutex::new(local));
    let shared = state.clone();
    std::thread::Builder::new()
        .name("snaptern-wl-clipboard".into())
        .spawn(move || {
            use std::os::fd::AsRawFd;
            let mut loops = 0u64;
            loop {
                loops += 1;
                if let Ok(mut s) = shared.lock() {
                    match queue.dispatch_pending(&mut s) {
                        Ok(n) if n > 0 => log::debug!("wayland clipboard: {n} events"),
                        Ok(_) => {}
                        Err(e) => {
                            log::warn!("wayland clipboard stopped: {e}");
                            return;
                        }
                    }
                }
                if loops % 20 == 0 {
                    log::debug!("wayland clipboard loop {loops}");
                }
                let _ = queue.flush();
                // Another reader (winit) may be reading the socket; then just retry.
                let Some(guard) = queue.prepare_read() else {
                    continue;
                };
                // Wait without holding the state lock, so reads never block on us.
                let mut pfd = libc::pollfd {
                    fd: guard.connection_fd().as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: one valid pollfd for the duration of the call.
                let ready = unsafe { libc::poll(&mut pfd, 1, 500) };
                if ready > 0 {
                    if let Err(e) = guard.read() {
                        log::warn!("wayland clipboard stopped: {e}");
                        return;
                    }
                } else {
                    drop(guard);
                }
            }
        })?;
    log::info!("listening to the Wayland clipboard");
    Ok(Worker { conn, state })
}

/// Starts listening before any real window exists: shows an invisible, non-activating
/// tiny window until its display connection is available, then calls `ready`. GNOME
/// sends the clipboard to a client only when one of its windows gains focus, so the
/// listener has to exist before Home or the editor appear. `ready` also runs after ~1 s
/// if the listener can't start (not Wayland, error).
pub fn start_early(ready: impl FnOnce() + 'static) {
    use slint::ComponentHandle;
    let Ok(probe) =
        crate::window_flags::with_flags(crate::window_flags::Flags::TOAST, crate::ProbeWindow::new)
    else {
        ready();
        return;
    };
    let _ = crate::window_flags::with_flags(crate::window_flags::Flags::TOAST, || probe.show());
    let ready = std::cell::Cell::new(Some(ready));
    let tries = std::cell::Cell::new(0);
    let timer = std::rc::Rc::new(slint::Timer::default());
    let keep = timer.clone();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(16),
        move || {
            tries.set(tries.get() + 1);
            attach(probe.window());
            if generation().is_some() || tries.get() > 60 {
                let _ = probe.hide();
                keep.stop();
                if let Some(f) = ready.take() {
                    f();
                }
            }
        },
    );
}

/// Mime type to request, in order of preference.
fn pick(mimes: &[String]) -> Option<&str> {
    const IMAGES: &[&str] = &[
        "image/png",
        "image/webp",
        "image/jpeg",
        "image/bmp",
        "image/tiff",
        "image/gif",
    ];
    IMAGES
        .iter()
        .find(|m| mimes.iter().any(|x| x == *m))
        .copied()
        .or_else(|| {
            mimes
                .iter()
                .any(|m| m == "text/uri-list")
                .then_some("text/uri-list")
        })
}

/// Changes whenever the clipboard does; `None` when not listening (not Wayland).
pub fn generation() -> Option<u64> {
    let worker = WORKER.get()?.as_ref()?;
    worker.state.lock().ok().map(|s| s.generation)
}

/// The clipboard's image, or its files when files were copied. `None` when the clipboard
/// has neither, when no Snaptern window has focus, or off Wayland.
pub fn read() -> Option<crate::clipboard::Pasted> {
    let worker = WORKER.get()?.as_ref()?;
    let (offer, mime) = {
        let state = worker.state.lock().ok()?;
        let (offer, mimes) = state.selection.as_ref()?;
        log::info!("wayland clipboard offers {mimes:?}");
        (offer.clone(), pick(mimes)?.to_string())
    };
    let (mut reader, writer) = std::io::pipe().ok()?;
    offer.receive(mime.clone(), writer.as_fd());
    worker.conn.flush().ok()?;
    drop(writer);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = tx.send(reader.read_to_end(&mut bytes).map(|_| bytes));
    });
    let bytes = rx.recv_timeout(Duration::from_secs(5)).ok()?.ok()?;
    if mime == "text/uri-list" {
        let files: Vec<_> = String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(|l| l.trim().strip_prefix("file://").map(percent_decode))
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_file())
            .collect();
        return (!files.is_empty()).then_some(crate::clipboard::Pasted::Files(files));
    }
    match image::load_from_memory(&bytes) {
        Ok(img) => Some(crate::clipboard::Pasted::Image(img.to_rgba8())),
        Err(e) => {
            log::warn!("clipboard {mime} could not be decoded: {e}");
            None
        }
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..(i + 3).min(s.len())], 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_png_then_files() {
        let m = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            pick(&m(&["text/plain", "image/jpeg", "image/png"])),
            Some("image/png")
        );
        assert_eq!(
            pick(&m(&["text/uri-list", "text/plain"])),
            Some("text/uri-list")
        );
        assert_eq!(pick(&m(&["text/plain"])), None);
        assert_eq!(percent_decode("/home/a%20b/x.png"), "/home/a b/x.png");
    }
}
