//! X11 backend: RandR monitors, EWMH window list, XShm/GetImage capture, pointer queries.
//! Used whenever a Linux session is not Wayland (see `crate::is_wayland`).

use crate::convert::{self, SrcOrder};
use crate::{CaptureError, DisplayInfo, WindowInfo};
use image::RgbaImage;
use xcb::{Connection, Xid, randr, shm, x};

/// A display in physical (X screen) pixels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PhysDisplay {
    pub id: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

/// A top-level window in physical pixels; `frame` is what gets captured (includes decorations).
#[derive(Debug, Clone)]
pub(crate) struct PhysWindow {
    pub id: u32,
    pub frame: x::Window,
    pub title: String,
    pub app_name: String,
    pub pid: Option<u32>,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// Invisible client-side-decoration margins (left, right, top, bottom) to crop away.
    pub csd: [u32; 4],
}

pub(crate) struct X11 {
    conn: Connection,
    root: x::Window,
    root_size: (u32, u32),
    order: SrcOrder,
    shm: bool,
}

fn xerr(e: impl std::fmt::Display) -> CaptureError {
    CaptureError::Other(format!("X11: {e}"))
}

impl X11 {
    pub fn connect() -> Result<X11, CaptureError> {
        let (conn, screen_num) = Connection::connect_with_extensions(
            None,
            &[],
            &[xcb::Extension::RandR, xcb::Extension::Shm],
        )
        .map_err(xerr)?;
        let setup = conn.get_setup();
        let screen = setup
            .roots()
            .nth(screen_num.max(0) as usize)
            .ok_or_else(|| xerr("no X screen"))?;
        let root = screen.root();
        let root_size = (
            screen.width_in_pixels() as u32,
            screen.height_in_pixels() as u32,
        );
        let order = if setup.image_byte_order() == x::ImageOrder::LsbFirst {
            SrcOrder::Bgra
        } else {
            SrcOrder::Argb
        };
        let shm = conn.active_extensions().any(|e| e == xcb::Extension::Shm)
            && std::env::var_os("SNAPTERN_NO_XSHM").is_none();
        Ok(X11 {
            conn,
            root,
            root_size,
            order,
            shm,
        })
    }

    pub fn root_size(&self) -> (u32, u32) {
        self.root_size
    }

    fn atom(&self, name: &str) -> Result<x::Atom, CaptureError> {
        let cookie = self.conn.send_request(&x::InternAtom {
            only_if_exists: true,
            name: name.as_bytes(),
        });
        Ok(self.conn.wait_for_reply(cookie).map_err(xerr)?.atom())
    }

