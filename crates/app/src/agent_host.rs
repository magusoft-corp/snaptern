//! Serves AI agents and scripts (`snaptern screen --target …`, `snaptern record start`, the
//! MCP tools) over the agent socket, and shows an indicator with a Stop button while an agent
//! records. The capture work itself lives in `snaptern_tools::agent::service`.

use crate::AgentHud;
use crate::app::App;
use crate::window_flags::{Flags, with_flags};
use slint::ComponentHandle;
use snaptern_tools::agent::service::{Host, RecordingInfo, Service};
use snaptern_tools::agent::{Op, Request, ipc};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

static SERVICE: OnceLock<Arc<Service>> = OnceLock::new();

thread_local! {
    static APP: RefCell<Weak<App>> = const { RefCell::new(Weak::new()) };
    static HUDS: RefCell<HashMap<String, Indicator>> = RefCell::new(HashMap::new());
}

struct Indicator {
    hud: AgentHud,
    _timer: slint::Timer,
}

struct UiHost;

impl Host for UiHost {
    fn recording_started(&self, rec: &RecordingInfo) {
        let rec = rec.clone();
        let _ = slint::invoke_from_event_loop(move || show(rec));
    }

    fn recording_finished(&self, id: &str) {
        let id = id.to_string();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ind) = HUDS.with(|h| h.borrow_mut().remove(&id)) {
                let _ = ind.hud.hide();
            }
            if HUDS.with(|h| h.borrow().is_empty()) {
                crate::toast::show_info("Agent recording saved");
            }
        });
    }

    fn tokens_changed(&self) {
        let _ = slint::invoke_from_event_loop(|| {
            let Some(app) = APP.with(|a| a.borrow().upgrade()) else {
                return;
            };
            {
                let mut s = app.settings.borrow_mut();
                s.wayland_restore_token = snaptern_capture::wayland_restore_token();
                s.wayland_window_restore_token = snaptern_capture::wayland_window_restore_token();
            }
            app.save_settings();
        });
    }
}

/// Starts serving agents (call once the event loop is about to run).
pub fn start(app: &Rc<App>) {
    APP.with(|a| *a.borrow_mut() = Rc::downgrade(app));
    if let Some(image) = snaptern_tools::agent::setup::appimage() {
        std::thread::spawn(move || {
            if let Err(e) = snaptern_tools::agent::setup::ensure_launcher(&image) {
                log::warn!("agent launcher: {e:#}");
            }
        });
    }
    let service = SERVICE.get_or_init(|| Service::new(Arc::new(UiHost)));
    match ipc::serve(service.handler()) {
        Ok(path) => log::info!("serving agents on {}", path.display()),
        Err(e) => log::warn!("agent socket: {e}"),
    }
}

/// Stops agent recordings and removes the socket (on quit).
pub fn on_exit() {
    if let Some(service) = SERVICE.get() {
        service.stop_all();
        ipc::cleanup();
    }
}

/// Revokes the agents' grant (Settings › AI Agents).
pub fn revoke() {
    if let Some(service) = SERVICE.get().cloned() {
        std::thread::spawn(move || {
            let _ = service.handle(Request::new(Op::Revoke));
        });
    }
}

fn client_label(client: &str) -> String {
    let c = client.to_ascii_lowercase();
    if c.contains("claude") {
        "Claude Code".into()
    } else if c.contains("codex") {
        "Codex".into()
    } else if c.contains("cursor") {
        "Cursor".into()
    } else if c == "cli" || c == "unknown" || c.is_empty() {
        "A script".into()
    } else {
        client.to_string()
    }
}

fn detail(rec: &RecordingInfo) -> String {
    let t = &rec.target;
    match t.kind {
        "window" if !t.title.is_empty() => format!("Window “{}”", t.title),
        "window" => format!("A window of {}", t.app),
        "screen" => "The whole screen".into(),
        _ => format!("An area of {}×{}", t.bounds[2], t.bounds[3]),
    }
}

fn show(rec: RecordingInfo) {
    let Ok(hud) = with_flags(Flags::HUD, AgentHud::new) else {
        return;
    };
    hud.set_headline(format!("{} is recording", client_label(&rec.client)).into());
    hud.set_detail(detail(&rec).into());
    {
        let id = rec.id.clone();
        hud.on_stop(move || {
            let id = id.clone();
            if let Some(service) = SERVICE.get().cloned() {
                std::thread::spawn(move || {
                    let _ = service.handle(Request::new(Op::RecordStop { id: Some(id) }));
                });
            }
        });
    }
    if let Some(d) = snaptern_capture::displays()
        .ok()
        .and_then(|ds| ds.into_iter().find(|d| d.primary))
    {
        let width = 380.0;
        let x = d.x as f32 + (d.width as f32 - width) / 2.0;
        hud.window()
            .set_position(slint::LogicalPosition::new(x, d.y as f32 + 12.0));
    }
    if let Err(e) = with_flags(Flags::HUD, || hud.show()) {
        log::warn!("agent recording indicator: {e}");
    }
    let started = Instant::now();
    let blink = Rc::new(Cell::new(true));
    let timer = slint::Timer::default();
    let weak = hud.as_weak();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(500),
        move || {
            if let Some(hud) = weak.upgrade() {
                blink.set(!blink.get());
                hud.set_blink(blink.get());
                hud.set_elapsed(crate::recording::format_elapsed(started.elapsed()).into());
            }
        },
    );
    HUDS.with(|h| {
        h.borrow_mut()
            .insert(rec.id, Indicator { hud, _timer: timer })
    });
}

/// Demo state for `--screenshots` (see shots.rs).
pub fn shots(app: &Rc<App>, shot: crate::shots::Shot) {
    if let Ok(w) = AgentHud::new() {
        crate::settings_window::track_appearance(app, &w);
        w.set_headline("Claude Code is recording".into());
        w.set_detail("Window “Pull request #128 · Checkout flow”".into());
        w.set_elapsed("00:14".into());
        w.set_stage_width(420.0);
        w.set_stage_height(84.0);
        w.set_backdrop(crate::imaging::to_slint(&crate::shots::demo_image(
            840, 168,
        )));
        shot("agent-recording-hud", w.window(), 420, 84);
    }
}
