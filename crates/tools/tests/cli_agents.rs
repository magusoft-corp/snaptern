//! `snaptern-cli agents` in a temp home folder (never the real agent configs).

use std::path::Path;
use std::process::{Command, Output};

const CLI: &str = env!("CARGO_BIN_EXE_snaptern-cli");

fn cli(home: &Path, args: &[&str]) -> Output {
    Command::new(CLI)
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("APPDATA", home.join("AppData/Roaming"))
        .env("PATH", home.join("bin"))
        .output()
        .expect("run snaptern-cli")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn registers_lists_and_unregisters_installed_agents() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    std::fs::create_dir_all(h.join(".codex")).unwrap();
    std::fs::create_dir_all(h.join(".cursor")).unwrap();
    std::fs::write(h.join(".cursor/mcp.json"), "{\n  \"mcpServers\": {}\n}\n").unwrap();

    let out = cli(h, &["agents", "register", "--all"]);
    assert!(out.status.success(), "{out:?}");
    let text = stdout(&out);
    assert!(text.contains("Registered with Codex"), "{text}");
    assert!(text.contains("Registered with Cursor"), "{text}");
    assert!(!text.contains("Claude"), "only installed agents: {text}");

    let toml = std::fs::read_to_string(h.join(".codex/config.toml")).unwrap();
    assert!(toml.contains("[mcp_servers.snaptern]"), "{toml}");
    let cursor: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(h.join(".cursor/mcp.json")).unwrap())
            .unwrap();
    let command = cursor["mcpServers"]["snaptern"]["command"]
        .as_str()
        .unwrap();
    assert!(Path::new(command).is_file(), "{command}");
    assert!(command.ends_with(&format!("snaptern-mcp{}", std::env::consts::EXE_SUFFIX)));

    let out = cli(h, &["--json", "agents", "list"]);
    assert!(out.status.success());
    let list: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let row = |id: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(row("codex")["registered"], true);
    assert_eq!(row("codex")["current"], true);
    assert_eq!(row("claude-code")["installed"], false);

    let out = cli(h, &["agents", "register", "codex"]);
    assert!(stdout(&out).contains("already registered"));

    let out = cli(h, &["agents", "unregister", "--all"]);
    assert!(out.status.success());
    assert!(stdout(&out).contains("Removed from Cursor"));
    assert_eq!(
        std::fs::read_to_string(h.join(".cursor/mcp.json")).unwrap(),
        "{\n  \"mcpServers\": {}\n}\n"
    );
}

#[test]
fn reports_unknown_agents_and_malformed_files() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    let out = cli(h, &["agents", "register", "nope"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown agent"));

    std::fs::create_dir_all(h.join(".gemini")).unwrap();
    std::fs::write(h.join(".gemini/settings.json"), "{ broken").unwrap();
    let out = cli(h, &["agents", "register", "gemini"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stdout(&out).contains("file left unchanged"));
    assert_eq!(
        std::fs::read_to_string(h.join(".gemini/settings.json")).unwrap(),
        "{ broken"
    );
}
