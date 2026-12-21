//! AI agents: Settings › AI Agents, the welcome step and the one-time Home suggestion that
//! set Snaptern up as an MCP server in Claude Code, Codex, Cursor… (`snaptern-agents`).
//!
//! Nothing is registered without a click. At startup (delayed, on a worker thread) the
//! agents Snaptern registered are checked for a moved server and silently updated, and newly
//! installed agents are offered once on Home.

use crate::app::App;
use crate::{AgentRow, SettingsWindow};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use snaptern_agents::{CLIENTS, Change, Client, Env, Registration, ServerCommand};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// `AgentRow.state` (settings.slint).
const NOT_SET_UP: i32 = 0;
const READY: i32 = 1;
const OTHER_COPY: i32 = 2;
const MOVED: i32 = 3;
const UNREADABLE: i32 = 4;

/// The row can be set up or updated.
fn pending(state: i32) -> bool {
    matches!(state, NOT_SET_UP | OTHER_COPY | MOVED)
}

/// Startup check, after the first window is up.
const START_DELAY: Duration = Duration::from_secs(4);

thread_local! {
    /// Agents offered on Home: installed, not registered, never offered before.
    static SUGGESTED: RefCell<Vec<&'static Client>> = const { RefCell::new(Vec::new()) };
}

fn in_flatpak() -> bool {
    std::env::var_os("FLATPAK_ID").is_some()
}

/// The environment and this installation's server command (`None` without either).
fn context() -> Option<(Env, ServerCommand)> {
    Some((Env::current()?, ServerCommand::detect()?))
}

/// "Codex", "Codex and Cursor", "Claude Code, Codex and Cursor".
fn names(clients: &[&Client]) -> String {
    match clients {
        [] => String::new(),
        [one] => one.name.to_string(),
        [rest @ .., last] => format!(
            "{} and {}",
            rest.iter().map(|c| c.name).collect::<Vec<_>>().join(", "),
            last.name
        ),
    }
}

/// Repairs moved registrations and finds agents to suggest, off the UI thread.
pub fn start(app: &Rc<App>) {
    let app = Rc::downgrade(app);
    slint::Timer::single_shot(START_DELAY, move || {
        let Some(app) = app.upgrade() else { return };
        let (prefs, onboarded) = {
            let s = app.settings.borrow();
            (s.agents.clone(), s.onboarded)
        };
        std::thread::spawn(move || {
            let Some((env, command)) = context() else {
                return;
            };
            if !prefs.registered.is_empty() {
                for c in snaptern_agents::repair_stale(&env, &prefs.registered, &command) {
                    log::info!("updated the Snaptern server path in {}", c.name);
                }
            }
            if !onboarded {
                return;
            }
            let known = |c: &&Client| {
                prefs.suggested.iter().any(|id| id == c.id)
                    || prefs.registered.iter().any(|id| id == c.id)
            };
            let fresh: Vec<&'static Client> = CLIENTS
                .iter()
                .filter(|c| !known(c) && c.is_installed(&env))
                .filter(|c| {
                    snaptern_agents::status(c, &env).registration == Registration::NotRegistered
                })
                .collect();
            if fresh.is_empty() {
                return;
            }
            log::info!("suggesting Snaptern for {}", names(&fresh));
            let _ = slint::invoke_from_event_loop(move || {
                SUGGESTED.with(|s| *s.borrow_mut() = fresh);
                crate::home::refresh_agents();
            });
        });
    });
}

/// "Use Snaptern from Codex" for the Home banner, or "" when there is nothing to suggest.
pub fn suggestion() -> String {
    SUGGESTED.with(|s| {
        let s = s.borrow();
        if s.is_empty() {
            String::new()
        } else {
            format!("Use Snaptern from {}", names(&s))
        }
    })
}

/// Home banner "Set Up": registers the suggested agents.
pub fn accept_suggestion(app: &Rc<App>) {
    let clients = SUGGESTED.with(|s| std::mem::take(&mut *s.borrow_mut()));
    crate::home::refresh_agents();
    register_all(app, clients, |_| {});
}

/// Home banner "Not Now": never suggests these agents again.
pub fn dismiss_suggestion(app: &Rc<App>) {
    let clients = SUGGESTED.with(|s| std::mem::take(&mut *s.borrow_mut()));
    remember(app, &clients, &[]);
    crate::home::refresh_agents();
}

/// Records agents as offered and (some of them) as registered, and saves the settings.
fn remember(app: &Rc<App>, offered: &[&Client], registered: &[&Client]) {
    {
        let mut s = app.settings.borrow_mut();
        for c in offered.iter().chain(registered) {
            if !s.agents.suggested.iter().any(|id| id == c.id) {
                s.agents.suggested.push(c.id.to_string());
            }
        }
        for c in registered {
            if !s.agents.registered.iter().any(|id| id == c.id) {
                s.agents.registered.push(c.id.to_string());
            }
        }
    }
    app.save_settings();
}

