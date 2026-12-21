//! Wayland recording source: an xdg-desktop-portal ScreenCast session whose PipeWire stream
//! is received on a thread (SHM buffers) and written as rawvideo into the current ffmpeg
//! segment's stdin at a steady frame rate. The session outlives pause/resume segments.

use super::SharedProcess;
use super::clicks::{self, ClickMarks, ClickPoller};
use super::cursor::{CursorFeed, FeedState, shape_from_bitmap};
use super::mutter;
use crate::wayland::portal_err;
use crate::{CaptureError, RecordCursor};
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, Session};
use futures_channel::oneshot;
use futures_util::StreamExt;
use futures_util::future::{Either, select};
use pipewire::spa::param::ParamType;
use pipewire::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pipewire::spa::param::format_utils;
use pipewire::spa::param::video::{VideoFormat, VideoInfoRaw};
use pipewire::spa::pod::{self, Pod, serialize::PodSerializer};
use pipewire::spa::sys as spa_sys;
use pipewire::spa::utils::{Direction, Fraction, Rectangle, SpaTypes};
use pipewire::stream::StreamState as PwState;
use std::cell::Cell;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Negotiated stream properties.
#[derive(Debug, Clone)]
pub(crate) struct CastInfo {
    pub width: u32,
    pub height: u32,
    pub pix_fmt: &'static str,
    /// Logical position and size of the captured monitor, when the portal reports them.
    pub position: Option<(i32, i32)>,
    pub logical_size: Option<(i32, i32)>,
    /// How the compositor delivers the cursor.
    pub cursor: CastCursor,
    /// The stream shows exactly the recorded area (no crop needed).
    pub exact: bool,
}

/// Cursor mode the portal session ended up with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CastCursor {
    /// Drawn into the frames.
    Embedded,
    /// Not in the frames; position and bitmap arrive as stream metadata.
    Metadata,
    /// Not in the frames and not reported.
    Hidden,
}

static RESTORE_TOKENS: Mutex<[Option<String>; 2]> = Mutex::new([None, None]);

pub(crate) fn restore_token(window: bool) -> Option<String> {
    RESTORE_TOKENS.lock().unwrap_or_else(|e| e.into_inner())[usize::from(window)].clone()
}

pub(crate) fn set_restore_token(window: bool, token: Option<String>) {
    RESTORE_TOKENS.lock().unwrap_or_else(|e| e.into_inner())[usize::from(window)] = token;
}

/// How long a stream may stay paused after streaming before its source counts as gone
/// (PipeWire pauses a stream whose producer node was removed; renegotiation pauses briefly).
const PAUSE_GRACE: Duration = Duration::from_secs(3);

/// Whether the session or its stream ended from outside (e.g. stopped from the top bar).
#[derive(Default)]
pub(crate) struct SourceEnd {
    ended: AtomicBool,
    /// Since when the stream is paused after it was streaming.
    paused_since: Mutex<Option<Instant>>,
}

impl SourceEnd {
    pub fn end(&self) {
        self.ended.store(true, Ordering::Relaxed);
    }

    /// Once true, stays true: the writer exits for good when it sees this.
    pub fn is_ended(&self) -> bool {
        if self.ended.load(Ordering::Relaxed) {
            return true;
        }
        let expired = self
            .paused_since
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|t| t.elapsed() > PAUSE_GRACE);
        if expired {
            self.end();
        }
        expired
    }

    fn set_streaming(&self, streaming: bool) {
        if streaming && self.is_ended() {
            return;
        }
        let mut since = self.paused_since.lock().unwrap_or_else(|e| e.into_inner());
        *since = if streaming {
            None
        } else {
            Some(since.unwrap_or_else(Instant::now))
        };
    }
}

/// Where the stream comes from.
pub(crate) enum CastSource {
    /// The xdg-desktop-portal ScreenCast (picker dialog, screen-sharing indicator).
    Portal { window: bool },
    /// Mutter's own ScreenCast API (GNOME, unsandboxed).
    Mutter {
        conn: zbus::blocking::Connection,
        source: mutter::Source,
        /// The part of the (cropped) frames to keep, as fractions `(x, y, width, height)`.
        inner: Option<(f64, f64, f64, f64)>,
    },
}

enum Opened {
    /// The portal session lives on a thread that watches for its `Closed` signal and closes
    /// it when told to stop (or when the sender is dropped).
    Portal {
        stop: oneshot::Sender<()>,
        thread: JoinHandle<()>,
    },
    Mutter(mutter::Session),
}

pub(crate) struct Cast {
    session: Option<Opened>,
    quit: pipewire::channel::Sender<()>,
    pw_thread: Option<JoinHandle<()>>,
    writer_stop: Arc<AtomicBool>,
    writer: Option<JoinHandle<()>>,
    ended: Arc<SourceEnd>,
    /// Cursor position and shape from the stream metadata (metadata mode only).
    pub feed: Option<CursorFeed>,
    /// Collects the clicks drawn into the frames (click highlights only).
    pub clicks: Option<ClickPoller>,
}

