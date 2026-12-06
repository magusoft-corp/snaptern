//! ScreenCaptureKit system audio on macOS 13 and later. FFmpeg still captures the picture.

use super::{AudioKind, PcmPacket, TrackWarnings};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, kAudioFormatFlagIsFloat, kAudioFormatLinearPCM,
};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    CMAudioFormatDescriptionGetStreamBasicDescription, CMClock, CMSampleBuffer, CMTime,
    kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamOutput,
    SCStreamOutputType,
};
use std::mem::MaybeUninit;
use std::ptr::{NonNull, null_mut};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;

define_class!(
    #[unsafe(super(NSObject))]
    #[ivars = SyncSender<PcmPacket>]
    struct AudioOutput;

    unsafe impl NSObjectProtocol for AudioOutput {}

    unsafe impl SCStreamOutput for AudioOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn receive_audio(&self, _: &SCStream, buffer: &CMSampleBuffer, kind: SCStreamOutputType) {
            let now = Instant::now();
            if kind == SCStreamOutputType::Audio && let Some(samples) = pcm(buffer) {
                let age = unsafe {
                    CMClock::host_time_clock().time().seconds()
                        - buffer.presentation_time_stamp().seconds()
                };
                let _ = self.ivars().try_send(PcmPacket::captured(
                    now,
                    Duration::try_from_secs_f64(age).ok(),
                    samples,
                    RATE,
                    CHANNELS,
                ));
            }
        }
    }
);

pub(super) struct Capture {
    _running: Arc<Mutex<Option<RunningStream>>>,
}

struct RunningStream {
    stream: Retained<SCStream>,
    _output: Retained<AudioOutput>,
}

// The stream is started and stopped via asynchronous ScreenCaptureKit methods. Sample
// callbacks run on a serial dispatch queue and access only a thread-safe sender.
unsafe impl Send for RunningStream {}

impl Drop for RunningStream {
    fn drop(&mut self) {
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
}

pub(super) fn start(
    kind: AudioKind,
    sink: SyncSender<PcmPacket>,
    warnings: Arc<TrackWarnings>,
) -> (Capture, u32, u16) {
    debug_assert_eq!(kind, AudioKind::System);
    // macOS may ask for consent. Leave the main thread free while the PCM input supplies silence.
    let running = Arc::new(Mutex::new(None));
    let active = Arc::downgrade(&running);
    let shareable = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            if active.strong_count() == 0 {
                return;
            }
            // ScreenCaptureKit keeps the objects alive for this call.
            let result = unsafe {
                content.as_ref().map_or_else(
                    || Err(error_text(error, "could not list displays")),
                    |content| open(content, sink.clone()),
                )
            };
            match result {
                Ok((stream, output)) => {
                    start_stream(stream, output, active.clone(), Arc::clone(&warnings));
                }
                Err(e) => warnings.report(format_args!("failed to start: {e}")),
            }
        },
    );
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&shareable) };
    (Capture { _running: running }, RATE, CHANNELS)
}

fn start_stream(
    stream: Retained<SCStream>,
    output: Retained<AudioOutput>,
    active: Weak<Mutex<Option<RunningStream>>>,
    warnings: Arc<TrackWarnings>,
) {
    let starting = stream.clone();
    let completion = RcBlock::new(move |error: *mut NSError| {
        if !error.is_null() {
            let e = error_text(error, "could not start ScreenCaptureKit");
            warnings.report(format_args!("failed to start: {e}"));
            return;
        }
        let started = RunningStream {
            stream: starting.clone(),
            _output: output.clone(),
        };
        // If the segment ended during startup, drop the stream here, now that it can be stopped.
        if let Some(active) = active.upgrade() {
            *active.lock().unwrap_or_else(|e| e.into_inner()) = Some(started);
        }
    });
    unsafe { stream.startCaptureWithCompletionHandler(Some(&completion)) };
}

fn error_text(error: *mut NSError, fallback: &str) -> String {
    unsafe { error.as_ref() }.map_or_else(
        || fallback.to_string(),
        |e| e.localizedDescription().to_string(),
    )
}

fn open(
    content: &SCShareableContent,
    sink: SyncSender<PcmPacket>,
) -> Result<(Retained<SCStream>, Retained<AudioOutput>), String> {
    // The filter gives ScreenCaptureKit a display context. Only an audio output is registered.
    unsafe {
        let display = content
            .displays()
            .firstObject()
            .ok_or("no display available")?;
        let filter = SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &display,
            &NSArray::new(),
        );
        let config = SCStreamConfiguration::new();
        config.setWidth(2);
        config.setHeight(2);
        config.setShowsCursor(false);
        config.setMinimumFrameInterval(CMTime::new(1, 1));
        config.setCapturesAudio(true);
        config.setSampleRate(RATE as isize);
        config.setChannelCount(CHANNELS as isize);
        let stream = SCStream::initWithFilter_configuration_delegate(
            SCStream::alloc(),
            &filter,
            &config,
            None,
        );
        let output: Retained<AudioOutput> =
            msg_send![super(AudioOutput::alloc().set_ivars(sink)), init];
        let queue = DispatchQueue::new("com.magusoft.snaptern.system-audio", None);
        stream
            .addStreamOutput_type_sampleHandlerQueue_error(
                ProtocolObject::from_ref(&*output),
                SCStreamOutputType::Audio,
                Some(&queue),
            )
            .map_err(|e| e.localizedDescription().to_string())?;
        Ok((stream, output))
    }
}

fn pcm(sample: &CMSampleBuffer) -> Option<Vec<f32>> {
    // AudioBufferList has a variable-length trailing array with either one interleaved
    // buffer or two single-channel buffers for our stereo configuration.
    #[repr(C)]
    struct StereoBuffers {
        count: u32,
        buffers: [AudioBuffer; CHANNELS as usize],
    }

    unsafe {
        let format = sample.format_description()?;
        let format = CMAudioFormatDescriptionGetStreamBasicDescription(&format).as_ref()?;
        if format.mFormatID != kAudioFormatLinearPCM
            || format.mFormatFlags & kAudioFormatFlagIsFloat == 0
            || format.mBitsPerChannel != 32
            || format.mChannelsPerFrame != u32::from(CHANNELS)
        {
            return None;
        }
        let mut list = MaybeUninit::<StereoBuffers>::zeroed();
        let mut block = null_mut();
        let status = sample.audio_buffer_list_with_retained_block_buffer(
            null_mut(),
            list.as_mut_ptr().cast::<AudioBufferList>(),
            size_of::<StereoBuffers>(),
            None,
            None,
            kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
            &mut block,
        );
        // CoreMedia returns a retained object that backs the pointers in the list.
        let _block = CFRetained::from_raw(NonNull::new(block)?);
        let list = list.assume_init();
        if status != 0 {
            return None;
        }
        fn samples(buffer: &AudioBuffer) -> Option<&[f32]> {
            let data = NonNull::new(buffer.mData.cast::<f32>())?;
            if !data.is_aligned() {
                return None;
            }
            Some(unsafe {
                std::slice::from_raw_parts(
                    data.as_ptr(),
                    buffer.mDataByteSize as usize / size_of::<f32>(),
                )
            })
        }
        match list.count {
            1 => Some(samples(&list.buffers[0])?.to_vec()),
            2 => Some(
                samples(&list.buffers[0])?
                    .iter()
                    .zip(samples(&list.buffers[1])?)
                    .flat_map(|(&left, &right)| [left, right])
                    .collect(),
            ),
            _ => None,
        }
    }
}
