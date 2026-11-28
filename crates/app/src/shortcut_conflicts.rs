//! Who else uses a Snaptern shortcut. Owner: capture-ux agent.
//!
//! * GNOME: its own keybindings (gsettings) and other apps' approved global shortcuts
//!   (dconf). The compositor handles those first, so Snaptern never receives the keys.
//! * KDE: `~/.config/kglobalshortcutsrc`.
//! * Windows, X11, macOS: a shortcut the system refused to register (see hotkeys.rs).
//!
//! [`check`] runs shortly after startup, when Settings opens and whenever GNOME's
//! keybindings change ([`watch`]). When a shortcut that collided becomes free, the global
//! shortcuts are bound again, so it works without restarting Snaptern.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use crate::app::App;
use std::cell::RefCell;
use std::process::Command;
use std::rc::{Rc, Weak};

const CTRL: u8 = 1;
const ALT: u8 = 2;
const SHIFT: u8 = 4;
const SUPER: u8 = 8;

/// Snaptern's own ids in GNOME's global-shortcuts store (current and legacy).
const OWN_APP_IDS: [&str; 2] = ["com.magusoft.snaptern", "snaptern"];

/// GNOME schemas whose keys are keybindings.
const GNOME_SCHEMAS: [&str; 5] = [
    "org.gnome.shell.keybindings",
    "org.gnome.desktop.wm.keybindings",
    "org.gnome.mutter.keybindings",
    "org.gnome.mutter.wayland.keybindings",
    MEDIA_KEYS,
];
const MEDIA_KEYS: &str = "org.gnome.settings-daemon.plugins.media-keys";

/// A key combination with normalized modifiers and key name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combo {
    mods: u8,
    key: String,
}

/// Parses Snaptern / Qt (`CmdOrCtrl+Shift+4`) and GTK (`<Primary><Shift>4`) accelerators.
pub fn parse(accel: &str) -> Option<Combo> {
    let accel = accel.trim();
    let mut mods = 0;
    let key = if accel.starts_with('<') {
        let mut rest = accel;
        while let Some(r) = rest.strip_prefix('<') {
            let (name, after) = r.split_once('>')?;
            mods |= modifier(name)?;
            rest = after;
        }
        rest
    } else {
        let (names, key) = accel.rsplit_once('+').unwrap_or(("", accel));
        for name in names.split('+').filter(|n| !n.trim().is_empty()) {
            mods |= modifier(name)?;
        }
        key
    };
    let (key, shift) = key_name(key)?;
    Some(Combo {
        mods: mods | shift,
        key,
    })
}

fn modifier(name: &str) -> Option<u8> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "primary" | "control" | "ctrl" | "ctl" | "cmdorctrl" | "commandorcontrol" => CTRL,
        "alt" | "mod1" | "option" => ALT,
        "shift" => SHIFT,
        "super" | "meta" | "mod4" | "logo" | "win" | "cmd" | "command" => SUPER,
        _ => return None,
    })
}

/// Normalized key name, plus Shift for GTK names of shifted digits (`<Alt>dollar`).
fn key_name(key: &str) -> Option<(String, u8)> {
    const SHIFTED: [(&str, &str); 10] = [
        ("exclam", "1"),
        ("at", "2"),
        ("numbersign", "3"),
        ("dollar", "4"),
        ("percent", "5"),
        ("asciicircum", "6"),
        ("ampersand", "7"),
        ("asterisk", "8"),
        ("parenleft", "9"),
        ("parenright", "0"),
    ];
    let k = key.trim().to_ascii_lowercase();
    if k.is_empty() || k == "disabled" || k == "none" {
        return None;
    }
    if let Some((_, digit)) = SHIFTED.iter().find(|(name, _)| *name == k) {
        return Some(((*digit).to_string(), SHIFT));
    }
    let k = if let Some(rest) = k.strip_prefix("digit").filter(|r| r.len() == 1) {
        rest.to_string()
    } else if let Some(rest) = k.strip_prefix("key").filter(|r| r.len() == 1) {
        rest.to_string()
    } else if let Some(rest) = k.strip_prefix("kp_").or_else(|| k.strip_prefix("numpad")) {
        format!("kp{rest}")
    } else {
        match k.as_str() {
            "printscreen" | "sysrq" => "print",
            "esc" => "escape",
            "enter" => "return",
            "arrowup" => "up",
            "arrowdown" => "down",
            "arrowleft" => "left",
            "arrowright" => "right",
            "prior" | "page_up" => "pageup",
            "next" | "page_down" => "pagedown",
            "quote" => "apostrophe",
            "backquote" => "grave",
            "del" => "delete",
            other => other,
        }
        .to_string()
    };
    Some((k, 0))
}

