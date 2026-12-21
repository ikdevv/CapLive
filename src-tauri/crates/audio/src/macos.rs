//! ScreenCaptureKit system-audio capture (macOS 13+).
//!
//! ScreenCaptureKit requires a display content filter even for audio, but only
//! an *audio* stream output is registered: no video frame is ever delivered to
//! this process. The video side is shrunk to 2×2 at 1 fps to keep it idle.

use std::ptr::{self, NonNull};
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass};
use objc2_core_audio_types::{AudioBuffer, AudioBufferList};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    CMAudioFormatDescriptionGetStreamBasicDescription, CMBlockBuffer, CMSampleBuffer, CMTime,
};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate,
    SCStreamOutput, SCStreamOutputType,
};

use crate::{ActiveCapture, CaptureError, CaptureEvent, CaptureHandler, Resampler, SAMPLE_RATE};

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

const SYSTEM_TIMEOUT: Duration = Duration::from_secs(10);
/// `SCStreamErrorUserDeclined`.
const ERROR_USER_DECLINED: isize = -3801;
const FORMAT_FLAG_IS_FLOAT: u32 = 1 << 0;
const FORMAT_FLAG_IS_NON_INTERLEAVED: u32 = 1 << 5;
/// Room for more channels than the two ScreenCaptureKit can deliver.
const MAX_BUFFERS: usize = 8;

struct OutputState {
    handler: CaptureHandler,
    resampler: Mutex<Resampler>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and `StreamOutput`
    // does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = OutputState]
    struct StreamOutput;

    unsafe impl NSObjectProtocol for StreamOutput {}

    unsafe impl SCStreamOutput for StreamOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, _stream: &SCStream, buffer: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind != SCStreamOutputType::Audio {
                return;
            }
            // SAFETY: `buffer` is a live sample buffer for this callback.
            if let Some((mono, rate)) = unsafe { read_mono(buffer) } {
                let samples = match self.ivars().resampler.lock() {
                    Ok(mut resampler) => {
                        if resampler.input_rate() != rate {
                            *resampler = Resampler::new(rate);
                        }
                        resampler.process(&mono)
                    }
                    Err(_) => return,
                };
                (self.ivars().handler)(CaptureEvent::Audio(samples));
            }
        }
    }

    unsafe impl SCStreamDelegate for StreamOutput {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, error: &NSError) {
            (self.ivars().handler)(CaptureEvent::Stopped(error.localizedDescription().to_string()));
        }
    }
);

impl StreamOutput {
    fn new(handler: CaptureHandler) -> Retained<Self> {
        let this = Self::alloc().set_ivars(OutputState {
            handler,
            resampler: Mutex::new(Resampler::new(SAMPLE_RATE)),
        });
        // SAFETY: plain NSObject initialiser.
        unsafe { msg_send![super(this), init] }
    }
}

/// Copies the PCM out of an audio sample buffer and downmixes it to mono.
///
/// # Safety
/// `buffer` must be a valid sample buffer.
unsafe fn read_mono(buffer: &CMSampleBuffer) -> Option<(Vec<f32>, u32)> {
    if !buffer.is_valid() || !buffer.data_is_ready() {
        return None;
    }
    let format = buffer.format_description()?;
    let description = CMAudioFormatDescriptionGetStreamBasicDescription(&format).as_ref()?;
    if description.mFormatFlags & FORMAT_FLAG_IS_FLOAT == 0 || description.mBitsPerChannel != 32 {
        return None;
    }

    #[repr(C)]
    struct BufferList {
        list: AudioBufferList,
        _extra: [AudioBuffer; MAX_BUFFERS - 1],
    }
    let mut storage: BufferList = std::mem::zeroed();
    let mut block: *mut CMBlockBuffer = ptr::null_mut();
    let status = buffer.audio_buffer_list_with_retained_block_buffer(
        ptr::null_mut(),
        ptr::addr_of_mut!(storage).cast::<AudioBufferList>(),
        std::mem::size_of::<BufferList>(),
        None,
        None,
        0,
        &mut block,
    );
    if status != 0 {
        return None;
    }
    // Owns the +1 reference; keeps the sample memory alive until we return.
    let _block = NonNull::new(block).map(|block| CFRetained::from_raw(block));

    let count = (storage.list.mNumberBuffers as usize).min(MAX_BUFFERS);
    let first = ptr::addr_of!(storage).cast::<u8>().add(std::mem::offset_of!(AudioBufferList, mBuffers));
    let buffers = std::slice::from_raw_parts(first.cast::<AudioBuffer>(), count);

    let interleaved = description.mFormatFlags & FORMAT_FLAG_IS_NON_INTERLEAVED == 0;
    let mut mono: Vec<f32> = Vec::new();
    let mut channels = 0usize;
    for audio in buffers {
        if audio.mData.is_null() {
            continue;
        }
        let samples = std::slice::from_raw_parts(
            audio.mData.cast::<f32>(),
            audio.mDataByteSize as usize / std::mem::size_of::<f32>(),
        );
        let width = if interleaved { audio.mNumberChannels.max(1) as usize } else { 1 };
        mono.resize(mono.len().max(samples.len() / width), 0.0);
        for (out, frame) in mono.iter_mut().zip(samples.chunks_exact(width)) {
            *out += frame.iter().sum::<f32>();
        }
        channels += width;
    }
    if channels == 0 {
        return None;
    }
    for sample in &mut mono {
        *sample /= channels as f32;
    }
    Some((mono, description.mSampleRate as u32))
}

