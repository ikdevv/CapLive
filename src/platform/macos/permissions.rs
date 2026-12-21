//! TCC permissions. Exactly two are needed, and the microphone is not one of them:
//!  * Screen & System Audio Recording — required by ScreenCaptureKit, even audio-only.
//!  * Speech Recognition — required by SFSpeechRecognizer.

use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2_speech::{SFSpeechRecognizer, SFSpeechRecognizerAuthorizationStatus};

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

pub const SCREEN_DENIED: &str = "Screen & System Audio Recording access is required to hear system audio \
(no video is captured). Allow it in System Settings → Privacy & Security → Screen & System Audio Recording, \
then restart Live Captions.";

/// Shows the system prompt the first time. macOS only applies a fresh grant to a new process,
/// so a `false` here means "grant it, then relaunch".
pub fn ensure_screen_capture_access() -> Result<(), String> {
    // SAFETY: plain C functions without preconditions.
    unsafe {
        if CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess() {
            Ok(())
        } else {
            Err(SCREEN_DENIED.into())
        }
    }
}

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
