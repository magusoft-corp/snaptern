//! Registers the Snaptern MCP server (`snaptern-mcp`) with AI agents installed on this
//! computer, by editing each agent's own configuration file.
//!
//! CONTRACT (used by `snaptern-cli agents` and Settings › AI Agents; add, don't rename):
//!
//! * [`CLIENTS`] — every supported agent, in display order.
//! * [`Env`] — home folder, OS and environment overrides; [`Env::current`] for real use,
//!   [`Env::new`] for tests (a temp home, any OS).
//! * [`ServerCommand::detect`] — how agents start this installation's server.
//! * [`status`], [`register`], [`unregister`], [`repair_stale`].
//!
//! Edits keep every other key, comment and the layout of the file, are written atomically
//! (temp file + rename) and back the original up once to `<file>.snaptern-backup`.
//! A file that can't be parsed is never written; the error says why.

mod jsonc;

use jsonc::Slot;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

/// The name Snaptern is registered under in every agent.
pub const SERVER_NAME: &str = "snaptern";
/// The Flatpak application id.
pub const FLATPAK_ID: &str = "com.magusoft.snaptern";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Linux,
    MacOs,
    Windows,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Os::MacOs
        } else if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        }
    }
}

/// Environment variables that move agent config folders.
const VARS: [&str; 9] = [
    "CLAUDE_CONFIG_DIR",
    "GEMINI_CLI_HOME",
    "CODEX_HOME",
    "QWEN_HOME",
    "COPILOT_HOME",
    "CLINE_DIR",
    "XDG_CONFIG_HOME",
    "APPDATA",
    "PATH",
];

/// Where to look: the OS, the home folder and the variables that move config folders.
#[derive(Clone, Debug)]
pub struct Env {
    pub os: Os,
    pub home: PathBuf,
    vars: HashMap<&'static str, OsString>,
}

impl Env {
    /// An environment with only a home folder (tests: a temp dir, any OS).
    pub fn new(os: Os, home: impl Into<PathBuf>) -> Self {
        Self {
            os,
            home: home.into(),
            vars: HashMap::new(),
        }
    }

    /// The real environment; `None` without a home folder.
    pub fn current() -> Option<Self> {
        let os = Os::current();
        let home = if os == Os::Windows {
            std::env::var_os("USERPROFILE")
        } else {
            std::env::var_os("HOME")
        }
        .filter(|h| !h.is_empty())?;
        let mut env = Self::new(os, home);
        for var in VARS {
            if let Some(value) = std::env::var_os(var) {
                env.vars.insert(var, value);
            }
        }
        Some(env)
    }

    /// Sets one of the known variables (`CODEX_HOME`, `APPDATA`, `PATH`…).
    pub fn with_var(mut self, name: &str, value: impl Into<OsString>) -> Self {
        if let Some(var) = VARS.iter().find(|v| **v == name) {
            self.vars.insert(var, value.into());
        }
        self
    }

    fn dir_var(&self, name: &str) -> Option<PathBuf> {
        self.vars
            .get(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }

    /// `$XDG_CONFIG_HOME`, else `~/.config` (also used on macOS and Windows by CLI tools).
    fn xdg_config(&self) -> PathBuf {
        self.dir_var("XDG_CONFIG_HOME")
            .unwrap_or_else(|| self.home.join(".config"))
    }

    /// The OS's per-user application settings folder.
    fn app_config(&self) -> PathBuf {
        match self.os {
            Os::Linux => self.xdg_config(),
            Os::MacOs => self.home.join("Library/Application Support"),
            Os::Windows => self
                .dir_var("APPDATA")
                .unwrap_or_else(|| self.home.join("AppData").join("Roaming")),
        }
    }

    fn on_path(&self, program: &str) -> bool {
        let Some(path) = self.vars.get("PATH") else {
            return false;
        };
        let names: Vec<String> = if self.os == Os::Windows {
            ["exe", "cmd", "bat"]
                .iter()
                .map(|e| format!("{program}.{e}"))
                .collect()
        } else {
            vec![program.to_string()]
        };
        std::env::split_paths(path).any(|dir| names.iter().any(|n| dir.join(n).is_file()))
    }
}

/// How an agent starts the server: a program and its arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerCommand {
    pub command: String,
    pub args: Vec<String>,
}

