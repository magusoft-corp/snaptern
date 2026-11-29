//! Every agent format, on every OS layout, in a temp home folder.

use serde_json::{Value, json};
use snaptern_agents::{
    CLIENTS, Change, Client, Env, Os, Registration, ServerCommand, backup_path, client, register,
    repair_stale, status, unregister,
};
use std::path::Path;

const OSES: [Os; 3] = [Os::Linux, Os::MacOs, Os::Windows];

fn server(home: &Path) -> ServerCommand {
    let exe = home.join("Snaptern App").join("snaptern-mcp");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"").unwrap();
    ServerCommand::new(exe.to_string_lossy(), &[])
}

/// A config file with somebody else's server and a top-level key.
fn existing_config(c: &Client) -> String {
    match c.id {
        "codex" => "# my codex settings\nmodel = \"gpt-5\"\n\n[mcp_servers.other]\ncommand = \"other-mcp\"\nargs = [\"--fast\"] # keep\n".into(),
        "grok" => "{\n  \"defaultModel\": \"grok-4\",\n  \"mcp\": {\n    \"servers\": [\n      { \"id\": \"other\", \"transport\": \"stdio\", \"command\": \"other-mcp\" }\n    ]\n  }\n}\n".into(),
        _ => {
            let key = servers_key(c);
            let other = if c.id == "opencode" {
                json!({"type": "local", "command": ["other-mcp"]})
            } else {
                json!({"command": "other-mcp", "args": ["--fast"]})
            };
            format!(
                "{{\n  // comment kept\n  \"theme\": \"dark\",\n  \"{key}\": {{\n    \"other\": {other}\n  }}\n}}\n"
            )
        }
    }
}

fn servers_key(c: &Client) -> &'static str {
    match c.id {
        "vscode" | "vscode-insiders" => "servers",
        "zed" => "context_servers",
        "opencode" => "mcp",
        _ => "mcpServers",
    }
}

/// The entry as the agent will read it, checked against its expected shape.
fn check_entry(c: &Client, text: &str, cmd: &ServerCommand) {
    if c.id == "codex" {
        let doc: toml_edit::DocumentMut = text.parse().expect("valid TOML");
        let entry = &doc["mcp_servers"]["snaptern"];
        assert_eq!(entry["command"].as_str(), Some(cmd.command.as_str()));
        assert_eq!(entry["args"].as_array().map(|a| a.len()), Some(0));
        return;
    }
    let strict = strip_comments(text);
    let root: Value = serde_json::from_str(&strict).expect("valid JSON");
    let entry = match c.id {
        "grok" => root["mcp"]["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "snaptern")
            .cloned()
            .unwrap(),
        _ => root[servers_key(c)]["snaptern"].clone(),
    };
    match c.id {
        "opencode" => {
            assert_eq!(entry["type"], "local");
            assert_eq!(entry["command"], json!([cmd.command]));
            assert_eq!(entry["enabled"], true);
        }
        "grok" => {
            assert_eq!(entry["transport"], "stdio");
            assert_eq!(entry["enabled"], true);
            assert_eq!(entry["command"], json!(cmd.command));
            assert_eq!(entry["args"], json!([]));
        }
        _ => {
            assert_eq!(entry["command"], json!(cmd.command), "{}", c.id);
            assert_eq!(entry["args"], json!([]), "{}", c.id);
        }
    }
    match c.id {
        "claude-code" | "cursor" | "vscode" | "vscode-insiders" | "cline" => {
            assert_eq!(entry["type"], "stdio", "{}", c.id)
        }
        "copilot" => {
            assert_eq!(entry["type"], "local");
            assert_eq!(entry["tools"], json!(["*"]));
        }
        _ => {}
    }
}

/// Our test files only use `//` comments on their own lines.
fn strip_comments(text: &str) -> String {
    text.lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn every_client_on_every_os_round_trips() {
    for os in OSES {
        for c in CLIENTS {
            let home = tempfile::tempdir().unwrap();
            let env = Env::new(os, home.path());
            let cmd = server(home.path());
            let path = c.config_path(&env);
            assert!(path.starts_with(home.path()), "{} {os:?}: {path:?}", c.id);

            // Not installed, nothing registered.
            let st = status(c, &env);
            assert!(!st.installed, "{} {os:?}", c.id);
            assert_eq!(st.registration, Registration::NotRegistered);

            // A fresh file.
            assert_eq!(register(c, &env, &cmd).unwrap(), Change::Added, "{}", c.id);
            let fresh = std::fs::read_to_string(&path).unwrap();
            check_entry(c, &fresh, &cmd);
            let st = status(c, &env);
            assert!(st.installed);
            assert_eq!(st.registered(), Some(&cmd), "{} {os:?}", c.id);
            assert!(!backup_path(&path).exists(), "no backup of a new file");

            // Idempotent.
            assert_eq!(register(c, &env, &cmd).unwrap(), Change::Unchanged);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), fresh);

            // Someone else's config is kept byte for byte around our entry.
            let original = existing_config(c);
            std::fs::write(&path, &original).unwrap();
            assert_eq!(status(c, &env).registration, Registration::NotRegistered);
            assert_eq!(register(c, &env, &cmd).unwrap(), Change::Added, "{}", c.id);
            let edited = std::fs::read_to_string(&path).unwrap();
            check_entry(c, &edited, &cmd);
            assert!(edited.contains("other-mcp"), "{}: {edited}", c.id);
            if c.id != "codex" {
                assert!(edited.contains("// comment kept") || c.id == "grok");
            } else {
                assert!(edited.starts_with("# my codex settings\n"));
                assert!(edited.contains("args = [\"--fast\"] # keep"));
            }
            assert_eq!(
                std::fs::read_to_string(backup_path(&path)).unwrap(),
                original
            );
            assert_eq!(register(c, &env, &cmd).unwrap(), Change::Unchanged);

            // Unregister restores the original file exactly.
            assert_eq!(unregister(c, &env).unwrap(), Change::Removed);
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                original,
                "{} {os:?}",
                c.id
            );
            assert_eq!(unregister(c, &env).unwrap(), Change::Unchanged);
        }
    }
}

