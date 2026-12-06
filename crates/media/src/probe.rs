//! Media probing via ffprobe JSON, with a fallback that parses `ffmpeg -i` output.

use crate::process::hide_console;
use crate::{MediaError, MediaInfo, ffmpeg_path, ffprobe_path};
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output, Stdio};

pub(crate) fn run(exe: &Path, args: &[&std::ffi::OsStr]) -> Result<Output, MediaError> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console(&mut cmd);
    Ok(cmd.output()?)
}

fn check_input(path: &Path) -> Result<(), MediaError> {
    if path.is_file() {
        Ok(())
    } else {
        Err(MediaError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{} not found", path.display()),
        )))
    }
}

pub fn probe(path: &Path) -> Result<MediaInfo, MediaError> {
    check_input(path)?;
    if let Some(ffprobe) = ffprobe_path() {
        let out = run(
            &ffprobe,
            &[
                "-v".as_ref(),
                "error".as_ref(),
                "-show_entries".as_ref(),
                "format=duration,format_name,bit_rate:stream=index,codec_type,codec_name,width,height,avg_frame_rate,r_frame_rate,duration,pix_fmt,bit_rate:stream_side_data=rotation:stream_disposition=attached_pic:stream_tags=handler_name".as_ref(),
                "-of".as_ref(),
                "json".as_ref(),
                path.as_os_str(),
            ],
        )?;
        if out.status.success()
            && let Ok(json) = serde_json::from_slice::<Value>(&out.stdout)
            && let Some(info) = parse_ffprobe_json(&json)
        {
            return Ok(info);
        }
    }
    let ffmpeg = ffmpeg_path().ok_or(MediaError::FfmpegMissing)?;
    let out = run(
        &ffmpeg,
        &["-hide_banner".as_ref(), "-i".as_ref(), path.as_os_str()],
    )?;
    let text = String::from_utf8_lossy(&out.stderr);
    parse_ffmpeg_banner(&text).ok_or_else(|| MediaError::Ffmpeg(text.trim().to_string()))
}

/// Length in seconds of a sound file (music: MP3, M4A, OGG, FLAC, WAV…) or of a video with
/// sound; an error when the file has no audio stream.
pub fn audio_duration(path: &Path) -> Result<f64, MediaError> {
    check_input(path)?;
    if let Some(ffprobe) = ffprobe_path() {
        let out = run(
            &ffprobe,
            &[
                "-v".as_ref(),
                "error".as_ref(),
                "-show_entries".as_ref(),
                "format=duration:stream=codec_type,duration".as_ref(),
                "-of".as_ref(),
                "json".as_ref(),
                path.as_os_str(),
            ],
        )?;
        if out.status.success()
            && let Ok(json) = serde_json::from_slice::<Value>(&out.stdout)
            && let Some(seconds) = parse_audio_json(&json)
        {
            return Ok(seconds);
        }
    }
    let ffmpeg = ffmpeg_path().ok_or(MediaError::FfmpegMissing)?;
    let out = run(
        &ffmpeg,
        &["-hide_banner".as_ref(), "-i".as_ref(), path.as_os_str()],
    )?;
    let text = String::from_utf8_lossy(&out.stderr);
    parse_audio_banner(&text).ok_or_else(|| MediaError::Ffmpeg(text.trim().to_string()))
}

fn parse_audio_json(json: &Value) -> Option<f64> {
    let audio = json
        .get("streams")?
        .as_array()?
        .iter()
        .find(|s| s["codec_type"] == "audio")?;
    num(&json["format"]["duration"])
        .or_else(|| num(&audio["duration"]))
        .filter(|d| *d > 0.0)
}

fn parse_audio_banner(text: &str) -> Option<f64> {
    let mut duration = None;
    let mut audio = false;
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("Duration: ") {
            duration = rest.split(',').next().and_then(|d| parse_hms(d.trim()));
        } else if line.starts_with("Stream #0:") && line.contains(": Audio: ") {
            audio = true;
        }
    }
    duration.filter(|d| audio && *d > 0.0)
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
    .filter(|x: &f64| x.is_finite())
}

fn rate(v: &Value) -> Option<f64> {
    let s = v.as_str()?;
    let (n, d) = s.split_once('/').unwrap_or((s, "1"));
    let (n, d): (f64, f64) = (n.parse().ok()?, d.parse().ok()?);
    (n > 0.0 && d > 0.0).then(|| n / d)
}