impl ServerCommand {
    pub fn new(command: impl Into<String>, args: &[&str]) -> Self {
        Self {
            command: command.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
        }
    }

    /// The command for the running installation:
    ///
    /// * Flatpak: `flatpak run --command=snaptern-mcp com.magusoft.snaptern`.
    /// * AppImage: `<the .AppImage> mcp`. Programs inside the image only exist while it is
    ///   mounted, so agents start the image itself and its `AppRun` hands `mcp` over to
    ///   `snaptern-mcp`.
    /// * Otherwise `snaptern-mcp` next to the running executable (the app, `snaptern-cli`
    ///   or `snaptern-mcp`), as an absolute path.
    ///
    /// `None` when the server isn't installed next to the executable (some dev builds).
    pub fn detect() -> Option<Self> {
        let exe = std::env::current_exe().ok()?;
        Self::for_install(
            &exe,
            std::env::var_os("APPIMAGE").map(PathBuf::from).as_deref(),
            std::env::var("FLATPAK_ID").ok().as_deref(),
        )
    }

    /// [`detect`](Self::detect) for a given executable, `$APPIMAGE` and `$FLATPAK_ID`.
    pub fn for_install(exe: &Path, appimage: Option<&Path>, flatpak: Option<&str>) -> Option<Self> {
        if flatpak == Some(FLATPAK_ID) {
            return Some(Self::new(
                "flatpak",
                &["run", "--command=snaptern-mcp", FLATPAK_ID],
            ));
        }
        if let Some(image) = appimage.filter(|p| p.is_file()) {
            return Some(Self::new(image.to_string_lossy(), &["mcp"]));
        }
        let name = format!("snaptern-mcp{}", std::env::consts::EXE_SUFFIX);
        let server = exe.parent()?.join(name);
        server.is_file().then(|| {
            let server = std::fs::canonicalize(&server).unwrap_or(server);
            Self::new(strip_verbatim(&server), &[])
        })
    }

    /// The server program no longer exists (the app was moved, or an AppImage replaced).
    /// Commands found on `PATH` (no folder in them) are never stale.
    pub fn is_stale(&self) -> bool {
        let path = Path::new(&self.command);
        path.is_absolute() && !path.exists()
    }

    /// `command arg…`, quoted where needed, for display.
    pub fn display(&self) -> String {
        std::iter::once(&self.command)
            .chain(&self.args)
            .map(|s| {
                if s.contains([' ', '"', '\'']) || s.is_empty() {
                    format!("\"{}\"", s.replace('"', "\\\""))
                } else {
                    s.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The usual `mcpServers` JSON for agents Snaptern doesn't know.
    pub fn snippet(&self) -> String {
        format!(
            "{{\n  \"mcpServers\": {{\n    \"{SERVER_NAME}\": {{\n      \"command\": {},\n      \"args\": {}\n    }}\n  }}\n}}",
            json!(self.command),
            json!(self.args)
        )
    }
}

/// `\\?\C:\…` (from `canonicalize` on Windows) → `C:\…`, which every agent understands.
fn strip_verbatim(path: &Path) -> String {
    let s = path.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => rest.to_string(),
        _ => s.into_owned(),
    }
}

/// The shape of the `snaptern` entry an agent expects.
#[derive(Clone, Copy, Debug)]
enum Shape {
    /// `{"command": "…", "args": []}` plus fixed extra fields.
    Plain(&'static [(&'static str, Fixed)]),
    /// opencode: `{"type": "local", "command": ["…", args…], "enabled": true}`.
    OpenCode,
    /// Grok CLI: an element of an array, `{"id": "snaptern", "transport": "stdio", …}`.
    Grok,
}

#[derive(Clone, Copy, Debug)]
enum Fixed {
    Str(&'static str),
    Bool(bool),
    EmptyObject,
    EmptyArray,
    AllTools,
}

impl Fixed {
    fn value(self) -> Value {
        match self {
            Fixed::Str(s) => json!(s),
            Fixed::Bool(b) => json!(b),
            Fixed::EmptyObject => json!({}),
            Fixed::EmptyArray => json!([]),
            Fixed::AllTools => json!(["*"]),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Format {
    /// JSON (comments allowed) with the servers object at `path`.
    Json {
        path: &'static [&'static str],
        shape: Shape,
    },
    /// Codex `config.toml`: `[mcp_servers.snaptern]`.
    CodexToml,
}

/// An AI agent Snaptern can register with.
pub struct Client {
    /// Stable id for the CLI and settings (`claude-code`, `codex`…).
    pub id: &'static str,
    /// Product name shown to people.
    pub name: &'static str,
    config: fn(&Env) -> PathBuf,
    /// Folders (or files) that exist once the agent is installed or was used.
    markers: fn(&Env) -> Vec<PathBuf>,
    /// Programs on `PATH` that mean the agent is installed.
    programs: &'static [&'static str],
    format: Format,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id)
    }
}

impl Client {
    /// The configuration file Snaptern edits for this agent.
    pub fn config_path(&self, env: &Env) -> PathBuf {
        (self.config)(env)
    }

