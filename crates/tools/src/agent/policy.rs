//! What agents may capture (Settings › AI Agents: allow and deny lists) and the audit log of
//! every agent capture.

use super::target::{Resolved, TargetInfo};
use super::{AgentError, ErrorCode};
use serde::Serialize;
use snaptern_capture::WindowInfo;
use snaptern_core::settings::AgentPrefs;
use std::io::Write;
use std::path::PathBuf;

/// One allow/deny rule.
#[derive(Debug, Clone)]
enum Rule {
    /// App name contains this (lowercase).
    App(String),
    /// Title matches.
    Title(regex::Regex),
    /// Title or app name contains this (lowercase).
    Text(String),
}

impl Rule {
    fn parse(text: &str) -> Option<Rule> {
        let t = text.trim();
        if t.is_empty() {
            return None;
        }
        let lower = t.to_ascii_lowercase();
        if lower.starts_with("app:") {
            let name = t[4..].trim().to_lowercase();
            return (!name.is_empty()).then_some(Rule::App(name));
        }
        if lower.starts_with("window:") {
            return match regex::RegexBuilder::new(t[7..].trim())
                .case_insensitive(true)
                .build()
            {
                Ok(re) => Some(Rule::Title(re)),
                Err(e) => {
                    log::warn!("ignoring the agent rule {t:?}: {e}");
                    None
                }
            };
        }
        Some(Rule::Text(t.to_lowercase()))
    }

    fn matches(&self, title: &str, app: &str) -> bool {
        match self {
            Rule::App(name) => app.to_lowercase().contains(name),
            Rule::Title(re) => re.is_match(title),
            Rule::Text(t) => title.to_lowercase().contains(t) || app.to_lowercase().contains(t),
        }
    }

    fn label(&self) -> String {
        match self {
            Rule::App(n) => format!("app:{n}"),
            Rule::Title(re) => format!("window:{}", re.as_str()),
            Rule::Text(t) => t.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Policy {
    pub capture: bool,
    allow: Vec<Rule>,
    deny: Vec<Rule>,
    pub redact_passwords: bool,
    pub audit_log: bool,
}

impl Policy {
    pub fn from_prefs(p: &AgentPrefs) -> Policy {
        Policy {
            capture: p.capture,
            allow: p.allow.iter().filter_map(|r| Rule::parse(r)).collect(),
            deny: p.deny.iter().filter_map(|r| Rule::parse(r)).collect(),
            redact_passwords: p.redact_passwords,
            audit_log: p.audit_log,
        }
    }

    pub fn load() -> Policy {
        Policy::from_prefs(&snaptern_core::settings::Settings::load().agents)
    }

    fn denied_by(&self, title: &str, app: &str) -> Option<String> {
        self.deny
            .iter()
            .find(|r| r.matches(title, app))
            .map(Rule::label)
    }

    /// Whether agents may capture `target`. `windows` are the open windows (front to back) so
    /// a screen or rect capture is refused while a denied window shows in it.
    pub fn check(&self, target: &Resolved, windows: &[WindowInfo]) -> Result<(), AgentError> {
        if !self.capture {
            return Err(AgentError::new(
                ErrorCode::Denied,
                "the user turned off captures by AI agents",
            )
            .hint("Snaptern › Settings › AI Agents › Allow agents to capture"));
        }
        let deny = |what: String, rule: String| {
            Err(AgentError::new(
                ErrorCode::Denied,
                format!("{what} is on the user's deny list ({rule})"),
            )
            .hint("the user can change the list in Snaptern › Settings › AI Agents"))
        };
        match target {
            Resolved::Window(w) => {
                if let Some(rule) = self.denied_by(&w.title, &w.app_name) {
                    return deny(format!("{:?}", w.title), rule);
                }
                if !self.allow.is_empty()
                    && !self.allow.iter().any(|r| r.matches(&w.title, &w.app_name))
                {
                    return Err(AgentError::new(
                        ErrorCode::Denied,
                        format!("{:?} is not on the user's allow list", w.title),
                    ));
                }
            }
            other => {
                let [x, y, wd, ht] = other.bounds();
                for w in windows {
                    let overlaps = (w.x as i64) < x + wd
                        && x < w.x as i64 + w.width as i64
                        && (w.y as i64) < y + ht
                        && y < w.y as i64 + w.height as i64;
                    if overlaps && let Some(rule) = self.denied_by(&w.title, &w.app_name) {
                        return deny(format!("the visible window {:?}", w.title), rule);
                    }
                }
                if !self.allow.is_empty() {
                    return Err(AgentError::new(
                        ErrorCode::Denied,
                        "only allow-listed windows may be captured, not screens or areas",
                    ));
                }
            }
        }
        Ok(())
    }
}

/// `<data_dir>/agent-audit.jsonl`.
pub fn audit_path() -> PathBuf {
    snaptern_core::settings::data_dir().join("agent-audit.jsonl")
}

#[derive(Debug, Serialize)]
pub struct AuditEntry<'a> {
    pub time: String,
    pub client: &'a str,
    pub op: &'a str,
    pub target: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved: Option<&'a TargetInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<&'a std::path::Path>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<&'a str>,
}

/// Appends one line to the audit log (best effort).
pub fn audit(entry: &AuditEntry) {
    let path = audit_path();
    let result = (|| -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        let line = serde_json::to_string(entry).map_err(std::io::Error::other)?;
        writeln!(f, "{line}")
    })();
    if let Err(e) = result {
        log::warn!("agent audit log {}: {e}", path.display());
    }
}

/// UTC time as RFC 3339 (`2026-12-21T12:00:00Z`).
pub fn now_rfc3339() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    rfc3339(secs)
}

