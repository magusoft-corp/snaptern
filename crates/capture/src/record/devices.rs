//! Capture-device discovery by parsing `ffmpeg -list_devices` output (macOS / Windows).

/// avfoundation devices: (video, audio), each as (index, name).
#[derive(Debug, Default, PartialEq)]
pub(crate) struct AvDevices {
    pub video: Vec<(usize, String)>,
    pub audio: Vec<(usize, String)>,
}

impl AvDevices {
    /// avfoundation index of "Capture screen N".
    pub fn screen(&self, n: usize) -> Option<usize> {
        let name = format!("Capture screen {n}");
        self.video.iter().find(|(_, v)| *v == name).map(|(i, _)| *i)
    }
}

pub(crate) fn parse_avfoundation(stderr: &str) -> AvDevices {
    let mut out = AvDevices::default();
    let mut audio = false;
    for line in stderr.lines() {
        let body = line.split_once("] ").map_or(line, |(_, b)| b).trim();
        if body.contains("AVFoundation video devices") {
            audio = false;
            continue;
        }
        if body.contains("AVFoundation audio devices") {
            audio = true;
            continue;
        }
        let Some(rest) = body.strip_prefix('[') else {
            continue;
        };
        let Some((idx, name)) = rest.split_once("] ") else {
            continue;
        };
        let Ok(idx) = idx.parse::<usize>() else {
            continue;
        };
        let entry = (idx, name.trim().to_string());
        if audio {
            out.audio.push(entry);
        } else {
            out.video.push(entry);
        }
    }
    out
}

/// DirectShow audio capture device names, in listing order.
pub(crate) fn parse_dshow_audio(stderr: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut legacy_audio_section = false;
    for line in stderr.lines() {
        let body = line.split_once("] ").map_or(line, |(_, b)| b).trim();
        if body.contains("DirectShow audio devices") {
            legacy_audio_section = true;
            continue;
        }
        if body.contains("DirectShow video devices") {
            legacy_audio_section = false;
            continue;
        }
        if body.starts_with("Alternative name") {
            continue;
        }
        let Some(rest) = body.strip_prefix('"') else {
            continue;
        };
        let Some((name, tail)) = rest.split_once('"') else {
            continue;
        };
        let tail = tail.trim();
        if tail == "(audio)" || (tail.is_empty() && legacy_audio_section) {
            out.push(name.to_string());
        }
    }
    out
}

/// Runs a device listing and returns ffmpeg's stderr.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) fn list_devices(format: &str) -> String {
    use snaptern_media::process::FfmpegProcess;
    let input = if format == "dshow" { "dummy" } else { "" };
    let args: Vec<String> = ["-f", format, "-list_devices", "true", "-i", input]
        .iter()
        .map(|s| s.to_string())
        .collect();
    match FfmpegProcess::spawn(&args, false) {
        Ok(p) => {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let mut p = p;
            while p.is_running() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let tail = p.stderr_tail();
            p.kill();
            tail
        }
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avfoundation_listing() {
        let s = "\
[AVFoundation indev @ 0x7f8] AVFoundation video devices:
[AVFoundation indev @ 0x7f8] [0] FaceTime HD Camera
[AVFoundation indev @ 0x7f8] [1] Capture screen 0
[AVFoundation indev @ 0x7f8] [2] Capture screen 1
[AVFoundation indev @ 0x7f8] AVFoundation audio devices:
[AVFoundation indev @ 0x7f8] [0] MacBook Pro Microphone
[in#0 @ 0x600] Error opening input: Input/output error";
        let d = parse_avfoundation(s);
        assert_eq!(d.screen(0), Some(1));
        assert_eq!(d.screen(1), Some(2));
        assert_eq!(d.screen(2), None);
        assert_eq!(d.audio, vec![(0, "MacBook Pro Microphone".to_string())]);
    }

    #[test]
    fn dshow_listing_new_and_legacy() {
        let new = r#"
[dshow @ 0000020] "Integrated Camera" (video)
[dshow @ 0000020]   Alternative name "@device_pnp_\\?\usb"
[dshow @ 0000020] "Microphone Array (Realtek(R) Audio)" (audio)
[dshow @ 0000020]   Alternative name "@device_cm_{33D9A762}\wave_{1}"
"#;
        assert_eq!(
            parse_dshow_audio(new),
            vec!["Microphone Array (Realtek(R) Audio)".to_string()]
        );
        let legacy = r#"
[dshow @ 01] DirectShow video devices (some may be both video and audio devices)
[dshow @ 01]  "USB Camera"
[dshow @ 01] DirectShow audio devices
[dshow @ 01]  "Microphone (USB Audio)"
[dshow @ 01]     Alternative name "@device_cm_x"
"#;
        assert_eq!(
            parse_dshow_audio(legacy),
            vec!["Microphone (USB Audio)".to_string()]
        );
    }
}
