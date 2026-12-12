//! The default WASAPI input for narration and the default output in loopback mode.

use super::{AudioKind, PcmPacket};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use std::sync::mpsc::SyncSender;
use std::time::Instant;

pub(super) type Capture = cpal::Stream;

pub(super) fn start(
    kind: AudioKind,
    sink: SyncSender<PcmPacket>,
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
    let stream = match format {
        SampleFormat::F32 => input::<f32>(&device, &config, sink),
        SampleFormat::I16 => input::<i16>(&device, &config, sink),
        SampleFormat::I24 => input::<cpal::I24>(&device, &config, sink),
        SampleFormat::I32 => input::<i32>(&device, &config, sink),
        SampleFormat::U16 => input::<u16>(&device, &config, sink),
        _ => return Err(format!("unsupported {format} audio format")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, config.sample_rate, config.channels))
}

fn input<T: SizedSample>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    sink: SyncSender<PcmPacket>,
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
            let _ = sink.try_send(PcmPacket::captured(
                now,
                age,
                samples.iter().copied().map(f32::from_sample_).collect(),
                config.sample_rate,
                config.channels,
            ));
        },
        |e| log::warn!("WASAPI recording: {e}"),
        None,
    )
}
