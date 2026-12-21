//! Capture targets as agents write them: `screen`, `screen:N`, `window:"<title regex>"`,
//! `window-id:N`, `app:<name>` and `rect:x,y,w,h` (logical desktop pixels).

use super::{AgentError, ErrorCode};
use serde::Serialize;
use snaptern_capture::{DisplayInfo, WindowInfo};

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// A display by id, or the primary one.
    Screen(Option<u32>),
    /// The frontmost window whose title matches (case-insensitive regex).
    Window(String),
    WindowId(u32),
    /// The frontmost window of an app whose name contains this (case-insensitive).
    App(String),
    Rect {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
}

fn unquote(s: &str) -> &str {
    let s = s.trim();
    for q in ['"', '\''] {
        if s.len() >= 2 && s.starts_with(q) && s.ends_with(q) {
            return &s[1..s.len() - 1];
        }
    }
    s
}

pub fn parse(text: &str) -> Result<Target, AgentError> {
    let text = text.trim();
    let (kind, rest) = match text.split_once(':') {
        Some((k, r)) => (k.trim().to_ascii_lowercase(), Some(r)),
        None => (text.to_ascii_lowercase(), None),
    };
    let bad = |why: &str| {
        AgentError::invalid(format!(
            "bad target {text:?}: {why}; use screen[:N], window:\"<title regex>\", app:<name> \
             or rect:x,y,w,h"
        ))
    };
    match (kind.as_str(), rest) {
        ("screen" | "display", None) => Ok(Target::Screen(None)),
        ("screen" | "display", Some(n)) => unquote(n)
            .parse()
            .map(|n| Target::Screen(Some(n)))
            .map_err(|_| bad("the screen is a display id")),
        ("window", Some(re)) => {
            let re = unquote(re);
            if re.is_empty() {
                return Err(bad("the window title pattern is empty"));
            }
            regex::RegexBuilder::new(re)
                .case_insensitive(true)
                .build()
                .map_err(|e| bad(&format!("invalid regex ({e})")))?;
            Ok(Target::Window(re.to_string()))
        }
        ("window-id" | "window_id", Some(n)) => unquote(n)
            .trim_start_matches('#')
            .parse()
            .map(Target::WindowId)
            .map_err(|_| bad("the window id is a number")),
        ("app", Some(name)) if !unquote(name).is_empty() => Ok(Target::App(unquote(name).into())),
        ("rect" | "region" | "area", Some(r)) => {
            let n: Vec<i64> = unquote(r)
                .split([',', ' ', 'x'])
                .filter(|p| !p.trim().is_empty())
                .map(|p| p.trim().parse::<i64>())
                .collect::<Result<_, _>>()
                .map_err(|_| bad("the rect is four integers"))?;
            match n[..] {
                [x, y, w, h] if w > 0 && h > 0 => Ok(Target::Rect {
                    x: x as i32,
                    y: y as i32,
                    width: w as u32,
                    height: h as u32,
                }),
                _ => Err(bad("the rect is x,y,width,height with a positive size")),
            }
        }
        _ => Err(bad("unknown kind")),
    }
}

/// What a target resolved to.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolved {
    Display(DisplayInfo),
    Window(WindowInfo),
    /// A rect on one display, relative to that display's top-left (logical pixels).
    Rect {
        display: DisplayInfo,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
}

/// A short description for answers and the audit log.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TargetInfo {
    pub kind: &'static str,
    pub id: u32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub app: String,
    /// x, y, width, height in logical desktop pixels.
    pub bounds: [i64; 4],
}