impl Cast {
    /// Opens the session (the portal shows its picker unless a restore token is accepted),
    /// then waits for the PipeWire stream to negotiate a format.
    /// `Editable` asks for cursor metadata and falls back to an embedded cursor when the
    /// compositor doesn't offer it.
    pub fn start(
        source: CastSource,
        cursor: RecordCursor,
        fps: u32,
        sink: SharedProcess,
        marks: Option<ClickMarks>,
    ) -> Result<(Cast, CastInfo), CaptureError> {
        let ended = Arc::new(SourceEnd::default());
        let mut inner = None;
        let (session, fd, node, mode, position, logical_size, exact) = match source {
            CastSource::Portal { window } => {
                let (proxy, session, stream, fd, mode) =
                    pollster::block_on(open_portal(window, cursor))?;
                let node = stream.pipe_wire_node_id();
                let (stop, stop_rx) = oneshot::channel();
                let portal_ended = Arc::clone(&ended);
                let thread = std::thread::Builder::new()
                    .name("portal-session".into())
                    .spawn(move || watch_portal(proxy, session, stop_rx, &portal_ended))
                    .map_err(|e| CaptureError::Other(e.to_string()))?;
                let session = Opened::Portal { stop, thread };
                (
                    session,
                    Some(fd),
                    node,
                    mode,
                    stream.position(),
                    stream.size(),
                    false,
                )
            }
            CastSource::Mutter {
                conn,
                source,
                inner: keep,
            } => {
                inner = keep;
                let (code, mode) = mutter::cursor_mode(cursor);
                let (session, node) =
                    mutter::Session::open(conn, &source, code, Arc::clone(&ended))?;
                (Opened::Mutter(session), None, node, mode, None, None, true)
            }
        };
        let feed = (mode == CastCursor::Metadata).then(CursorFeed::default);
        let pw_feed = feed.clone();

        let (format_tx, format_rx) = mpsc::channel();
        let (frame_tx, frame_rx) = mpsc::sync_channel::<Vec<u8>>(2);
        let (recycle_tx, recycle_rx) = mpsc::sync_channel::<Vec<u8>>(3);
        let (quit, quit_rx) = pipewire::channel::channel::<()>();
        let pw_ended = Arc::clone(&ended);
        let pw_thread = std::thread::Builder::new()
            .name("pipewire-cast".into())
            .spawn(move || {
                let channels = Channels {
                    format: format_tx,
                    frames: frame_tx,
                    recycle: recycle_rx,
                    quit: quit_rx,
                    ended: Arc::clone(&pw_ended),
                };
                if let Err(e) = run_pipewire(fd, node, fps, channels, pw_feed, inner) {
                    log::error!("PipeWire stream failed: {e}");
                    pw_ended.end();
                }
            })
            .map_err(|e| CaptureError::Other(e.to_string()))?;

        let writer_stop = Arc::new(AtomicBool::new(false));
        let mut cast = Cast {
            session: Some(session),
            quit,
            pw_thread: Some(pw_thread),
            writer_stop: Arc::clone(&writer_stop),
            writer: None,
            ended: Arc::clone(&ended),
            feed,
            clicks: None,
        };
        let (width, height, format) = match format_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(f) => f,
            Err(_) => {
                cast.stop();
                return Err(CaptureError::Other(
                    "the screen-cast stream did not start (no PipeWire format)".into(),
                ));
            }
        };
        let pix_fmt = match format {
            VideoFormat::BGRx => "bgr0",
            VideoFormat::RGBx => "rgb0",
            VideoFormat::BGRA => "bgra",
            _ => "rgba",
        };
        let overlay = marks.map(|marks| Overlay {
            marks,
            width: width as usize,
            bgr: pix_fmt.starts_with("bgr"),
        });
        cast.writer = Some(
            std::thread::Builder::new()
                .name("cast-writer".into())
                .spawn(move || {
                    write_frames(frame_rx, recycle_tx, sink, fps, writer_stop, ended, overlay)
                })
                .map_err(|e| CaptureError::Other(e.to_string()))?,
        );
        let info = CastInfo {
            width,
            height,
            pix_fmt,
            position,
            logical_size,
            cursor: mode,
            exact,
        };
        Ok((cast, info))
    }

    /// Whether the session or its stream ended from outside.
    pub fn ended(&self) -> bool {
        self.ended.is_ended()
    }

    pub fn stop(&mut self) {
        self.clicks = None;
        self.writer_stop.store(true, Ordering::Relaxed);
        let _ = self.quit.send(());
        if let Some(t) = self.pw_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.writer.take() {
            let _ = t.join();
        }
        match self.session.take() {
            Some(Opened::Portal { stop, thread }) => {
                let _ = stop.send(());
                let _ = thread.join();
            }
            Some(Opened::Mutter(mut session)) => session.stop(),
            None => {}
        }
    }
}

impl Drop for Cast {
    fn drop(&mut self) {
        if self.pw_thread.is_some() || self.writer.is_some() || self.session.is_some() {
            self.stop();
        }
    }
}

/// Owns the portal session: flags `ended` when the portal closes it (sharing stopped from the
/// system's indicator), and closes it once `stop` fires or is dropped.
fn watch_portal(
    _proxy: Screencast,
    session: Session<Screencast>,
    mut stop: oneshot::Receiver<()>,
    ended: &SourceEnd,
) {
    pollster::block_on(async {
        let closed_by_portal = match session.receive_closed().await {
            Ok(closed) => {
                let mut closed = std::pin::pin!(closed);
                match select(closed.next(), &mut stop).await {
                    Either::Left((Some(_), _)) => true,
                    Either::Left((None, _)) => {
                        let _ = (&mut stop).await;
                        false
                    }
                    Either::Right(_) => false,
                }
            }
            Err(e) => {
                log::debug!("portal session: no Closed signal: {e}");
                let _ = (&mut stop).await;
                false
            }
        };
        if closed_by_portal {
            log::info!("the portal closed the screen-cast session");
            ended.end();
        } else {
            let _ = session.close().await;
        }
    });
}

