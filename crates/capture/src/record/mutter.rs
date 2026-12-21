//! GNOME Wayland recording source without the portal: Mutter's own ScreenCast D-Bus API
//! (`org.gnome.Mutter.ScreenCast`), the interface the portal and GNOME's screen recorder use.
//! No dialog, a recording indicator instead of screen sharing, and a stream of exactly the
//! recorded monitor or area. Only for unsandboxed apps (Flatpak and Snap must use the portal).

use super::wayland_cast::{CastCursor, SourceEnd};
use crate::{CaptureError, DisplayInfo, RecordCursor};
use futures_channel::oneshot;
use futures_util::StreamExt;
use futures_util::future::{Either, select};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::message::Type as MessageType;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const BUS: &str = "org.gnome.Mutter.ScreenCast";
const ROOT: &str = "/org/gnome/Mutter/ScreenCast";
const SESSION_IFACE: &str = "org.gnome.Mutter.ScreenCast.Session";
const STREAM_IFACE: &str = "org.gnome.Mutter.ScreenCast.Stream";
const NODE_TIMEOUT: Duration = Duration::from_secs(5);

/// Whether the recording of a target may use Mutter directly. Windows need their Mutter id,
/// which only Snaptern's GNOME Shell extension (`shell_windows`) provides.
pub(crate) fn wanted(
    window: bool,
    shell_windows: bool,
    flatpak: bool,
    snap: bool,
    force_portal: bool,
) -> bool {
    (!window || shell_windows) && !flatpak && !snap && !force_portal
}

/// [`wanted`] for this process's environment.
pub(crate) fn wanted_here(window: bool) -> bool {
    let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    let force_portal = std::env::var("SNAPTERN_WAYLAND_CAST").is_ok_and(|v| v == "portal");
    let shell = window && crate::gnome_shell::available();
    wanted(window, shell, set("FLATPAK_ID"), set("SNAP"), force_portal)
}

/// Mutter's cursor mode and what it gives. Mutter offers all three modes.
pub(crate) fn cursor_mode(want: RecordCursor) -> (u32, CastCursor) {
    match want {
        RecordCursor::Editable | RecordCursor::Hidden => (2, CastCursor::Metadata),
        RecordCursor::Baked => (1, CastCursor::Embedded),
    }
}

/// What Mutter records.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Source {
    /// A whole monitor, by connector (`eDP-1`).
    Monitor(String),
    /// A rectangle in stage coordinates.
    Area {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
    /// A window by its Mutter id (from the GNOME Shell extension).
    Window(u64),
}

/// One logical monitor from `org.gnome.Mutter.DisplayConfig.GetCurrentState`, in stage
/// coordinates.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LogicalMonitor {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub connectors: Vec<String>,
    pub scale: f64,
    pub primary: bool,
}

/// Stage size of a monitor whose current mode is `mode` pixels: the mode in the physical
/// layout mode, divided by the scale in the logical one; rotated by `transform`.
fn stage_size(mode: (i32, i32), scale: f64, transform: u32, physical: bool) -> (u32, u32) {
    let (w, h) = if transform % 2 == 1 {
        (mode.1, mode.0)
    } else {
        mode
    };
    let k = if physical || scale <= 0.0 { 1.0 } else { scale };
    let size = |v: i32| (v.max(0) as f64 / k).round() as u32;
    (size(w), size(h))
}

/// Monitor layout: in the physical layout mode stage coordinates are physical pixels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Layout {
    pub physical: bool,
    pub monitors: Vec<LogicalMonitor>,
}

/// The logical monitor showing `display`: same connector, else same logical position, else
/// the only one.
fn monitor_for<'a>(layout: &'a Layout, display: &DisplayInfo) -> Option<&'a LogicalMonitor> {
    let ms = &layout.monitors;
    ms.iter()
        .find(|m| m.connectors.contains(&display.name))
        .or_else(|| {
            (!layout.physical)
                .then(|| ms.iter().find(|m| (m.x, m.y) == (display.x, display.y)))
                .flatten()
        })
        .or_else(|| (ms.len() == 1).then(|| &ms[0]))
}

