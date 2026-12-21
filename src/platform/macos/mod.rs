//! macOS 26+ pipeline: Core Audio system tap → SFSpeechRecognizer (on-device).
//!
//! Audio path:
//!   global mono process tap → AVAudioPCMBuffer (one copy) → appendAudioPCMBuffer
//!
//! Why SFSpeechRecognizer and not SpeechAnalyzer: see README ("Feasibility findings").

mod permissions;
mod audio_tap;
mod diag;
mod speech_api;
mod window;

use crate::captions::events::EventSink;

pub use window::make_window_floating;

pub use diag::summary as diagnostics;
pub use speech_api::next_task_floor;

/// A running capture + recognition pipeline.
pub struct Session {
    // Field order matters for drop: stop capture before tearing down recognition.
    capture: Option<audio_tap::Capture>,
    speech: Option<std::sync::Arc<speech_api::Recognizer>>,
}

// SAFETY: the wrapped Objective-C objects (Core Audio objects, SFSpeech*) are documented as usable from
// any thread; they are only ever driven from one place at a time (start worker → UI-owned
// `Phase` → stop worker), never concurrently.
unsafe impl Send for Session {}

pub fn start_session(sink: EventSink) -> Result<Session, String> {
    diag::reset();
    permissions::ensure_speech_access()?;

    let speech = speech_api::Recognizer::start(sink.clone())?;
    let capture = match audio_tap::Capture::start(speech.clone(), sink) {
        Ok(c) => c,
        Err(e) => {
            speech.stop(false);
            return Err(e);
        }
    };
    Ok(Session { capture: Some(capture), speech: Some(speech) })
}

impl Session {
    /// Ends the current recognition task and begins a fresh one (used by "Clear").
    pub fn restart_recognition(&self) {
        if let Some(s) = &self.speech {
            s.rotate();
        }
    }

    /// Stops capture, then recognition. With `flush`, the last words are finalized and still
    /// delivered; otherwise everything is cancelled immediately.
    pub fn stop(mut self, flush: bool) {
        self.shutdown(flush);
    }

    fn shutdown(&mut self, flush: bool) {
        if let Some(capture) = self.capture.take() {
            capture.stop();
        }
        if let Some(speech) = self.speech.take() {
            speech.stop(flush);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shutdown(false);
    }
}
