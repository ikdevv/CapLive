//! Local, incremental speech-to-text over a rolling audio window.

mod streaming;
#[cfg(feature = "whisper")]
mod whisper;

pub use streaming::{CaptionEvent, Streamer, StreamingConfig};
#[cfg(feature = "whisper")]
pub use whisper::WhisperRecognizer;

/// Sample rate the recognizer expects (mono `f32`).
pub const SAMPLE_RATE: usize = 16_000;

/// One recognized word, timed relative to the start of the audio passed in.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

pub trait Recognizer {
    fn transcribe(&mut self, samples: &[f32]) -> Result<Vec<Word>, String>;
}