    /// The agent's folder exists or its program is on `PATH` (only stats files).
    pub fn is_installed(&self, env: &Env) -> bool {
        (self.markers)(env).iter().any(|p| p.exists())
            || self.programs.iter().any(|p| env.on_path(p))
    }
}

const STDIO: &[(&str, Fixed)] = &[("type", Fixed::Str("stdio"))];

/// Every supported agent, in display order. Paths and shapes follow each agent's docs.
pub static CLIENTS: &[Client] = &[
    // https://code.claude.com/docs/en/mcp — user scope lives in ~/.claude.json
    // ($CLAUDE_CONFIG_DIR/.claude.json when that is set).
    Client {
        id: "claude-code",
        name: "Claude Code",
        config: |e| {
            e.dir_var("CLAUDE_CONFIG_DIR")
                .unwrap_or_else(|| e.home.clone())
                .join(".claude.json")
        },
        markers: |e| vec![e.home.join(".claude"), e.home.join(".claude.json")],
        programs: &["claude"],
        format: Format::Json {
            path: &["mcpServers"],
            shape: Shape::Plain(&[("type", Fixed::Str("stdio")), ("env", Fixed::EmptyObject)]),
        },
    },
    // https://modelcontextprotocol.io/docs/develop/connect-local-servers
    Client {
        id: "claude-desktop",
        name: "Claude Desktop",
        config: |e| e.app_config().join("Claude/claude_desktop_config.json"),
        markers: |e| vec![e.app_config().join("Claude")],
        programs: &[],
        format: Format::Json {
            path: &["mcpServers"],
            shape: Shape::Plain(&[]),
        },
    },
    // https://developers.openai.com/codex/mcp — $CODEX_HOME/config.toml
    Client {
        id: "codex",
        name: "Codex",
        config: |e| codex_home(e).join("config.toml"),
        markers: |e| vec![codex_home(e)],
        programs: &["codex"],
        format: Format::CodexToml,
    },
    // gemini-cli docs/tools/mcp-server.md; GEMINI_CLI_HOME replaces the home folder.
    Client {
        id: "gemini",
        name: "Gemini CLI",
        config: |e| gemini_dir(e).join("settings.json"),
        markers: |e| vec![gemini_dir(e)],
        programs: &["gemini"],
        format: Format::Json {
            path: &["mcpServers"],
            shape: Shape::Plain(&[]),
        },
    },
    // https://cursor.com/docs/context/mcp
    Client {
        id: "cursor",
        name: "Cursor",
        config: |e| e.home.join(".cursor/mcp.json"),
        markers: |e| vec![e.home.join(".cursor")],
        programs: &["cursor"],
        format: Format::Json {
            path: &["mcpServers"],
            shape: Shape::Plain(STDIO),
        },
    },
    // https://code.visualstudio.com/docs/copilot/reference/mcp-configuration
    Client {
        id: "vscode",
        name: "VS Code",
        config: |e| e.app_config().join("Code/User/mcp.json"),
        markers: |e| vec![e.app_config().join("Code/User")],
        programs: &["code"],
        format: Format::Json {
            path: &["servers"],
            shape: Shape::Plain(STDIO),
        },
    },
    Client {
        id: "vscode-insiders",
        name: "VS Code Insiders",
        config: |e| e.app_config().join("Code - Insiders/User/mcp.json"),
        markers: |e| vec![e.app_config().join("Code - Insiders/User")],
        programs: &["code-insiders"],
        format: Format::Json {
            path: &["servers"],
            shape: Shape::Plain(STDIO),
        },
    },
    // https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/add-mcp-servers
    // (also read by the Copilot agent in VS Code).
    Client {
        id: "copilot",
        name: "GitHub Copilot CLI",
        config: |e| copilot_home(e).join("mcp-config.json"),
        markers: |e| vec![copilot_home(e)],
        programs: &["copilot"],
        format: Format::Json {
            path: &["mcpServers"],
            shape: Shape::Plain(&[("type", Fixed::Str("local")), ("tools", Fixed::AllTools)]),
        },
    },
    // https://docs.windsurf.com/windsurf/cascade/mcp
    Client {
        id: "windsurf",
        name: "Windsurf",
        config: |e| e.home.join(".codeium/windsurf/mcp_config.json"),
        markers: |e| vec![e.home.join(".codeium/windsurf")],
        programs: &["windsurf"],
        format: Format::Json {
            path: &["mcpServers"],
            shape: Shape::Plain(&[]),
        },
    },
    // Zed: crates/settings_content/src/project.rs (flattened custom server), crates/paths.
    Client {
        id: "zed",
        name: "Zed",
        config: |e| zed_dir(e).join("settings.json"),
        markers: |e| vec![zed_dir(e)],
        programs: &["zed", "zeditor"],
        format: Format::Json {
            path: &["context_servers"],
            shape: Shape::Plain(&[]),
        },
    },
    // https://opencode.ai/docs/mcp-servers — ~/.config/opencode on every OS.
    Client {
        id: "opencode",
        name: "opencode",
        config: |e| {
            let dir = e.xdg_config().join("opencode");
            let jsonc = dir.join("opencode.jsonc");
            if jsonc.is_file() && !dir.join("opencode.json").is_file() {
                jsonc
            } else {
                dir.join("opencode.json")
            }
        },
        markers: |e| vec![e.xdg_config().join("opencode")],
        programs: &["opencode"],
        format: Format::Json {
            path: &["mcp"],
            shape: Shape::OpenCode,
        },
    },
    // superagent-ai/grok-cli src/utils/settings.ts: `mcp.servers` is an array.
    Client {
        id: "grok",
        name: "Grok CLI",
        config: |e| e.home.join(".grok/user-settings.json"),
        markers: |e| vec![e.home.join(".grok")],
        programs: &["grok"],
        format: Format::Json {
            path: &["mcp", "servers"],
            shape: Shape::Grok,
        },
    },
    // qwen-code packages/core/src/config/storage.ts; QWEN_HOME replaces ~/.qwen.
    Client {
        id: "qwen",
        name: "Qwen Code",
        config: |e| qwen_dir(e).join("settings.json"),
        markers: |e| vec![qwen_dir(e)],
        programs: &["qwen"],
        format: Format::Json {
            path: &["mcpServers"],
            shape: Shape::Plain(&[]),
        },
    },
    // Cline (extension and CLI) keep their data in ~/.cline/data ($CLINE_DIR/data).
    Client {
        id: "cline",
        name: "Cline",
        config: |e| cline_dir(e).join("data/settings/cline_mcp_settings.json"),
        markers: |e| vec![cline_dir(e)],
        programs: &["cline"],
        format: Format::Json {
            path: &["mcpServers"],
            shape: Shape::Plain(&[
                ("type", Fixed::Str("stdio")),
                ("disabled", Fixed::Bool(false)),
                ("autoApprove", Fixed::EmptyArray),
            ]),
        },
    },
    // https://kiro.dev/docs/mcp/configuration/ (Kiro IDE and Kiro CLI, formerly Amazon Q).
    Client {
        id: "kiro",
        name: "Kiro",
        config: |e| e.home.join(".kiro/settings/mcp.json"),
        markers: |e| vec![e.home.join(".kiro")],
        programs: &["kiro", "kiro-cli"],
        format: Format::Json {
            path: &["mcpServers"],
            shape: Shape::Plain(&[("disabled", Fixed::Bool(false))]),
        },
    },
    // https://lmstudio.ai/docs/app/mcp
    Client {
        id: "lmstudio",
        name: "LM Studio",
        config: |e| e.home.join(".lmstudio/mcp.json"),
        markers: |e| vec![e.home.join(".lmstudio")],
        programs: &["lms"],
        format: Format::Json {
            path: &["mcpServers"],
            shape: Shape::Plain(&[]),
        },
    },
];

fn codex_home(e: &Env) -> PathBuf {
    e.dir_var("CODEX_HOME")
        .unwrap_or_else(|| e.home.join(".codex"))
}

fn gemini_dir(e: &Env) -> PathBuf {
    e.dir_var("GEMINI_CLI_HOME")
        .unwrap_or_else(|| e.home.clone())
        .join(".gemini")
}

fn qwen_dir(e: &Env) -> PathBuf {
    e.dir_var("QWEN_HOME")
        .unwrap_or_else(|| e.home.join(".qwen"))
}

fn copilot_home(e: &Env) -> PathBuf {
    e.dir_var("COPILOT_HOME")
        .unwrap_or_else(|| e.home.join(".copilot"))
}

fn cline_dir(e: &Env) -> PathBuf {
    e.dir_var("CLINE_DIR")
        .unwrap_or_else(|| e.home.join(".cline"))
}

fn zed_dir(e: &Env) -> PathBuf {
    match e.os {
        Os::Linux => e.xdg_config().join("zed"),
        Os::MacOs => e.home.join(".config/zed"),
        Os::Windows => e.app_config().join("Zed"),
    }
}

/// The agent with this id.
pub fn client(id: &str) -> Option<&'static Client> {
    CLIENTS.iter().find(|c| c.id == id)
}