/// The Mutter source for a whole display, or for `region` (logical, relative to the display).
pub(crate) fn source_for(
    layout: &Layout,
    display: &DisplayInfo,
    region: Option<(i32, i32, u32, u32)>,
) -> Result<Source, CaptureError> {
    let m = monitor_for(layout, display).ok_or_else(|| {
        CaptureError::Other(format!("display {} is not a Mutter monitor", display.name))
    })?;
    let Some((x, y, w, h)) = region else {
        return m
            .connectors
            .first()
            .map(|c| Source::Monitor(c.clone()))
            .ok_or_else(|| CaptureError::Other("monitor without a connector".into()));
    };
    let (x, y, w, h) =
        super::clip_to(x, y, w, h, display.width, display.height).ok_or_else(super::outside)?;
    // The display's units differ from the stage's (xcap divides every monitor by the largest
    // scale of all of them), so scale by the monitor's stage size over the display's size.
    let ratio = |stage: u32, shown: u32| {
        if stage == 0 || shown == 0 {
            1.0
        } else {
            stage as f64 / shown as f64
        }
    };
    let (kx, ky) = (
        ratio(m.width, display.width),
        ratio(m.height, display.height),
    );
    let px = |v: u32, k: f64| (v as f64 * k).round() as i32;
    Ok(Source::Area {
        x: m.x + px(x, kx),
        y: m.y + px(y, ky),
        width: px(w, kx),
        height: px(h, ky),
    })
}

fn dbus_err(e: impl std::fmt::Display) -> CaptureError {
    CaptureError::Other(format!("Mutter screen cast: {e}"))
}

/// The session bus, when Mutter's ScreenCast service is on it.
pub(crate) fn connect() -> Result<Connection, CaptureError> {
    let conn = Connection::session().map_err(dbus_err)?;
    let dbus = zbus::blocking::fdo::DBusProxy::new(&conn).map_err(dbus_err)?;
    let name = zbus::names::BusName::try_from(BUS).map_err(dbus_err)?;
    if !dbus.name_has_owner(name).map_err(dbus_err)? {
        return Err(CaptureError::Unsupported(format!("{BUS} is not running")));
    }
    Ok(conn)
}

type MonitorMode = (
    String,
    i32,
    i32,
    f64,
    f64,
    Vec<f64>,
    HashMap<String, OwnedValue>,
);
type Monitor = (
    (String, String, String, String),
    Vec<MonitorMode>,
    HashMap<String, OwnedValue>,
);
type Logical = (
    i32,
    i32,
    f64,
    u32,
    bool,
    Vec<(String, String, String, String)>,
    HashMap<String, OwnedValue>,
);
type State = (u32, Vec<Monitor>, Vec<Logical>, HashMap<String, OwnedValue>);

pub(crate) fn layout(conn: &Connection) -> Result<Layout, CaptureError> {
    let proxy = Proxy::new(
        conn,
        "org.gnome.Mutter.DisplayConfig",
        "/org/gnome/Mutter/DisplayConfig",
        "org.gnome.Mutter.DisplayConfig",
    )
    .map_err(dbus_err)?;
    let (_, monitors, logical, props): State =
        proxy.call("GetCurrentState", &()).map_err(dbus_err)?;
    let physical = props.get("layout-mode").and_then(|v| u32::try_from(v).ok()) == Some(2);
    let current_mode = |connector: &str| {
        monitors
            .iter()
            .find(|m| m.0.0 == connector)
            .and_then(|m| {
                m.1.iter().find(|mode| {
                    mode.6
                        .get("is-current")
                        .and_then(|v| bool::try_from(v).ok())
                        .unwrap_or(false)
                })
            })
            .map(|mode| (mode.1, mode.2))
    };
    Ok(Layout {
        physical,
        monitors: logical
            .into_iter()
            .map(|(x, y, scale, transform, primary, monitors, _)| {
                let connectors: Vec<String> = monitors.into_iter().map(|m| m.0).collect();
                let mode = connectors
                    .iter()
                    .find_map(|c| current_mode(c))
                    .unwrap_or((0, 0));
                let (width, height) = stage_size(mode, scale, transform, physical);
                LogicalMonitor {
                    x,
                    y,
                    width,
                    height,
                    connectors,
                    scale,
                    primary,
                }
            })
            .collect(),
    })
}