fn capture_error(error: &NSError) -> CaptureError {
    if error.code() == ERROR_USER_DECLINED {
        CaptureError::PermissionDenied
    } else {
        CaptureError::Failed(error.localizedDescription().to_string())
    }
}

/// Moves a ScreenCaptureKit object from a completion queue to the caller.
struct SendRetained<T>(Retained<T>);
// SAFETY: only used to hand over an immutable snapshot object exactly once.
unsafe impl<T> Send for SendRetained<T> {}

fn shareable_content() -> Result<Retained<SCShareableContent>, CaptureError> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let block = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        // SAFETY: the pointers are valid (or null) for the duration of the call.
        let result = unsafe {
            match Retained::retain(content) {
                Some(content) => Ok(SendRetained(content)),
                None => Err(error.as_ref().map_or_else(
                    || CaptureError::Failed("no shareable content".into()),
                    capture_error,
                )),
            }
        };
        let _ = sender.send(result);
    });
    // SAFETY: the block matches the expected signature and is copied by the OS.
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&block) };
    receiver
        .recv_timeout(SYSTEM_TIMEOUT)
        .map_err(|_| CaptureError::Failed("timed out waiting for macOS".into()))?
        .map(|content| content.0)
}

/// Runs a start/stop call and waits for its completion handler.
fn wait_for(call: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>)) -> Result<(), CaptureError> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let block = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: valid or null for the duration of the call.
        let result = unsafe { error.as_ref() }.map_or(Ok(()), |error| Err(capture_error(error)));
        let _ = sender.send(result);
    });
    call(&block);
    receiver
        .recv_timeout(SYSTEM_TIMEOUT)
        .map_err(|_| CaptureError::Failed("timed out waiting for macOS".into()))?
}

struct MacCapture {
    stream: Retained<SCStream>,
    output: Retained<StreamOutput>,
    _queue: DispatchRetained<DispatchQueue>,
    running: bool,
}

// SAFETY: SCStream may be controlled from any thread, and all access goes
// through `&mut self`. The output object's state is `Send + Sync`.
unsafe impl Send for MacCapture {}

impl ActiveCapture for MacCapture {
    fn stop(&mut self) -> Result<(), CaptureError> {
        if !std::mem::take(&mut self.running) {
            return Ok(());
        }
        // SAFETY: stream and output are live; the output was added in `start`.
        unsafe {
            let _ = self.stream.removeStreamOutput_type_error(
                ProtocolObject::from_ref(&*self.output),
                SCStreamOutputType::Audio,
            );
            wait_for(|done| self.stream.stopCaptureWithCompletionHandler(Some(done)))
        }
    }
}

impl Drop for MacCapture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

pub fn start(handler: CaptureHandler) -> Result<Box<dyn ActiveCapture>, CaptureError> {
    // SAFETY: argument-less CoreGraphics permission calls.
    if unsafe { !CGPreflightScreenCaptureAccess() && !CGRequestScreenCaptureAccess() } {
        return Err(CaptureError::PermissionDenied);
    }

    let content = shareable_content()?;
    // SAFETY: standard ScreenCaptureKit setup with correctly typed arguments.
    unsafe {
        let display = content
            .displays()
            .firstObject()
            .ok_or_else(|| CaptureError::Failed("no display available".into()))?;
        let filter = SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &display,
            &NSArray::new(),
        );

        let configuration = SCStreamConfiguration::new();
        configuration.setCapturesAudio(true);
        configuration.setExcludesCurrentProcessAudio(true);
        configuration.setSampleRate(SAMPLE_RATE as isize);
        configuration.setChannelCount(1);
        configuration.setWidth(2);
        configuration.setHeight(2);
        configuration.setMinimumFrameInterval(CMTime::new(1, 1));
        configuration.setShowsCursor(false);

        let output = StreamOutput::new(handler);
        let stream = SCStream::initWithFilter_configuration_delegate(
            SCStream::alloc(),
            &filter,
            &configuration,
            Some(ProtocolObject::from_ref(&*output)),
        );
        let queue = DispatchQueue::new("live-captions.audio", None);
        stream
            .addStreamOutput_type_sampleHandlerQueue_error(
                ProtocolObject::from_ref(&*output),
                SCStreamOutputType::Audio,
                Some(&queue),
            )
            .map_err(|error| capture_error(&error))?;

        wait_for(|done| stream.startCaptureWithCompletionHandler(Some(done)))?;
        Ok(Box::new(MacCapture { stream, output, _queue: queue, running: true }))
    }
}
