//! TCC permissions. Exactly two are needed; the microphone and the screen are not among them:
//!  * System Audio Recording Only — prompted by macOS itself when the Core Audio tap starts
//!    (there is no public API to pre-check it; `audio_tap` reports silence instead).
//!  * Speech Recognition — requested here, required by SFSpeechRecognizer.

use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2_speech::{SFSpeechRecognizer, SFSpeechRecognizerAuthorizationStatus};

pub fn ensure_speech_access() -> Result<(), String> {
    // SAFETY: class method without preconditions.
    let status = unsafe { SFSpeechRecognizer::authorizationStatus() };
    if status == SFSpeechRecognizerAuthorizationStatus::Authorized {
        return Ok(());
    }
    if status == SFSpeechRecognizerAuthorizationStatus::NotDetermined {
        let (tx, rx) = mpsc::channel();
        let handler = RcBlock::new(move |s: SFSpeechRecognizerAuthorizationStatus| {
            let _ = tx.send(s);
        });
        // SAFETY: the block is copied by the framework; it only sends on a channel.
        unsafe { SFSpeechRecognizer::requestAuthorization(&handler) };
        if let Ok(s) = rx.recv_timeout(Duration::from_secs(120)) {
            if s == SFSpeechRecognizerAuthorizationStatus::Authorized {
                return Ok(());
            }
        }
    }
    Err("Speech Recognition access is required to caption audio on this Mac (it runs on-device; \
nothing is uploaded). Allow it in System Settings → Privacy & Security → Speech Recognition."
        .into())
}