pub(crate) fn parse_ffprobe_json(json: &Value) -> Option<MediaInfo> {
    let streams = json.get("streams")?.as_array()?;
    let video = streams.iter().find(|s| {
        s["codec_type"] == "video" && s["disposition"]["attached_pic"].as_i64().unwrap_or(0) == 0
    })?;
    let audio = streams.iter().find(|s| s["codec_type"] == "audio");
    let format = &json["format"];
    let mut width = video["width"].as_u64()? as u32;
    let mut height = video["height"].as_u64()? as u32;
    let rotation = video["side_data_list"]
        .as_array()
        .and_then(|l| l.iter().find_map(|d| num(&d["rotation"])))
        .unwrap_or(0.0);
    if (rotation.abs() - 90.0).abs() < 1.0 {
        std::mem::swap(&mut width, &mut height);
    }
    let fps = rate(&video["avg_frame_rate"])
        .filter(|f| *f < 1000.0)
        .or_else(|| rate(&video["r_frame_rate"]))
        .unwrap_or(0.0);
    let duration = num(&format["duration"])
        .or_else(|| num(&video["duration"]))
        .unwrap_or(0.0);
    Some(MediaInfo {
        duration,
        width,
        height,
        fps,
        has_audio: audio.is_some(),
        video_codec: video["codec_name"].as_str().unwrap_or_default().to_string(),
        audio_codec: audio.and_then(|a| a["codec_name"].as_str().map(str::to_string)),
        container: format["format_name"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        pix_fmt: video["pix_fmt"].as_str().unwrap_or_default().to_string(),
        bit_rate: num(&format["bit_rate"]).map(|b| b as u64),
        audio_tracks: streams
            .iter()
            .filter(|s| s["codec_type"] == "audio")
            .map(|s| {
                s["tags"]["handler_name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect(),
    })
}

/// Parses the stream summary ffmpeg prints for `ffmpeg -i <file>`.
pub(crate) fn parse_ffmpeg_banner(text: &str) -> Option<MediaInfo> {
    let mut info = MediaInfo::default();
    let mut have_video = false;
    // The stream whose metadata lines follow is a sound track.
    let mut in_audio = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with("Stream #") {
            in_audio = line.contains(": Audio: ");
        }
        if let Some(rest) = line.strip_prefix("Input #0, ") {
            info.container = rest.split(", from").next()?.to_string();
        } else if let Some(rest) = line.strip_prefix("Duration: ") {
            let d = rest.split(',').next()?.trim();
            info.duration = parse_hms(d).unwrap_or(0.0);
            if let Some(b) = rest.split("bitrate: ").nth(1) {
                info.bit_rate = b
                    .split_whitespace()
                    .next()
                    .and_then(|k| k.parse::<u64>().ok())
                    .map(|k| k * 1000);
            }
        } else if line.starts_with("Stream #0:") {
            if let Some(v) = line.split(": Video: ").nth(1) {
                if have_video || line.contains("(attached pic)") {
                    continue;
                }
                have_video = true;
                info.video_codec = v.split([' ', ',']).next()?.to_string();
                let parts = split_top_level(v);
                info.pix_fmt = parts
                    .get(1)
                    .map(|p| p.split('(').next().unwrap_or(p).trim().to_string())
                    .unwrap_or_default();
                for p in &parts {
                    let token = p.split_whitespace().next().unwrap_or("");
                    if let Some((w, h)) = token.split_once('x')
                        && let (Ok(w), Ok(h)) = (w.parse(), h.parse())
                    {
                        info.width = w;
                        info.height = h;
                    }
                    if let Some(f) = p.strip_suffix(" fps") {
                        info.fps = f.trim().parse().unwrap_or(0.0);
                    }
                }
            } else if let Some(a) = line.split(": Audio: ").nth(1) {
                info.audio_tracks.push(String::new());
                if info.audio_codec.is_none() {
                    info.has_audio = true;
                    info.audio_codec = a.split([' ', ',']).next().map(str::to_string);
                }
            }
        } else if in_audio
            && let Some(name) = line.strip_prefix("handler_name")
            && let Some(last) = info.audio_tracks.last_mut()
            && last.is_empty()
        {
            *last = name.trim_start().trim_start_matches(':').trim().to_string();
        }
    }
    (have_video && info.width > 0).then_some(info)
}
fn split_top_level(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in s.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(cur.trim().to_string());
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    out.push(cur.trim().to_string());
    out
}

fn parse_hms(s: &str) -> Option<f64> {
    let mut t = 0.0;
    for part in s.split(':') {
        t = t * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(t)
}

/// Presentation times (seconds) of the video keyframes, sorted. Demuxes only; no decoding.
pub fn keyframes(path: &Path) -> Result<Vec<f64>, MediaError> {
    check_input(path)?;
    let mut times = if let Some(ffprobe) = ffprobe_path() {
        let out = run(
            &ffprobe,
            &[
                "-v".as_ref(),
                "error".as_ref(),
                "-select_streams".as_ref(),
                "v:0".as_ref(),
                "-show_entries".as_ref(),
                "packet=pts_time,flags".as_ref(),
                "-of".as_ref(),
                "csv=p=0".as_ref(),
                path.as_os_str(),
            ],
        )?;
        if !out.status.success() {
            return Err(MediaError::Ffmpeg(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| {
                let (t, flags) = l.split_once(',')?;
                flags.starts_with('K').then(|| t.parse::<f64>().ok())?
            })
            .collect::<Vec<_>>()
    } else {
        let ffmpeg = ffmpeg_path().ok_or(MediaError::FfmpegMissing)?;
        let out = run(
            &ffmpeg,
            &[
                "-v".as_ref(),
                "error".as_ref(),
                "-i".as_ref(),
                path.as_os_str(),
                "-map".as_ref(),
                "0:v:0".as_ref(),
                "-c".as_ref(),
                "copy".as_ref(),
                "-f".as_ref(),
                "framecrc".as_ref(),
                "-".as_ref(),
            ],
        )?;
        if !out.status.success() {
            return Err(MediaError::Ffmpeg(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        parse_framecrc_keyframes(&String::from_utf8_lossy(&out.stdout))
    };
    times.sort_by(f64::total_cmp);
    times.dedup();
    Ok(times)
}

/// framecrc lines: `stream, dts, pts, duration, size, crc[, F=flags]`; keyframes carry no `F=` or an odd one.
fn parse_framecrc_keyframes(text: &str) -> Vec<f64> {
    let mut tb = 1.0 / 90000.0;
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("#tb 0: ") {
            if let Some((n, d)) = rest.trim().split_once('/')
                && let (Ok(n), Ok(d)) = (n.parse::<f64>(), d.parse::<f64>())
            {
                tb = n / d;
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        if cols.len() < 6 {
            continue;
        }
        let key = match cols.get(6).and_then(|f| f.strip_prefix("F=0x")) {
            Some(hex) => u32::from_str_radix(hex, 16).is_ok_and(|f| f & 1 == 1),
            None => true,
        };
        if key && let Ok(pts) = cols[2].parse::<i64>() {
            out.push(pts as f64 * tb);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_banner() {
        let text = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'a.mp4':\n  Duration: 00:01:03.30, start: 0.000000, bitrate: 1943 kb/s\n  Stream #0:0[0x1](und): Video: h264 (Constrained Baseline) (avc1 / 0x31637661), yuv420p(progressive), 640x360 [SAR 1:1 DAR 16:9], 1929 kb/s, 29.78 fps, 30 tbr, 15360 tbn (default)\n  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 44100 Hz, mono, fltp, 69 kb/s (default)\n";
        let i = parse_ffmpeg_banner(text).unwrap();
        assert_eq!((i.width, i.height), (640, 360));
        assert!((i.duration - 63.3).abs() < 1e-9);
        assert!((i.fps - 29.78).abs() < 1e-9);
        assert_eq!(i.video_codec, "h264");
        assert_eq!(i.audio_codec.as_deref(), Some("aac"));
        assert_eq!(i.pix_fmt, "yuv420p");
        assert_eq!(i.container, "mov,mp4,m4a,3gp,3g2,mj2");
        assert_eq!(i.bit_rate, Some(1_943_000));
        assert!(i.has_audio);
    }

    #[test]
    fn parses_framecrc() {
        let text = "#tb 0: 1/15360\n0,      -1024,          0,      512,    22196, 0x208ea634\n0,       -512,       1536,      512,    14298, 0x248fe31c, F=0x0\n0,  30208,  30720,  512, 9000, 0x1, F=0x1\n";
        assert_eq!(parse_framecrc_keyframes(text), vec![0.0, 2.0]);
    }

    #[test]
    fn sound_files_have_a_length_without_a_picture() {
        let mp3 = "Input #0, mp3, from 'track.mp3':\n  Duration: 00:02:31.05, start: 0.025057, bitrate: 128 kb/s\n  Stream #0:0: Audio: mp3 (mp3float), 44100 Hz, stereo, fltp, 128 kb/s\n";
        assert!((parse_audio_banner(mp3).unwrap() - 151.05).abs() < 1e-9);
        assert_eq!(
            parse_ffmpeg_banner(mp3).map(|i| i.duration),
            None,
            "probe wants video"
        );
        let silent = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'a.mp4':\n  Duration: 00:00:05.00, start: 0.000000, bitrate: 900 kb/s\n  Stream #0:0[0x1](und): Video: h264, yuv420p, 640x360, 30 fps\n";
        assert_eq!(parse_audio_banner(silent), None);
        let json: Value = serde_json::from_str(
            r#"{"streams":[{"codec_type":"audio","duration":"3.000000"}],"format":{"duration":"3.012"}}"#,
        )
        .unwrap();
        assert_eq!(parse_audio_json(&json), Some(3.012));
        let json: Value = serde_json::from_str(
            r#"{"streams":[{"codec_type":"video"}],"format":{"duration":"3"}}"#,
        )
        .unwrap();
        assert_eq!(parse_audio_json(&json), None);
    }
}
