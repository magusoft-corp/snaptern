//! FFmpeg command lines for recording segments. Pure functions so every platform's
//! arguments are unit-tested on any host.

use super::encoder::VideoEncoder;
use snaptern_core::video::{MIC_TRACK, MIX_TRACK, SYSTEM_TRACK};
use std::path::Path;

/// A crop rectangle in source pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Crop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Each platform constructs only its own variants.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum VideoInput {
    /// Linux/X11. Rectangle in X screen pixels.
    X11Grab {
        display: String,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        cursor: bool,
    },
    /// macOS. `screen` is the avfoundation device index of "Capture screen N".
    AvFoundation {
        screen: usize,
        cursor: bool,
        /// Screen size in pixels.
        width: u32,
        height: u32,
        crop: Option<Crop>,
    },
    /// Windows 8+ Desktop Duplication. Offsets are relative to output `output_idx`.
    DdaGrab {
        output_idx: usize,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        cursor: bool,
    },
    /// Windows GDI fallback. Rectangle in virtual-desktop pixels.
    GdiGrab {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        cursor: bool,
    },
    /// Raw frames written to stdin (Wayland PipeWire stream).
    RawPipe {
        width: u32,
        height: u32,
        pix_fmt: &'static str,
        crop: Option<Crop>,
    },
}

impl VideoInput {
    pub fn reads_stdin(&self) -> bool {
        matches!(self, VideoInput::RawPipe { .. })
    }

