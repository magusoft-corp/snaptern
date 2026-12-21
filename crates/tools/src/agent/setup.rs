//! Making Snaptern callable by agents: `snaptern mcp install` (every Claude Code profile and
//! Codex home found, not only the default ones), the `snaptern` launcher on `PATH` that runs
//! an AppImage without FUSE, and `snaptern doctor`.

use serde::Serialize;
use snaptern_agents::{Change, Env, Registration, ServerCommand};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `--expect VERSION` in a registration: the build the configuration was written for.
pub const EXPECT_FLAG: &str = "--expect";

// ----- the launcher --------------------------------------------------------------------

/// `~/.local/bin/snaptern` (Linux).
pub fn launcher_path() -> Option<PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/bin/snaptern"))
}

const LAUNCHER_MARK: &str = "# Snaptern launcher";

fn launcher_script(image: &Path) -> String {
    let quoted = format!("'{}'", image.display().to_string().replace('\'', r"'\''"));
    format!(
        "#!/bin/sh\n{LAUNCHER_MARK} (written by Snaptern; rewritten when the AppImage moves).\n\
         # Runs the AppImage, and without FUSE (sandboxes, containers) unpacked instead.\n\
         img={quoted}\n\
         if [ -z \"${{APPIMAGE_EXTRACT_AND_RUN-}}\" ] && {{ [ ! -w /dev/fuse ] || {{ ! command -v fusermount3 >/dev/null 2>&1 && ! command -v fusermount >/dev/null 2>&1; }}; }}; then\n\
         \texport APPIMAGE_EXTRACT_AND_RUN=1\n\
         fi\n\
         exec \"$img\" \"$@\"\n"
    )
}

/// Whether `path` is a launcher Snaptern wrote (never overwrite someone else's file).
fn is_our_launcher(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|t| t.contains(LAUNCHER_MARK))
}

/// Writes (or refreshes) the launcher for `image` (the running AppImage). Returns its path
/// when it is ours and current.
pub fn ensure_launcher(image: &Path) -> std::io::Result<Option<PathBuf>> {
    let Some(path) = launcher_path() else {
        return Ok(None);
    };
    let script = launcher_script(image);
    if path.exists() && !is_our_launcher(&path) {
        log::info!(
            "{} exists and isn't Snaptern's launcher; leaving it",
            path.display()
        );
        return Ok(None);
    }
    if std::fs::read_to_string(&path).ok().as_deref() != Some(script.as_str()) {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, &script)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::rename(&tmp, &path)?;
    }
    Ok(Some(path))
}

/// The running AppImage, if this process came from one.
pub fn appimage() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
}

fn fuse_usable() -> bool {
    let writable = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/fuse")
        .is_ok();
    let on_path = |p: &str| {
        std::env::var_os("PATH")
            .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(p).is_file()))
    };
    writable && (on_path("fusermount3") || on_path("fusermount"))
}

/// How agents start this installation: `<snaptern> mcp --expect <version>`.
/// AppImages go through the launcher (FUSE fallback, survives moving the image).
pub fn server_command() -> Option<ServerCommand> {
    let version = env!("CARGO_PKG_VERSION");
    if std::env::var("FLATPAK_ID").ok().as_deref() == Some(snaptern_agents::FLATPAK_ID) {
        return ServerCommand::detect();
    }
    let program = if let Some(image) = appimage() {
        match ensure_launcher(&image) {
            Ok(Some(launcher)) => launcher,
            _ => image,
        }
    } else {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        let main = dir.join(format!("snaptern{}", std::env::consts::EXE_SUFFIX));
        let main = if main.is_file() { main } else { exe };
        std::fs::canonicalize(&main).unwrap_or(main)
    };
    Some(ServerCommand::new(
        program.to_string_lossy(),
        &["mcp", EXPECT_FLAG, version],
    ))
}

// ----- finding agent configurations ----------------------------------------------------

