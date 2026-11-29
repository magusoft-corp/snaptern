//! Command line: `snaptern [area|screen|window|scroll|record|ocr|color|settings] [--delay N]`,
//! `snaptern [open] FILE…`, `snaptern --screenshots DIR`.

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    Area,
    Screen,
    Window,
    Scrolling,
    RepeatArea,
    Ocr,
    ColorPicker,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Home,
    /// Capture after a delay in seconds; `None` uses the default delay from Settings.
    Capture(CaptureMode, Option<u32>),
    /// Start (or stop) recording; the countdown is `None` = the default 3 s.
    Record(Option<u32>),
    /// Open the clipboard's image in the editor.
    Paste,
    /// Files to open; several images open in one editor that steps through them.
    Open(Vec<PathBuf>),
    Settings,
    /// Start in the menu bar / tray without opening a window (launch at login).
    Background,
    Screenshots(PathBuf),
}

pub fn parse(args: impl Iterator<Item = String>) -> anyhow::Result<Command> {
    let mut delay: Option<u32> = None;
    let mut cmd: Option<Command> = None;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        let mode = match arg.as_str() {
            "area" | "region" => Some(CaptureMode::Area),
            "screen" | "full" => Some(CaptureMode::Screen),
            "window" => Some(CaptureMode::Window),
            "scroll" | "scrolling" => Some(CaptureMode::Scrolling),
            "repeat" => Some(CaptureMode::RepeatArea),
            "ocr" => Some(CaptureMode::Ocr),
            "color" | "pick-color" => Some(CaptureMode::ColorPicker),
            _ => None,
        };
        if let Some(mode) = mode {
            cmd = Some(Command::Capture(mode, None));
            continue;
        }
        match arg.as_str() {
            "record" => cmd = Some(Command::Record(None)),
            "paste" => cmd = Some(Command::Paste),
            "settings" => cmd = Some(Command::Settings),
            "--background" => cmd = Some(Command::Background),
            "capture" => {}
            "open" => {
                let before = files.len();
                while let Some(next) = args.next_if(|a| is_file(a)) {
                    files.push(next.into());
                }
                if files.len() == before {
                    match args.next() {
                        Some(missing) => anyhow::bail!("File not found: {missing}"),
                        None => anyhow::bail!("open needs a file"),
                    }
                }
            }
            "--delay" | "-d" => delay = Some(parse_delay(args.next())?),
            "--screenshots" => {
                cmd = Some(Command::Screenshots(
                    args.next()
                        .ok_or_else(|| anyhow::anyhow!("--screenshots needs a dir"))?
                        .into(),
                ))
            }
            "-h" | "--help" => {
                println!("{}", HELP);
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("snaptern {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other if is_file(other) => files.push(other.into()),
            other if looks_like_path(other) => anyhow::bail!("File not found: {other}"),
            other => anyhow::bail!("unknown argument: {other}\n\n{HELP}"),
        }
    }
    if cmd.is_none() && !files.is_empty() {
        cmd = Some(Command::Open(files));
    }
    Ok(match cmd.unwrap_or(Command::Home) {
        Command::Capture(mode, _) => Command::Capture(mode, delay),
        Command::Record(_) => Command::Record(delay),
        c => c,
    })
}

/// Longest delay the countdown supports.
pub const MAX_DELAY: u32 = 10;

fn parse_delay(value: Option<String>) -> anyhow::Result<u32> {
    let value = value.ok_or_else(|| anyhow::anyhow!("--delay needs a number of seconds"))?;
    match value.parse::<u32>() {
        Ok(n) if n <= MAX_DELAY => Ok(n),
        Ok(_) => anyhow::bail!("--delay can be at most {MAX_DELAY} seconds"),
        Err(_) => anyhow::bail!("--delay needs a number of seconds, not \"{value}\""),
    }
}

/// An argument meant as a file: it has a path separator or an extension.
fn looks_like_path(arg: &str) -> bool {
    !arg.starts_with('-')
        && (arg.contains('/')
            || arg.contains(std::path::MAIN_SEPARATOR)
            || std::path::Path::new(arg).extension().is_some())
}

fn is_file(arg: &str) -> bool {
    std::path::Path::new(arg).exists()
}

pub const HELP: &str = "Snaptern — screenshots and screen recordings with a built-in editor

Usage: snaptern [COMMAND] [--delay SECONDS]
       snaptern FILE…

Commands:
  area       Capture a selected area
  screen     Capture the full screen
  window     Capture a window
  scroll     Scrolling capture
  repeat     Capture the last selected area again
  ocr        Copy text from a selected area
  color      Pick a color from the screen
  record     Start or stop a screen recording
  paste      Edit the image on the clipboard
  open FILE… Open images, projects or videos (several images: use ← → to browse)
  settings   Open settings
  update     Download and install the newest version (--check: only check,
             --open: open Snaptern afterwards)

Options:
  --delay N      Wait N seconds (0–10) before capturing or recording
  --background   Start in the menu bar / tray only
";

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Command {
        parse(s.split_whitespace().map(String::from)).unwrap()
    }

    #[test]
    fn parses_commands() {
        assert_eq!(p(""), Command::Home);
        assert_eq!(
            p("area --delay 3"),
            Command::Capture(CaptureMode::Area, Some(3))
        );
        assert_eq!(
            p("capture screen"),
            Command::Capture(CaptureMode::Screen, None)
        );
        assert_eq!(p("record"), Command::Record(None));
        assert_eq!(p("record --delay 5"), Command::Record(Some(5)));
    }

    #[test]
    fn delay_zero_is_explicit_and_bad_delays_are_errors() {
        assert_eq!(
            p("area --delay 0"),
            Command::Capture(CaptureMode::Area, Some(0))
        );
        let err = |s: &str| {
            parse(s.split_whitespace().map(String::from))
                .unwrap_err()
                .to_string()
        };
        assert!(err("area --delay x").contains("number of seconds"));
        assert!(err("area --delay 30").contains("at most 10"));
        assert!(err("area --delay").contains("number of seconds"));
    }

    #[test]
    fn missing_files_are_reported_as_such() {
        let err = |s: &str| {
            parse(s.split_whitespace().map(String::from))
                .unwrap_err()
                .to_string()
        };
        assert_eq!(err("nope-missing.png"), "File not found: nope-missing.png");
        assert_eq!(
            err("open nope-missing.png"),
            "File not found: nope-missing.png"
        );
        assert!(err("frobnicate").starts_with("unknown argument: frobnicate"));
    }

    #[test]
    fn parses_several_files() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.png");
        let b = dir.path().join("b b.jpg");
        std::fs::write(&a, b"x").unwrap();
        std::fs::write(&b, b"x").unwrap();
        let args =
            |v: &[&std::path::Path]| parse(v.iter().map(|p| p.display().to_string())).unwrap();
        assert_eq!(args(&[&a]), Command::Open(vec![a.clone()]));
        assert_eq!(args(&[&a, &b]), Command::Open(vec![a.clone(), b.clone()]));
        let open = parse(
            [
                "open".to_string(),
                a.display().to_string(),
                b.display().to_string(),
            ]
            .into_iter(),
        )
        .unwrap();
        assert_eq!(open, Command::Open(vec![a, b]));
        assert!(parse(["open".to_string()].into_iter()).is_err());
    }
}