/// Whether and how Snaptern is registered with one agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Registration {
    NotRegistered,
    Registered(ServerCommand),
    /// The configuration file can't be read or parsed (Snaptern won't change it).
    Unreadable(String),
}

#[derive(Clone, Debug)]
pub struct Status {
    pub client: &'static Client,
    pub installed: bool,
    pub config: PathBuf,
    pub registration: Registration,
}

impl Status {
    pub fn registered(&self) -> Option<&ServerCommand> {
        match &self.registration {
            Registration::Registered(cmd) => Some(cmd),
            _ => None,
        }
    }
}

/// What a [`register`] or [`unregister`] call did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Added,
    Updated,
    Removed,
    /// The file already said so; nothing was written.
    Unchanged,
}

#[derive(Debug)]
pub struct Error {
    pub path: PathBuf,
    pub message: String,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.message)
    }
}

impl std::error::Error for Error {}

fn error(path: &Path, message: impl fmt::Display) -> Error {
    Error {
        path: path.to_path_buf(),
        message: message.to_string(),
    }
}

/// The status of one agent (reads its configuration file only when it exists).
pub fn status(client: &'static Client, env: &Env) -> Status {
    let config = client.config_path(env);
    let registration = match read(&config) {
        Err(e) => Registration::Unreadable(e.message),
        Ok(None) => Registration::NotRegistered,
        Ok(Some(text)) => match lookup(client, &text) {
            Ok(Some(cmd)) => Registration::Registered(cmd),
            Ok(None) => Registration::NotRegistered,
            Err(e) => Registration::Unreadable(e),
        },
    };
    let installed = client.is_installed(env) || matches!(registration, Registration::Registered(_));
    Status {
        client,
        installed,
        config,
        registration,
    }
}