/// Folders under `home` (depth ≤ 5, only inside dot-folders) holding `marker`, whose path
/// mentions `word` — e.g. Claude Code profiles kept in `~/.claude-config/orgs/*/claude`.
fn discover(home: &Path, word: &str, marker: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(home.to_path_buf(), 0)];
    let mut visited = 0;
    while let Some((dir, depth)) = stack.pop() {
        visited += 1;
        if visited > 4000 {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.filter_map(Result::ok) {
            let Ok(kind) = e.file_type() else { continue };
            if !kind.is_dir() {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_lowercase();
            let path = e.path();
            if depth == 0 && !name.starts_with('.') {
                continue;
            }
            if matches!(
                name.as_str(),
                "node_modules"
                    | ".cache"
                    | ".git"
                    | "projects"
                    | "shell-snapshots"
                    | "todos"
                    | "statsig"
                    | "plugins"
                    | "sessions"
                    | "file-history"
                    | "debug"
                    | "logs"
                    | ".npm"
                    | ".cargo"
                    | ".rustup"
                    | ".local"
                    | ".var"
                    | ".mozilla"
                    | "snap"
            ) {
                continue;
            }
            if depth == 0 && !name.contains(word) {
                continue;
            }
            if path.join(marker).is_file() {
                found.push(path.clone());
            }
            if depth + 1 < 5 {
                stack.push((path, depth + 1));
            }
        }
    }
    found.sort();
    found
}

/// Every Claude Code configuration: the default (`~/.claude.json`), `$CLAUDE_CONFIG_DIR` and
/// the profile folders found under dot-folders named like `*claude*`.
pub fn claude_profiles(env: &Env) -> Vec<Option<PathBuf>> {
    let mut out: Vec<Option<PathBuf>> = vec![None];
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        out.push(Some(PathBuf::from(dir)));
    }
    for dir in discover(&env.home, "claude", ".claude.json") {
        out.push(Some(dir));
    }
    dedup(out)
}

/// Every Codex home: `$CODEX_HOME`, `~/.codex` and `*codex*` folders with a config.toml.
pub fn codex_homes(env: &Env) -> Vec<Option<PathBuf>> {
    let mut out: Vec<Option<PathBuf>> = vec![None];
    if let Some(dir) = std::env::var_os("CODEX_HOME").filter(|d| !d.is_empty()) {
        out.push(Some(PathBuf::from(dir)));
    }
    out.push(Some(env.home.join(".codex")));
    for dir in discover(&env.home, "codex", "config.toml") {
        out.push(Some(dir));
    }
    dedup(out)
}

fn dedup(items: Vec<Option<PathBuf>>) -> Vec<Option<PathBuf>> {
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut out = Vec::new();
    for item in items {
        if let Some(p) = &item {
            let key = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
        }
        out.push(item);
    }
    out
}

/// One configuration file Snaptern can be registered in.
#[derive(Debug, Clone)]
pub struct Target {
    pub client: &'static snaptern_agents::Client,
    pub env: Env,
    /// The profile folder (`CLAUDE_CONFIG_DIR`/`CODEX_HOME`), `None` for the default.
    pub profile: Option<PathBuf>,
}

impl Target {
    pub fn config(&self) -> PathBuf {
        self.client.config_path(&self.env)
    }
}