/// A started Mutter screen-cast session. Stopped when dropped.
pub(crate) struct Session {
    conn: Connection,
    path: OwnedObjectPath,
    stopped: bool,
    /// Ends the signal thread (dropping it does too).
    stop_watch: Option<oneshot::Sender<()>>,
}

impl Session {
    /// Creates the session, adds the stream and starts it; returns the PipeWire node.
    /// `ended` is set when Mutter closes the session (e.g. from GNOME's top bar).
    pub fn open(
        conn: Connection,
        source: &Source,
        cursor_mode: u32,
        ended: Arc<SourceEnd>,
    ) -> Result<(Session, u32), CaptureError> {
        let root = Proxy::new(&conn, BUS, ROOT, "org.gnome.Mutter.ScreenCast").map_err(dbus_err)?;
        let path: OwnedObjectPath = root
            .call("CreateSession", &(HashMap::<&str, Value>::new(),))
            .map_err(dbus_err)?;
        let mut session = Session {
            conn,
            path,
            stopped: false,
            stop_watch: None,
        };
        let node = session.record(source, cursor_mode, ended)?;
        Ok((session, node))
    }

    fn record(
        &mut self,
        source: &Source,
        cursor_mode: u32,
        ended: Arc<SourceEnd>,
    ) -> Result<u32, CaptureError> {
        let proxy =
            Proxy::new(&self.conn, BUS, self.path.as_str(), SESSION_IFACE).map_err(dbus_err)?;
        let mut props: HashMap<&str, Value> = HashMap::new();
        props.insert("cursor-mode", Value::U32(cursor_mode));
        props.insert("is-recording", Value::Bool(true));
        let stream: OwnedObjectPath = match source {
            Source::Monitor(connector) => proxy.call("RecordMonitor", &(connector.as_str(), props)),
            Source::Area {
                x,
                y,
                width,
                height,
            } => proxy.call("RecordArea", &(*x, *y, *width, *height, props)),
            Source::Window(id) => {
                props.insert("window-id", Value::U64(*id));
                proxy.call("RecordWindow", &(props,))
            }
        }
        .map_err(dbus_err)?;
        // Subscribe before Start: the node is announced right after it.
        let rule = zbus::MatchRule::builder()
            .msg_type(MessageType::Signal)
            .sender(BUS)
            .map_err(dbus_err)?
            .path_namespace(ROOT)
            .map_err(dbus_err)?
            .build();
        let signals = MessageIterator::for_match_rule(rule, &self.conn, Some(16))
            .map_err(dbus_err)?
            .into_inner();
        let (node_tx, node_rx) = mpsc::channel();
        let (stop_tx, stop_rx) = oneshot::channel();
        let session_path = self.path.clone();
        std::thread::Builder::new()
            .name("mutter-cast".into())
            .spawn(move || {
                pollster::block_on(watch(
                    signals,
                    &session_path,
                    &stream,
                    node_tx,
                    stop_rx,
                    &ended,
                ))
            })
            .map_err(|e| CaptureError::Other(e.to_string()))?;
        self.stop_watch = Some(stop_tx);
        proxy.call::<_, _, ()>("Start", &()).map_err(dbus_err)?;
        node_rx
            .recv_timeout(NODE_TIMEOUT)
            .map_err(|_| dbus_err("no PipeWire stream was announced"))
    }

