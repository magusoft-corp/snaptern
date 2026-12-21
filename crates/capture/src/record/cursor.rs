//! Cursor tracking while recording; the track types live in `snaptern_core::cursor`.
//!
//! A thread polls the pointer at ~60 Hz. Button edges come from an event source where the
//! platform has one (XInput2 raw events on X11, "pressed since last poll" counters on macOS
//! and Windows), so clicks shorter than the poll interval are not lost. On Wayland the
//! position and shape come from the screen-cast stream's cursor metadata ([`CursorFeed`])
//! and the buttons from the mouse devices in `/dev/input` (readable by the `input` group).

use super::Clock;
pub use snaptern_core::cursor::{
    CURSOR_TRACK_VERSION, CursorSample, CursorTrack, cursor_track_path, shape,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// Maps pointer coordinates (platform pointer space) into video pixels.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CursorMapping {
    pub origin_x: f64,
    pub origin_y: f64,
    pub scale: f64,
    pub width: u32,
    pub height: u32,
}

/// Latest cursor state published by the Wayland screen-cast stream (stream pixels).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct FeedState {
    pub x: f64,
    pub y: f64,
    pub shape: u8,
    /// At least one position arrived.
    pub valid: bool,
}

pub(crate) type CursorFeed = Arc<Mutex<FeedState>>;

/// A button changing state (bit 0 left, bit 1 right, bit 2 middle).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Edge {
    pub bit: u8,
    pub down: bool,
}

/// One poll of the pointer source.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Poll {
    pub x: f64,
    pub y: f64,
    /// Buttons held right now.
    pub buttons: u8,
    /// Button changes since the previous poll, oldest first (may be empty).
    pub edges: Vec<Edge>,
    pub shape: u8,
}

/// Seconds between the samples emitted for button edges that arrived in the same poll.
const EDGE_STEP: f64 = 0.001;
/// A stationary pointer still gets one sample per second.
const HEARTBEAT: f64 = 1.0;

/// Turns polls into track samples (pure, unit-tested).
#[derive(Debug, Default)]
pub(crate) struct TrackBuilder {
    samples: Vec<CursorSample>,
    buttons: u8,
    last_t: f64,
}

impl TrackBuilder {
    pub fn push(&mut self, t: f64, x: f32, y: f32, poll: &Poll) {
        let t = t.max(self.samples.last().map_or(0.0, |s| s.t));
        let mut at = t;
        let mut emitted = false;
        for e in &poll.edges {
            let next = if e.down {
                self.buttons | e.bit
            } else {
                self.buttons & !e.bit
            };
            if next != self.buttons {
                self.buttons = next;
                self.emit(at, x, y, poll.shape);
                at += EDGE_STEP;
                emitted = true;
            }
        }
        // Without edges the polled state is authoritative (also repairs a lost event).
        if poll.edges.is_empty() {
            self.buttons = poll.buttons;
        }
        if emitted {
            return;
        }
        let changed = self.samples.last().is_none_or(|s| {
            s.x != x || s.y != y || s.buttons != self.buttons || s.shape != poll.shape
        });
        if changed || t - self.last_t >= HEARTBEAT {
            self.emit(t, x, y, poll.shape);
        }
    }

    fn emit(&mut self, t: f64, x: f32, y: f32, shape: u8) {
        self.samples.push(CursorSample {
            t,
            x,
            y,
            buttons: self.buttons,
            shape,
        });
        self.last_t = t;
    }

    pub fn finish(self) -> Vec<CursorSample> {
        self.samples
    }
}

/// Edges implied by two polled button states and a "pressed since the last poll" mask
/// (macOS event counters, Windows `GetAsyncKeyState` bit 0).
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(crate) fn edges_from_states(prev: u8, now: u8, pressed_since: u8) -> Vec<Edge> {
    let mut out = Vec::new();
    for bit in [1u8, 2, 4] {
        let (was, is, pressed) = (prev & bit != 0, now & bit != 0, pressed_since & bit != 0);
        let seq: &[bool] = match (was, is, pressed) {
            (false, true, _) => &[true],
            (true, false, false) => &[false],
            (true, false, true) => &[false, true, false],
            (false, false, true) => &[true, false],
            (true, true, true) => &[false, true],
            _ => &[],
        };
        out.extend(seq.iter().map(|&down| Edge { bit, down }));
    }
    out
}

