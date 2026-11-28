//! Wayland recording source: an xdg-desktop-portal ScreenCast session whose PipeWire stream
//! is received on a thread (SHM buffers) and written as rawvideo into the current ffmpeg
//! segment's stdin at a steady frame rate. The session outlives pause/resume segments.

use super::SharedProcess;
use crate::CaptureError;
use crate::wayland::portal_err;
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, Session};
use pipewire::spa::param::ParamType;
use pipewire::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pipewire::spa::param::format_utils;
use pipewire::spa::param::video::{VideoFormat, VideoInfoRaw};
use pipewire::spa::pod::{self, Pod, serialize::PodSerializer};
use pipewire::spa::utils::{Direction, Fraction, Rectangle, SpaTypes};
use std::io::Write;
use std::os::fd::OwnedFd;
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
}

static RESTORE_TOKEN: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn restore_token() -> Option<String> {
    RESTORE_TOKEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub(crate) fn set_restore_token(token: Option<String>) {
    *RESTORE_TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = token;
}

pub(crate) struct Cast {
    proxy: Screencast,
    session: Session<Screencast>,
    quit: pipewire::channel::Sender<()>,
    pw_thread: Option<JoinHandle<()>>,
    writer_stop: Arc<AtomicBool>,
    writer: Option<JoinHandle<()>>,
}

impl Cast {
    /// Opens the portal (showing its picker unless a restore token is accepted), then waits
    /// for the PipeWire stream to negotiate a format.
    pub fn start(
        window: bool,
        cursor: bool,
        fps: u32,
        sink: SharedProcess,
    ) -> Result<(Cast, CastInfo), CaptureError> {
        let (proxy, session, stream, fd) = pollster::block_on(open_portal(window, cursor))?;
        let node = stream.pipe_wire_node_id();

        let (format_tx, format_rx) = mpsc::channel();
        let (frame_tx, frame_rx) = mpsc::sync_channel::<Vec<u8>>(2);
        let (recycle_tx, recycle_rx) = mpsc::sync_channel::<Vec<u8>>(3);
        let (quit, quit_rx) = pipewire::channel::channel::<()>();
        let pw_thread = std::thread::Builder::new()
            .name("pipewire-cast".into())
            .spawn(move || {
                if let Err(e) =
                    run_pipewire(fd, node, fps, format_tx, frame_tx, recycle_rx, quit_rx)
                {
                    log::error!("PipeWire stream failed: {e}");
                }
            })
            .map_err(|e| CaptureError::Other(e.to_string()))?;

        let writer_stop = Arc::new(AtomicBool::new(false));
        let mut cast = Cast {
            proxy,
            session,
            quit,
            pw_thread: Some(pw_thread),
            writer_stop: Arc::clone(&writer_stop),
            writer: None,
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
        cast.writer = Some(
            std::thread::Builder::new()
                .name("cast-writer".into())
                .spawn(move || write_frames(frame_rx, recycle_tx, sink, fps, writer_stop))
                .map_err(|e| CaptureError::Other(e.to_string()))?,
        );
        let info = CastInfo {
            width,
            height,
            pix_fmt,
            position: stream.position(),
            logical_size: stream.size(),
        };
        Ok((cast, info))
    }

    pub fn stop(&mut self) {
        self.writer_stop.store(true, Ordering::Relaxed);
        let _ = self.quit.send(());
        if let Some(t) = self.pw_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.writer.take() {
            let _ = t.join();
        }
        let _ = pollster::block_on(self.session.close());
        let _ = &self.proxy;
    }
}

impl Drop for Cast {
    fn drop(&mut self) {
        if self.pw_thread.is_some() || self.writer.is_some() {
            self.stop();
        }
    }
}

async fn open_portal(
    window: bool,
    cursor: bool,
) -> Result<
    (
        Screencast,
        Session<Screencast>,
        ashpd::desktop::screencast::Stream,
        OwnedFd,
    ),
    CaptureError,
> {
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
    let token = restore_token();
    let mut opts = SelectSourcesOptions::default()
        .set_sources(kind)
        .set_multiple(false);
    if let Ok(modes) = proxy.available_cursor_modes().await {
        let want = if cursor {
            CursorMode::EMBEDDED
        } else {
            CursorMode::HIDDEN
        };
        if modes.contains(want) {
            opts = opts.set_cursor_mode(want);
        }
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
        set_restore_token(Some(t.to_string()));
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
    Ok((proxy, session, stream, fd))
}

struct StreamState {
    info: VideoInfoRaw,
    target: Option<(u32, u32)>,
    format_tx: Option<mpsc::Sender<(u32, u32, VideoFormat)>>,
    frames: SyncSender<Vec<u8>>,
    recycle: Receiver<Vec<u8>>,
}

fn pw_err(e: impl std::fmt::Display) -> CaptureError {
    CaptureError::Other(format!("PipeWire: {e}"))
}

#[allow(clippy::too_many_arguments)]
fn run_pipewire(
    fd: OwnedFd,
    node: u32,
    fps: u32,
    format_tx: mpsc::Sender<(u32, u32, VideoFormat)>,
    frames: SyncSender<Vec<u8>>,
    recycle: Receiver<Vec<u8>>,
    quit_rx: pipewire::channel::Receiver<()>,
) -> Result<(), CaptureError> {
    use pipewire::context::ContextRc;
    use pipewire::keys::{MEDIA_CATEGORY, MEDIA_ROLE, MEDIA_TYPE};
    use pipewire::main_loop::MainLoopRc;
    use pipewire::properties::properties;
    use pipewire::stream::{StreamFlags, StreamRc};

    pipewire::init();
    let main_loop = MainLoopRc::new(None).map_err(pw_err)?;
    let context = ContextRc::new(&main_loop, None).map_err(pw_err)?;
    let core = context.connect_fd_rc(fd, None).map_err(pw_err)?;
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

    let state = StreamState {
        info: VideoInfoRaw::default(),
        target: None,
        format_tx: Some(format_tx),
        frames,
        recycle,
    };
    let _listener = stream
        .add_local_listener_with_user_data(state)
        .param_changed(|_, st, id, param| {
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
            let size = st.info.size();
            if st.target.is_none() && size.width > 0 && size.height > 0 {
                st.target = Some((size.width, size.height));
                if let Some(tx) = st.format_tx.take() {
                    let _ = tx.send((size.width, size.height, st.info.format()));
                }
            }
        })
        .process(|stream, st| {
            let Some((tw, th)) = st.target else { return };
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let datas = buffer.datas_mut();
            let Some(d) = datas.first_mut() else { return };
            let chunk = d.chunk();
            if chunk.size() == 0
                || chunk
                    .flags()
                    .contains(pipewire::spa::buffer::ChunkFlags::CORRUPTED)
            {
                return;
            }
            let size = st.info.size();
            let (sw, sh) = (size.width as usize, size.height as usize);
            let offset = chunk.offset() as usize;
            let stride = if chunk.stride() > 0 {
                chunk.stride() as usize
            } else {
                sw * 4
            };
            let Some(data) = d.data() else { return };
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
    let _quit = quit_rx.attach(main_loop.loop_(), move |_| ml.quit());
    main_loop.run();
    let _ = stream.disconnect();
    Ok(())
}

/// Writes the newest frame into the current ffmpeg segment `fps` times per second
/// (repeating the last frame when the compositor sends none, e.g. a static screen).
fn write_frames(
    frames: Receiver<Vec<u8>>,
    recycle: SyncSender<Vec<u8>>,
    sink: SharedProcess,
    fps: u32,
    stop: Arc<AtomicBool>,
) {
    let interval = Duration::from_secs_f64(1.0 / fps.max(1) as f64);
    let mut latest: Option<Vec<u8>> = None;
    let mut next = Instant::now();
    let keep = |frame: Vec<u8>, latest: &mut Option<Vec<u8>>| {
        if let Some(old) = latest.replace(frame) {
            let _ = recycle.try_send(old);
        }
    };
    while !stop.load(Ordering::Relaxed) {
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
        let Some(frame) = &latest else { continue };
        let mut guard = sink.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(stdin) = guard.as_mut().and_then(|p| p.stdin())
            && let Err(e) = stdin.write_all(frame)
        {
            log::debug!("dropping frame: ffmpeg stdin closed ({e})");
        }
    }
}