#[test]
fn malformed_files_are_left_untouched() {
    for c in CLIENTS {
        let home = tempfile::tempdir().unwrap();
        let env = Env::new(Os::Linux, home.path());
        let cmd = server(home.path());
        let path = c.config_path(&env);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let broken = if c.id == "codex" {
            "[mcp_servers\ncommand = \n"
        } else {
            "{ \"mcpServers\": { \"a\": 1, }, oops }"
        };
        std::fs::write(&path, broken).unwrap();
        let err = register(c, &env, &cmd).unwrap_err();
        assert_eq!(err.path, path);
        assert!(!err.message.is_empty());
        assert!(unregister(c, &env).is_err(), "{}", c.id);
        assert!(matches!(
            status(c, &env).registration,
            Registration::Unreadable(_)
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        assert!(!backup_path(&path).exists());
    }
}

#[test]
fn updates_a_changed_path_and_keeps_user_fields() {
    let home = tempfile::tempdir().unwrap();
    let env = Env::new(Os::Linux, home.path());
    let c = client("claude-desktop").unwrap();
    let path = c.config_path(&env);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "{\n  \"mcpServers\": {\n    \"snaptern\": {\n      \"command\": \"/gone/snaptern-mcp\",\n      \"env\": { \"SNAPTERN_OUTPUT_DIR\": \"/tmp/out\" }\n    }\n  }\n}\n",
    )
    .unwrap();
    let cmd = server(home.path());
    assert_eq!(register(c, &env, &cmd).unwrap(), Change::Updated);
    let text = std::fs::read_to_string(&path).unwrap();
    let root: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        root["mcpServers"]["snaptern"]["command"],
        json!(cmd.command)
    );
    assert_eq!(
        root["mcpServers"]["snaptern"]["env"]["SNAPTERN_OUTPUT_DIR"],
        "/tmp/out"
    );
    // "command" stays before "env", as the user wrote it.
    assert!(text.find("\"command\"").unwrap() < text.find("\"env\"").unwrap());
}

#[test]
fn repairs_only_stale_registrations() {
    let home = tempfile::tempdir().unwrap();
    let env = Env::new(Os::Linux, home.path());
    let gone = ServerCommand::new(home.path().join("old/snaptern-mcp").to_string_lossy(), &[]);
    let elsewhere = server(&home.path().join("other"));
    let current = server(home.path());
    let cursor = client("cursor").unwrap();
    let codex = client("codex").unwrap();
    let gemini = client("gemini").unwrap();
    register(cursor, &env, &gone).unwrap();
    register(codex, &env, &elsewhere).unwrap();
    register(gemini, &env, &gone).unwrap();
    assert!(gone.is_stale() && !elsewhere.is_stale());
    let ids = vec!["cursor".to_string(), "codex".to_string()];
    let repaired = repair_stale(&env, &ids, &current);
    assert_eq!(repaired.len(), 1);
    assert_eq!(repaired[0].id, "cursor");
    assert_eq!(status(cursor, &env).registered(), Some(&current));
    assert_eq!(status(codex, &env).registered(), Some(&elsewhere));
    // Not in the list: left alone even though it is stale.
    assert_eq!(status(gemini, &env).registered(), Some(&gone));
}