/// The portal cursor mode for a recording mode, given the modes the compositor offers.
fn pick_cursor_mode(want: RecordCursor, available: CursorMode) -> Option<(CursorMode, CastCursor)> {
    let order: &[(CursorMode, CastCursor)] = match want {
        RecordCursor::Editable => &[
            (CursorMode::METADATA, CastCursor::Metadata),
            (CursorMode::EMBEDDED, CastCursor::Embedded),
        ],
        RecordCursor::Baked => &[(CursorMode::EMBEDDED, CastCursor::Embedded)],
        // Metadata keeps the cursor out of the frames and still fills the track.
        RecordCursor::Hidden => &[
            (CursorMode::METADATA, CastCursor::Metadata),
            (CursorMode::HIDDEN, CastCursor::Hidden),
        ],
    };
    order.iter().copied().find(|(m, _)| available.contains(*m))
}

type Portal = (
    Screencast,
    Session<Screencast>,
    ashpd::desktop::screencast::Stream,
    OwnedFd,
    CastCursor,
);

async fn open_portal(window: bool, cursor: RecordCursor) -> Result<Portal, CaptureError> {
    crate::wayland::wait_for_registration();
    let proxy = Screencast::new().await.map_err(portal_err)?;
    let session = proxy
        .create_session(Default::default())
        .await
        .map_err(portal_err)?;
    let kind = if window {
        SourceType::WINDOW
    } else {
        SourceType::MONITOR
    };
    let token = restore_token(window);
    let mut opts = SelectSourcesOptions::default()
        .set_sources(kind)
        .set_multiple(false);
    // The portal's default is a hidden cursor.
    let mut mode = CastCursor::Hidden;
    if let Ok(modes) = proxy.available_cursor_modes().await
        && let Some((m, c)) = pick_cursor_mode(cursor, modes)
    {
        opts = opts.set_cursor_mode(m);
        mode = c;
    }
    if proxy.version() >= 4 {
        opts = opts
            .set_persist_mode(PersistMode::ExplicitlyRevoked)
            .set_restore_token(token.as_deref());
    }
    proxy
        .select_sources(&session, opts)
        .await
        .map_err(portal_err)?
        .response()
        .map_err(portal_err)?;
    let streams = proxy
        .start(&session, None, Default::default())
        .await
        .map_err(portal_err)?
        .response()
        .map_err(portal_err)?;
    if let Some(t) = streams.restore_token() {
        set_restore_token(window, Some(t.to_string()));
    }
    let stream = streams
        .streams()
        .first()
        .cloned()
        .ok_or_else(|| CaptureError::Other("no screen-cast source was selected".into()))?;
    let fd = proxy
        .open_pipe_wire_remote(&session, Default::default())
        .await
        .map_err(portal_err)?;
    Ok((proxy, session, stream, fd, mode))
}

struct Receiving {
    info: VideoInfoRaw,
    target: Option<(u32, u32)>,
    /// The size negotiated; the output size is fixed by the first frame (its crop region).
    negotiated: Option<(u32, u32)>,
    format_tx: Option<mpsc::Sender<(u32, u32, VideoFormat)>>,
    frames: SyncSender<Vec<u8>>,
    recycle: Receiver<Vec<u8>>,
    cursor: Option<CursorFeed>,
    ended: Arc<SourceEnd>,
    quitting: Rc<Cell<bool>>,
}

/// The PipeWire thread's links to the rest of the recorder.
struct Channels {
    format: mpsc::Sender<(u32, u32, VideoFormat)>,
    frames: SyncSender<Vec<u8>>,
    recycle: Receiver<Vec<u8>>,
    quit: pipewire::channel::Receiver<()>,
    ended: Arc<SourceEnd>,
}

fn pw_err(e: impl std::fmt::Display) -> CaptureError {
    CaptureError::Other(format!("PipeWire: {e}"))
}

/// What a stream state change says about the producer.
#[derive(Debug, PartialEq)]
enum Change {
    /// It went away.
    Gone,
    /// The stream paused after streaming: the producer may be gone (see [`PAUSE_GRACE`]).
    Stalled,
    Streaming,
    Other,
}

fn change(old: &PwState, new: &PwState) -> Change {
    match (old, new) {
        (_, PwState::Error(_)) => Change::Gone,
        (PwState::Unconnected, PwState::Unconnected) => Change::Other,
        (_, PwState::Unconnected) => Change::Gone,
        (PwState::Streaming, PwState::Paused) => Change::Stalled,
        (_, PwState::Streaming) => Change::Streaming,
        _ => Change::Other,
    }
}

