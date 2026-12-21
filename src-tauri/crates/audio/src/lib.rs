//! System-audio capture behind a platform-independent interface.
//!
//! Only *system output* audio is ever captured. No implementation may open a
//! microphone, and platforms without support must say so instead of falling
//! back to another source.

mod resample;

pub use resample::Resampler;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;

#[cfg(not(target_os = "macos"))]
#[path = "unsupported.rs"]
mod platform;

/// Sample rate of every [`CaptureEvent::Audio`] buffer (mono `f32`).
pub const SAMPLE_RATE: u32 = 16_000;

#[derive(Debug)]
pub enum CaptureEvent {
    /// Mono PCM at [`SAMPLE_RATE`].
    Audio(Vec<f32>),
    /// The stream stopped on its own; no more audio will arrive.
    Stopped(String),
}

/// Called from a capture thread. Must return quickly and never block.
pub type CaptureHandler = Box<dyn Fn(CaptureEvent) + Send + Sync + 'static>;

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("System audio capture is only available on macOS 13 or later. This platform is not supported, and the microphone is never used as a substitute.")]
    Unsupported,
    #[error("Live Captions is not allowed to capture system audio. Enable it in System Settings → Privacy & Security → Screen & System Audio Recording, then quit and reopen the app.")]
    PermissionDenied,
    #[error("System audio capture failed: {0}")]
    Failed(String),
}

/// A running capture. Dropping it stops the capture.
pub trait ActiveCapture: Send {
    fn stop(&mut self) -> Result<(), CaptureError>;
}

/// Whether this build can capture system audio at all.
pub const fn is_supported() -> bool {
    cfg!(target_os = "macos")
}

/// Starts capturing system audio. Blocks while the OS sets up the stream, so
/// call it from a worker thread, never the UI thread.
pub fn start_system_capture(handler: CaptureHandler) -> Result<Box<dyn ActiveCapture>, CaptureError> {
    platform::start(handler)
}