#[test]
fn environment_overrides_move_config_files() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    let env = Env::new(Os::Linux, h)
        .with_var("CODEX_HOME", h.join("codex-home"))
        .with_var("CLAUDE_CONFIG_DIR", h.join("claude-profile"))
        .with_var("XDG_CONFIG_HOME", h.join("xdg"))
        .with_var("GEMINI_CLI_HOME", h.join("g"));
    let path = |id| client(id).unwrap().config_path(&env);
    assert_eq!(path("codex"), h.join("codex-home/config.toml"));
    assert_eq!(path("claude-code"), h.join("claude-profile/.claude.json"));
    assert_eq!(path("zed"), h.join("xdg/zed/settings.json"));
    assert_eq!(path("opencode"), h.join("xdg/opencode/opencode.json"));
    assert_eq!(path("gemini"), h.join("g/.gemini/settings.json"));
    assert_eq!(
        path("claude-desktop"),
        h.join("xdg/Claude/claude_desktop_config.json")
    );

    let win = Env::new(Os::Windows, h).with_var("APPDATA", h.join("Roaming"));
    assert_eq!(
        client("vscode").unwrap().config_path(&win),
        h.join("Roaming/Code/User/mcp.json")
    );
    assert_eq!(
        client("zed").unwrap().config_path(&win),
        h.join("Roaming/Zed/settings.json")
    );
    let mac = Env::new(Os::MacOs, h);
    assert_eq!(
        client("claude-desktop").unwrap().config_path(&mac),
        h.join("Library/Application Support/Claude/claude_desktop_config.json")
    );
    assert_eq!(
        client("zed").unwrap().config_path(&mac),
        h.join(".config/zed/settings.json")
    );
}

#[test]
fn detects_installed_agents_by_folder_or_program() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    std::fs::create_dir_all(h.join(".codex")).unwrap();
    std::fs::create_dir_all(h.join("bin")).unwrap();
    std::fs::write(h.join("bin/gemini"), b"").unwrap();
    let env = Env::new(Os::Linux, h).with_var("PATH", h.join("bin"));
    let installed: Vec<&str> = CLIENTS
        .iter()
        .filter(|c| c.is_installed(&env))
        .map(|c| c.id)
        .collect();
    assert_eq!(installed, ["codex", "gemini"]);
}

#[test]
fn opencode_prefers_an_existing_jsonc_file() {
    let home = tempfile::tempdir().unwrap();
    let env = Env::new(Os::MacOs, home.path());
    let dir = home.path().join(".config/opencode");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("opencode.jsonc"), "{\n  // mine\n}\n").unwrap();
    let c = client("opencode").unwrap();
    assert_eq!(c.config_path(&env), dir.join("opencode.jsonc"));
    register(c, &env, &server(home.path())).unwrap();
    let text = std::fs::read_to_string(dir.join("opencode.jsonc")).unwrap();
    assert!(text.starts_with("{\n  // mine\n  \"mcp\": {"), "{text}");
}

#[test]
fn server_command_for_each_install_kind() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("snaptern");
    assert_eq!(ServerCommand::for_install(&exe, None, None), None);
    let mcp = dir
        .path()
        .join(format!("snaptern-mcp{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&mcp, b"").unwrap();
    let found = ServerCommand::for_install(&exe, None, None).unwrap();
    // Windows canonical paths are verbatim (`\\?\C:\…`); agents get the plain form.
    let canonical = std::fs::canonicalize(&mcp).unwrap();
    let canonical = canonical.to_string_lossy();
    assert_eq!(
        found.command,
        canonical.strip_prefix(r"\\?\").unwrap_or(&canonical)
    );
    assert!(found.args.is_empty());

    let image = dir.path().join("Snaptern-0.5.0-x86_64.AppImage");
    std::fs::write(&image, b"").unwrap();
    let appimage = ServerCommand::for_install(&exe, Some(&image), None).unwrap();
    assert_eq!(
        appimage,
        ServerCommand::new(image.to_string_lossy(), &["mcp"])
    );

    let flatpak =
        ServerCommand::for_install(&exe, Some(&image), Some("com.magusoft.snaptern")).unwrap();
    assert_eq!(flatpak.command, "flatpak");
    assert_eq!(
        flatpak.args,
        ["run", "--command=snaptern-mcp", "com.magusoft.snaptern"]
    );
    assert!(!flatpak.is_stale());
    assert_eq!(
        ServerCommand::new("/A b/snaptern-mcp", &["mcp"]).display(),
        "\"/A b/snaptern-mcp\" mcp"
    );
    let snippet: Value = serde_json::from_str(&flatpak.snippet()).unwrap();
    assert_eq!(snippet["mcpServers"]["snaptern"]["command"], "flatpak");
}

#[test]
fn writes_through_a_symlinked_config() {
    #[cfg(unix)]
    {
        let home = tempfile::tempdir().unwrap();
        let env = Env::new(Os::Linux, home.path());
        let real = home.path().join("dotfiles/mcp.json");
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::write(&real, "{}\n").unwrap();
        std::fs::create_dir_all(home.path().join(".cursor")).unwrap();
        let link = home.path().join(".cursor/mcp.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let c = client("cursor").unwrap();
        register(c, &env, &server(home.path())).unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(std::fs::read_to_string(&real).unwrap().contains("snaptern"));
    }
}