/// Receives the stream `node` (through the portal's `fd`, else the default PipeWire daemon).
fn run_pipewire(
    fd: Option<OwnedFd>,
    node: u32,
    fps: u32,
    channels: Channels,
    cursor: Option<CursorFeed>,
    inner: Option<(f64, f64, f64, f64)>,
) -> Result<(), CaptureError> {
    use pipewire::context::ContextRc;
    use pipewire::keys::{MEDIA_CATEGORY, MEDIA_ROLE, MEDIA_TYPE};
    use pipewire::main_loop::MainLoopRc;
    use pipewire::properties::properties;
    use pipewire::stream::{StreamFlags, StreamRc};

    pipewire::init();
    let main_loop = MainLoopRc::new(None).map_err(pw_err)?;
    let context = ContextRc::new(&main_loop, None).map_err(pw_err)?;
    let core = match fd {
        Some(fd) => context.connect_fd_rc(fd, None),
        None => context.connect_rc(None),
    }
    .map_err(pw_err)?;
    let stream = StreamRc::new(
        core.clone(),
        "snaptern",
        properties! {
            *MEDIA_TYPE => "Video",
            *MEDIA_CATEGORY => "Capture",
            *MEDIA_ROLE => "Screen",
        },
    )
    .map_err(pw_err)?;

    let quitting = Rc::new(Cell::new(false));
    let state = Receiving {
        info: VideoInfoRaw::default(),
        target: None,
        negotiated: None,
        format_tx: Some(channels.format),
        frames: channels.frames,
        recycle: channels.recycle,
        cursor,
        ended: channels.ended,
        quitting: Rc::clone(&quitting),
    };
    let _listener = stream
        .add_local_listener_with_user_data(state)
        .state_changed(|_, st, old, new| {
            log::debug!("PipeWire stream: {old:?} -> {new:?}");
            if st.quitting.get() {
                return;
            }
            match change(&old, &new) {
                Change::Gone => st.ended.end(),
                Change::Stalled => st.ended.set_streaming(false),
                Change::Streaming => st.ended.set_streaming(true),
                Change::Other => {}
            }
        })
        .param_changed(|stream, st, id, param| {
            let Some(param) = param else { return };
            if id != ParamType::Format.as_raw() {
                return;
            }
            match format_utils::parse_format(param) {
                Ok((MediaType::Video, MediaSubtype::Raw)) => {}
                _ => return,
            }
            if st.info.parse(param).is_err() {
                return;
            }
            // Window streams are as large as a monitor and show the window in the crop
            // region; the cursor comes as metadata when asked for.
            let mut metas = vec![meta_param(spa_sys::SPA_META_VideoCrop, None)];
            if st.cursor.is_some() {
                metas.push(cursor_meta_param());
            }
            let metas: Vec<Vec<u8>> = metas
                .into_iter()
                .filter_map(|m| m.map_err(|e| log::warn!("PipeWire: {e}")).ok())
                .collect();
            let mut pods: Vec<&Pod> = metas.iter().filter_map(|b| Pod::from_bytes(b)).collect();
            if let Err(e) = stream.update_params(&mut pods) {
                log::warn!("PipeWire: metadata not requested: {e}");
            }
            let size = st.info.size();
            if size.width > 0 && size.height > 0 {
                st.negotiated = Some((size.width, size.height));
            }
        })
        .process(move |stream, st| {
            // SAFETY: the buffer is dequeued from this stream, read while dequeued and
            // queued back by the guard before the callback returns.
            let raw = unsafe { stream.dequeue_raw_buffer() };
            if raw.is_null() {
                return;
            }
            let _requeue = Requeue(stream, raw);
            let buffer = unsafe { (*raw).buffer };
            if buffer.is_null() {
                return;
            }
            let buffer = unsafe { &*buffer };
            if let Some(feed) = &st.cursor {
                for meta in raw_slice(buffer.metas, buffer.n_metas) {
                    if meta.type_ != spa_sys::SPA_META_Cursor {
                        continue;
                    }
                    let bytes = raw_slice(meta.data as *const u8, meta.size);
                    if let Some(update) = parse_cursor_meta(bytes) {
                        let mut f = feed.lock().unwrap_or_else(|e| e.into_inner());
                        update.apply(&mut f);
                    }
                }
            }
            let crop = raw_slice(buffer.metas, buffer.n_metas)
                .iter()
                .find(|m| m.type_ == spa_sys::SPA_META_VideoCrop)
                .and_then(|m| parse_crop(raw_slice(m.data as *const u8, m.size)));
            let Some((nw, nh)) = st.negotiated else {
                return;
            };
            let region = crop
                .filter(|&(x, y, w, h)| x >= 0 && y >= 0 && w > 0 && h > 0)
                .map(|(x, y, w, h)| {
                    let x = (x as u32).min(nw.saturating_sub(1));
                    let y = (y as u32).min(nh.saturating_sub(1));
                    (x, y, w.min(nw - x), h.min(nh - y))
                })
                .unwrap_or((0, 0, nw, nh));
            let region = match inner {
                Some(part) => inner_region(region, part),
                None => region,
            };
            // Some producers send cursor-only buffers without pixels.
            let Some(d) = raw_slice(buffer.datas, buffer.n_datas).first() else {
                return;
            };
            if d.chunk.is_null() || d.data.is_null() {
                return;
            }
            let chunk = unsafe { &*d.chunk };
            if chunk.size == 0 || chunk.flags & spa_sys::SPA_CHUNK_FLAG_CORRUPTED as i32 != 0 {
                return;
            }
            if st.target.is_none() {
                log::debug!(
                    "first frame: {}x{} negotiated, crop {crop:?}, metas {:?}",
                    nw,
                    nh,
                    raw_slice(buffer.metas, buffer.n_metas)
                        .iter()
                        .map(|m| m.type_)
                        .collect::<Vec<_>>()
                );
                // Even sizes for the encoder (yuv420p).
                let (w, h) = ((region.2 & !1).max(2), (region.3 & !1).max(2));
                st.target = Some((w, h));
                if let Some(tx) = st.format_tx.take() {
                    let _ = tx.send((w, h, st.info.format()));
                }
            }
            let Some((tw, th)) = st.target else { return };
            let data = raw_slice(d.data as *const u8, d.maxsize);
            let (sw, sh) = (region.2 as usize, region.3 as usize);
            let stride = if chunk.stride > 0 {
                chunk.stride as usize
            } else {
                st.negotiated.map_or(sw, |n| n.0 as usize) * 4
            };
            let offset = chunk.offset as usize + region.1 as usize * stride + region.0 as usize * 4;
            let (tw, th) = (tw as usize, th as usize);
            let mut buf = st.recycle.try_recv().unwrap_or_default();
            buf.resize(tw * th * 4, 0);
            if (sw, sh) != (tw, th) {
                buf.fill(0);
            }
            let row = sw.min(tw) * 4;
            for y in 0..sh.min(th) {
                let src = offset + y * stride;
                let Some(line) = data.get(src..src + row) else {
                    break;
                };
                buf[y * tw * 4..y * tw * 4 + row].copy_from_slice(line);
            }
            let _ = st.frames.try_send(buf);
        })
        .register()
        .map_err(pw_err)?;

    let obj = pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::RGBx,
            VideoFormat::BGRA,
            VideoFormat::RGBA
        ),
        pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle {
                width: 1920,
                height: 1080
            },
            Rectangle {
                width: 1,
                height: 1
            },
            Rectangle {
                width: 16384,
                height: 16384
            }
        ),
        pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            Fraction { num: fps, denom: 1 },
            Fraction { num: 0, denom: 1 },
            Fraction { num: 240, denom: 1 }
        ),
    );
    let values =
        PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &pod::Value::Object(obj))
            .map_err(pw_err)?
            .0
            .into_inner();
    let mut params = [Pod::from_bytes(&values).ok_or_else(|| pw_err("bad format pod"))?];
    stream
        .connect(
            Direction::Input,
            Some(node),
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(pw_err)?;

    let ml = main_loop.clone();
    let _quit = channels.quit.attach(main_loop.loop_(), move |_| {
        quitting.set(true);
        ml.quit();
    });
    main_loop.run();
    let _ = stream.disconnect();
    Ok(())
}