/// Shape id of an X11 / freedesktop cursor-theme name (unknown names map to the arrow).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn shape_from_name(name: &str) -> u8 {
    match name.to_ascii_lowercase().as_str() {
        "hand"
        | "hand1"
        | "hand2"
        | "pointer"
        | "pointing_hand"
        | "e29285e634086352946a0e7090d73106"
        | "9d800788f1b08800ae810202380a0822" => shape::POINTER,
        "xterm" | "text" | "ibeam" | "vertical-text" => shape::TEXT,
        "crosshair" | "cross" | "tcross" | "cross_reverse" | "diamond_cross" | "cell" => {
            shape::CROSSHAIR
        }
        "openhand" | "grab" | "fleur" | "move" | "all-scroll" | "size_all" | "dnd-move" => {
            shape::GRAB
        }
        "closedhand" | "grabbing" | "dnd-none" => shape::GRABBING,
        "sb_h_double_arrow"
        | "h_double_arrow"
        | "ew-resize"
        | "col-resize"
        | "e-resize"
        | "w-resize"
        | "size_hor"
        | "left_side"
        | "right_side"
        | "split_h"
        | "14fef782d02440884392942c11205230"
        | "028006030e0e7ebffc7f7070c0600140" => shape::RESIZE_H,
        "sb_v_double_arrow"
        | "v_double_arrow"
        | "ns-resize"
        | "row-resize"
        | "n-resize"
        | "s-resize"
        | "size_ver"
        | "top_side"
        | "bottom_side"
        | "split_v"
        | "2870a09082c103050810ffdffffe0204"
        | "00008160000006810000408080010102" => shape::RESIZE_V,
        "not-allowed"
        | "crossed_circle"
        | "forbidden"
        | "no-drop"
        | "circle"
        | "03b6e0fcb3499374a867c041f52298f0" => shape::NOT_ALLOWED,
        "watch"
        | "wait"
        | "progress"
        | "left_ptr_watch"
        | "half-busy"
        | "clock"
        | "08e8e1c95fe2fc01f976f1e063a24ccd"
        | "3ecb610c1bf2410f44200f48c40d3599" => shape::WAIT,
        _ => shape::ARROW,
    }
}