impl Resolved {
    pub fn info(&self) -> TargetInfo {
        match self {
            Resolved::Display(d) => TargetInfo {
                kind: "screen",
                id: d.id,
                title: d.name.clone(),
                app: String::new(),
                bounds: [d.x as i64, d.y as i64, d.width as i64, d.height as i64],
            },
            Resolved::Window(w) => TargetInfo {
                kind: "window",
                id: w.id,
                title: w.title.clone(),
                app: w.app_name.clone(),
                bounds: [w.x as i64, w.y as i64, w.width as i64, w.height as i64],
            },
            Resolved::Rect {
                display,
                x,
                y,
                width,
                height,
            } => TargetInfo {
                kind: "rect",
                id: display.id,
                title: display.name.clone(),
                app: String::new(),
                bounds: [
                    (display.x + x) as i64,
                    (display.y + y) as i64,
                    *width as i64,
                    *height as i64,
                ],
            },
        }
    }

    /// Desktop rect covered (for policy checks against other windows).
    pub fn bounds(&self) -> [i64; 4] {
        self.info().bounds
    }
}

fn not_found(what: String, windows: &[WindowInfo]) -> AgentError {
    let mut msg = format!("no {what}");
    if !windows.is_empty() {
        let names: Vec<String> = windows
            .iter()
            .take(12)
            .map(|w| format!("{:?} ({})", w.title, w.app_name))
            .collect();
        msg.push_str(&format!("; open windows: {}", names.join(", ")));
    }
    AgentError::new(ErrorCode::TargetNotFound, msg)
        .hint("run list_targets (`snaptern targets --json`) to see what can be captured")
}