/// Queues a raw buffer back to its stream when dropped.
struct Requeue<'a>(&'a pipewire::stream::Stream, *mut pipewire::sys::pw_buffer);

impl Drop for Requeue<'_> {
    fn drop(&mut self) {
        // SAFETY: the buffer was dequeued from this stream and is queued back exactly once.
        unsafe { self.0.queue_raw_buffer(self.1) };
    }
}

/// A slice over `len` elements at `ptr` (empty for null).
fn raw_slice<'a, T, N: TryInto<usize>>(ptr: *const T, len: N) -> &'a [T] {
    let len = len.try_into().unwrap_or(0);
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        // SAFETY: callers pass PipeWire buffer arrays that stay valid while dequeued.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

/// Byte size of a cursor metadata block holding a `w`×`h` RGBA bitmap.
const fn cursor_meta_size(w: i32, h: i32) -> i32 {
    (CURSOR_HEADER + BITMAP_HEADER) as i32 + w * h * 4
}

/// The `SPA_PARAM_Meta` pod asking the producer for cursor metadata.
fn cursor_meta_param() -> Result<Vec<u8>, CaptureError> {
    meta_param(
        spa_sys::SPA_META_Cursor,
        Some((
            cursor_meta_size(64, 64),
            cursor_meta_size(1, 1),
            cursor_meta_size(1024, 1024),
        )),
    )
}

/// A `SPA_PARAM_Meta` pod asking for metadata `kind`: a fixed-size block, or a size range
/// `(default, min, max)`.
fn meta_param(kind: u32, range: Option<(i32, i32, i32)>) -> Result<Vec<u8>, CaptureError> {
    use pipewire::spa::pod::{ChoiceValue, Property, PropertyFlags, Value};
    use pipewire::spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Id};
    let size = match range {
        Some((default, min, max)) => Value::Choice(ChoiceValue::Int(Choice(
            ChoiceFlags::empty(),
            ChoiceEnum::Range { default, min, max },
        ))),
        None => Value::Int(VIDEO_CROP_SIZE as i32),
    };
    let obj = pod::Object {
        type_: SpaTypes::ObjectParamMeta.as_raw(),
        id: ParamType::Meta.as_raw(),
        properties: vec![
            Property {
                key: spa_sys::SPA_PARAM_META_type,
                flags: PropertyFlags::empty(),
                value: Value::Id(Id(kind)),
            },
            Property {
                key: spa_sys::SPA_PARAM_META_size,
                flags: PropertyFlags::empty(),
                value: size,
            },
        ],
    };
    Ok(
        PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &pod::Value::Object(obj))
            .map_err(pw_err)?
            .0
            .into_inner(),
    )
}