fn rfc3339(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use snaptern_capture::DisplayInfo;

    fn window(title: &str, app: &str, x: i32) -> WindowInfo {
        WindowInfo {
            id: 1,
            title: title.into(),
            app_name: app.into(),
            x,
            y: 0,
            width: 400,
            height: 300,
        }
    }

    #[test]
    fn default_deny_list_blocks_password_managers_and_banking() {
        let p = Policy::from_prefs(&AgentPrefs::default());
        let w = |t: &str, a: &str| p.check(&Resolved::Window(window(t, a, 0)), &[]);
        assert_eq!(w("Vault", "Bitwarden").unwrap_err().code, ErrorCode::Denied);
        assert_eq!(
            w("All items", "KeePassXC").unwrap_err().code,
            ErrorCode::Denied
        );
        assert!(w("Login – Online Banking – Chrome", "Google Chrome").is_err());
        assert!(w("Snaptern E2E – Google Chrome", "Google Chrome").is_ok());
        let screen = Resolved::Display(DisplayInfo {
            id: 0,
            name: "D".into(),
            x: 0,
            y: 0,
            width: 1000,
            height: 800,
            scale_factor: 1.0,
            primary: true,
        });
        assert!(p.check(&screen, &[window("Editor", "Code", 0)]).is_ok());
        let e = p
            .check(&screen, &[window("Vault", "1Password", 100)])
            .unwrap_err();
        assert!(e.message.contains("Vault"));
        assert!(
            p.check(&screen, &[window("Vault", "1Password", 5000)])
                .is_ok()
        );
    }

    #[test]
    fn allow_list_and_switch() {
        let prefs = AgentPrefs {
            allow: vec!["app:chrome".into()],
            ..AgentPrefs::default()
        };
        let p = Policy::from_prefs(&prefs);
        assert!(
            p.check(&Resolved::Window(window("x", "Google Chrome", 0)), &[])
                .is_ok()
        );
        assert!(
            p.check(&Resolved::Window(window("x", "Terminal", 0)), &[])
                .is_err()
        );
        let off = Policy::from_prefs(&AgentPrefs {
            capture: false,
            ..AgentPrefs::default()
        });
        assert!(
            off.check(&Resolved::Window(window("x", "y", 0)), &[])
                .is_err()
        );
    }

    #[test]
    fn formats_times() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_798_200_000), "2026-12-25T12:00:00Z");
    }
}