/// How to free a shortcut taken by GNOME: the gsettings key that binds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fix {
    schema: String,
    key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// "GNOME (Take a screenshot interactively)", "Firefox (Show sidebar)"…
    pub owner: String,
    /// Set when Snaptern can free the shortcut itself (GNOME keybindings).
    pub fix: Option<Fix>,
}

impl Conflict {
    /// A GNOME keybinding conflict for `--screenshots`.
    pub fn demo(owner: &str) -> Self {
        Self {
            owner: owner.into(),
            fix: Some(Fix {
                schema: "org.gnome.shell.keybindings".into(),
                key: "show-screenshot-ui".into(),
            }),
        }
    }

    pub fn message(&self) -> String {
        format!("Used by {} — Snaptern won't receive it.", self.owner)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Owner {
    /// A GNOME keybinding; `name` is set for custom shortcuts.
    Gnome {
        schema: String,
        key: String,
        name: Option<String>,
    },
    /// Another app's global shortcut (GNOME portal or KDE): app id or name, action.
    App { app: String, action: String },
}

#[derive(Debug, Clone, PartialEq)]
struct Binding {
    combo: Combo,
    owner: Owner,
}

impl Binding {
    fn conflict(&self) -> Conflict {
        match &self.owner {
            Owner::Gnome { schema, key, name } => Conflict {
                owner: match name {
                    Some(name) => format!("GNOME (custom shortcut “{name}”)"),
                    None => format!("GNOME ({})", gnome_summary(schema, key)),
                },
                fix: Some(Fix {
                    schema: schema.clone(),
                    key: key.clone(),
                }),
            },
            Owner::App { app, action } => {
                let name = app_name(app);
                Conflict {
                    owner: if action.is_empty() {
                        name
                    } else {
                        format!("{name} ({action})")
                    },
                    fix: None,
                }
            }
        }
    }
}

/// Who else uses each accelerator; `None` when nobody we know of (or it is unset).
pub fn find(accels: &[String]) -> Vec<Option<Conflict>> {
    let bindings = system_bindings();
    accels
        .iter()
        .map(|accel| {
            if accel.trim().is_empty() {
                return None;
            }
            if let Some(combo) = parse(accel)
                && let Some(b) = bindings.iter().find(|b| b.combo == combo)
            {
                return Some(b.conflict());
            }
            crate::hotkeys::registration_failed(accel).then(|| Conflict {
                owner: "another app".into(),
                fix: None,
            })
        })
        .collect()
}

thread_local! {
    static LAST: RefCell<Option<Vec<bool>>> = const { RefCell::new(None) };
    static APP: RefCell<Weak<App>> = const { RefCell::new(Weak::new()) };
    static DEBOUNCE: slint::Timer = slint::Timer::default();
}

/// Looks for collisions of the current shortcuts, logs new ones, binds the shortcuts again
/// when one that collided is free now, and updates Settings. Returns one entry per action.
pub fn check(app: &Rc<App>) -> Vec<Option<Conflict>> {
    if crate::hotkeys::has_registration_failures() {
        crate::hotkeys::reload(app);
    }
    let accels = crate::hotkeys::accelerators(&app.settings.borrow().hotkeys);
    let found = find(&accels);
    let now: Vec<bool> = found.iter().map(Option::is_some).collect();
    let before = LAST.with(|l| l.replace(Some(now.clone())));
    for (i, conflict) in found.iter().enumerate() {
        if let Some(c) = conflict
            && !before.as_ref().is_some_and(|b| b.get(i) == Some(&true))
        {
            log::warn!("shortcut {}: {}", accels[i], c.message());
        }
    }
    if let Some(before) = before
        && before.iter().zip(&now).any(|(was, is)| *was && !*is)
    {
        log::info!("a shortcut that collided is free now; binding the shortcuts again");
        crate::hotkeys::rebind(app);
    }
    crate::settings_window::show_conflicts(&found);
    found
}

/// Checks after startup (off the cold-start path) and again whenever GNOME's keybindings
/// or other apps' global shortcuts change.
pub fn install(app: &Rc<App>) {
    APP.with(|a| *a.borrow_mut() = Rc::downgrade(app));
    schedule_check(std::time::Duration::from_millis(1500));
    #[cfg(target_os = "linux")]
    if is_gnome() {
        watch();
    }
}

fn schedule_check(delay: std::time::Duration) {
    DEBOUNCE.with(|t| {
        t.start(slint::TimerMode::SingleShot, delay, || {
            if let Some(app) = APP.with(|a| a.borrow().upgrade()) {
                check(&app);
            }
        })
    });
}

/// Listens for dconf writes (`ca.desrt.dconf.Writer.Notify` on the session bus).
#[cfg(target_os = "linux")]
fn watch() {
    const PATHS: [&str; 5] = [
        "/org/gnome/shell/keybindings/",
        "/org/gnome/desktop/wm/keybindings/",
        "/org/gnome/mutter/",
        "/org/gnome/settings-daemon/plugins/media-keys/",
        "/org/gnome/settings-daemon/global-shortcuts/",
    ];
    let spawned = std::thread::Builder::new()
        .name("snaptern-keybindings".into())
        .spawn(|| {
            let rule = "type='signal',interface='ca.desrt.dconf.Writer',member='Notify'";
            let messages = zbus::blocking::Connection::session().and_then(|conn| {
                zbus::blocking::MessageIterator::for_match_rule(rule, &conn, Some(64))
            });
            let messages = match messages {
                Ok(m) => m,
                Err(e) => return log::debug!("not watching keybindings: {e}"),
            };
            for msg in messages.flatten() {
                let Ok((prefix, changes, _)) =
                    msg.body().deserialize::<(String, Vec<String>, String)>()
                else {
                    continue;
                };
                let relevant = std::iter::once(String::new())
                    .chain(changes)
                    .map(|c| format!("{prefix}{c}"))
                    .any(|path| {
                        PATHS
                            .iter()
                            .any(|p| path.starts_with(p) || p.starts_with(&path))
                    });
                if relevant {
                    let _ = slint::invoke_from_event_loop(|| {
                        // A burst of writes settles, and GNOME Shell applies them first.
                        schedule_check(std::time::Duration::from_millis(500));
                    });
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("keybinding watcher: {e}");
    }
}

/// Frees a shortcut taken by GNOME: removes the colliding accelerators from its key. When
/// none are left, the key goes back to its default unless that collides too.
pub fn free(fix: &Fix, accels: &[String]) -> anyhow::Result<()> {
    let ours: Vec<Combo> = accels.iter().filter_map(|a| parse(a)).collect();
    let collides = |a: &str| parse(a).is_some_and(|c| ours.contains(&c));
    let (schema, key) = (fix.schema.as_str(), fix.key.as_str());
    let current = gsettings(&["get", schema, key])?;
    if !current.starts_with(['[', '@']) {
        // A single accelerator: a custom shortcut's binding.
        gsettings(&["set", schema, key, "''"])?;
        return Ok(());
    }
    let remaining: Vec<String> = quoted(&current)
        .into_iter()
        .filter(|a| !collides(a))
        .collect();
    if remaining.is_empty() {
        gsettings(&["reset", schema, key])?;
        let default = gsettings(&["get", schema, key])?;
        if !quoted(&default).iter().any(|a| collides(a)) {
            log::info!("freed shortcut: reset {schema} {key} to {default}");
            return Ok(());
        }
    }
    let list = format!(
        "[{}]",
        remaining
            .iter()
            .map(|a| format!("'{}'", a.replace('\\', "\\\\").replace('\'', "\\'")))
            .collect::<Vec<_>>()
            .join(", ")
    );
    gsettings(&["set", schema, key, &list])?;
    log::info!("freed shortcut: set {schema} {key} to {list}");
    Ok(())
}

fn gsettings(args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new("gsettings").args(args).output()?;
    anyhow::ensure!(
        out.status.success(),
        "gsettings {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn is_gnome() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .contains("gnome")
}

fn system_bindings() -> Vec<Binding> {
    let mut out = Vec::new();
    if !cfg!(target_os = "linux") || crate::hotkeys::disabled() {
        return out;
    }
    if is_gnome() {
        gnome_bindings(&mut out);
        if let Some(dump) = run(
            "dconf",
            &["dump", "/org/gnome/settings-daemon/global-shortcuts/"],
        ) {
            out.extend(portal_bindings(&dump));
        }
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".config")));
    if let Some(text) =
        config.and_then(|c| std::fs::read_to_string(c.join("kglobalshortcutsrc")).ok())
    {
        out.extend(kde_bindings(&text));
    }
    out
}

fn gnome_bindings(out: &mut Vec<Binding>) {
    for schema in GNOME_SCHEMAS {
        let Some(text) = run("gsettings", &["list-recursively", schema]) else {
            continue;
        };
        for line in text.lines() {
            let mut parts = line.splitn(3, ' ');
            let (Some(schema), Some(key), Some(value)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if key == "custom-keybindings" {
                continue;
            }
            for accel in quoted(value) {
                if let Some(combo) = parse(&accel) {
                    out.push(Binding {
                        combo,
                        owner: Owner::Gnome {
                            schema: schema.into(),
                            key: key.into(),
                            name: None,
                        },
                    });
                }
            }
        }
    }
    let Some(paths) = run("gsettings", &["get", MEDIA_KEYS, "custom-keybindings"]) else {
        return;
    };
    for path in quoted(&paths) {
        // Snaptern's own fallback shortcuts (Settings › Add as Custom Shortcuts).
        if path.contains("/snaptern-") {
            continue;
        }
        let schema = format!("{MEDIA_KEYS}.custom-keybinding:{path}");
        let get = |key| run("gsettings", &["get", &schema, key]).map(|v| quoted(&v));
        let binding = get("binding").and_then(|v| v.into_iter().next());
        let name = get("name").and_then(|v| v.into_iter().next());
        if let Some(combo) = binding.as_deref().and_then(parse) {
            out.push(Binding {
                combo,
                owner: Owner::Gnome {
                    schema,
                    key: "binding".into(),
                    name: Some(name.unwrap_or_default()),
                },
            });
        }
    }
}

/// Other apps' approved shortcuts from `dconf dump /org/gnome/settings-daemon/global-shortcuts/`.
fn portal_bindings(dump: &str) -> Vec<Binding> {
    let mut out = Vec::new();
    let mut app = None;
    for line in dump.lines() {
        if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            app = (section != "/" && !OWN_APP_IDS.contains(&section)).then(|| section.to_string());
            continue;
        }
        let (Some(app), Some(value)) = (&app, line.strip_prefix("shortcuts=")) else {
            continue;
        };
        for entry in value.split("}),") {
            let triggers = between(entry, "'shortcuts': <[", "]>").map(quoted);
            let action = between(entry, "'description': <'", "'>").unwrap_or_default();
            for accel in triggers.unwrap_or_default() {
                if let Some(combo) = parse(&accel) {
                    out.push(Binding {
                        combo,
                        owner: Owner::App {
                            app: app.clone(),
                            action: action.to_string(),
                        },
                    });
                }
            }
        }
    }
    out
}

/// KDE's global shortcuts: `[component]` sections of `action=active,default,Friendly name`.
fn kde_bindings(text: &str) -> Vec<Binding> {
    let mut out = Vec::new();
    let mut names = std::collections::HashMap::new();
    let mut component = String::new();
    for line in text.lines() {
        if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            component = section.to_string();
            continue;
        }
        let Some((action, value)) = line.split_once('=') else {
            continue;
        };
        if action == "_k_friendly_name" {
            names.insert(component.clone(), value.to_string());
            continue;
        }
        if component.is_empty() || component.to_ascii_lowercase().contains("snaptern") {
            continue;
        }
        let mut fields = value.splitn(3, ',');
        let active = fields.next().unwrap_or_default();
        let friendly = fields.nth(1).unwrap_or(action);
        for accel in active.split("\\t").flat_map(|a| a.split('\t')) {
            if let Some(combo) = parse(accel) {
                out.push(Binding {
                    combo,
                    owner: Owner::App {
                        app: component.clone(),
                        action: friendly.to_string(),
                    },
                });
            }
        }
    }
    for b in &mut out {
        if let Owner::App { app, .. } = &mut b.owner
            && let Some(name) = names.get(app.as_str())
        {
            *app = name.clone();
        }
    }
    out
}

fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let from = s.find(start)? + start.len();
    let len = s[from..].find(end)?;
    Some(&s[from..from + len])
}

/// The single-quoted strings of a GVariant text value (`['<Super>a', '<Alt>F4']`).
fn quoted(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\'' {
            continue;
        }
        let mut s = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => s.extend(chars.next()),
                '\'' => break,
                c => s.push(c),
            }
        }
        out.push(s);
    }
    out
}