    pub fn stop(&mut self) {
        if std::mem::replace(&mut self.stopped, true) {
            return;
        }
        let result = Proxy::new(&self.conn, BUS, self.path.as_str(), SESSION_IFACE)
            .and_then(|p| p.call::<_, _, ()>("Stop", &()));
        if let Err(e) = result {
            log::debug!("Mutter screen cast: stopping the session: {e}");
        }
        if let Some(stop) = self.stop_watch.take() {
            let _ = stop.send(());
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Forwards the stream's node id and flags the session's end. Returns when the session closes
/// (Mutter also emits `Closed` after our own `Stop`) or `stop` fires or is dropped.
async fn watch(
    mut signals: zbus::MessageStream,
    session: &OwnedObjectPath,
    stream: &OwnedObjectPath,
    node: mpsc::Sender<u32>,
    mut stop: oneshot::Receiver<()>,
    ended: &SourceEnd,
) {
    loop {
        let msg = match select(signals.next(), &mut stop).await {
            Either::Left((Some(Ok(msg)), _)) => msg,
            _ => break,
        };
        let header = msg.header();
        let (Some(path), Some(member)) = (header.path(), header.member()) else {
            continue;
        };
        let iface = header.interface().map(|i| i.as_str());
        if path.as_str() == stream.as_str()
            && iface == Some(STREAM_IFACE)
            && member == "PipeWireStreamAdded"
        {
            if let Ok(id) = msg.body().deserialize::<u32>() {
                let _ = node.send(id);
            }
        } else if path.as_str() == session.as_str()
            && iface == Some(SESSION_IFACE)
            && member == "Closed"
        {
            ended.end();
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(name: &str, x: i32, y: i32, w: u32, h: u32) -> DisplayInfo {
        DisplayInfo {
            id: 1,
            name: name.into(),
            x,
            y,
            width: w,
            height: h,
            scale_factor: 2.0,
            primary: true,
        }
    }

    fn monitor(connector: &str, x: i32, y: i32, (width, height): (u32, u32)) -> LogicalMonitor {
        LogicalMonitor {
            x,
            y,
            width,
            height,
            connectors: vec![connector.into()],
            scale: 1.0,
            primary: false,
        }
    }

    #[test]
    fn native_only_for_unsandboxed_screens_regions_and_shell_windows() {
        assert!(wanted(false, false, false, false, false));
        assert!(!wanted(true, false, false, false, false));
        assert!(wanted(true, true, false, false, false));
        assert!(!wanted(true, true, true, false, false));
        assert!(!wanted(false, false, true, false, false));
        assert!(!wanted(false, false, false, true, false));
        assert!(!wanted(false, false, false, false, true));
    }

    #[test]
    fn cursor_modes() {
        assert_eq!(
            cursor_mode(RecordCursor::Editable),
            (2, CastCursor::Metadata)
        );
        assert_eq!(cursor_mode(RecordCursor::Hidden), (2, CastCursor::Metadata));
        assert_eq!(cursor_mode(RecordCursor::Baked), (1, CastCursor::Embedded));
    }

    #[test]
    fn displays_record_their_connector() {
        let layout = Layout {
            physical: false,
            monitors: vec![
                monitor("eDP-1", 0, 0, (1440, 900)),
                monitor("DP-2", 1440, 0, (1920, 1080)),
            ],
        };
        let by_name = display("DP-2", 1440, 0, 1920, 1080);
        assert_eq!(
            source_for(&layout, &by_name, None).unwrap(),
            Source::Monitor("DP-2".into())
        );
        let by_position = display("DELL U2720Q", 1440, 0, 1920, 1080);
        assert_eq!(
            source_for(&layout, &by_position, None).unwrap(),
            Source::Monitor("DP-2".into())
        );
        assert!(source_for(&layout, &display("?", 9, 9, 10, 10), None).is_err());
    }

    #[test]
    fn regions_become_stage_areas() {
        let logical = Layout {
            physical: false,
            monitors: vec![
                monitor("eDP-1", 0, 0, (1440, 900)),
                monitor("DP-2", 1440, 0, (1920, 1080)),
            ],
        };
        let d = display("DP-2", 1440, 0, 1920, 1080);
        assert_eq!(
            source_for(&logical, &d, Some((100, 50, 640, 480))).unwrap(),
            Source::Area {
                x: 1540,
                y: 50,
                width: 640,
                height: 480
            }
        );
        // Clipped to the display.
        assert_eq!(
            source_for(&logical, &d, Some((1800, 1000, 640, 480))).unwrap(),
            Source::Area {
                x: 3240,
                y: 1000,
                width: 120,
                height: 80
            }
        );
        let physical = Layout {
            physical: true,
            monitors: vec![
                monitor("eDP-1", 0, 0, (2880, 1800)),
                monitor("DP-2", 2880, 0, (1920, 1080)),
            ],
        };
        let e = display("eDP-1", 0, 0, 1440, 900);
        assert_eq!(
            source_for(&physical, &e, Some((10, 20, 300, 200))).unwrap(),
            Source::Area {
                x: 20,
                y: 40,
                width: 600,
                height: 400
            }
        );
        assert!(source_for(&logical, &d, Some((5000, 0, 10, 10))).is_err());
    }

    #[test]
    fn stage_sizes_follow_the_layout_mode() {
        assert_eq!(stage_size((2880, 1800), 2.0, 0, false), (1440, 900));
        assert_eq!(stage_size((2880, 1800), 2.0, 0, true), (2880, 1800));
        assert_eq!(stage_size((2880, 1800), 1.5, 0, false), (1920, 1200));
        assert_eq!(stage_size((1920, 1080), 1.0, 1, false), (1080, 1920));
    }

    /// A 2x laptop panel next to a 1x monitor: xcap divides both by the largest scale (2),
    /// so the region is scaled by each monitor's stage size over the display's size.
    #[test]
    fn mixed_scales_record_the_selected_rect() {
        let laptop = (2880, 1800);
        let external = (1920, 1080);
        let shown_laptop = display("eDP-1", 0, 0, 1440, 900);
        let shown_external = display("DP-2", 720, 0, 960, 540);
        let region = Some((100, 50, 320, 240));

        let logical = Layout {
            physical: false,
            monitors: vec![
                monitor("eDP-1", 0, 0, stage_size(laptop, 2.0, 0, false)),
                monitor("DP-2", 1440, 0, stage_size(external, 1.0, 0, false)),
            ],
        };
        let shown_laptop_logical = display("eDP-1", 0, 0, 720, 450);
        assert_eq!(
            source_for(&logical, &shown_laptop_logical, region).unwrap(),
            Source::Area {
                x: 200,
                y: 100,
                width: 640,
                height: 480
            }
        );
        assert_eq!(
            source_for(&logical, &shown_external, region).unwrap(),
            Source::Area {
                x: 1640,
                y: 100,
                width: 640,
                height: 480
            }
        );

        let physical = Layout {
            physical: true,
            monitors: vec![
                monitor("eDP-1", 0, 0, stage_size(laptop, 2.0, 0, true)),
                monitor("DP-2", 2880, 0, stage_size(external, 1.0, 0, true)),
            ],
        };
        assert_eq!(
            source_for(&physical, &shown_laptop, region).unwrap(),
            Source::Area {
                x: 200,
                y: 100,
                width: 640,
                height: 480
            }
        );
        assert_eq!(
            source_for(&physical, &shown_external, region).unwrap(),
            Source::Area {
                x: 3080,
                y: 100,
                width: 640,
                height: 480
            }
        );
    }
}