/// Every Claude Code and Codex configuration on this computer, plus the other agents
/// Snaptern knows that are installed.
pub fn targets(base: &Env) -> Vec<Target> {
    let base = base
        .clone()
        .with_var("CLAUDE_CONFIG_DIR", "")
        .with_var("CODEX_HOME", "");
    let mut out = Vec::new();
    let claude = snaptern_agents::client("claude-code");
    let codex = snaptern_agents::client("codex");
    if let Some(c) = claude {
        for profile in claude_profiles(&base) {
            let env = match &profile {
                Some(p) => base.clone().with_var("CLAUDE_CONFIG_DIR", p.clone()),
                None => base.clone(),
            };
            // The default profile counts only when Claude Code is installed.
            if profile.is_some() || c.is_installed(&env) {
                out.push(Target {
                    client: c,
                    env,
                    profile,
                });
            }
        }
    }
    if let Some(c) = codex {
        for profile in codex_homes(&base) {
            let env = match &profile {
                Some(p) => base.clone().with_var("CODEX_HOME", p.clone()),
                None => base.clone(),
            };
            let exists = profile.as_ref().is_none_or(|p| p.is_dir());
            if exists && c.is_installed(&env) {
                out.push(Target {
                    client: c,
                    env,
                    profile,
                });
            }
        }
    }
    for c in snaptern_agents::CLIENTS
        .iter()
        .filter(|c| c.id != "claude-code" && c.id != "codex")
    {
        if c.is_installed(&base) {
            out.push(Target {
                client: c,
                env: base.clone(),
                profile: None,
            });
        }
    }
    // The same file reached twice (e.g. CODEX_HOME = ~/.codex) is written once.
    let mut seen: Vec<PathBuf> = Vec::new();
    out.retain(|t| {
        let path = t.config();
        if seen.contains(&path) {
            false
        } else {
            seen.push(path);
            true
        }
    });
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct Written {
    pub agent: &'static str,
    pub config: PathBuf,
    /// "added", "updated", "unchanged" or "error".
    pub change: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallReport {
    pub command: String,
    pub written: Vec<Written>,
}

/// Registers the MCP server in every configuration from [`targets`] (or only `only` agent
/// ids when given). Other keys of each file stay as they were.
pub fn mcp_install(only: &[String]) -> anyhow::Result<InstallReport> {
    let env = Env::current().ok_or_else(|| anyhow::anyhow!("no home folder"))?;
    let command = server_command()
        .ok_or_else(|| anyhow::anyhow!("can't tell how agents should start Snaptern"))?;
    let mut written = Vec::new();
    for t in targets(&env) {
        if !only.is_empty() && !only.iter().any(|o| o == t.client.id) {
            continue;
        }
        let result = snaptern_agents::register(t.client, &t.env, &command);
        written.push(Written {
            agent: t.client.id,
            config: t.config(),
            change: match &result {
                Ok(Change::Added) => "added",
                Ok(Change::Updated) => "updated",
                Ok(_) => "unchanged",
                Err(_) => "error",
            },
            error: result.err().map(|e| e.message),
        });
    }
    Ok(InstallReport {
        command: command.display(),
        written,
    })
}

// ----- doctor --------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub name: String,
    /// "ok", "warn" or "fail".
    pub status: &'static str,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub version: &'static str,
    pub checks: Vec<Check>,
    /// An agent configuration expects a newer build than the one it starts.
    pub update_needed: bool,
}

fn check(name: &str, status: &'static str, detail: impl Into<String>, fix: Option<&str>) -> Check {
    Check {
        name: name.into(),
        status,
        detail: detail.into(),
        fix: fix.map(String::from),
    }
}

/// The first release with agent capture (screenshot/record tools, `snaptern grant`):
/// registrations written before `--expect` existed need at least this.
pub const FIRST_AGENT_VERSION: &str = "0.15.0";

/// `a < b` for dotted versions ("0.14.0" < "0.15.0"); unparsable parts count as 0.
pub fn older(a: &str, b: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim()
            .trim_start_matches('v')
            .split(['.', '-', '+'])
            .take(3)
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    };
    parse(a) < parse(b)
}

/// The version printed by `<command> --version` (e.g. "snaptern 0.14.0"), with a timeout.
fn version_of(cmd: &ServerCommand) -> Option<String> {
    let mut c = std::process::Command::new(&cmd.command);
    // `<image> mcp --version` asks the MCP server inside an AppImage; plain installs answer
    // `snaptern --version` the same way.
    if cmd.args.first().is_some_and(|a| a == "mcp") {
        c.arg("mcp");
    }
    c.arg("--version")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped());
    let mut child = c.spawn().ok()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut out = String::new();
    std::io::Read::read_to_string(child.stdout.as_mut()?, &mut out).ok()?;
    out.split_whitespace()
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .map(String::from)
}

fn expected(cmd: &ServerCommand) -> Option<&str> {
    let i = cmd.args.iter().position(|a| a == EXPECT_FLAG)?;
    cmd.args.get(i + 1).map(String::as_str)
}