/// Registers (or updates) Snaptern in one agent's configuration.
pub fn register(
    client: &'static Client,
    env: &Env,
    command: &ServerCommand,
) -> Result<Change, Error> {
    let path = client.config_path(env);
    let text = read(&path)?;
    let old = text.as_deref().unwrap_or_default();
    let new = match client.format {
        Format::Json { path: at, shape } => {
            let slot = slot(shape);
            let current = jsonc::get(old, at, slot).map_err(|e| error(&path, e))?;
            let ours = entry(shape, command);
            let entry = match current {
                // Keep fields the user added (env, timeouts…) and their order; ours win.
                Some(current) => {
                    let mut merged = current.clone();
                    for (k, v) in ours {
                        match merged.iter_mut().find(|(mk, _)| *mk == k) {
                            Some(field) => field.1 = v,
                            None => merged.push((k, v)),
                        }
                    }
                    if merged == current {
                        return Ok(Change::Unchanged);
                    }
                    merged
                }
                None => ours,
            };
            jsonc::set(old, at, slot, &jsonc::Out::from(&entry)).map_err(|e| error(&path, e))?
        }
        Format::CodexToml => codex::set(old, command).map_err(|e| error(&path, e))?,
    };
    if new == old {
        return Ok(Change::Unchanged);
    }
    let was_registered = lookup(client, old).ok().flatten().is_some();
    write(&path, &new, text.is_some())?;
    Ok(if was_registered {
        Change::Updated
    } else {
        Change::Added
    })
}