    fn property(
        &self,
        window: x::Window,
        property: x::Atom,
        ty: x::Atom,
        len: u32,
    ) -> Option<x::GetPropertyReply> {
        if property == x::ATOM_NONE {
            return None;
        }
        let cookie = self.conn.send_request(&x::GetProperty {
            delete: false,
            window,
            property,
            r#type: ty,
            long_offset: 0,
            long_length: len,
        });
        let reply = self.conn.wait_for_reply(cookie).ok()?;
        (reply.r#type() != x::ATOM_NONE).then_some(reply)
    }

    /// Logical-to-physical scale from `Xft.dpi` (what toolkits and winit use), default 1.0.
    pub fn scale_factor(&self) -> f32 {
        let Some(reply) =
            self.property(self.root, x::ATOM_RESOURCE_MANAGER, x::ATOM_STRING, 1 << 16)
        else {
            return 1.0;
        };
        parse_xft_dpi(&String::from_utf8_lossy(reply.value::<u8>()))
            .map_or(1.0, |dpi| (dpi / 96.0).clamp(0.5, 8.0))
    }

    pub fn displays(&self) -> Result<Vec<PhysDisplay>, CaptureError> {
        let cookie = self.conn.send_request(&randr::GetMonitors {
            window: self.root,
            get_active: true,
        });
        let mut out = Vec::new();
        if let Ok(reply) = self.conn.wait_for_reply(cookie) {
            for m in reply.monitors() {
                let name = self.atom_name(m.name()).unwrap_or_default();
                let id = m
                    .outputs()
                    .first()
                    .map_or(m.name().resource_id(), |o| o.resource_id());
                out.push(PhysDisplay {
                    id,
                    name,
                    x: m.x() as i32,
                    y: m.y() as i32,
                    width: m.width() as u32,
                    height: m.height() as u32,
                    primary: m.primary(),
                });
            }
        }
        if out.is_empty() {
            out.push(PhysDisplay {
                id: 0,
                name: "Screen".into(),
                x: 0,
                y: 0,
                width: self.root_size.0,
                height: self.root_size.1,
                primary: true,
            });
        }
        if !out.iter().any(|d| d.primary) {
            out[0].primary = true;
        }
        Ok(out)
    }

    fn atom_name(&self, atom: x::Atom) -> Option<String> {
        let cookie = self.conn.send_request(&x::GetAtomName { atom });
        let reply = self.conn.wait_for_reply(cookie).ok()?;
        Some(reply.name().to_utf8().into_owned())
    }

    /// Captures a rectangle of `drawable` into RGBA.
    pub fn capture(
        &self,
        drawable: x::Drawable,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        keep_alpha: bool,
    ) -> Result<RgbaImage, CaptureError> {
        let grab = self.grab(drawable, x, y, width, height)?;
        self.convert(&grab, 0, 0, width, height, keep_alpha)
    }

    /// Copies pixels from the server: XShm when available (no socket copy), else GetImage.
    fn grab(
        &self,
        drawable: x::Drawable,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    ) -> Result<Grab, CaptureError> {
        if width == 0 || height == 0 {
            return Err(CaptureError::Other("empty capture area".into()));
        }
        if width > u16::MAX as u32 || height > u16::MAX as u32 {
            return Err(CaptureError::Other("capture area too large".into()));
        }
        if self.shm {
            match self.grab_shm(drawable, x, y, width, height) {
                Ok(g) => return Ok(g),
                Err(e) => log::debug!("XShm capture failed, using GetImage: {e}"),
            }
        }
        let cookie = self.conn.send_request(&x::GetImage {
            format: x::ImageFormat::ZPixmap,
            drawable,
            x: x as i16,
            y: y as i16,
            width: width as u16,
            height: height as u16,
            plane_mask: u32::MAX,
        });
        let reply = self.conn.wait_for_reply(cookie).map_err(xerr)?;
        Ok(Grab {
            depth: reply.depth(),
            width,
            height,
            pixels: GrabPixels::Reply(reply),
        })
    }

    fn grab_shm(
        &self,
        drawable: x::Drawable,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    ) -> Result<Grab, CaptureError> {
        let size = width as usize * height as usize * 4;
        let segment = ShmSegment::new(size)?;
        let seg: shm::Seg = self.conn.generate_id();
        self.conn
            .send_and_check_request(&shm::Attach {
                shmseg: seg,
                shmid: segment.id as u32,
                read_only: false,
            })
            .map_err(xerr)?;
        // Attached on both sides: the segment can be marked for removal now.
        segment.mark_removed();
        let cookie = self.conn.send_request(&shm::GetImage {
            drawable,
            x: x as i16,
            y: y as i16,
            width: width as u16,
            height: height as u16,
            plane_mask: u32::MAX,
            format: x::ImageFormat::ZPixmap as u8,
            shmseg: seg,
            offset: 0,
        });
        let reply = self.conn.wait_for_reply(cookie);
        self.conn.send_request(&shm::Detach { shmseg: seg });
        let _ = self.conn.flush();
        let reply = reply.map_err(xerr)?;
        if (reply.size() as usize) < size {
            return Err(xerr("short XShm image"));
        }
        Ok(Grab {
            depth: reply.depth(),
            width,
            height,
            pixels: GrabPixels::Shm(segment),
        })
    }

    fn bits_per_pixel(&self, depth: u8) -> Option<u8> {
        self.conn
            .get_setup()
            .pixmap_formats()
            .iter()
            .find(|f| f.depth() == depth)
            .map(|f| f.bits_per_pixel())
    }

    /// Converts the sub-rectangle `(x, y, width, height)` of a grab into RGBA.
    fn convert(
        &self,
        grab: &Grab,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        keep_alpha: bool,
    ) -> Result<RgbaImage, CaptureError> {
        if self.bits_per_pixel(grab.depth) != Some(32) {
            return Err(CaptureError::Unsupported(format!(
                "X11 visual depth {} (only 24/32-bit TrueColor is supported)",
                grab.depth
            )));
        }
        if x + width > grab.width || y + height > grab.height {
            return Err(xerr("sub-rectangle outside the grab"));
        }
        let stride = grab.width as usize * 4;
        let start = y as usize * stride + x as usize * 4;
        let with_alpha = keep_alpha && grab.depth == 32;
        let mut rgba = convert::to_rgba(
            &grab.bytes()[start..],
            width as usize,
            height as usize,
            stride,
            self.order,
            !with_alpha,
        );
        if with_alpha {
            convert::unpremultiply(&mut rgba);
        }
        RgbaImage::from_raw(width, height, rgba).ok_or_else(|| xerr("bad image size"))
    }

    pub fn capture_root(&self, d: &PhysDisplay) -> Result<RgbaImage, CaptureError> {
        self.capture_root_rect(d.x, d.y, d.width, d.height)
    }

    /// All displays from a single grab of the screen, so they show the same instant.
    pub fn capture_roots(&self, displays: &[PhysDisplay]) -> Result<Vec<RgbaImage>, CaptureError> {
        let rects: Vec<_> = displays
            .iter()
            .map(|d| {
                clip(
                    d.x,
                    d.y,
                    d.width,
                    d.height,
                    self.root_size.0,
                    self.root_size.1,
                )
            })
            .collect::<Option<_>>()
            .ok_or_else(|| xerr("display outside the X screen"))?;
        let x0 = rects.iter().map(|r| r.0).min().unwrap_or(0);
        let y0 = rects.iter().map(|r| r.1).min().unwrap_or(0);
        let x1 = rects.iter().map(|r| r.0 + r.2 as i32).max().unwrap_or(0);
        let y1 = rects.iter().map(|r| r.1 + r.3 as i32).max().unwrap_or(0);
        let grab = self.grab(
            x::Drawable::Window(self.root),
            x0,
            y0,
            (x1 - x0) as u32,
            (y1 - y0) as u32,
        )?;
        rects
            .iter()
            .map(|&(x, y, w, h)| self.convert(&grab, (x - x0) as u32, (y - y0) as u32, w, h, false))
            .collect()
    }

    pub fn capture_root_rect(
        &self,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    ) -> Result<RgbaImage, CaptureError> {
        let (x0, y0, w, h) = clip(x, y, width, height, self.root_size.0, self.root_size.1)
            .ok_or_else(|| xerr("area outside the X screen"))?;
        self.capture(x::Drawable::Window(self.root), x0, y0, w, h, false)
    }

    /// Captures a window including its frame. Uses the window drawable (correct even when
    /// obscured under a compositor) and falls back to the visible screen area.
    pub fn capture_window(&self, w: &PhysWindow) -> Result<RgbaImage, CaptureError> {
        let [l, _, t, _] = w.csd;
        let direct = self.capture(
            x::Drawable::Window(w.frame),
            l as i32,
            t as i32,
            w.width,
            w.height,
            true,
        );
        match direct {
            Ok(img) => Ok(img),
            Err(e) => {
                log::debug!("window drawable capture failed ({e}); capturing screen area");
                self.capture_root_rect(w.x, w.y, w.width, w.height)
            }
        }
    }

    /// Top-level windows, front to back.
    pub fn windows(&self) -> Result<Vec<PhysWindow>, CaptureError> {
        let stacking = self.atom("_NET_CLIENT_LIST_STACKING")?;
        let clients: Vec<x::Window> = match self.property(self.root, stacking, x::ATOM_WINDOW, 4096)
        {
            Some(r) => r.value::<x::Window>().to_vec(),
            None => {
                // No EWMH window manager: use mapped children of the root (stacking order).
                let cookie = self.conn.send_request(&x::QueryTree { window: self.root });
                let tree = self.conn.wait_for_reply(cookie).map_err(xerr)?;
                tree.children().to_vec()
            }
        };
        let atoms = Atoms {
            net_wm_name: self.atom("_NET_WM_NAME")?,
            utf8: self.atom("UTF8_STRING")?,
            pid: self.atom("_NET_WM_PID")?,
            state: self.atom("_NET_WM_STATE")?,
            hidden: self.atom("_NET_WM_STATE_HIDDEN")?,
            ty: self.atom("_NET_WM_WINDOW_TYPE")?,
            skip_types: [
                self.atom("_NET_WM_WINDOW_TYPE_DESKTOP")?,
                self.atom("_NET_WM_WINDOW_TYPE_DOCK")?,
                self.atom("_NET_WM_WINDOW_TYPE_TOOLTIP")?,
                self.atom("_NET_WM_WINDOW_TYPE_NOTIFICATION")?,
                self.atom("_NET_WM_WINDOW_TYPE_DND")?,
            ],
            gtk_extents: self.atom("_GTK_FRAME_EXTENTS")?,
        };
        let mut out = Vec::new();
        for &client in clients.iter().rev() {
            if let Some(w) = self.window_info(client, &atoms) {
                out.push(w);
            }
        }
        Ok(out)
    }

    fn window_info(&self, client: x::Window, a: &Atoms) -> Option<PhysWindow> {
        let attrs = self
            .conn
            .wait_for_reply(
                self.conn
                    .send_request(&x::GetWindowAttributes { window: client }),
            )
            .ok()?;
        if attrs.map_state() != x::MapState::Viewable
            || attrs.class() == x::WindowClass::InputOnly
            || attrs.override_redirect()
        {
            return None;
        }
        if let Some(st) = self.property(client, a.state, x::ATOM_ATOM, 64)
            && st.value::<x::Atom>().contains(&a.hidden)
        {
            return None;
        }
        if let Some(ty) = self.property(client, a.ty, x::ATOM_ATOM, 16)
            && ty
                .value::<x::Atom>()
                .iter()
                .any(|t| a.skip_types.contains(t))
        {
            return None;
        }
        let title = self
            .property(client, a.net_wm_name, a.utf8, 1024)
            .or_else(|| self.property(client, x::ATOM_WM_NAME, x::ATOM_ANY, 1024))
            .map(|r| String::from_utf8_lossy(r.value::<u8>()).into_owned())
            .unwrap_or_default();
        let app_name = self
            .property(client, x::ATOM_WM_CLASS, x::ATOM_STRING, 256)
            .map(|r| parse_wm_class(r.value::<u8>()))
            .unwrap_or_default();
        let pid = self
            .property(client, a.pid, x::ATOM_CARDINAL, 1)
            .and_then(|r| r.value::<u32>().first().copied());

        // The frame is the ancestor that is a direct child of the root (reparenting WMs).
        let frame = self.toplevel_ancestor(client).unwrap_or(client);
        let geo = self
            .conn
            .wait_for_reply(self.conn.send_request(&x::GetGeometry {
                drawable: x::Drawable::Window(frame),
            }))
            .ok()?;
        let pos = self
            .conn
            .wait_for_reply(self.conn.send_request(&x::TranslateCoordinates {
                src_window: frame,
                dst_window: self.root,
                src_x: 0,
                src_y: 0,
            }))
            .ok()?;
        let mut csd = [0u32; 4];
        if frame == client
            && let Some(r) = self.property(client, a.gtk_extents, x::ATOM_CARDINAL, 4)
            && let [l, rr, t, b] = r.value::<u32>()
        {
            csd = [*l, *rr, *t, *b];
        }
        let width = (geo.width() as u32).saturating_sub(csd[0] + csd[1]);
        let height = (geo.height() as u32).saturating_sub(csd[2] + csd[3]);
        Some(PhysWindow {
            id: client.resource_id(),
            frame,
            title,
            app_name,
            pid,
            x: pos.dst_x() as i32 + csd[0] as i32,
            y: pos.dst_y() as i32 + csd[2] as i32,
            width,
            height,
            csd,
        })
    }

    fn toplevel_ancestor(&self, mut w: x::Window) -> Option<x::Window> {
        for _ in 0..16 {
            let tree = self
                .conn
                .wait_for_reply(self.conn.send_request(&x::QueryTree { window: w }))
                .ok()?;
            if tree.parent() == self.root || tree.parent().is_none() {
                return Some(w);
            }
            w = tree.parent();
        }
        None
    }

    /// Pointer position (root coordinates) and pressed buttons (bit 0 left, 1 right, 2 middle).
    pub fn pointer(&self) -> Option<(i32, i32, u8)> {
        let reply = self
            .conn
            .wait_for_reply(
                self.conn
                    .send_request(&x::QueryPointer { window: self.root }),
            )
            .ok()?;
        let mask = reply.mask();
        let mut buttons = 0u8;
        if mask.contains(x::KeyButMask::BUTTON1) {
            buttons |= 1;
        }
        if mask.contains(x::KeyButMask::BUTTON3) {
            buttons |= 2;
        }
        if mask.contains(x::KeyButMask::BUTTON2) {
            buttons |= 4;
        }
        Some((reply.root_x() as i32, reply.root_y() as i32, buttons))
    }
}

struct Atoms {
    net_wm_name: x::Atom,
    utf8: x::Atom,
    pid: x::Atom,
    state: x::Atom,
    hidden: x::Atom,
    ty: x::Atom,
    skip_types: [x::Atom; 5],
    gtk_extents: x::Atom,
}

/// Pixels copied from the X server, tightly packed (`width * 4` bytes per row).
struct Grab {
    depth: u8,
    width: u32,
    height: u32,
    pixels: GrabPixels,
}

enum GrabPixels {
    Shm(ShmSegment),
    Reply(x::GetImageReply),
}

impl Grab {
    fn bytes(&self) -> &[u8] {
        match &self.pixels {
            GrabPixels::Shm(s) => s.bytes(),
            GrabPixels::Reply(r) => r.data(),
        }
    }
}

/// Runs `f` on a process-wide X connection, reconnecting after connection errors.
/// Connection setup costs a round trip plus auth, so captures reuse one connection.
pub(crate) fn with_x11<T>(
    f: impl FnOnce(&X11) -> Result<T, CaptureError>,
) -> Result<T, CaptureError> {
    static SHARED: std::sync::Mutex<Option<X11>> = std::sync::Mutex::new(None);
    let mut guard = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_none_or(|x| x.conn.has_error().is_err()) {
        *guard = Some(X11::connect()?);
    }
    let x = guard.as_ref().expect("connected");
    let result = f(x);
    if x.conn.has_error().is_err() {
        *guard = None;
    }
    result
}

/// A System V shared memory segment used for XShm transfers.
struct ShmSegment {
    id: i32,
    addr: *mut libc::c_void,
    size: usize,
}

impl ShmSegment {
    fn new(size: usize) -> Result<ShmSegment, CaptureError> {
        // SAFETY: plain libc calls; failures are checked and the segment is detached on drop.
        unsafe {
            let id = libc::shmget(libc::IPC_PRIVATE, size, libc::IPC_CREAT | 0o600);
            if id < 0 {
                return Err(xerr("shmget failed"));
            }
            let addr = libc::shmat(id, std::ptr::null(), 0);
            if addr as isize == -1 {
                libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
                return Err(xerr("shmat failed"));
            }
            Ok(ShmSegment { id, addr, size })
        }
    }

