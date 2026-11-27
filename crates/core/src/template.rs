//! Filename templates such as `Snaptern {date} at {time}`.
//!
//! Tokens: `{date}` (2026-11-27), `{time}` (14.05.09), `{year}`, `{month}`, `{day}`,
//! `{hour}`, `{minute}`, `{second}`, `{counter}` (zero-padded), `{kind}` (Screenshot /
//! Recording), `{width}`, `{height}`.

use chrono::{DateTime, Datelike, Local, Timelike};

pub const DEFAULT_TEMPLATE: &str = "Snaptern {date} at {time}";

pub const TOKENS: &[&str] = &[
    "{date}",
    "{time}",
    "{year}",
    "{month}",
    "{day}",
    "{hour}",
    "{minute}",
    "{second}",
    "{counter}",
    "{kind}",
    "{width}",
    "{height}",
];

pub struct TemplateContext<'a> {
    pub now: DateTime<Local>,
    pub counter: u32,
    pub kind: &'a str,
    pub width: u32,
    pub height: u32,
}

pub fn render(template: &str, ctx: &TemplateContext) -> String {
    let n = ctx.now;
    let out = template
        .replace(
            "{date}",
            &format!("{:04}-{:02}-{:02}", n.year(), n.month(), n.day()),
        )
        .replace(
            "{time}",
            &format!("{:02}.{:02}.{:02}", n.hour(), n.minute(), n.second()),
        )
        .replace("{year}", &format!("{:04}", n.year()))
        .replace("{month}", &format!("{:02}", n.month()))
        .replace("{day}", &format!("{:02}", n.day()))
        .replace("{hour}", &format!("{:02}", n.hour()))
        .replace("{minute}", &format!("{:02}", n.minute()))
        .replace("{second}", &format!("{:02}", n.second()))
        .replace("{counter}", &format!("{:03}", ctx.counter))
        .replace("{kind}", ctx.kind)
        .replace("{width}", &ctx.width.to_string())
        .replace("{height}", &ctx.height.to_string());
    sanitize(&out)
}

/// Removes characters that are invalid in file names on any supported OS.
pub fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches('.');
    if trimmed.is_empty() {
        "Snaptern".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn renders_tokens() {
        let ctx = TemplateContext {
            now: Local.with_ymd_and_hms(2026, 11, 27, 9, 5, 3).unwrap(),
            counter: 7,
            kind: "Screenshot",
            width: 1920,
            height: 1080,
        };
        assert_eq!(
            render(DEFAULT_TEMPLATE, &ctx),
            "Snaptern 2026-11-27 at 09.05.03"
        );
        assert_eq!(
            render("{kind}_{counter}_{width}x{height}", &ctx),
            "Screenshot_007_1920x1080"
        );
        assert_eq!(render("a/b:c", &ctx), "a-b-c");
        assert_eq!(render("  ", &ctx), "Snaptern");
    }
}
