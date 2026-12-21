//! Audio-only ScreenCaptureKit session.
//!
//! * Only `SCStreamOutputType::Audio` is registered — no Screen output, no Microphone output,
//!   and `captureMicrophone` is left at its default (off), so the mic is never touched.
//! * ScreenCaptureKit requires a content filter; a display filter is used but the video
//!   configuration is shrunk to 2×2 px at 1 fps and no video handler is attached.
//! * The system itself delivers 16 kHz mono Float32, which is what speech recognition wants,
//!   so there is no resampling or copying in this process.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate,
    SCStreamOutput, SCStreamOutputType, SCWindow,
};

use super::permissions::SCREEN_DENIED;
use super::speech_api::Recognizer;
use crate::captions::events::{Event, EventSink};

const SAMPLE_RATE: isize = 16_000;
const OP_TIMEOUT: Duration = Duration::from_secs(15);

/// Lets a non-Send native object cross a channel; only used for objects Apple documents as
/// thread-safe and handed over exactly once.
struct SendBox<T>(T);
unsafe impl<T> Send for SendBox<T> {}

struct SinkIvars {
    recognizer: Arc<Recognizer>,
    events: EventSink,
    stopping: AtomicBool,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "LCAudioSink"]
    #[ivars = SinkIvars]
    struct AudioSink;

    unsafe impl NSObjectProtocol for AudioSink {}

    unsafe impl SCStreamOutput for AudioSink {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn stream_did_output(&self, _stream: &SCStream, buffer: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind == SCStreamOutputType::Audio {
                // Runs on our private serial queue; append only enqueues, so it never blocks.
                self.ivars().recognizer.append(buffer);
            }
        }
    }

    unsafe impl SCStreamDelegate for AudioSink {
        #[unsafe(method(stream:didStopWithError:))]
        fn stream_did_stop(&self, _stream: &SCStream, error: &NSError) {
            let ivars = self.ivars();
            if !ivars.stopping.load(Ordering::Acquire) {
                let detail = error.localizedDescription().to_string();
                (ivars.events)(Event::Failed(format!("System audio capture stopped: {detail}")));
            }
        }
    }
);

impl AudioSink {
    fn new(recognizer: Arc<Recognizer>, events: EventSink) -> Retained<Self> {
        let this = Self::alloc().set_ivars(SinkIvars { recognizer, events, stopping: AtomicBool::new(false) });
        unsafe { msg_send![super(this), init] }
    }
}

pub struct Capture {
    stream: Retained<SCStream>,
    sink: Retained<AudioSink>,
    _queue: DispatchRetained<DispatchQueue>,
}

// SAFETY: SCStream is thread-safe; `Capture` is moved between the start worker, the UI-owned
// session and the stop worker, never used concurrently.
unsafe impl Send for Capture {}

impl Capture {
    pub fn start(recognizer: Arc<Recognizer>, events: EventSink) -> Result<Self, String> {
        let display = first_display()?;

        // SAFETY: standard ScreenCaptureKit setup on objects we own.
        let (stream, sink, queue) = unsafe {
            let no_windows: Retained<NSArray<SCWindow>> = NSArray::new();
            let filter = SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                &display,
                &no_windows,
            );

            let config = SCStreamConfiguration::new();
            config.setCapturesAudio(true);
            config.setExcludesCurrentProcessAudio(true);
            config.setSampleRate(SAMPLE_RATE);
            config.setChannelCount(1);
            config.setShowsCursor(false);
            // Minimal video: required to exist, but no frame consumer is attached.
            config.setWidth(2);
            config.setHeight(2);
            config.setMinimumFrameInterval(CMTime::with_seconds(1.0, 1));

            let sink = AudioSink::new(recognizer, events);
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &config,
                Some(ProtocolObject::from_ref(&*sink)),
            );
            let queue = DispatchQueue::new("live-captions.system-audio", None);
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*sink),
                    SCStreamOutputType::Audio,
                    Some(&queue),
                )
                .map_err(|e| format!("Could not attach the audio output: {}", e.localizedDescription()))?;
            (stream, sink, queue)
        };

        let (tx, rx) = mpsc::channel::<Option<String>>();
        let done = RcBlock::new(move |error: *mut NSError| {
            let message = unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string());
            let _ = tx.send(message);
        });
        // SAFETY: the completion block is retained by the framework until it runs.
        unsafe { stream.startCaptureWithCompletionHandler(Some(&done)) };
        match rx.recv_timeout(OP_TIMEOUT) {
            Ok(None) => Ok(Self { stream, sink, _queue: queue }),
            Ok(Some(message)) => Err(capture_error(&message)),
            Err(_) => Err("Timed out starting system audio capture.".into()),
        }
    }

    /// Stops delivery and waits (bounded) for ScreenCaptureKit to confirm.
    pub fn stop(self) {
        self.sink.ivars().stopping.store(true, Ordering::Release);
        let (tx, rx) = mpsc::channel::<()>();
        let done = RcBlock::new(move |_error: *mut NSError| {
            let _ = tx.send(());
        });
        // SAFETY: as in `start`.
        unsafe {
            self.stream.stopCaptureWithCompletionHandler(Some(&done));
            let _ = rx.recv_timeout(OP_TIMEOUT);
            let _ = self.stream.removeStreamOutput_type_error(
                ProtocolObject::from_ref(&*self.sink),
                SCStreamOutputType::Audio,
            );
        }
        // Dropping `self` releases the stream, sink (and its Recognizer ref) and queue.
    }
}

fn first_display() -> Result<Retained<objc2_screen_capture_kit::SCDisplay>, String> {
    let (tx, rx) = mpsc::channel::<Result<SendBox<Retained<SCShareableContent>>, String>>();
    let handler = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        let result = match unsafe { Retained::retain(content) } {
            Some(content) => Ok(SendBox(content)),
            None => Err(unsafe { error.as_ref() }
                .map(|e| e.localizedDescription().to_string())
                .unwrap_or_default()),
        };
        let _ = tx.send(result);
    });
    // SAFETY: the handler block is retained by the framework until it runs.
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler) };
    match rx.recv_timeout(OP_TIMEOUT) {
        Ok(Ok(content)) => unsafe { content.0.displays().firstObject() }
            .ok_or_else(|| "No display found; ScreenCaptureKit needs one to capture system audio.".to_string()),
        Ok(Err(message)) => Err(capture_error(&message)),
        Err(_) => Err("Timed out asking ScreenCaptureKit for shareable content.".into()),
    }
}

fn capture_error(message: &str) -> String {
    let lower = message.to_lowercase();
    if lower.contains("declined") || lower.contains("not authorized") || lower.contains("permission") {
        SCREEN_DENIED.to_string()
    } else {
        format!("System audio capture failed: {message}")
    }
}