/// Resolves `target` against the current displays and windows (front to back).
/// `windows_listed` is false where the platform can't list windows (Wayland without the
/// GNOME Shell extension): window targets then need the user to grant access.
pub fn resolve(
    target: &Target,
    displays: &[DisplayInfo],
    windows: &[WindowInfo],
    windows_listed: bool,
) -> Result<Resolved, AgentError> {
    let need_windows = || {
        if windows_listed {
            Ok(())
        } else {
            Err(AgentError::permission(
                "this desktop doesn't tell apps which windows are open",
            ))
        }
    };
    match target {
        Target::Screen(id) => {
            let d = match id {
                Some(id) => displays.iter().find(|d| d.id == *id),
                None => displays
                    .iter()
                    .find(|d| d.primary)
                    .or_else(|| displays.first()),
            };
            d.cloned().map(Resolved::Display).ok_or_else(|| {
                let ids: Vec<String> = displays
                    .iter()
                    .map(|d| format!("{} ({})", d.id, d.name))
                    .collect();
                AgentError::new(
                    ErrorCode::TargetNotFound,
                    format!("no such screen; screens: {}", ids.join(", ")),
                )
            })
        }
        Target::Window(re) => {
            need_windows()?;
            let re = regex::RegexBuilder::new(re)
                .case_insensitive(true)
                .build()
                .map_err(|e| AgentError::invalid(format!("invalid regex: {e}")))?;
            windows
                .iter()
                .find(|w| re.is_match(&w.title))
                .cloned()
                .map(Resolved::Window)
                .ok_or_else(|| {
                    not_found(format!("window title matches {:?}", re.as_str()), windows)
                })
        }
        Target::WindowId(id) => {
            need_windows()?;
            windows
                .iter()
                .find(|w| w.id == *id)
                .cloned()
                .map(Resolved::Window)
                .ok_or_else(|| not_found(format!("window with id {id}"), windows))
        }
        Target::App(name) => {
            need_windows()?;
            let needle = name.to_lowercase();
            windows
                .iter()
                .find(|w| w.app_name.to_lowercase() == needle)
                .or_else(|| {
                    windows
                        .iter()
                        .find(|w| w.app_name.to_lowercase().contains(&needle))
                })
                .cloned()
                .map(Resolved::Window)
                .ok_or_else(|| not_found(format!("window of an app named {name:?}"), windows))
        }
        Target::Rect {
            x,
            y,
            width,
            height,
        } => {
            let d = displays
                .iter()
                .find(|d| {
                    *x >= d.x
                        && *y >= d.y
                        && *x < d.x + d.width as i32
                        && *y < d.y + d.height as i32
                })
                .ok_or_else(|| {
                    AgentError::new(
                        ErrorCode::TargetNotFound,
                        format!("rect {x},{y} is on no screen"),
                    )
                })?;
            let rx = x - d.x;
            let ry = y - d.y;
            let w = (*width).min((d.width as i32 - rx).max(0) as u32);
            let h = (*height).min((d.height as i32 - ry).max(0) as u32);
            Ok(Resolved::Rect {
                display: d.clone(),
                x: rx,
                y: ry,
                width: w,
                height: h,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: u32, x: i32, primary: bool) -> DisplayInfo {
        DisplayInfo {
            id,
            name: format!("D{id}"),
            x,
            y: 0,
            width: 1920,
            height: 1080,
            scale_factor: 1.0,
            primary,
        }
    }

    fn window(id: u32, title: &str, app: &str) -> WindowInfo {
        WindowInfo {
            id,
            title: title.into(),
            app_name: app.into(),
            x: 10,
            y: 20,
            width: 800,
            height: 600,
        }
    }

    #[test]
    fn parses_every_kind() {
        assert_eq!(parse("screen").unwrap(), Target::Screen(None));
        assert_eq!(parse("screen:2").unwrap(), Target::Screen(Some(2)));
        assert_eq!(
            parse("window:\"Snaptern E2E.*Chrome\"").unwrap(),
            Target::Window("Snaptern E2E.*Chrome".into())
        );
        assert_eq!(parse("window-id:#42").unwrap(), Target::WindowId(42));
        assert_eq!(
            parse("app:Google Chrome").unwrap(),
            Target::App("Google Chrome".into())
        );
        assert_eq!(
            parse("rect:10,20,300,200").unwrap(),
            Target::Rect {
                x: 10,
                y: 20,
                width: 300,
                height: 200
            }
        );
        for bad in [
            "",
            "window:",
            "window:(",
            "rect:1,2,3",
            "rect:1,2,0,4",
            "tab:x",
            "screen:a",
        ] {
            let e = parse(bad).unwrap_err();
            assert_eq!(e.code, ErrorCode::InvalidArgument, "{bad}");
        }
    }

    #[test]
    fn resolves_against_the_desktop() {
        let displays = [display(1, 0, false), display(2, 1920, true)];
        let windows = [
            window(7, "Inbox — Mail", "Thunderbird"),
            window(9, "Snaptern E2E Test - Google Chrome", "Google Chrome"),
        ];
        let r = |t: &str| resolve(&parse(t).unwrap(), &displays, &windows, true);
        assert_eq!(r("screen").unwrap(), Resolved::Display(displays[1].clone()));
        assert_eq!(
            r("screen:1").unwrap(),
            Resolved::Display(displays[0].clone())
        );
        assert_eq!(
            r("window:e2e test").unwrap(),
            Resolved::Window(windows[1].clone())
        );
        assert_eq!(
            r("app:chrome").unwrap(),
            Resolved::Window(windows[1].clone())
        );
        assert_eq!(
            r("window-id:7").unwrap(),
            Resolved::Window(windows[0].clone())
        );
        match r("rect:2000,100,5000,50").unwrap() {
            Resolved::Rect {
                display, x, width, ..
            } => {
                assert_eq!(display.id, 2);
                assert_eq!(x, 80);
                assert_eq!(width, 1840);
            }
            other => panic!("{other:?}"),
        }
        let e = r("window:nope").unwrap_err();
        assert_eq!(e.code, ErrorCode::TargetNotFound);
        assert!(e.message.contains("Inbox"));
        assert_eq!(r("screen:5").unwrap_err().code, ErrorCode::TargetNotFound);
        let unlisted = resolve(&parse("window:x").unwrap(), &displays, &[], false).unwrap_err();
        assert_eq!(unlisted.code, ErrorCode::PermissionRequired);
    }
}