    /// Output size before the even-dimension crop.
    pub fn size(&self) -> (u32, u32) {
        match *self {
            VideoInput::X11Grab { width, height, .. }
            | VideoInput::DdaGrab { width, height, .. }
            | VideoInput::GdiGrab { width, height, .. } => (width, height),
            VideoInput::AvFoundation {
                width,
                height,
                crop,
                ..
            }
            | VideoInput::RawPipe {
                width,
                height,
                crop,
                ..
            } => crop.map_or((width, height), |c| (c.width, c.height)),
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum AudioDevice {
    Pulse(String),
    AvFoundation,
    /// Keeps the established microphone track when no microphone is available on resume.
    Silence,
    /// Interleaved float PCM from a native audio capture stream.
    Pcm {
        port: u16,
        rate: u32,
        channels: u16,
    },
    #[cfg(test)]
    Lavfi(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AudioKind {
    Microphone,
    System,
}

impl AudioKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Microphone => "microphone audio",
            Self::System => "system audio",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AudioInput {
    pub kind: AudioKind,
    pub device: AudioDevice,
}

fn s(v: impl ToString) -> String {
    v.to_string()
}

fn even(v: u32) -> u32 {
    (v & !1).max(2)
}

fn input_args(video: &VideoInput, fps: u32, sync_avfoundation: bool) -> (Vec<String>, Vec<String>) {
    let mut args = Vec::new();
    let mut filters = Vec::new();
    match video {
        VideoInput::X11Grab {
            display,
            x,
            y,
            width,
            height,
            cursor,
        } => {
            args.extend([
                s("-thread_queue_size"),
                s(512),
                s("-f"),
                s("x11grab"),
                s("-framerate"),
                s(fps),
                s("-draw_mouse"),
                s(*cursor as u8),
                s("-video_size"),
                format!("{}x{}", even(*width), even(*height)),
                s("-i"),
                format!("{display}+{x},{y}"),
            ]);
        }
        VideoInput::AvFoundation {
            screen,
            cursor,
            crop,
            ..
        } => {
            args.extend([
                s("-thread_queue_size"),
                s(512),
                s("-f"),
                s("avfoundation"),
                s("-framerate"),
                s(fps),
                s("-capture_cursor"),
                s(*cursor as u8),
                s("-capture_mouse_clicks"),
                s(0),
            ]);
            if sync_avfoundation {
                args.extend([s("-use_wallclock_as_timestamps"), s(1)]);
            }
            args.extend([s("-i"), format!("{screen}:none")]);
            if let Some(c) = crop {
                filters.push(crop_filter(c));
            }
        }
        VideoInput::DdaGrab {
            output_idx,
            x,
            y,
            width,
            height,
            cursor,
        } => {
            args.extend([
                s("-f"),
                s("lavfi"),
                s("-i"),
                format!(
                    "ddagrab=output_idx={output_idx}:framerate={fps}:draw_mouse={}:video_size={}x{}:offset_x={x}:offset_y={y}",
                    *cursor as u8,
                    even(*width),
                    even(*height)
                ),
            ]);
            filters.push(s("hwdownload"));
            filters.push(s("format=bgra"));
        }
        VideoInput::GdiGrab {
            x,
            y,
            width,
            height,
            cursor,
        } => {
            args.extend([
                s("-thread_queue_size"),
                s(512),
                s("-f"),
                s("gdigrab"),
                s("-framerate"),
                s(fps),
                s("-draw_mouse"),
                s(*cursor as u8),
                s("-offset_x"),
                s(x),
                s("-offset_y"),
                s(y),
                s("-video_size"),
                format!("{}x{}", even(*width), even(*height)),
                s("-i"),
                s("desktop"),
            ]);
        }
        VideoInput::RawPipe {
            width,
            height,
            pix_fmt,
            crop,
        } => {
            args.extend([
                s("-thread_queue_size"),
                s(64),
                s("-f"),
                s("rawvideo"),
                s("-pix_fmt"),
                s(pix_fmt),
                s("-video_size"),
                format!("{width}x{height}"),
                s("-framerate"),
                s(fps),
                s("-use_wallclock_as_timestamps"),
                s(1),
                s("-i"),
                s("-"),
            ]);
            if let Some(c) = crop {
                filters.push(crop_filter(c));
            }
        }
    }
    (args, filters)
}

fn crop_filter(c: &Crop) -> String {
    format!("crop={}:{}:{}:{}", c.width, c.height, c.x, c.y)
}

/// Full argument list for one recording segment (without the `ffmpeg -hide_banner` prefix).
pub(crate) fn segment_args(
    video: &VideoInput,
    audio: &[AudioInput],
    encoder: &VideoEncoder,
    fps: u32,
    output: &Path,
) -> Vec<String> {
    // ffmpeg polls stdin for `q` once per stats period (0.5 s by default); keep stops prompt.
    let mut args = vec![s("-y"), s("-stats_period"), s("0.05")];
    args.extend(encoder.global_args.iter().cloned());
    let sync_avfoundation = audio.iter().any(|a| a.device == AudioDevice::AvFoundation);
    let (inputs, mut vfilters) = input_args(video, fps, sync_avfoundation);
    // Capture devices describe their stream up front; skipping stream probing starts the
    // recording sooner and keeps probe-time frames from preceding the "Input #0" report.
    args.extend([s("-probesize"), s(32), s("-analyzeduration"), s(0)]);
    args.extend(inputs);
    for a in audio {
        args.extend([
            s("-thread_queue_size"),
            s(1024),
            s("-probesize"),
            s(32),
            s("-analyzeduration"),
            s(0),
        ]);
        match &a.device {
            AudioDevice::Pulse(src) => args.extend([s("-f"), s("pulse"), s("-i"), src.clone()]),
            AudioDevice::AvFoundation => {
                // The screen and mic use separate AVFoundation sessions. Sync their input
                // start times on FFmpeg's wall clock, independent of the device clocks.
                args.extend([
                    s("-use_wallclock_as_timestamps"),
                    s(1),
                    s("-isync"),
                    s(0),
                    s("-f"),
                    s("avfoundation"),
                    s("-i"),
                    s("none:default"),
                ]);
            }
            AudioDevice::Silence => {
                args.extend([
                    s("-re"),
                    s("-f"),
                    s("lavfi"),
                    s("-i"),
                    s("anullsrc=r=48000:cl=stereo"),
                ]);
            }
            AudioDevice::Pcm {
                port,
                rate,
                channels,
            } => args.extend([
                s("-f"),
                s("f32le"),
                s("-ar"),
                s(rate),
                s("-ac"),
                s(channels),
                s("-i"),
                format!("tcp://127.0.0.1:{port}?timeout=2000000"),
            ]),
            #[cfg(test)]
            AudioDevice::Lavfi(graph) => {
                args.extend([s("-re"), s("-f"), s("lavfi"), s("-i"), graph.clone()]);
            }
        }
    }

    // Even dimensions for yuv420p, then any encoder upload step.
    vfilters.push(s("crop=trunc(iw/2)*2:trunc(ih/2)*2"));
    if let Some(f) = &encoder.filter {
        vfilters.push(f.clone());
    }
    let mut graph = format!("[0:v]{}[v]", vfilters.join(","));
    // Pad every audio stream so only video EOF ends the segment. Padding runs at real
    // time: unpaced silence floods the -shortest queue until ffmpeg fails or stalls.
    let pad = video.reads_stdin() && !audio.is_empty();
    let audio_map = match audio.len() {
        0 => None,
        1 => Some(s("1:a:0")),
        n => {
            let ins: String = audio
                .iter()
                .enumerate()
                .map(|(index, a)| {
                    let input = index + 1;
                    if a.device == AudioDevice::AvFoundation {
                        graph.push_str(&format!(";[{input}:a:0]{ALIGN_AUDIO_START}[mic]"));
                        s("[mic]")
                    } else {
                        format!("[{input}:a:0]")
                    }
                })
                .collect();
            let tail = if pad {
                format!(",{PAD_AUDIO}")
            } else {
                String::new()
            };
            graph.push_str(&format!(";{ins}amix=inputs={n}:duration=longest{tail}[a]"));
            Some(s("[a]"))
        }
    };
    args.extend([s("-filter_complex"), graph, s("-map"), s("[v]")]);
    if let Some(m) = audio_map {
        args.extend([s("-map"), m]);
        if audio.len() == 1
            && let Some(chain) = audio_filters(sync_avfoundation, pad)
        {
            args.extend([s("-af"), chain]);
        }
        args.extend(separate_track_args(audio, pad));
        // Keep the stream format compatible across pause/resume if a device changes.
        args.extend([
            s("-c:a"),
            s("aac"),
            s("-b:a"),
            s("160k"),
            s("-ar"),
            s(48_000),
            s("-ac"),
            s(2),
        ]);
    }
    let (w, h) = video.size();
    args.extend(encoder.codec_args(w, h, fps));
    args.extend([s("-g"), s(fps * 2)]);
    if video.reads_stdin() {
        args.extend([s("-r"), s(fps)]);
        if pad {
            args.push(s("-shortest"));
        }
    }
    args.extend([
        s("-movflags"),
        s("+frag_keyframe+empty_moov+default_base_moof"),
        s("-f"),
        s("mp4"),
        output.to_string_lossy().into_owned(),
    ]);
    args
}

// Fill the microphone's startup delay with silence so amix and the separate track both
// start on the video timeline, like the native PCM stream.
const ALIGN_AUDIO_START: &str = "aresample=async=1:first_pts=0";

const PAD_AUDIO: &str = "apad,arealtime";

fn audio_filters(align: bool, pad: bool) -> Option<String> {
    let parts: Vec<&str> = [(align, ALIGN_AUDIO_START), (pad, PAD_AUDIO)]
        .into_iter()
        .filter_map(|(on, f)| on.then_some(f))
        .collect();
    (!parts.is_empty()).then(|| parts.join(","))
}

/// With a microphone and the computer's sound, each is also kept on a track of its own after
/// the mix, so the voice can be edited without the other sound. Players play the mix (the
/// only default track); the tracks are named [`MIX_TRACK`], [`MIC_TRACK`] and [`SYSTEM_TRACK`].
fn separate_track_args(audio: &[AudioInput], pad: bool) -> Vec<String> {
    let mic = audio.iter().position(|a| a.kind == AudioKind::Microphone);
    let system = audio.iter().position(|a| a.kind == AudioKind::System);
    let (Some(mic), Some(system)) = (mic, system) else {
        return Vec::new();
    };
    let mut a = Vec::new();
    for (track, (input, name)) in [(mic, MIC_TRACK), (system, SYSTEM_TRACK)]
        .into_iter()
        .enumerate()
    {
        a.extend([s("-map"), format!("{}:a:0", input + 1)]);
        if let Some(chain) = audio_filters(audio[input].device == AudioDevice::AvFoundation, pad) {
            a.extend([format!("-filter:a:{}", track + 1), chain]);
        }
        a.extend([
            format!("-metadata:s:a:{}", track + 1),
            format!("handler_name={name}"),
            format!("-disposition:a:{}", track + 1),
            s(0),
        ]);
    }
    a.extend([
        s("-metadata:s:a:0"),
        format!("handler_name={MIX_TRACK}"),
        s("-disposition:a:0"),
        s("default"),
    ]);
    a
}

/// Joins segments (stream copy) into a regular MP4 with the index up front.
pub(crate) fn concat_args(list_file: &Path, output: &Path) -> Vec<String> {
    vec![
        s("-y"),
        s("-f"),
        s("concat"),
        s("-safe"),
        s("0"),
        s("-i"),
        list_file.to_string_lossy().into_owned(),
        // Every track: the mix and the microphone and system sound on their own.
        s("-map"),
        s("0"),
        s("-c"),
        s("copy"),
        s("-movflags"),
        s("+faststart"),
        output.to_string_lossy().into_owned(),
    ]
}

/// `args` without any `-thread_queue_size <n>`. ffmpeg 9 made it a muxer option, so before
/// an input it stops ffmpeg from starting.
pub(crate) fn without_input_queues(args: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        if arg == "-thread_queue_size" {
            it.next();
        } else {
            out.push(arg);
        }
    }
    out
}

/// Contents of a concat-demuxer list file.
pub(crate) fn concat_list(segments: &[std::path::PathBuf]) -> String {
    segments
        .iter()
        .map(|p| format!("file '{}'\n", p.to_string_lossy().replace('\'', "'\\''")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn x264() -> VideoEncoder {
        VideoEncoder::software()
    }

    fn pulse(kind: AudioKind, source: &str) -> AudioInput {
        AudioInput {
            kind,
            device: AudioDevice::Pulse(source.into()),
        }
    }

    fn pcm(kind: AudioKind, port: u16, rate: u32, channels: u16) -> AudioInput {
        AudioInput {
            kind,
            device: AudioDevice::Pcm {
                port,
                rate,
                channels,
            },
        }
    }

    fn joined(v: &[String]) -> String {
        v.join(" ")
    }

    #[test]
    fn x11grab_region_with_two_audio_sources() {
        let v = VideoInput::X11Grab {
            display: ":0".into(),
            x: 100,
            y: 50,
            width: 641,
            height: 481,
            cursor: true,
        };
        let a = [
            pulse(AudioKind::Microphone, "alsa_input.mic"),
            pulse(AudioKind::System, "@DEFAULT_MONITOR@"),
        ];
        let args = segment_args(&v, &a, &x264(), 30, Path::new("/tmp/o.mp4"));
        let j = joined(&args);
        assert!(
            j.contains("-f x11grab -framerate 30 -draw_mouse 1 -video_size 640x480 -i :0+100,50")
        );
        assert!(j.contains("-f pulse -i alsa_input.mic"));
        assert!(j.contains("-f pulse -i @DEFAULT_MONITOR@"));
        assert!(j.contains("[1:a:0][2:a:0]amix=inputs=2:duration=longest[a]"));
        assert!(j.contains(
            "-map [a] -map 1:a:0 -metadata:s:a:1 handler_name=Microphone -disposition:a:1 0 \
             -map 2:a:0 -metadata:s:a:2 handler_name=System sound -disposition:a:2 0 \
             -metadata:s:a:0 handler_name=Mix -disposition:a:0 default -c:a aac"
        ));
        assert!(j.contains("-c:v libx264 -preset ultrafast -crf 23 -pix_fmt yuv420p"));
        assert!(
            j.contains("-movflags +frag_keyframe+empty_moov+default_base_moof -f mp4 /tmp/o.mp4")
        );
        assert_eq!(args.last().unwrap(), "/tmp/o.mp4");
    }

    #[test]
    fn only_a_microphone_and_the_computer_sound_get_tracks_of_their_own() {
        let mic = pulse(AudioKind::Microphone, "alsa_input.mic");
        let system = pulse(AudioKind::System, "@DEFAULT_MONITOR@");
        let video = VideoInput::RawPipe {
            width: 16,
            height: 16,
            pix_fmt: "bgr0",
            crop: None,
        };
        for source in [&mic, &system] {
            let args = segment_args(
                &video,
                std::slice::from_ref(source),
                &x264(),
                30,
                Path::new("one.mp4"),
            );
            let maps: Vec<&str> = args
                .windows(2)
                .filter(|pair| pair[0] == "-map")
                .map(|pair| pair[1].as_str())
                .collect();
            assert_eq!(maps, ["[v]", "1:a:0"]);
        }
        let both = joined(&separate_track_args(&[system, mic], false));
        assert!(both.starts_with("-map 2:a:0 -metadata:s:a:1 handler_name=Microphone"));
        assert!(
            joined(&concat_args(Path::new("l.txt"), Path::new("o.mp4"))).contains("-map 0 -c copy")
        );
    }

    #[test]
    fn avfoundation_crop_and_mic() {
        let v = VideoInput::AvFoundation {
            screen: 2,
            cursor: false,
            width: 2880,
            height: 1800,
            crop: Some(Crop {
                x: 20,
                y: 40,
                width: 800,
                height: 600,
            }),
        };
        let a = [AudioInput {
            kind: AudioKind::Microphone,
            device: AudioDevice::AvFoundation,
        }];
        let j = joined(&segment_args(&v, &a, &x264(), 60, Path::new("o.mp4")));
        assert!(j.contains(
            "-f avfoundation -framerate 60 -capture_cursor 0 -capture_mouse_clicks 0 \
             -use_wallclock_as_timestamps 1 -i 2:none"
        ));
        assert!(j.contains("[0:v]crop=800:600:20:40,crop=trunc(iw/2)*2:trunc(ih/2)*2[v]"));
        assert!(
            j.contains("-use_wallclock_as_timestamps 1 -isync 0 -f avfoundation -i none:default")
        );
        assert!(j.contains("-map 1:a:0 -af aresample=async=1:first_pts=0"));

        let both = [a[0].clone(), pcm(AudioKind::System, 12345, 48_000, 2)];
        let j = joined(&segment_args(&v, &both, &x264(), 60, Path::new("o.mp4")));
        assert!(j.contains(
            "[1:a:0]aresample=async=1:first_pts=0[mic];[mic][2:a:0]amix=inputs=2:duration=longest"
        ));
        assert!(j.contains("-map 1:a:0 -filter:a:1 aresample=async=1:first_pts=0"));
    }

    #[test]
    fn ddagrab_and_gdigrab() {
        let v = VideoInput::DdaGrab {
            output_idx: 1,
            x: 10,
            y: 20,
            width: 1920,
            height: 1080,
            cursor: true,
        };
        let a = [
            pcm(AudioKind::Microphone, 12345, 44_100, 1),
            pcm(AudioKind::System, 12346, 48_000, 2),
        ];
        let args = segment_args(&v, &a, &x264(), 30, Path::new("o.mp4"));
        let j = joined(&args);
        assert!(j.contains(
            "-f lavfi -i ddagrab=output_idx=1:framerate=30:draw_mouse=1:video_size=1920x1080:offset_x=10:offset_y=20"
        ));
        assert!(j.contains("[0:v]hwdownload,format=bgra,crop="));
        assert!(j.contains("-f f32le -ar 44100 -ac 1 -i tcp://127.0.0.1:12345"));
        assert!(j.contains("-f f32le -ar 48000 -ac 2 -i tcp://127.0.0.1:12346"));
        assert!(j.contains("[1:a:0][2:a:0]amix=inputs=2:duration=longest[a]"));

        let g = VideoInput::GdiGrab {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1080,
            cursor: false,
        };
        let j = joined(&segment_args(&g, &[], &x264(), 25, Path::new("o.mp4")));
        assert!(j.contains("-f gdigrab -framerate 25 -draw_mouse 0 -offset_x -1920 -offset_y 0 -video_size 1920x1080 -i desktop"));
        assert!(!j.contains("-map 1:a"));
    }

    #[test]
    fn every_grabber_can_leave_the_cursor_out() {
        let cases = [
            (
                VideoInput::X11Grab {
                    display: ":1".into(),
                    x: 0,
                    y: 0,
                    width: 640,
                    height: 480,
                    cursor: false,
                },
                "-f x11grab -framerate 30 -draw_mouse 0 ",
            ),
            (
                VideoInput::AvFoundation {
                    screen: 1,
                    cursor: false,
                    width: 640,
                    height: 480,
                    crop: None,
                },
                "-capture_cursor 0 -capture_mouse_clicks 0 -i 1:none",
            ),
            (
                VideoInput::DdaGrab {
                    output_idx: 0,
                    x: 0,
                    y: 0,
                    width: 640,
                    height: 480,
                    cursor: false,
                },
                "ddagrab=output_idx=0:framerate=30:draw_mouse=0:",
            ),
            (
                VideoInput::GdiGrab {
                    x: 0,
                    y: 0,
                    width: 640,
                    height: 480,
                    cursor: false,
                },
                "-f gdigrab -framerate 30 -draw_mouse 0 ",
            ),
        ];
        for (input, expected) in cases {
            let j = joined(&segment_args(&input, &[], &x264(), 30, Path::new("o.mp4")));
            assert!(j.contains(expected), "{j}");
            assert!(
                !j.contains("draw_mouse=1") && !j.contains("-draw_mouse 1"),
                "{j}"
            );
        }
    }

    #[test]
    fn rawpipe_wayland() {
        let v = VideoInput::RawPipe {
            width: 2560,
            height: 1440,
            pix_fmt: "bgr0",
            crop: Some(Crop {
                x: 100,
                y: 100,
                width: 1001,
                height: 701,
            }),
        };
        let j = joined(&segment_args(&v, &[], &x264(), 30, Path::new("o.mp4")));
        assert!(j.contains("-f rawvideo -pix_fmt bgr0 -video_size 2560x1440 -framerate 30 -use_wallclock_as_timestamps 1 -i -"));
        assert!(j.contains("crop=1001:701:100:100,crop=trunc(iw/2)*2:trunc(ih/2)*2"));
        assert!(j.contains("-r 30"));
    }

    #[test]
    fn raw_video_eof_finalizes_both_audio_sources_and_their_mix() {
        record_raw_video_with_audio(false);
    }

    #[test]
    fn raw_video_keeps_recording_after_both_audio_sources_end() {
        record_raw_video_with_audio(true);
    }

    fn record_raw_video_with_audio(end_audio_early: bool) {
        use snaptern_media::process::FfmpegProcess;
        use std::io::Write;
        use std::time::{Duration, Instant};

        if snaptern_media::ffmpeg_path().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("recording.mp4");
        let video = VideoInput::RawPipe {
            width: 16,
            height: 16,
            pix_fmt: "bgr0",
            crop: None,
        };
        let tone = |kind, frequency, duration| AudioInput {
            kind,
            device: AudioDevice::Lavfi(format!(
                "sine=frequency={frequency}:sample_rate=48000{}",
                if end_audio_early {
                    format!(":duration={duration}")
                } else {
                    String::new()
                }
            )),
        };
        let audio = [
            tone(AudioKind::Microphone, 440, 0.75),
            tone(AudioKind::System, 880, 1.0),
        ];
        let args = super::super::for_this_ffmpeg(segment_args(&video, &audio, &x264(), 30, &out));
        let mut ffmpeg = FfmpegProcess::spawn(&args, true).unwrap();
        for _ in 0..42 {
            ffmpeg
                .stdin()
                .unwrap()
                .write_all(&[0; 16 * 16 * 4])
                .unwrap();
            std::thread::sleep(Duration::from_millis(33));
        }
        ffmpeg.close_stdin();
        let deadline = Instant::now() + Duration::from_secs(3);
        while ffmpeg.is_running() {
            assert!(Instant::now() < deadline, "{}", ffmpeg.stderr_tail());
            std::thread::sleep(Duration::from_millis(10));
        }
        ffmpeg.wait().unwrap();

        let info = snaptern_media::probe(&out).unwrap();
        assert_eq!(info.audio_tracks, [MIX_TRACK, MIC_TRACK, SYSTEM_TRACK]);
        let power = |track: usize, frequency: f32, start: f64| {
            let mut reader = snaptern_media::AudioReader::open_track(
                &out,
                track,
                start,
                Some(start + 0.15),
                48_000,
                1,
            )
            .unwrap();
            let mut samples = [0.0; 8192];
            let count = reader.read(&mut samples).unwrap();
            assert!(count >= 4096, "only {count} samples in track {track}");
            let cycle = 2.0 * std::f32::consts::PI * frequency / 48_000.0;
            let (re, im) = samples[..count].iter().enumerate().fold(
                (0.0f32, 0.0f32),
                |(re, im), (i, sample)| {
                    let (sin, cos) = (cycle * i as f32).sin_cos();
                    (re + sample * cos, im + sample * sin)
                },
            );
            re.hypot(im) / count as f32
        };
        assert!(power(0, 440.0, 0.4) > 0.02 && power(0, 880.0, 0.4) > 0.02);
        assert!(power(1, 440.0, 0.4) > 0.04 && power(1, 880.0, 0.4) < 0.005);
        assert!(power(2, 440.0, 0.4) < 0.005 && power(2, 880.0, 0.4) > 0.04);
        if end_audio_early {
            assert!(power(0, 880.0, 0.8) > 0.02 && power(1, 440.0, 0.8) < 0.005);
            for track in 0..3 {
                assert!(power(track, 440.0, 1.15) < 0.005);
                assert!(power(track, 880.0, 1.15) < 0.005);
            }
        }
    }

    #[test]
    fn hardware_encoder_filters_follow_crop() {
        let enc = VideoEncoder {
            name: "h264_vaapi".into(),
            global_args: vec!["-vaapi_device".into(), "/dev/dri/renderD128".into()],
            filter: Some("format=nv12,hwupload".into()),
            codec: vec!["-c:v".into(), "h264_vaapi".into()],
            bitrate: false,
        };
        let v = VideoInput::X11Grab {
            display: ":1".into(),
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
            cursor: true,
        };
        let args = segment_args(&v, &[], &enc, 30, Path::new("o.mp4"));
        let j = joined(&args);
        assert!(
            j.starts_with("-y -stats_period 0.05 -vaapi_device /dev/dri/renderD128 -probesize 32")
        );
        assert!(j.contains("crop=trunc(iw/2)*2:trunc(ih/2)*2,format=nv12,hwupload[v]"));
    }

    #[test]
    fn input_queues_can_be_left_out() {
        let video = VideoInput::X11Grab {
            display: ":0".into(),
            x: 0,
            y: 0,
            width: 640,
            height: 480,
            cursor: true,
        };
        let audio = [pulse(AudioKind::Microphone, "alsa_input.mic")];
        let path = PathBuf::from("/tmp/seg.mp4");
        let full = segment_args(&video, &audio, &x264(), 30, &path);
        assert!(joined(&full).contains("-thread_queue_size 512"));
        let fitted = without_input_queues(full.clone());
        assert!(!fitted.iter().any(|a| a.contains("thread_queue")));
        assert_eq!(fitted.len(), full.len() - 4);
        assert!(joined(&fitted).contains("-f x11grab -framerate 30"));
        assert!(joined(&fitted).contains("-f pulse -i alsa_input.mic"));
    }

    #[test]
    fn concat_list_escapes_quotes() {
        let list = concat_list(&[PathBuf::from("/a/b's.mp4"), PathBuf::from("/c.mp4")]);
        assert_eq!(list, "file '/a/b'\\''s.mp4'\nfile '/c.mp4'\n");
    }
}