fn forget(app: &Rc<App>, client: &Client) {
    app.settings
        .borrow_mut()
        .agents
        .registered
        .retain(|id| id != client.id);
    app.save_settings();
}

/// Registers `clients` on a worker thread, then records them, toasts the outcome and
/// calls `done` with the agents that are now set up.
fn register_all(
    app: &Rc<App>,
    clients: Vec<&'static Client>,
    done: impl FnOnce(&[&'static Client]) + 'static,
) {
    if clients.is_empty() {
        return;
    }
    let Some((env, command)) = context() else {
        crate::toast::show_error("Snaptern's agent server isn't installed next to the app");
        return;
    };
    let app = Rc::downgrade(app);
    let work = move || {
        clients
            .into_iter()
            .map(|c| {
                let result =
                    snaptern_agents::register(c, &env, &command).map_err(|e| e.to_string());
                (c, result)
            })
            .collect::<Vec<(&'static Client, Result<Change, String>)>>()
    };
    in_background(work, move |results| {
        let ok: Vec<&'static Client> = results
            .iter()
            .filter(|(_, r)| r.is_ok())
            .map(|(c, _)| *c)
            .collect();
        let failed: Vec<&(&Client, Result<Change, String>)> =
            results.iter().filter(|(_, r)| r.is_err()).collect();
        if let Some(app) = app.upgrade() {
            let offered: Vec<&Client> = results.iter().map(|(c, _)| *c).collect();
            remember(&app, &offered, &ok);
        }
        for (c, r) in &failed {
            if let Err(e) = r {
                log::warn!("registering with {}: {e}", c.name);
            }
        }
        match (ok.as_slice(), failed.as_slice()) {
            (_, [(c, _)]) => crate::toast::show_error(&format!(
                "Couldn't change the settings of {} — see Settings › AI Agents",
                c.name
            )),
            (_, [_, ..]) => crate::toast::show_error(
                "Some agents couldn't be set up — see Settings › AI Agents",
            ),
            ([], []) => {}
            (ok, []) => crate::toast::show(&format!(
                "{} can use Snaptern — restart {}",
                names(ok),
                if ok.len() == 1 { "it" } else { "them" }
            )),
        }
        done(&ok);
    });
}

type Then = Box<dyn FnOnce(Box<dyn Any + Send>)>;

thread_local! {
    static WAITING: RefCell<Vec<(u64, Then)>> = const { RefCell::new(Vec::new()) };
    static NEXT_JOB: Cell<u64> = const { Cell::new(0) };
}

/// Runs `work` on a worker thread, then `then` with its result on the UI thread.
fn in_background<R: Send + 'static>(
    work: impl FnOnce() -> R + Send + 'static,
    then: impl FnOnce(R) + 'static,
) {
    let id = NEXT_JOB.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
    let then: Then = Box::new(move |result| {
        if let Ok(result) = result.downcast::<R>() {
            then(*result);
        }
    });
    WAITING.with(|w| w.borrow_mut().push((id, then)));
    std::thread::spawn(move || {
        let result: Box<dyn Any + Send> = Box::new(work());
        let _ = slint::invoke_from_event_loop(move || {
            let then = WAITING.with(|w| {
                let mut w = w.borrow_mut();
                let at = w.iter().position(|(i, _)| *i == id)?;
                Some(w.remove(at).1)
            });
            if let Some(then) = then {
                then(result);
            }
        });
    });
}

// ---------------------------------------------------------------------------------------
// Welcome

/// Installed agents without Snaptern, offered in the first-run welcome (only stats a few
/// folders and reads the configs of installed agents).
pub fn welcome_offer() -> Vec<&'static Client> {
    let Some((env, _)) = context() else {
        return Vec::new();
    };
    CLIENTS
        .iter()
        .filter(|c| c.is_installed(&env))
        .filter(|c| snaptern_agents::status(c, &env).registration == Registration::NotRegistered)
        .collect()
}

/// The welcome step's text for `clients`.
pub fn welcome_detail(clients: &[&Client]) -> String {
    format!(
        "Let {} take screenshots, annotate images and edit videos for you, right on this computer.",
        names(clients)
    )
}

/// "Get Started" in the welcome window: registers when the step was left on.
pub fn welcome_finish(app: &Rc<App>, clients: Vec<&'static Client>, register: bool) {
    if register {
        register_all(app, clients, |_| {});
    } else {
        remember(app, &clients, &[]);
    }
}

// ---------------------------------------------------------------------------------------
// Settings › AI Agents

fn row(status: &snaptern_agents::Status, current: Option<&ServerCommand>) -> AgentRow {
    let (state, detail) = match &status.registration {
        Registration::NotRegistered => (NOT_SET_UP, "Not set up".to_string()),
        Registration::Unreadable(_) => (
            UNREADABLE,
            format!(
                "Can't read {} — fix or remove it, then try again",
                tilde(&status.config)
            ),
        ),
        Registration::Registered(cmd) if Some(cmd) == current => {
            (READY, "Can use Snaptern".to_string())
        }
        Registration::Registered(cmd) if cmd.is_stale() => (
            MOVED,
            "Set up, but Snaptern has moved since — update it".to_string(),
        ),
        Registration::Registered(_) => (OTHER_COPY, "Set up with another copy of Snaptern".into()),
    };
    AgentRow {
        id: status.client.id.into(),
        name: status.client.name.into(),
        detail: detail.into(),
        state,
    }
}

/// `~/…` for paths in the home folder.
fn tilde(path: &std::path::Path) -> String {
    let home = Env::current().map(|e| e.home);
    match home.as_deref().and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// Reads every agent's status on a worker thread and shows the installed ones.
pub fn refresh_settings(w: &SettingsWindow) {
    let weak = w.as_weak();
    std::thread::spawn(move || {
        let current = ServerCommand::detect();
        let rows: Vec<(String, String, String, i32)> = match Env::current() {
            Some(env) => CLIENTS
                .iter()
                .map(|c| snaptern_agents::status(c, &env))
                .filter(|s| s.installed || matches!(s.registration, Registration::Unreadable(_)))
                .map(|s| {
                    let r = row(&s, current.as_ref());
                    (r.id.into(), r.name.into(), r.detail.into(), r.state)
                })
                .collect(),
            None => Vec::new(),
        };
        let _ = slint::invoke_from_event_loop(move || {
            let Some(w) = weak.upgrade() else { return };
            let rows: Vec<AgentRow> = rows
                .into_iter()
                .map(|(id, name, detail, state)| AgentRow {
                    id: id.into(),
                    name: name.into(),
                    detail: detail.into(),
                    state,
                })
                .collect();
            w.set_agents_pending(rows.iter().any(|r| pending(r.state)));
            w.set_agents(ModelRc::new(VecModel::from(rows)));
            w.set_agents_loaded(true);
        });
    });
}

/// The manual setup snippet and the note above the list.
fn set_static(w: &SettingsWindow) {
    let command = ServerCommand::detect();
    let snippet = command
        .clone()
        .unwrap_or_else(|| ServerCommand::new("snaptern-mcp", &[]))
        .snippet();
    w.set_agents_snippet(snippet.into());
    let note = if in_flatpak() {
        "The Flatpak sandbox keeps Snaptern from changing other apps' settings. Add the snippet below to your agent's MCP settings instead."
    } else if command.is_none() {
        "The agent server (snaptern-mcp) isn't installed next to Snaptern, so agents can't be set up from here."
    } else {
        ""
    };
    w.set_agents_note(note.into());
    w.set_agents_available(command.is_some() && !in_flatpak());
}

/// "1Password, Bitwarden, KeePass and 13 more"
fn deny_summary(deny: &[String]) -> String {
    let names: Vec<&str> = deny
        .iter()
        .map(|r| r.strip_prefix("app:").unwrap_or(r))
        .filter(|r| !r.starts_with("window:"))
        .collect();
    let mut text = names.iter().take(3).copied().collect::<Vec<_>>().join(", ");
    let rest = deny.len().saturating_sub(names.len().min(3));
    if rest > 0 {
        text.push_str(&format!(" and {rest} more"));
    }
    if text.is_empty() {
        "Nothing excluded".into()
    } else {
        text
    }
}

/// The agent capture switches from the settings.
pub fn set_capture_prefs(w: &SettingsWindow, prefs: &snaptern_core::settings::AgentPrefs) {
    w.set_agent_capture(prefs.capture);
    w.set_agent_redact_passwords(prefs.redact_passwords);
    w.set_agent_audit_log(prefs.audit_log);
    w.set_agent_deny_summary(deny_summary(&prefs.deny).into());
}

/// Wires the AI Agents pane of a live Settings window.
pub fn connect_settings(app: &Rc<App>, w: &SettingsWindow) {
    set_static(w);
    set_capture_prefs(w, &app.settings.borrow().agents);
    w.on_agent_revoke(|| {
        crate::agent_host::revoke();
        crate::toast::show("Agents must be granted access again (snaptern grant)");
    });
    w.on_agent_open_audit_log(|| {
        let path = snaptern_tools::agent::policy::audit_path();
        if !path.exists() {
            crate::toast::show("No agent has captured anything yet");
            return;
        }
        if let Err(e) = open::that_detached(&path) {
            crate::toast::show_error(&format!("Couldn't open the log: {e}"));
        }
    });
    {
        let app = app.clone();
        w.on_agent_edit_policy(move || {
            // The lists live in the settings file ("agents": {"deny": […], "allow": […]}).
            app.save_settings();
            if let Err(e) = open::that_detached(snaptern_core::settings::Settings::path()) {
                crate::toast::show_error(&format!("Couldn't open the settings file: {e}"));
            }
        });
    }
    let weak = w.as_weak();
    let app2 = app.clone();
    w.on_agent_register(move |id| {
        let Some(client) = snaptern_agents::client(&id) else {
            return;
        };
        let weak = weak.clone();
        register_all(&app2, vec![client], move |_| {
            if let Some(w) = weak.upgrade() {
                refresh_settings(&w);
            }
        });
    });
    let weak = w.as_weak();
    let app2 = app.clone();
    w.on_agents_register_all(move || {
        let Some(w) = weak.upgrade() else { return };
        let ids: Vec<String> = w
            .get_agents()
            .iter()
            .filter(|r| pending(r.state))
            .map(|r| r.id.to_string())
            .collect();
        let clients = ids
            .iter()
            .filter_map(|id| snaptern_agents::client(id))
            .collect();
        let weak = weak.clone();
        register_all(&app2, clients, move |_| {
            if let Some(w) = weak.upgrade() {
                refresh_settings(&w);
            }
        });
    });
    let weak = w.as_weak();
    let app2 = app.clone();
    w.on_agent_unregister(move |id| {
        let Some(client) = snaptern_agents::client(&id) else {
            return;
        };
        let Some(env) = Env::current() else { return };
        match snaptern_agents::unregister(client, &env) {
            Ok(_) => {
                forget(&app2, client);
                crate::toast::show(&format!("Removed Snaptern from {}", client.name));
            }
            Err(e) => {
                log::warn!("unregistering from {}: {e}", client.name);
                crate::toast::show_error(&format!(
                    "Couldn't change the settings of {}",
                    client.name
                ));
            }
        }
        if let Some(w) = weak.upgrade() {
            refresh_settings(&w);
        }
    });
    let weak = w.as_weak();
    w.on_copy_agents_snippet(move || {
        let Some(w) = weak.upgrade() else { return };
        match crate::clipboard::copy_text(&w.get_agents_snippet()) {
            Ok(()) => crate::toast::show("Copied to clipboard"),
            Err(e) => crate::toast::show_error(&format!("Couldn't copy: {e}")),
        }
    });
}

/// Demo rows for `--screenshots`.
pub fn demo_settings(w: &SettingsWindow) {
    set_capture_prefs(w, &snaptern_core::settings::AgentPrefs::default());
    let rows = [
        ("claude-code", "Claude Code", "Can use Snaptern", READY),
        ("codex", "Codex", "Not set up", NOT_SET_UP),
        (
            "cursor",
            "Cursor",
            "Set up, but Snaptern has moved since — update it",
            MOVED,
        ),
        ("vscode", "VS Code", "Not set up", NOT_SET_UP),
        (
            "zed",
            "Zed",
            "Can't read ~/.config/zed/settings.json — fix or remove it, then try again",
            UNREADABLE,
        ),
    ]
    .map(|(id, name, detail, state)| AgentRow {
        id: id.into(),
        name: name.into(),
        detail: detail.into(),
        state,
    });
    w.set_agents(ModelRc::new(VecModel::from(rows.to_vec())));
    w.set_agents_pending(true);
    w.set_agents_loaded(true);
    w.set_agents_available(true);
    w.set_agents_note("".into());
    w.set_agents_snippet(
        ServerCommand::new("/opt/Snaptern/snaptern-mcp", &[])
            .snippet()
            .into(),
    );
}

/// Demo agents for the welcome window in `--screenshots`.
pub fn demo_welcome() -> Vec<&'static Client> {
    ["claude-code", "codex"]
        .iter()
        .filter_map(|id| snaptern_agents::client(id))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn joins_names_like_a_sentence() {
        let pick = |ids: &[&str]| -> Vec<&'static snaptern_agents::Client> {
            ids.iter()
                .map(|id| snaptern_agents::client(id).unwrap())
                .collect()
        };
        assert_eq!(super::names(&pick(&["codex"])), "Codex");
        assert_eq!(
            super::names(&pick(&["codex", "cursor"])),
            "Codex and Cursor"
        );
        assert_eq!(
            super::names(&pick(&["claude-code", "codex", "zed"])),
            "Claude Code, Codex and Zed"
        );
    }
}
