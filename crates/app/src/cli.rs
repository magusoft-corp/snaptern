//! Command line: `snaptern [area|screen|window|scroll|record|ocr|color|settings] [--delay N]`,
//! `snaptern open FILE`, `snaptern --screenshots DIR`.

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
    Open(PathBuf),
    Settings,
    /// Start in the menu bar / tray without opening a window (launch at login).
    Background,
    Screenshots(PathBuf),
}

pub fn parse(mut args: impl Iterator<Item = String>) -> anyhow::Result<Command> {
    let mut delay = 0u32;
    let mut cmd: Option<Command> = None;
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
            "settings" => cmd = Some(Command::Settings),
            "--background" => cmd = Some(Command::Background),
            "capture" => {}
            "open" => {
                cmd = Some(Command::Open(
                    args.next()
                        .ok_or_else(|| anyhow::anyhow!("open needs a file"))?
                        .into(),
                ))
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
            other if std::path::Path::new(other).exists() => {
                cmd = Some(Command::Open(other.into()))
            }
            other => anyhow::bail!("unknown argument: {other}\n\n{HELP}"),
        }
    }
    Ok(match cmd.unwrap_or(Command::Home) {
        Command::Capture(mode, _) => Command::Capture(mode, delay),
        c => c,
    })
}

pub const HELP: &str = "Snaptern — screenshots and screen recordings with a built-in editor

Usage: snaptern [COMMAND] [--delay SECONDS]

Commands:
  area       Capture a selected area
  screen     Capture the full screen
  window     Capture a window
  scroll     Scrolling capture
  repeat     Capture the last selected area again
  ocr        Copy text from a selected area
  color      Pick a color from the screen
  record     Record the screen
  open FILE  Open an image, project or video in the editor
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
}
