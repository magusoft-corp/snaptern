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
    Capture(CaptureMode, u32),
    Record,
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
    let mut delay = 0u32;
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
            cmd = Some(Command::Capture(mode, 0));
            continue;
        }
        match arg.as_str() {
            "record" => cmd = Some(Command::Record),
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
                    anyhow::bail!("open needs a file");
                }
            }
            "--delay" | "-d" => delay = args.next().and_then(|v| v.parse().ok()).unwrap_or(0),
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
            other => anyhow::bail!("unknown argument: {other}\n\n{HELP}"),
        }
    }
    if cmd.is_none() && !files.is_empty() {
        cmd = Some(Command::Open(files));
    }
    Ok(match cmd.unwrap_or(Command::Home) {
        Command::Capture(mode, _) => Command::Capture(mode, delay),
        c => c,
    })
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
  record     Record the screen
  paste      Edit the image on the clipboard
  open FILE… Open images, projects or videos (several images: use ← → to browse)
  settings   Open settings

Options:
  --delay N      Wait N seconds before capturing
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
        assert_eq!(p("area --delay 3"), Command::Capture(CaptureMode::Area, 3));
        assert_eq!(
            p("capture screen"),
            Command::Capture(CaptureMode::Screen, 0)
        );
        assert_eq!(p("record"), Command::Record);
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