/// Removes Snaptern from one agent's configuration; everything else stays.
pub fn unregister(client: &'static Client, env: &Env) -> Result<Change, Error> {
    let path = client.config_path(env);
    let Some(text) = read(&path)? else {
        return Ok(Change::Unchanged);
    };
    let new = match client.format {
        Format::Json { path: at, shape } => {
            jsonc::remove(&text, at, slot(shape)).map_err(|e| error(&path, e))?
        }
        Format::CodexToml => codex::remove(&text).map_err(|e| error(&path, e))?,
    };
    match new {
        Some(new) => {
            write(&path, &new, true)?;
            Ok(Change::Removed)
        }
        None => Ok(Change::Unchanged),
    }
}

/// Points registrations whose server no longer exists (the app moved, an AppImage was
/// replaced) at `command`. Only the given agents are read; returns those it updated.
pub fn repair_stale(env: &Env, ids: &[String], command: &ServerCommand) -> Vec<&'static Client> {
    ids.iter()
        .filter_map(|id| client(id))
        .filter(|c| {
            let status = status(c, env);
            status
                .registered()
                .is_some_and(|old| old != command && old.is_stale())
                && register(c, env, command).is_ok()
        })
        .collect()
}

fn slot(shape: Shape) -> Slot<'static> {
    match shape {
        Shape::Grok => Slot::ArrayId {
            field: "id",
            id: SERVER_NAME,
        },
        _ => Slot::Key(SERVER_NAME),
    }
}

fn entry(shape: Shape, cmd: &ServerCommand) -> jsonc::Fields {
    let field = |k: &str, v: Value| (k.to_string(), v);
    match shape {
        Shape::Plain(extra) => {
            // "type" first, like the agents' own CLIs write it.
            let typed = extra.iter().filter(|(k, _)| *k == "type");
            let rest = extra.iter().filter(|(k, _)| *k != "type");
            typed
                .map(|(k, v)| field(k, v.value()))
                .chain([
                    field("command", json!(cmd.command)),
                    field("args", json!(cmd.args)),
                ])
                .chain(rest.map(|(k, v)| field(k, v.value())))
                .collect()
        }
        Shape::OpenCode => {
            let mut command = vec![cmd.command.clone()];
            command.extend(cmd.args.iter().cloned());
            vec![
                field("type", json!("local")),
                field("command", json!(command)),
                field("enabled", json!(true)),
            ]
        }
        Shape::Grok => vec![
            field("id", json!(SERVER_NAME)),
            field("label", json!("Snaptern")),
            field("enabled", json!(true)),
            field("transport", json!("stdio")),
            field("command", json!(cmd.command)),
            field("args", json!(cmd.args)),
            field("env", json!({})),
        ],
    }
}

/// The registered command in `text`, if any.
fn lookup(client: &Client, text: &str) -> Result<Option<ServerCommand>, String> {
    match client.format {
        Format::Json { path, shape } => {
            let Some(entry) = jsonc::get(text, path, slot(shape))? else {
                return Ok(None);
            };
            Ok(Some(parse_entry(shape, &entry)))
        }
        Format::CodexToml => codex::get(text),
    }
}

fn field<'a>(entry: &'a jsonc::Fields, key: &str) -> Option<&'a Value> {
    entry.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_entry(shape: Shape, entry: &jsonc::Fields) -> ServerCommand {
    match shape {
        Shape::OpenCode => {
            let mut parts = strings(field(entry, "command"));
            let command = if parts.is_empty() {
                String::new()
            } else {
                parts.remove(0)
            };
            ServerCommand {
                command,
                args: parts,
            }
        }
        _ => ServerCommand {
            command: field(entry, "command")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            args: strings(field(entry, "args")),
        },
    }
}

