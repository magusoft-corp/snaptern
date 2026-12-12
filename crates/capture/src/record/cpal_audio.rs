//! The default input device for narration (CoreAudio on macOS, WASAPI on Windows) and, on
//! Windows, the default output in loopback mode for the computer's sound.

use super::{AudioKind, PcmPacket, TrackWarnings};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use std::sync::Arc;
use std::sync::mpsc::SyncSender;
use std::time::Instant;

pub(super) type Capture = cpal::Stream;

// A working microphone always picks up some noise. This long a run of exact zeros means the
// system hands us silence, usually because the app may not use the microphone.
const SILENCE_WARNING_SECS: u32 = 3;

#[cfg(target_os = "macos")]
const MIC_PERMISSION: &str = "System Settings > Privacy & Security > Microphone";
#[cfg(target_os = "windows")]
const MIC_PERMISSION: &str = "Settings > Privacy & security > Microphone";

pub(super) fn start(
    kind: AudioKind,
    sink: SyncSender<PcmPacket>,
    warnings: Arc<TrackWarnings>,
) -> Result<(Capture, u32, u16), String> {
    let host = cpal::default_host();
    let device = match kind {
        AudioKind::Microphone => host.default_input_device(),
        AudioKind::System => host.default_output_device(),
    }
    .ok_or("no default audio device")?;
    let supported = match kind {
        AudioKind::Microphone => device.default_input_config(),
        AudioKind::System => device.default_output_config(),
    }
    .map_err(|e| e.to_string())?;
    let format = supported.sample_format();
    let config = supported.config();
    let silence = (kind == AudioKind::Microphone).then(|| SilenceCheck {
        frames_left: u64::from(config.sample_rate) * u64::from(SILENCE_WARNING_SECS),
        warnings,
    });
    let stream = match format {
        SampleFormat::F32 => input::<f32>(&device, &config, sink, silence),
        SampleFormat::I16 => input::<i16>(&device, &config, sink, silence),
        SampleFormat::I24 => input::<cpal::I24>(&device, &config, sink, silence),
        SampleFormat::I32 => input::<i32>(&device, &config, sink, silence),
        SampleFormat::U16 => input::<u16>(&device, &config, sink, silence),
        _ => return Err(format!("unsupported {format} audio format")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, config.sample_rate, config.channels))
}

/// Warns once if the first seconds of the microphone are all exact zeros.
struct SilenceCheck {
    frames_left: u64,
    warnings: Arc<TrackWarnings>,
}

impl SilenceCheck {
    /// Returns false once the check is over.
    fn feed(&mut self, samples: &[f32], channels: u16) -> bool {
        if samples.iter().any(|&s| s != 0.0) {
            return false;
        }
        let frames = (samples.len() / usize::from(channels.max(1))) as u64;
        self.frames_left = self.frames_left.saturating_sub(frames);
        if self.frames_left > 0 {
            return true;
        }
        self.warnings.report(format_args!(
            "is silent: allow Snaptern to use the microphone in {MIC_PERMISSION}"
        ));
        false
    }
}

fn input<T: SizedSample>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    sink: SyncSender<PcmPacket>,
    mut silence: Option<SilenceCheck>,
) -> Result<cpal::Stream, cpal::Error>
where
    f32: FromSample<T>,
{
    // CPAL uses WASAPI loopback when building an input stream on an output endpoint.
    let config = *config;
    device.build_input_stream(
        config,
        move |samples: &[T], info| {
            let now = Instant::now();
            let timestamp = info.timestamp();
            let age = timestamp.callback.checked_duration_since(timestamp.capture);
            let samples: Vec<f32> = samples.iter().copied().map(f32::from_sample_).collect();
            if silence
                .as_mut()
                .is_some_and(|check| !check.feed(&samples, config.channels))
            {
                silence = None;
            }
            let _ = sink.try_send(PcmPacket::captured(
                now,
                age,
                samples,
                config.sample_rate,
                config.channels,
            ));
        },
        |e| log::warn!("audio recording: {e}"),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;

    fn check(rate: u64) -> (SilenceCheck, Arc<TrackWarnings>) {
        let warnings = Arc::new(TrackWarnings {
            kind: AudioKind::Microphone,
            finishing: AtomicBool::new(false),
            pending: Mutex::new(Vec::new()),
        });
        let check = SilenceCheck {
            frames_left: rate * u64::from(SILENCE_WARNING_SECS),
            warnings: Arc::clone(&warnings),
        };
        (check, warnings)
    }

    fn pending(warnings: &TrackWarnings) -> Vec<String> {
        warnings.pending.lock().unwrap().clone()
    }

    #[test]
    fn a_silent_microphone_is_reported_once() {
        let (mut check, warnings) = check(100);
        let zeros = [0.0; 100];
        assert!(check.feed(&zeros, 2));
        assert!(check.feed(&zeros, 2));
        assert!(check.feed(&zeros, 2));
        assert!(check.feed(&zeros, 2));
        assert!(check.feed(&zeros, 2));
        assert!(pending(&warnings).is_empty());
        assert!(!check.feed(&zeros, 2));
        let reported = pending(&warnings);
        assert_eq!(reported.len(), 1);
        assert!(reported[0].starts_with("microphone audio is silent: allow Snaptern"));
    }

    #[test]
    fn any_signal_ends_the_check_without_a_warning() {
        let (mut check, warnings) = check(100);
        assert!(check.feed(&[0.0; 200], 1));
        let mut quiet = [0.0; 200];
        quiet[150] = 1e-6;
        assert!(!check.feed(&quiet, 1));
        assert!(pending(&warnings).is_empty());
    }
}