/// The `part` (fractions of it) of `region`, clipped to it; `region` itself when empty.
fn inner_region(region: (u32, u32, u32, u32), part: (f64, f64, f64, f64)) -> (u32, u32, u32, u32) {
    let (x, y, w, h) = region;
    let px = |f: f64, of: u32| (f * of as f64).round().clamp(0.0, of as f64) as u32;
    let (ix, iy) = (px(part.0, w), px(part.1, h));
    let (iw, ih) = (px(part.2, w).min(w - ix), px(part.3, h).min(h - iy));
    if iw == 0 || ih == 0 {
        return region;
    }
    (x + ix, y + iy, iw, ih)
}

/// `sizeof(struct spa_meta_region)`: x, y (i32), width, height (u32).
const VIDEO_CROP_SIZE: usize = 16;

/// The `SPA_META_VideoCrop` region `(x, y, width, height)`; `None` when absent or empty.
fn parse_crop(bytes: &[u8]) -> Option<(i32, i32, u32, u32)> {
    if bytes.len() < VIDEO_CROP_SIZE {
        return None;
    }
    let i = |o: usize| i32::from_ne_bytes(bytes[o..o + 4].try_into().unwrap_or_default());
    let u = |o: usize| u32::from_ne_bytes(bytes[o..o + 4].try_into().unwrap_or_default());
    let (w, h) = (u(8), u(12));
    (w > 0 && h > 0).then(|| (i(0), i(4), w, h))
}

/// `sizeof(struct spa_meta_cursor)`: id, flags, position, hotspot, bitmap_offset.
const CURSOR_HEADER: usize = 28;
/// `sizeof(struct spa_meta_bitmap)`: format, size, stride, offset.
const BITMAP_HEADER: usize = 20;

/// One `SPA_META_Cursor` block, validated.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CursorUpdate {
    pub x: i32,
    pub y: i32,
    /// New shape from a new bitmap; `None` keeps the previous one.
    pub shape: Option<u8>,
    /// The new bitmap is empty or fully transparent (cursor hidden by the compositor).
    pub hidden: bool,
}

impl CursorUpdate {
    fn apply(&self, f: &mut FeedState) {
        f.x = self.x as f64;
        f.y = self.y as f64;
        f.valid = true;
        if let Some(s) = self.shape {
            f.shape = s;
        }
    }
}

fn read_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn read_i32(b: &[u8], at: usize) -> Option<i32> {
    read_u32(b, at).map(|v| v as i32)
}

/// Parses a `spa_meta_cursor` block (and its optional `spa_meta_bitmap`), checking every
/// offset against the block size. `None` when the block carries no update (id 0) or is
/// malformed.
pub(crate) fn parse_cursor_meta(b: &[u8]) -> Option<CursorUpdate> {
    let id = read_u32(b, 0)?;
    if id == 0 || b.len() < CURSOR_HEADER {
        return None;
    }
    let (x, y) = (read_i32(b, 8)?, read_i32(b, 12)?);
    let (hx, hy) = (read_i32(b, 16)?, read_i32(b, 20)?);
    let bitmap_offset = read_u32(b, 24)? as usize;
    let mut update = CursorUpdate {
        x,
        y,
        shape: None,
        hidden: false,
    };
    if bitmap_offset < CURSOR_HEADER {
        return Some(update);
    }
    let bm = b.get(bitmap_offset..)?;
    if bm.len() < BITMAP_HEADER {
        return Some(update);
    }
    let format = read_u32(bm, 0)?;
    let (w, h) = (read_u32(bm, 4)?, read_u32(bm, 8)?);
    let stride = read_i32(bm, 12)?;
    let pixels_at = read_u32(bm, 16)? as usize;
    if format == 0 {
        return Some(update);
    }
    if w == 0 || h == 0 {
        update.hidden = true;
        return Some(update);
    }
    let alpha_byte = match format {
        spa_sys::SPA_VIDEO_FORMAT_RGBA | spa_sys::SPA_VIDEO_FORMAT_BGRA => Some(3),
        spa_sys::SPA_VIDEO_FORMAT_ARGB | spa_sys::SPA_VIDEO_FORMAT_ABGR => Some(0),
        _ => None,
    };
    let stride = if stride > 0 {
        stride as usize
    } else {
        w as usize * 4
    };
    if stride < w as usize * 4 || w > 4096 || h > 4096 {
        return Some(update);
    }
    let len = stride.checked_mul(h as usize - 1)? + w as usize * 4;
    let Some(px) = bm.get(pixels_at..).and_then(|p| p.get(..len)) else {
        return Some(update);
    };
    let classified = shape_from_bitmap(w, h, hx, hy, |x, y| match alpha_byte {
        Some(a) => px[y as usize * stride + x as usize * 4 + a],
        None => 255,
    });
    match classified {
        Some(s) => update.shape = Some(s),
        None => update.hidden = true,
    }
    Some(update)
}

/// Writes the newest frame into the current ffmpeg segment `fps` times per second
/// (repeating the last frame when the compositor sends none, e.g. a static screen).
/// Nothing is written while no segment runs (paused, or prepared but not started).
/// Click highlights drawn over the frames.
struct Overlay {
    marks: ClickMarks,
    width: usize,
    bgr: bool,
}