/// Classifies a cursor bitmap by its opaque area and hotspot (Wayland gives no names).
/// `alpha(x, y)` returns the pixel's alpha. `None` for a fully transparent (hidden) cursor.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn shape_from_bitmap(
    width: u32,
    height: u32,
    hot_x: i32,
    hot_y: i32,
    alpha: impl Fn(u32, u32) -> u8,
) -> Option<u8> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    let mut opaque = 0u32;
    for y in 0..height {
        for x in 0..width {
            if alpha(x, y) > 32 {
                opaque += 1;
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if opaque == 0 {
        return None;
    }
    let (bw, bh) = ((x1 - x0) as f32, (y1 - y0) as f32);
    let rx = (hot_x as f32 - x0 as f32) / bw;
    let ry = (hot_y as f32 - y0 as f32) / bh;
    let fill = opaque as f32 / (bw * bh);
    let centered = (0.25..=0.75).contains(&rx) && (0.25..=0.75).contains(&ry);
    Some(if rx <= 0.2 && ry <= 0.2 {
        shape::ARROW
    } else if ry <= 0.2 && (0.2..=0.65).contains(&rx) {
        shape::POINTER
    } else if centered && bw / bh < 0.42 {
        shape::TEXT
    } else if centered && bw / bh < 0.62 {
        shape::RESIZE_V
    } else if centered && bh / bw < 0.62 {
        shape::RESIZE_H
    } else if centered && fill < 0.3 {
        shape::CROSSHAIR
    } else {
        shape::ARROW
    })
}

pub(crate) struct Tracker {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<Vec<CursorSample>>,
    mapping: CursorMapping,
    cursor_in_video: bool,
}

impl Tracker {
    /// Starts polling the system pointer, or the Wayland stream's cursor `feed` when given.
    /// Returns `None` when no source is available (Wayland without cursor metadata).
    pub fn start(
        mapping: CursorMapping,
        clock: Arc<Clock>,
        feed: Option<CursorFeed>,
        cursor_in_video: bool,
    ) -> Option<Tracker> {
        let mut source = match feed {
            Some(feed) => {
                let buttons = evdev::Buttons::open();
                if buttons.is_none() {
                    log::warn!(
                        "clicks are not recorded: no readable mouse in /dev/input \
                         (add the user to the input group)"
                    );
                }
                Source::Feed(feed, buttons)
            }
            None => Source::System(PointerSource::open()?),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("cursor-track".into())
            .spawn(move || {
                let mut track = TrackBuilder::default();
                while !stop_flag.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_micros(16_667));
                    // Always drain events so a pause doesn't replay them on resume.
                    let poll = source.poll();
                    if clock.is_paused() {
                        continue;
                    }
                    let Some(poll) = poll else { continue };
                    let t = clock.elapsed().as_secs_f64();
                    let x = ((poll.x - mapping.origin_x) * mapping.scale) as f32;
                    let y = ((poll.y - mapping.origin_y) * mapping.scale) as f32;
                    track.push(t, x, y, &poll);
                }
                track.finish()
            })
            .ok()?;
        Some(Tracker {
            stop,
            handle,
            mapping,
            cursor_in_video,
        })
    }

    pub fn finish(self) -> CursorTrack {
        self.stop.store(true, Ordering::Relaxed);
        let samples = self.handle.join().unwrap_or_default();
        CursorTrack {
            version: CURSOR_TRACK_VERSION,
            width: self.mapping.width,
            height: self.mapping.height,
            samples,
            cursor_in_video: self.cursor_in_video,
        }
    }
}

enum Source {
    System(PointerSource),
    Feed(CursorFeed, Option<evdev::Buttons>),
}

impl Source {
    fn poll(&mut self) -> Option<Poll> {
        match self {
            Source::System(s) => s.poll(),
            Source::Feed(feed, buttons) => {
                let (held, edges) = buttons.as_mut().map(|b| b.poll()).unwrap_or_default();
                let f = *feed.lock().unwrap_or_else(|e| e.into_inner());
                f.valid.then_some(Poll {
                    x: f.x,
                    y: f.y,
                    buttons: held,
                    edges,
                    shape: f.shape,
                })
            }
        }
    }
}

/// Mouse buttons read from the input devices: Wayland gives apps no global pointer buttons.
#[cfg(target_os = "linux")]
pub(crate) mod evdev {
    use super::Edge;
    use std::fs::File;
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    const EV_KEY: u16 = 1;
    const BTN_LEFT: u16 = 0x110;
    const BTN_RIGHT: u16 = 0x111;
    const BTN_MIDDLE: u16 = 0x112;
    /// `KEY_MAX + 1` bits.
    const KEY_BYTES: usize = 0x300 / 8;
    const EVENT_SIZE: usize = std::mem::size_of::<libc::input_event>();

    /// The devices with a left button (mice, touchpads) that this user may read.
    pub(crate) struct Buttons {
        devices: Vec<File>,
        held: u8,
    }

    impl Buttons {
        pub fn open() -> Option<Buttons> {
            let devices: Vec<File> = std::fs::read_dir("/dev/input")
                .ok()?
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
                .filter_map(|e| {
                    std::fs::OpenOptions::new()
                        .read(true)
                        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
                        .open(e.path())
                        .ok()
                })
                .filter(has_left_button)
                .collect();
            (!devices.is_empty()).then_some(Buttons { devices, held: 0 })
        }

        /// Buttons held now and the changes since the previous poll.
        pub fn poll(&mut self) -> (u8, Vec<Edge>) {
            let mut edges = Vec::new();
            let mut buf = [0u8; EVENT_SIZE * 64];
            for device in &mut self.devices {
                while let Ok(n) = device.read(&mut buf) {
                    if n < EVENT_SIZE {
                        break;
                    }
                    edges.extend(parse(&buf[..n]));
                }
            }
            for e in &edges {
                if e.down {
                    self.held |= e.bit;
                } else {
                    self.held &= !e.bit;
                }
            }
            (self.held, edges)
        }
    }

    fn has_left_button(device: &File) -> bool {
        let mut bits = [0u8; KEY_BYTES];
        // EVIOCGBIT(EV_KEY, KEY_BYTES)
        let request = (2u64 << 30)
            | ((KEY_BYTES as u64) << 16)
            | (u64::from(b'E') << 8)
            | (0x20 + u64::from(EV_KEY));
        // SAFETY: the kernel writes at most KEY_BYTES bytes into `bits`.
        let r = unsafe { libc::ioctl(device.as_raw_fd(), request as _, bits.as_mut_ptr()) };
        r >= 0 && bits[usize::from(BTN_LEFT / 8)] & (1 << (BTN_LEFT % 8)) != 0
    }

    /// Button edges in a buffer of `input_event`s (key repeats are ignored).
    pub(super) fn parse(bytes: &[u8]) -> Vec<Edge> {
        bytes
            .as_chunks::<EVENT_SIZE>()
            .0
            .iter()
            .filter_map(|e| {
                let at = EVENT_SIZE - 8;
                let kind = u16::from_ne_bytes([e[at], e[at + 1]]);
                let code = u16::from_ne_bytes([e[at + 2], e[at + 3]]);
                let value = i32::from_ne_bytes([e[at + 4], e[at + 5], e[at + 6], e[at + 7]]);
                let bit = match code {
                    BTN_LEFT => 1,
                    BTN_RIGHT => 2,
                    BTN_MIDDLE => 4,
                    _ => return None,
                };
                (kind == EV_KEY && value != 2).then_some(Edge {
                    bit,
                    down: value == 1,
                })
            })
            .collect()
    }

    #[cfg(test)]
    pub(super) fn event(kind: u16, code: u16, value: i32) -> Vec<u8> {
        let mut e = vec![0u8; EVENT_SIZE];
        let at = EVENT_SIZE - 8;
        e[at..at + 2].copy_from_slice(&kind.to_ne_bytes());
        e[at + 2..at + 4].copy_from_slice(&code.to_ne_bytes());
        e[at + 4..].copy_from_slice(&value.to_ne_bytes());
        e
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) mod evdev {
    use super::Edge;

    pub(crate) struct Buttons;

    impl Buttons {
        pub fn open() -> Option<Buttons> {
            None
        }

        pub fn poll(&mut self) -> (u8, Vec<Edge>) {
            (0, Vec::new())
        }
    }
}

#[cfg(target_os = "linux")]
use linux::PointerSource;

#[cfg(target_os = "linux")]
mod linux {
    use super::{Edge, Poll, shape, shape_from_name};
    use std::collections::HashMap;
    use xcb::{Xid, x, xfixes, xinput};

    /// X11 pointer: `QueryPointer` for position, XInput2 raw button events for clicks and
    /// XFixes cursor-change notifications for the shape name.
    pub(crate) struct PointerSource {
        conn: xcb::Connection,
        root: x::Window,
        xi2: bool,
        shape: u8,
        names: HashMap<u32, u8>,
    }

    impl PointerSource {
        pub fn open() -> Option<PointerSource> {
            if crate::is_wayland() {
                return None;
            }
            let (conn, screen_num) = xcb::Connection::connect_with_extensions(
                None,
                &[],
                &[xcb::Extension::XFixes, xcb::Extension::Input],
            )
            .ok()?;
            let root = conn
                .get_setup()
                .roots()
                .nth(screen_num.max(0) as usize)?
                .root();
            let has_xfixes = conn
                .active_extensions()
                .any(|a| a == xcb::Extension::XFixes);
            let has_xi = conn.active_extensions().any(|a| a == xcb::Extension::Input);
            let mut src = PointerSource {
                xi2: false,
                shape: shape::ARROW,
                names: HashMap::new(),
                root,
                conn,
            };
            if has_xfixes && src.init_xfixes().is_none() {
                log::debug!("XFixes unavailable: cursor shapes are not recorded");
            }
            if has_xi {
                src.xi2 = src.init_xi2().is_some();
            }
            if !src.xi2 {
                log::debug!("XInput2 unavailable: clicks are polled");
            }
            let _ = src.conn.flush();
            Some(src)
        }

        fn init_xfixes(&mut self) -> Option<()> {
            let c = &self.conn;
            let v = c
                .wait_for_reply(c.send_request(&xfixes::QueryVersion {
                    client_major_version: 5,
                    client_minor_version: 0,
                }))
                .ok()?;
            if v.major_version() < 2 {
                return None;
            }
            c.send_and_check_request(&xfixes::SelectCursorInput {
                window: self.root,
                event_mask: xfixes::CursorNotifyMask::DISPLAY_CURSOR,
            })
            .ok()?;
            let img = c
                .wait_for_reply(c.send_request(&xfixes::GetCursorImageAndName {}))
                .ok()?;
            self.shape = shape_from_name(&img.name().to_utf8());
            Some(())
        }

        fn init_xi2(&self) -> Option<()> {
            let c = &self.conn;
            let v = c
                .wait_for_reply(c.send_request(&xinput::XiQueryVersion {
                    major_version: 2,
                    minor_version: 0,
                }))
                .ok()?;
            if v.major_version() < 2 {
                return None;
            }
            let mask = xinput::EventMaskBuf::new(
                xinput::Device::AllMaster,
                &[xinput::XiEventMask::RAW_BUTTON_PRESS | xinput::XiEventMask::RAW_BUTTON_RELEASE],
            );
            c.send_and_check_request(&xinput::XiSelectEvents {
                window: self.root,
                masks: &[mask],
            })
            .ok()
        }

        fn shape_of_atom(&mut self, atom: x::Atom) -> u8 {
            if atom.is_none() {
                return shape::ARROW;
            }
            if let Some(&s) = self.names.get(&atom.resource_id()) {
                return s;
            }
            let c = &self.conn;
            let s = c
                .wait_for_reply(c.send_request(&x::GetAtomName { atom }))
                .map_or(shape::ARROW, |r| shape_from_name(&r.name().to_utf8()));
            self.names.insert(atom.resource_id(), s);
            s
        }

        pub fn poll(&mut self) -> Option<Poll> {
            let mut edges = Vec::new();
            loop {
                match self.conn.poll_for_event() {
                    Ok(Some(xcb::Event::XFixes(xfixes::Event::CursorNotify(e)))) => {
                        self.shape = self.shape_of_atom(e.name());
                    }
                    Ok(Some(xcb::Event::Input(xinput::Event::RawButtonPress(e)))) => {
                        edges.extend(button_bit(e.detail()).map(|bit| Edge { bit, down: true }));
                    }
                    Ok(Some(xcb::Event::Input(xinput::Event::RawButtonRelease(e)))) => {
                        edges.extend(button_bit(e.detail()).map(|bit| Edge { bit, down: false }));
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(xcb::Error::Protocol(_)) => {}
                    Err(_) => return None,
                }
            }
            let c = &self.conn;
            let reply = c
                .wait_for_reply(c.send_request(&x::QueryPointer { window: self.root }))
                .ok()?;
            let mask = reply.mask();
            let mut buttons = 0u8;
            for (m, bit) in [
                (x::KeyButMask::BUTTON1, 1),
                (x::KeyButMask::BUTTON3, 2),
                (x::KeyButMask::BUTTON2, 4),
            ] {
                if mask.contains(m) {
                    buttons |= bit;
                }
            }
            Some(Poll {
                x: reply.root_x() as f64,
                y: reply.root_y() as f64,
                buttons,
                edges,
                shape: self.shape,
            })
        }
    }

    /// Track bit of an X button number; wheel and extra buttons are ignored.
    fn button_bit(detail: u32) -> Option<u8> {
        match detail {
            1 => Some(1),
            3 => Some(2),
            2 => Some(4),
            _ => None,
        }
    }
}

#[cfg(target_os = "macos")]
struct PointerSource {
    buttons: u8,
    counters: [u32; 3],
    tick: u32,
    shape: u8,
    shapes: Vec<(u64, u8)>,
}

#[cfg(target_os = "macos")]
impl PointerSource {
    fn open() -> Option<PointerSource> {
        let mut s = PointerSource {
            buttons: 0,
            counters: [0; 3],
            tick: 0,
            shape: shape::ARROW,
            shapes: Vec::new(),
        };
        s.counters = Self::counters();
        s.shapes = Self::standard_shapes();
        Some(s)
    }

    /// Mouse-down counters (left, right, other) of the session event source.
    fn counters() -> [u32; 3] {
        use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
        let state = CGEventSourceStateID::CombinedSessionState;
        [
            CGEventType::LeftMouseDown,
            CGEventType::RightMouseDown,
            CGEventType::OtherMouseDown,
        ]
        .map(|t| CGEventSource::counter_for_event_type(state, t))
    }

    fn image_hash(cursor: &objc2_app_kit::NSCursor) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let data = cursor.image().TIFFRepresentation()?;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        data.to_vec().hash(&mut h);
        Some(h.finish())
    }

    fn standard_shapes() -> Vec<(u64, u8)> {
        use objc2::rc::Retained;
        use objc2::{ClassType, msg_send};
        use objc2_app_kit::NSCursor;
        // Without an NSApplication (snaptern-cli, snaptern-mcp) AppKit returns nil for
        // the standard cursors, which the generated bindings turn into a panic.
        macro_rules! cursor {
            ($name:ident) => {{
                let c: Option<Retained<NSCursor>> = unsafe { msg_send![NSCursor::class(), $name] };
                c
            }};
        }
        let list = [
            (cursor!(arrowCursor), shape::ARROW),
            (cursor!(pointingHandCursor), shape::POINTER),
            (cursor!(IBeamCursor), shape::TEXT),
            (cursor!(crosshairCursor), shape::CROSSHAIR),
            (cursor!(openHandCursor), shape::GRAB),
            (cursor!(closedHandCursor), shape::GRABBING),
            (cursor!(resizeLeftRightCursor), shape::RESIZE_H),
            (cursor!(resizeUpDownCursor), shape::RESIZE_V),
            (cursor!(operationNotAllowedCursor), shape::NOT_ALLOWED),
        ];
        list.iter()
            .filter_map(|(c, s)| Some((Self::image_hash(c.as_deref()?)?, *s)))
            .collect()
    }

    /// The system-wide cursor compared with AppKit's standard cursors (about 8 times a second).
    #[allow(deprecated)]
    fn current_shape(&mut self) -> u8 {
        self.tick = self.tick.wrapping_add(1);
        if self.tick % 8 == 1 {
            self.shape = objc2_app_kit::NSCursor::currentSystemCursor()
                .and_then(|c| Self::image_hash(&c))
                .and_then(|h| self.shapes.iter().find(|(k, _)| *k == h).map(|(_, s)| *s))
                .unwrap_or(shape::ARROW);
        }
        self.shape
    }

    /// Global position in points (top-left origin) and button state; needs no permission.
    fn poll(&mut self) -> Option<Poll> {
        use objc2_core_graphics::{CGEvent, CGEventSource, CGEventSourceStateID, CGMouseButton};
        let event = CGEvent::new(None)?;
        let p = CGEvent::location(Some(&event));
        let state = CGEventSourceStateID::CombinedSessionState;
        let mut buttons = 0u8;
        for (b, bit) in [
            (CGMouseButton::Left, 1),
            (CGMouseButton::Right, 2),
            (CGMouseButton::Center, 4),
        ] {
            if CGEventSource::button_state(state, b) {
                buttons |= bit;
            }
        }
        let counters = Self::counters();
        let mut pressed = 0u8;
        for (i, bit) in [1u8, 2, 4].into_iter().enumerate() {
            if counters[i] != self.counters[i] {
                pressed |= bit;
            }
        }
        self.counters = counters;
        let edges = edges_from_states(self.buttons, buttons, pressed);
        self.buttons = buttons;
        Some(Poll {
            x: p.x,
            y: p.y,
            buttons,
            edges,
            shape: self.current_shape(),
        })
    }
}

#[cfg(target_os = "windows")]
struct PointerSource {
    buttons: u8,
    shapes: Vec<(isize, u8)>,
}

#[cfg(target_os = "windows")]
impl PointerSource {
    fn open() -> Option<PointerSource> {
        use windows::Win32::UI::WindowsAndMessaging::{
            IDC_APPSTARTING, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_NO, IDC_SIZEALL,
            IDC_SIZENS, IDC_SIZEWE, IDC_WAIT, LoadCursorW,
        };
        let list = [
            (IDC_ARROW, shape::ARROW),
            (IDC_HAND, shape::POINTER),
            (IDC_IBEAM, shape::TEXT),
            (IDC_CROSS, shape::CROSSHAIR),
            (IDC_SIZEALL, shape::GRAB),
            (IDC_SIZEWE, shape::RESIZE_H),
            (IDC_SIZENS, shape::RESIZE_V),
            (IDC_NO, shape::NOT_ALLOWED),
            (IDC_WAIT, shape::WAIT),
            (IDC_APPSTARTING, shape::WAIT),
        ];
        let shapes = list
            .iter()
            .filter_map(|(id, s)| {
                // SAFETY: loads a shared system cursor; the handle must not be destroyed.
                let h = unsafe { LoadCursorW(None, *id) }.ok()?;
                Some((h.0 as isize, *s))
            })
            .collect();
        Some(PointerSource { buttons: 0, shapes })
    }

    /// Virtual-desktop position in physical pixels (the app is per-monitor DPI aware).
    fn poll(&mut self) -> Option<Poll> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VIRTUAL_KEY, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
        };
        use windows::Win32::UI::WindowsAndMessaging::{CURSORINFO, GetCursorInfo};
        let mut info = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: GetCursorInfo writes into a valid, sized CURSORINFO.
        unsafe { GetCursorInfo(&mut info) }.ok()?;
        let (mut buttons, mut pressed) = (0u8, 0u8);
        for (vk, bit) in [(VK_LBUTTON, 1u8), (VK_RBUTTON, 2), (VK_MBUTTON, 4)] {
            let vk: VIRTUAL_KEY = vk;
            // SAFETY: plain state query. Bit 15: down now; bit 0: pressed since last call.
            let s = unsafe { GetAsyncKeyState(vk.0 as i32) } as u16;
            if s & 0x8000 != 0 {
                buttons |= bit;
            }
            if s & 1 != 0 {
                pressed |= bit;
            }
        }
        let edges = edges_from_states(self.buttons, buttons, pressed);
        self.buttons = buttons;
        let handle = info.hCursor.0 as isize;
        let shape = self
            .shapes
            .iter()
            .find(|(h, _)| *h == handle)
            .map_or(shape::ARROW, |(_, s)| *s);
        Some(Poll {
            x: info.ptScreenPos.x as f64,
            y: info.ptScreenPos.y as f64,
            buttons,
            edges,
            shape,
        })
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
struct PointerSource;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
impl PointerSource {
    fn open() -> Option<PointerSource> {
        None
    }
    fn poll(&mut self) -> Option<Poll> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poll(buttons: u8, edges: &[(u8, bool)]) -> Poll {
        Poll {
            x: 1.0,
            y: 2.0,
            buttons,
            edges: edges
                .iter()
                .map(|&(bit, down)| Edge { bit, down })
                .collect(),
            shape: shape::ARROW,
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn evdev_button_events_become_edges() {
        let mut bytes = evdev::event(1, 0x110, 1);
        bytes.extend(evdev::event(0, 0, 0));
        bytes.extend(evdev::event(1, 0x110, 2));
        bytes.extend(evdev::event(1, 0x1e, 1));
        bytes.extend(evdev::event(2, 0x110, 1));
        bytes.extend(evdev::event(1, 0x111, 1));
        bytes.extend(evdev::event(1, 0x110, 0));
        assert_eq!(
            evdev::parse(&bytes),
            [
                Edge { bit: 1, down: true },
                Edge { bit: 2, down: true },
                Edge {
                    bit: 1,
                    down: false
                },
            ]
        );
    }

    #[test]
    fn track_round_trips() {
        let dir = std::env::temp_dir().join(format!("snaptern-cursor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = cursor_track_path(&dir.join("rec.mp4"));
        assert!(path.ends_with("rec.cursor.json"));
        let track = CursorTrack {
            version: CURSOR_TRACK_VERSION,
            width: 640,
            height: 480,
            samples: vec![CursorSample {
                t: 0.5,
                x: 10.0,
                y: 20.5,
                buttons: 1,
                shape: shape::POINTER,
            }],
            cursor_in_video: false,
        };
        track.save(&path).unwrap();
        assert_eq!(CursorTrack::load(&path).unwrap(), track);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn short_click_between_polls_is_kept() {
        let mut b = TrackBuilder::default();
        b.push(0.0, 1.0, 2.0, &poll(0, &[]));
        // Press and release both happened within one poll interval.
        b.push(0.016, 1.0, 2.0, &poll(0, &[(1, true), (1, false)]));
        b.push(0.033, 1.0, 2.0, &poll(0, &[]));
        let s = b.finish();
        let buttons: Vec<u8> = s.iter().map(|s| s.buttons).collect();
        assert_eq!(buttons, [0, 1, 0]);
        assert!(s[2].t > s[1].t);
    }

    #[test]
    fn polled_state_repairs_missing_events_and_heartbeat() {
        let mut b = TrackBuilder::default();
        b.push(0.0, 1.0, 2.0, &poll(0, &[]));
        b.push(0.1, 1.0, 2.0, &poll(2, &[]));
        // The late event for the same press changes nothing.
        b.push(0.2, 1.0, 2.0, &poll(2, &[(2, true)]));
        b.push(0.5, 1.0, 2.0, &poll(2, &[]));
        b.push(1.3, 1.0, 2.0, &poll(2, &[]));
        let s = b.finish();
        let t: Vec<f64> = s.iter().map(|s| s.t).collect();
        assert_eq!(t, [0.0, 0.1, 1.3]);
        assert_eq!(s[1].buttons, 2);
    }

    #[test]
    fn shape_changes_are_samples() {
        let mut b = TrackBuilder::default();
        b.push(0.0, 1.0, 2.0, &poll(0, &[]));
        let mut p = poll(0, &[]);
        p.shape = shape::TEXT;
        b.push(0.1, 1.0, 2.0, &p);
        assert_eq!(b.finish()[1].shape, shape::TEXT);
    }

    #[test]
    fn edges_from_press_counters() {
        let e = |v: &[(u8, bool)]| -> Vec<Edge> {
            v.iter().map(|&(bit, down)| Edge { bit, down }).collect()
        };
        assert_eq!(edges_from_states(0, 0, 0), e(&[]));
        assert_eq!(edges_from_states(0, 1, 1), e(&[(1, true)]));
        assert_eq!(edges_from_states(0, 0, 1), e(&[(1, true), (1, false)]));
        assert_eq!(edges_from_states(1, 1, 1), e(&[(1, false), (1, true)]));
        assert_eq!(edges_from_states(1, 0, 0), e(&[(1, false)]));
        assert_eq!(edges_from_states(2, 4, 0), e(&[(2, false), (4, true)]));
    }

    #[test]
    fn theme_names_map_to_shapes() {
        assert_eq!(shape_from_name("left_ptr"), shape::ARROW);
        assert_eq!(shape_from_name("hand2"), shape::POINTER);
        assert_eq!(shape_from_name("xterm"), shape::TEXT);
        assert_eq!(shape_from_name("crosshair"), shape::CROSSHAIR);
        assert_eq!(shape_from_name("grabbing"), shape::GRABBING);
        assert_eq!(shape_from_name("sb_h_double_arrow"), shape::RESIZE_H);
        assert_eq!(shape_from_name("ns-resize"), shape::RESIZE_V);
        assert_eq!(shape_from_name("not-allowed"), shape::NOT_ALLOWED);
        assert_eq!(shape_from_name("watch"), shape::WAIT);
        assert_eq!(shape_from_name(""), shape::ARROW);
    }

    /// Draws `pixels` (`#` opaque) into an alpha lookup.
    fn classify(rows: &[&str], hot: (i32, i32)) -> Option<u8> {
        let h = rows.len() as u32;
        let w = rows[0].len() as u32;
        shape_from_bitmap(w, h, hot.0, hot.1, |x, y| {
            if rows[y as usize].as_bytes()[x as usize] == b'#' {
                255
            } else {
                0
            }
        })
    }

    #[test]
    fn bitmaps_classify_by_hotspot_and_extent() {
        let arrow = [
            "#.......", "##......", "###.....", "####....", "#####...", "######..", "###.....",
            "#.##....",
        ];
        assert_eq!(classify(&arrow, (0, 0)), Some(shape::ARROW));
        let ibeam = [
            "###", ".#.", ".#.", ".#.", ".#.", ".#.", ".#.", ".#.", ".#.", "###",
        ];
        assert_eq!(classify(&ibeam, (1, 5)), Some(shape::TEXT));
        let hand = [
            "..##....", "..##....", "..##....", "..######", "########", "########", ".#######",
            "..#####.",
        ];
        assert_eq!(classify(&hand, (3, 0)), Some(shape::POINTER));
        let resize_h = [
            "..#......#..",
            ".##......##.",
            "############",
            ".##......##.",
            "..#......#..",
        ];
        assert_eq!(classify(&resize_h, (6, 2)), Some(shape::RESIZE_H));
        let cross = [
            "....#....",
            "....#....",
            "....#....",
            "....#....",
            "#########",
            "....#....",
            "....#....",
            "....#....",
            "....#....",
        ];
        assert_eq!(classify(&cross, (4, 4)), Some(shape::CROSSHAIR));
        assert_eq!(classify(&["...", "..."], (0, 0)), None);
    }
}