    fn mark_removed(&self) {
        // SAFETY: valid segment id; removal is deferred until every process detaches.
        unsafe {
            libc::shmctl(self.id, libc::IPC_RMID, std::ptr::null_mut());
        }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: `addr` maps `size` bytes for the lifetime of `self`.
        unsafe { std::slice::from_raw_parts(self.addr as *const u8, self.size) }
    }
}

impl Drop for ShmSegment {
    fn drop(&mut self) {
        // SAFETY: detaches the mapping created in `new`; IPC_RMID is idempotent.
        unsafe {
            libc::shmdt(self.addr);
            libc::shmctl(self.id, libc::IPC_RMID, std::ptr::null_mut());
        }
    }
}

/// Clips a rectangle to the screen; returns `None` when nothing is left.
fn clip(x: i32, y: i32, w: u32, h: u32, sw: u32, sh: u32) -> Option<(i32, i32, u32, u32)> {
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w as i32).min(sw as i32);
    let y1 = (y + h as i32).min(sh as i32);
    (x1 > x0 && y1 > y0).then(|| (x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
}

fn parse_xft_dpi(resources: &str) -> Option<f32> {
    resources.lines().find_map(|l| {
        let v = l.strip_prefix("Xft.dpi:")?;
        v.trim().parse::<f32>().ok().filter(|d| *d > 0.0)
    })
}

/// WM_CLASS is "instance\0class\0"; the class is the application name.
fn parse_wm_class(raw: &[u8]) -> String {
    let mut parts = raw.split(|&b| b == 0).filter(|p| !p.is_empty());
    let instance = parts.next();
    let class = parts.next().or(instance).unwrap_or_default();
    String::from_utf8_lossy(class).into_owned()
}

pub(crate) fn to_display_info(d: &PhysDisplay, scale: f32) -> DisplayInfo {
    DisplayInfo {
        id: d.id,
        name: d.name.clone(),
        x: (d.x as f32 / scale).round() as i32,
        y: (d.y as f32 / scale).round() as i32,
        width: (d.width as f32 / scale).round() as u32,
        height: (d.height as f32 / scale).round() as u32,
        scale_factor: scale,
        primary: d.primary,
    }
}

pub(crate) fn to_window_info(w: &PhysWindow, scale: f32) -> WindowInfo {
    WindowInfo {
        id: w.id,
        title: w.title.clone(),
        app_name: w.app_name.clone(),
        x: (w.x as f32 / scale).round() as i32,
        y: (w.y as f32 / scale).round() as i32,
        width: (w.width as f32 / scale).round() as u32,
        height: (w.height as f32 / scale).round() as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_resources() {
        assert_eq!(
            parse_xft_dpi("Xft.antialias:\t1\nXft.dpi:\t144\n"),
            Some(144.0)
        );
        assert_eq!(parse_xft_dpi("Xcursor.size: 24"), None);
        assert_eq!(parse_wm_class(b"code\0Code\0"), "Code");
        assert_eq!(parse_wm_class(b"xterm\0"), "xterm");
    }

    #[test]
    fn clips_rects() {
        assert_eq!(clip(-10, 5, 100, 50, 80, 40), Some((0, 5, 80, 35)));
        assert_eq!(clip(100, 0, 10, 10, 80, 40), None);
    }
}