fn write_frames(
    frames: Receiver<Vec<u8>>,
    recycle: SyncSender<Vec<u8>>,
    sink: SharedProcess,
    fps: u32,
    stop: Arc<AtomicBool>,
    ended: Arc<SourceEnd>,
    overlay: Option<Overlay>,
) {
    let interval = Duration::from_secs_f64(1.0 / fps.max(1) as f64);
    let mut latest: Option<Vec<u8>> = None;
    let mut scratch: Vec<u8> = Vec::new();
    let mut next = Instant::now();
    let keep = |frame: Vec<u8>, latest: &mut Option<Vec<u8>>| {
        if let Some(old) = latest.replace(frame) {
            let _ = recycle.try_send(old);
        }
    };
    // Once the source has ended, repeating its last frame would only pad the recording.
    while !stop.load(Ordering::Relaxed) && !ended.is_ended() {
        let now = Instant::now();
        if now < next {
            match frames.recv_timeout(next - now) {
                Ok(f) => {
                    keep(f, &mut latest);
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            while let Ok(f) = frames.try_recv() {
                keep(f, &mut latest);
            }
        }
        next += interval;
        let now = Instant::now();
        if next < now {
            next = now + interval;
        }
        let Some(mut frame) = latest.as_deref() else {
            continue;
        };
        if let Some(o) = &overlay {
            let now = Instant::now();
            let live = clicks::live(&o.marks, now);
            if !live.is_empty() {
                scratch.clear();
                scratch.extend_from_slice(frame);
                clicks::draw(&mut scratch, o.width, &live, now, o.bgr);
                frame = &scratch;
            }
        }
        // Write through a duplicate of the pipe so a stalled ffmpeg never holds the process
        // lock; the segment's end of input only arrives once the duplicate is dropped.
        let pipe = {
            let mut guard = sink.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .as_mut()
                .and_then(|p| p.stdin())
                .and_then(|stdin| std::os::fd::AsFd::as_fd(&*stdin).try_clone_to_owned().ok())
        };
        if let Some(pipe) = pipe
            && let Err(e) = std::fs::File::from(pipe).write_all(frame)
        {
            log::debug!("dropping frame: ffmpeg stdin closed ({e})");
        }
    }
    if !stop.load(Ordering::Relaxed) {
        ended.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::cursor::shape;

    #[test]
    fn stream_states_that_end_the_source() {
        use PwState::*;
        // Normal startup.
        assert_eq!(change(&Unconnected, &Connecting), Change::Other);
        assert_eq!(change(&Connecting, &Paused), Change::Other);
        assert_eq!(change(&Paused, &Streaming), Change::Streaming);
        // Node removed, or the connection lost.
        assert_eq!(change(&Streaming, &Paused), Change::Stalled);
        assert_eq!(change(&Streaming, &Unconnected), Change::Gone);
        assert_eq!(change(&Paused, &Error("x".into())), Change::Gone);
        assert_eq!(change(&Unconnected, &Unconnected), Change::Other);
    }

    #[test]
    fn a_stall_ends_the_source_only_after_the_grace() {
        let end = SourceEnd::default();
        end.set_streaming(false);
        assert!(!end.is_ended());
        *end.paused_since.lock().unwrap() = Some(Instant::now() - PAUSE_GRACE * 2);
        assert!(end.is_ended());
        end.set_streaming(true);
        assert!(end.is_ended());

        let end = SourceEnd::default();
        end.set_streaming(false);
        end.set_streaming(true);
        assert!(!end.is_ended());
        end.end();
        end.set_streaming(true);
        assert!(end.is_ended());
    }

    /// Builds a `spa_meta_cursor` block like a compositor writes it, with an optional
    /// RGBA/ARGB bitmap drawn from `rows` (`#` opaque).
    fn meta(id: u32, pos: (i32, i32), hot: (i32, i32), bitmap: Option<(u32, &[&str])>) -> Vec<u8> {
        let mut b = Vec::new();
        let push = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_ne_bytes());
        push(&mut b, id);
        push(&mut b, 0);
        push(&mut b, pos.0 as u32);
        push(&mut b, pos.1 as u32);
        push(&mut b, hot.0 as u32);
        push(&mut b, hot.1 as u32);
        let Some((format, rows)) = bitmap else {
            push(&mut b, 0);
            return b;
        };
        push(&mut b, CURSOR_HEADER as u32);
        let (w, h) = (rows[0].len() as u32, rows.len() as u32);
        let stride = w * 4 + 8; // padded rows
        push(&mut b, format);
        push(&mut b, w);
        push(&mut b, h);
        push(&mut b, stride);
        push(&mut b, BITMAP_HEADER as u32);
        let alpha_at = if format == spa_sys::SPA_VIDEO_FORMAT_ARGB {
            0
        } else {
            3
        };
        for row in rows {
            let mut line = vec![0u8; stride as usize];
            for (x, c) in row.bytes().enumerate() {
                if c == b'#' {
                    line[x * 4..x * 4 + 4].copy_from_slice(&[200, 200, 200, 200]);
                    line[x * 4 + alpha_at] = 255;
                }
            }
            b.extend_from_slice(&line);
        }
        b
    }

    const ARROW: [&str; 6] = ["#.....", "##....", "###...", "####..", "##....", "#....."];
    const IBEAM: [&str; 8] = ["###", ".#.", ".#.", ".#.", ".#.", ".#.", ".#.", "###"];

    #[test]
    fn position_only_update_keeps_the_shape() {
        let u = parse_cursor_meta(&meta(7, (120, -4), (0, 0), None)).unwrap();
        assert_eq!((u.x, u.y, u.shape, u.hidden), (120, -4, None, false));
        let mut f = FeedState {
            shape: shape::TEXT,
            ..FeedState::default()
        };
        u.apply(&mut f);
        assert_eq!(
            (f.x, f.y, f.shape, f.valid),
            (120.0, -4.0, shape::TEXT, true)
        );
    }

    #[test]
    fn bitmaps_give_shapes() {
        let rgba = spa_sys::SPA_VIDEO_FORMAT_RGBA;
        let u = parse_cursor_meta(&meta(1, (5, 6), (0, 0), Some((rgba, &ARROW)))).unwrap();
        assert_eq!(u.shape, Some(shape::ARROW));
        let argb = spa_sys::SPA_VIDEO_FORMAT_ARGB;
        let u = parse_cursor_meta(&meta(1, (5, 6), (1, 4), Some((argb, &IBEAM)))).unwrap();
        assert_eq!(u.shape, Some(shape::TEXT));
        let blank = ["....", "...."];
        let u = parse_cursor_meta(&meta(1, (5, 6), (0, 0), Some((rgba, &blank)))).unwrap();
        assert!(u.hidden);
        assert_eq!(u.shape, None);
    }

    #[test]
    fn invalid_blocks_are_rejected_or_trimmed() {
        // id 0: no new cursor data.
        assert_eq!(parse_cursor_meta(&meta(0, (1, 1), (0, 0), None)), None);
        // Too short for the header.
        assert_eq!(parse_cursor_meta(&[1, 0, 0, 0, 0, 0]), None);
        let full = meta(
            3,
            (9, 9),
            (0, 0),
            Some((spa_sys::SPA_VIDEO_FORMAT_BGRA, &ARROW)),
        );
        // A truncated bitmap keeps the position but no shape.
        let cut = parse_cursor_meta(&full[..full.len() - 10]).unwrap();
        assert_eq!((cut.x, cut.shape), (9, None));
        // Bitmap offset pointing past the block.
        let mut bad = meta(3, (9, 9), (0, 0), None);
        bad[24..28].copy_from_slice(&1000u32.to_ne_bytes());
        assert_eq!(parse_cursor_meta(&bad), None);
        // Format 0 means "no new bitmap".
        let mut nofmt = full.clone();
        nofmt[CURSOR_HEADER..CURSOR_HEADER + 4].copy_from_slice(&0u32.to_ne_bytes());
        assert_eq!(parse_cursor_meta(&nofmt).unwrap().shape, None);
    }

    #[test]
    fn cursor_mode_choice_and_fallback() {
        let all = CursorMode::HIDDEN | CursorMode::EMBEDDED | CursorMode::METADATA;
        let no_meta = CursorMode::HIDDEN | CursorMode::EMBEDDED;
        let pick = |w, a| pick_cursor_mode(w, a).map(|(_, c)| c);
        assert_eq!(
            pick(RecordCursor::Editable, all),
            Some(CastCursor::Metadata)
        );
        assert_eq!(
            pick(RecordCursor::Editable, no_meta),
            Some(CastCursor::Embedded)
        );
        assert_eq!(pick(RecordCursor::Baked, all), Some(CastCursor::Embedded));
        assert_eq!(pick(RecordCursor::Hidden, all), Some(CastCursor::Metadata));
        assert_eq!(
            pick(RecordCursor::Hidden, no_meta),
            Some(CastCursor::Hidden)
        );
        assert_eq!(pick(RecordCursor::Baked, CursorMode::HIDDEN), None);
    }

    #[test]
    fn keeps_the_frame_inside_the_buffer() {
        let part = (12.0 / 1000.0, 10.0 / 640.0, 976.0 / 1000.0, 615.0 / 640.0);
        assert_eq!(inner_region((0, 0, 1000, 640), part), (12, 10, 976, 615));
        // HiDPI: the stream has twice the pixels.
        assert_eq!(inner_region((0, 0, 2000, 1280), part), (24, 20, 1952, 1230));
        assert_eq!(
            inner_region((0, 0, 100, 100), (0.0, 0.0, 0.0, 0.0)),
            (0, 0, 100, 100)
        );
    }

    #[test]
    fn crop_region_parses() {
        let mut b = Vec::new();
        for v in [12i32, 10] {
            b.extend_from_slice(&v.to_ne_bytes());
        }
        for v in [976u32, 615] {
            b.extend_from_slice(&v.to_ne_bytes());
        }
        assert_eq!(parse_crop(&b), Some((12, 10, 976, 615)));
        assert_eq!(parse_crop(&b[..8]), None);
        assert_eq!(parse_crop(&[0; 16]), None);
        assert!(meta_param(spa_sys::SPA_META_VideoCrop, None).is_ok());
    }

    #[test]
    fn meta_param_serializes() {
        let bytes = cursor_meta_param().unwrap();
        assert!(Pod::from_bytes(&bytes).is_some());
        assert_eq!(cursor_meta_size(1, 1), 52);
    }
}