/// The file's text, `None` when it doesn't exist.
fn read(path: &Path) -> Result<Option<String>, Error> {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| error(path, "the file is not UTF-8 text")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(error(path, e)),
    }
}

/// The backup Snaptern makes before it first changes a file.
pub fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".snaptern-backup");
    path.with_file_name(name)
}

/// Writes `text` atomically (temp file in the same folder, then rename), keeping the
/// file's permissions; a symlinked config is written through to its target.
fn write(path: &Path, text: &str, existed: bool) -> Result<(), Error> {
    let target = match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            std::fs::canonicalize(path).map_err(|e| error(path, e))?
        }
        _ => path.to_path_buf(),
    };
    let dir = target
        .parent()
        .ok_or_else(|| error(path, "no parent folder"))?;
    std::fs::create_dir_all(dir).map_err(|e| error(path, e))?;
    if existed {
        let backup = backup_path(&target);
        if !backup.exists() {
            std::fs::copy(&target, &backup).map_err(|e| error(path, format!("backup: {e}")))?;
        }
    }
    let mut tmp_name = target.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(format!(".snaptern-{}.tmp", std::process::id()));
    let tmp = target.with_file_name(tmp_name);
    let result = (|| {
        use std::io::Write;
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        if existed && let Ok(meta) = std::fs::metadata(&target) {
            file.set_permissions(meta.permissions())?;
        }
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, &target)
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(error(path, e));
    }
    Ok(())
}

mod codex {
    use super::{SERVER_NAME, ServerCommand};
    use toml_edit::{Array, DocumentMut, Item, Table, value};

    fn parse(text: &str) -> Result<DocumentMut, String> {
        text.parse::<DocumentMut>().map_err(|e| e.to_string())
    }

    pub fn get(text: &str) -> Result<Option<ServerCommand>, String> {
        let doc = parse(text)?;
        let Some(entry) = doc
            .get("mcp_servers")
            .and_then(|s| s.get(SERVER_NAME))
            .and_then(Item::as_table_like)
        else {
            return Ok(None);
        };
        Ok(Some(ServerCommand {
            command: entry
                .get("command")
                .and_then(Item::as_str)
                .unwrap_or_default()
                .to_string(),
            args: entry
                .get("args")
                .and_then(Item::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
        }))
    }

    pub fn set(text: &str, cmd: &ServerCommand) -> Result<String, String> {
        let mut doc = parse(text)?;
        let inline = doc.get("mcp_servers").is_some_and(Item::is_inline_table);
        let servers = doc.entry("mcp_servers").or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(true);
            Item::Table(t)
        });
        let servers = servers
            .as_table_like_mut()
            .ok_or("mcp_servers is not a table")?;
        let args: Array = cmd.args.iter().map(String::as_str).collect();
        match servers.get_mut(SERVER_NAME) {
            Some(entry) => {
                let entry = entry
                    .as_table_like_mut()
                    .ok_or("mcp_servers.snaptern is not a table")?;
                if entry.get("command").and_then(Item::as_str) != Some(cmd.command.as_str()) {
                    entry.insert("command", value(cmd.command.as_str()));
                }
                let same_args = entry.get("args").and_then(Item::as_array).is_some_and(|a| {
                    a.iter()
                        .map(|v| v.as_str())
                        .eq(cmd.args.iter().map(|s| Some(s.as_str())))
                });
                if !same_args {
                    entry.insert("args", value(args));
                }
            }
            None => {
                let mut entry = Table::new();
                entry.insert("command", value(cmd.command.as_str()));
                entry.insert("args", value(args));
                let item = if inline {
                    value(entry.into_inline_table())
                } else {
                    Item::Table(entry)
                };
                servers.insert(SERVER_NAME, item);
            }
        }
        Ok(doc.to_string())
    }

    pub fn remove(text: &str) -> Result<Option<String>, String> {
        let mut doc = parse(text)?;
        let removed = doc
            .get_mut("mcp_servers")
            .and_then(Item::as_table_like_mut)
            .and_then(|s| s.remove(SERVER_NAME));
        Ok(removed.map(|_| doc.to_string()))
    }
}