/// "Take a screenshot interactively" for `org.gnome.shell.keybindings show-screenshot-ui`.
fn gnome_summary(schema: &str, key: &str) -> String {
    run("gsettings", &["describe", schema, key])
        .and_then(|d| {
            d.lines()
                .next()
                .map(|l| l.trim().trim_end_matches('.').to_string())
        })
        .filter(|d| !d.is_empty() && d.len() <= 80)
        .unwrap_or_else(|| key.replace('-', " "))
}

/// The display name from the app's desktop entry, else the id's last part.
fn app_name(app: &str) -> String {
    let file = format!("applications/{app}.desktop");
    let home = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".local/share"))
        });
    let dirs =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    let name = home
        .into_iter()
        .chain(dirs.split(':').map(std::path::PathBuf::from))
        .filter_map(|dir| std::fs::read_to_string(dir.join(&file)).ok())
        .find_map(|text| {
            text.lines()
                .find_map(|l| l.strip_prefix("Name=").map(str::to_string))
        });
    name.unwrap_or_else(|| app.rsplit('.').next().unwrap_or(app).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: &str, b: &str) -> bool {
        parse(a).is_some() && parse(a) == parse(b)
    }

    #[test]
    fn accelerators_normalize() {
        assert!(same("Alt+Shift+4", "<Shift><Alt>4"));
        assert!(same("CmdOrCtrl+Shift+C", "<Primary><Shift>c"));
        assert!(same("Ctrl+Alt+T", "<Control><Alt>t"));
        assert!(same("Alt+Shift+Digit4", "<Alt>dollar"));
        assert!(same("Super+KeyE", "<Mod4>e"));
        assert!(same("PrintScreen", "Print"));
        assert!(same("Meta+Print", "<Super>Print"));
        assert!(same("Alt+ArrowUp", "<Alt>Up"));
        assert!(same("Ctrl+Numpad4", "<Ctrl>KP_4"));
        assert!(!same("Ctrl+Numpad4", "<Ctrl>4"));
        assert!(!same("Alt+Shift+4", "<Alt>4"));
        assert!(!same("Alt+Shift+4", "<Shift><Super>4"));
        assert_eq!(parse(""), None);
        assert_eq!(parse("disabled"), None);
        assert_eq!(parse("<Hyper>x"), None);
    }

    #[test]
    fn gvariant_strings() {
        assert_eq!(quoted("['<Super>a', '<Alt>F4']"), ["<Super>a", "<Alt>F4"]);
        assert_eq!(quoted("@as []"), Vec::<String>::new());
        assert_eq!(quoted(r"'it\'s'"), ["it's"]);
    }

    #[test]
    fn other_apps_global_shortcuts() {
        let dump = "[/]\napplications=['com.example.Notes', 'com.magusoft.snaptern']\n\n\
            [com.example.Notes]\nshortcuts=[('new', {'shortcuts': <['<Shift><Alt>4']>, 'description': <'New note'>}), \
            ('none', {'description': <'Unbound'>})]\n\n\
            [com.magusoft.snaptern]\nshortcuts=[('capture-area', {'shortcuts': <['<Shift><Alt>3']>, 'description': <'Capture an area'>})]\n";
        let found = portal_bindings(dump);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].combo, parse("Alt+Shift+4").unwrap());
        assert_eq!(
            found[0].owner,
            Owner::App {
                app: "com.example.Notes".into(),
                action: "New note".into()
            }
        );
    }

    #[test]
    fn kde_shortcuts() {
        let text = "[org.kde.konsole.desktop]\n_k_friendly_name=Konsole\n\
            NewTab=Ctrl+Alt+T\\tMeta+Return,Ctrl+Alt+T,Open a new tab\nOther=none,none,Other\n\
            [snaptern]\narea=Alt+Shift+4,Alt+Shift+4,Capture\n";
        let found = kde_bindings(text);
        assert_eq!(found.len(), 2);
        assert_eq!(found[1].combo, parse("<Super>Return").unwrap());
        assert_eq!(
            found[0].owner,
            Owner::App {
                app: "Konsole".into(),
                action: "Open a new tab".into()
            }
        );
    }
}