pub fn doctor() -> DoctorReport {
    let version = env!("CARGO_PKG_VERSION");
    let mut checks = Vec::new();
    let mut update_needed = false;
    let exe = std::env::current_exe().unwrap_or_default();
    let kind = if appimage().is_some() {
        "AppImage"
    } else if std::env::var_os("FLATPAK_ID").is_some() {
        "Flatpak"
    } else {
        "installed files"
    };
    checks.push(check(
        "snaptern",
        "ok",
        format!(
            "{version} ({kind}: {})",
            appimage().unwrap_or(exe).display()
        ),
        None,
    ));

    if let Some(image) = appimage() {
        if fuse_usable() {
            checks.push(check("fuse", "ok", "FUSE works; the AppImage mounts", None));
        } else {
            checks.push(check(
                "fuse",
                "warn",
                "no FUSE here: the launcher unpacks the AppImage on each start (slower)",
                Some("install libfuse2/fuse3, or use the .tar.gz build"),
            ));
        }
        match launcher_path() {
            Some(l) if is_our_launcher(&l) => {
                let current =
                    std::fs::read_to_string(&l).is_ok_and(|t| t == launcher_script(&image));
                checks.push(check(
                    "launcher",
                    if current { "ok" } else { "warn" },
                    format!(
                        "{} {}",
                        l.display(),
                        if current {
                            "runs this AppImage"
                        } else {
                            "points elsewhere"
                        }
                    ),
                    (!current).then_some("snaptern doctor --fix"),
                ));
            }
            Some(l) => checks.push(check(
                "launcher",
                "warn",
                format!("{} is missing", l.display()),
                Some("snaptern doctor --fix"),
            )),
            None => {}
        }
    }

    match Env::current() {
        Some(env) => {
            let mut any = false;
            for t in targets(&env) {
                let status = snaptern_agents::status(t.client, &t.env);
                let name = match &t.profile {
                    Some(p) => format!("mcp {} ({})", t.client.id, p.display()),
                    None => format!("mcp {}", t.client.id),
                };
                match status.registration {
                    Registration::NotRegistered => {
                        if matches!(t.client.id, "claude-code" | "codex") {
                            checks.push(check(
                                &name,
                                "warn",
                                format!("not registered in {}", t.config().display()),
                                Some("snaptern mcp install"),
                            ));
                        }
                    }
                    Registration::Unreadable(e) => {
                        checks.push(check(&name, "fail", e, None));
                    }
                    Registration::Registered(cmd) => {
                        any = true;
                        if cmd.is_stale() {
                            checks.push(check(
                                &name,
                                "fail",
                                format!("{} no longer exists", cmd.command),
                                Some("snaptern mcp install"),
                            ));
                            continue;
                        }
                        let installed = version_of(&cmd);
                        let want = expected(&cmd).unwrap_or(FIRST_AGENT_VERSION);
                        match installed {
                            Some(v) if older(&v, want) => {
                                update_needed = true;
                                checks.push(check(
                                    &name,
                                    "fail",
                                    format!(
                                        "{} is {v}, older than the {want} this configuration \
                                         expects (no agent capture tools)",
                                        cmd.command
                                    ),
                                    Some("snaptern update, then snaptern mcp install"),
                                ));
                            }
                            Some(v) => checks.push(check(
                                &name,
                                "ok",
                                format!("{} ({v})", cmd.display()),
                                None,
                            )),
                            None => checks.push(check(
                                &name,
                                "warn",
                                format!("{} did not report its version", cmd.display()),
                                Some("snaptern mcp install"),
                            )),
                        }
                    }
                }
            }
            if !any {
                checks.push(check(
                    "mcp",
                    "warn",
                    "no agent starts Snaptern's MCP server yet",
                    Some("snaptern mcp install"),
                ));
            }
        }
        None => checks.push(check("mcp", "fail", "no home folder", None)),
    }

    let ping = super::ipc::call_with_timeout(
        &super::Request::new(super::Op::Ping),
        Duration::from_secs(3),
    )
    .ok()
    .and_then(|r| r.into_result().ok());
    match ping {
        Some(p) => {
            let running = p["version"].as_str().unwrap_or("?").to_string();
            if running != version {
                checks.push(check(
                    "running app",
                    "warn",
                    format!("Snaptern {running} is running, this is {version}"),
                    Some("quit Snaptern and start it again"),
                ));
            } else {
                checks.push(check(
                    "running app",
                    "ok",
                    format!(
                        "listening on {} (pid {})",
                        super::ipc::socket_path().display(),
                        p["pid"]
                    ),
                    None,
                ));
            }
        }
        None => checks.push(check(
            "running app",
            "warn",
            "Snaptern is not running; agent commands start it in the tray",
            Some("snaptern --background"),
        )),
    }

    #[cfg(target_os = "linux")]
    if snaptern_capture::is_wayland() {
        use snaptern_capture::gnome_shell::ExtensionStatus as S;
        let (status, detail, fix) = match snaptern_capture::gnome_shell::status() {
            S::Active(v) => ("ok", format!("GNOME Shell helper active (API {v})"), None),
            S::NeedsLogin => (
                "fail",
                "GNOME Shell helper installed; it starts after you log out and back in".into(),
                Some("log out and back in"),
            ),
            S::NotInstalled => (
                "fail",
                "GNOME Shell helper not installed: agents can't list or record windows".into(),
                Some("snaptern grant"),
            ),
            S::Disabled => (
                "fail",
                "GNOME Shell helper is switched off".into(),
                Some("snaptern grant"),
            ),
            S::Outdated(v) => (
                "fail",
                format!("GNOME Shell helper is outdated (API {v})"),
                Some("snaptern grant, then log out and back in"),
            ),
            S::NotGnome => {
                let token = snaptern_core::settings::Settings::load()
                    .wayland_restore_token
                    .is_some();
                (
                    if token { "ok" } else { "fail" },
                    if token {
                        "screen-cast grant stored (portal restore token)".into()
                    } else {
                        "no screen-cast grant yet".into()
                    },
                    (!token).then_some("snaptern grant"),
                )
            }
        };
        checks.push(check("wayland access", status, detail, fix));
    }

    checks.push(match snaptern_media::ffmpeg_path() {
        Some(p) => check("ffmpeg", "ok", p.display().to_string(), None),
        None => check(
            "ffmpeg",
            "fail",
            "not found: recordings won't work",
            Some("reinstall Snaptern"),
        ),
    });
    checks.push(if crate::image_ops::ocr_ready() {
        check("ocr", "ok", "password fields are redacted", None)
    } else {
        check(
            "ocr",
            "warn",
            "OCR models missing: password fields can't be redacted",
            Some("reinstall Snaptern"),
        )
    });
    let sock = super::ipc::socket_path();
    checks.push(check(
        "sandbox",
        "ok",
        format!(
            "MCP servers run outside Claude Code's sandbox. For `snaptern …` commands in \
             sandboxed shells allow the socket {} (or add \"snaptern *\" to \
             sandbox.excludedCommands)",
            sock.display()
        ),
        None,
    ));
    DoctorReport {
        version,
        checks,
        update_needed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(older("0.14.0", "0.15.0"));
        assert!(!older("0.15.0", "0.15.0"));
        assert!(!older("1.0.0", "0.15.3"));
        assert!(older("v0.9.9", "0.10.0"));
    }

    #[test]
    fn finds_claude_profiles_and_codex_homes() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        for d in [
            ".claude-config/orgs/personal/claude",
            ".claude-config/orgs/work/claude",
            ".claude-config/orgs/work/claude/projects/x",
            "code/.claude",
        ] {
            std::fs::create_dir_all(h.join(d)).unwrap();
        }
        std::fs::write(
            h.join(".claude-config/orgs/personal/claude/.claude.json"),
            "{}",
        )
        .unwrap();
        std::fs::write(h.join(".claude-config/orgs/work/claude/.claude.json"), "{}").unwrap();
        std::fs::write(h.join("code/.claude/.claude.json"), "{}").unwrap();
        let found = discover(h, "claude", ".claude.json");
        assert_eq!(
            found,
            vec![
                h.join(".claude-config/orgs/personal/claude"),
                h.join(".claude-config/orgs/work/claude"),
            ]
        );
        std::fs::create_dir_all(h.join(".codex-work")).unwrap();
        std::fs::write(h.join(".codex-work/config.toml"), "").unwrap();
        assert_eq!(
            discover(h, "codex", "config.toml"),
            vec![h.join(".codex-work")]
        );
    }

    #[test]
    fn registers_in_every_profile() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        let profile = h.join(".claude-config/orgs/personal/claude");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join(".claude.json"), "{\"theme\": \"dark\"}").unwrap();
        let env = Env::new(snaptern_agents::Os::Linux, h);
        let ts = targets(&env);
        let t = ts
            .iter()
            .find(|t| t.profile.as_deref() == Some(profile.as_path()))
            .expect("profile found");
        let cmd = ServerCommand::new("/opt/snaptern", &["mcp", EXPECT_FLAG, "9.9.9"]);
        snaptern_agents::register(t.client, &t.env, &cmd).unwrap();
        let text = std::fs::read_to_string(profile.join(".claude.json")).unwrap();
        assert!(text.contains("\"theme\""));
        assert!(text.contains("/opt/snaptern"));
        let status = snaptern_agents::status(t.client, &t.env);
        assert_eq!(expected(status.registered().unwrap()), Some("9.9.9"));
    }

    #[test]
    fn launcher_falls_back_to_extract_and_run() {
        let s = launcher_script(Path::new("/home/u/Apps/it's.AppImage"));
        assert!(s.contains("APPIMAGE_EXTRACT_AND_RUN=1"));
        assert!(s.contains(r"img='/home/u/Apps/it'\''s.AppImage'"));
        assert!(s.contains(LAUNCHER_MARK));
    }

    #[cfg(unix)]
    #[test]
    fn launcher_unpacks_without_dev_fuse_even_with_fusermount() {
        let d = tempfile::tempdir().unwrap();
        let img = d.path().join("img");
        std::fs::write(
            &img,
            "#!/bin/sh\necho \"${APPIMAGE_EXTRACT_AND_RUN-unset}\"\n",
        )
        .unwrap();
        let bin = d.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(bin.join("fusermount"), "#!/bin/sh\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        for f in [&img, &bin.join("fusermount")] {
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let script = launcher_script(&img).replace("/dev/fuse", "/nonexistent/fuse");
        let out = std::process::Command::new("sh")
            .args(["-c", &script])
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env_remove("APPIMAGE_EXTRACT_AND_RUN")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "1");
    }
}
