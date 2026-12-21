Third beta: the app is now named CapLive (bundle `CapLive.app`, new bundle ID, so macOS will ask for permissions again). Pipeline code is unchanged from v0.0.2beta.

**Beta: the macOS capture and speech pipeline compiles and links on macOS 26 in CI but has not been run end-to-end on a real Mac yet.** Expect rough edges and please report what you see.

- System audio only (ScreenCaptureKit); the microphone is never used.
- Apple's on-device `SFSpeechRecognizer` (offline once your language's Dictation model is installed). `SpeechAnalyzer` is Swift-only and not reachable from Rust; see the README.
- Main window plus an always-on-top floating captions window.

**Requirements:** macOS 26+, Apple Silicon. The language model must be downloaded once in System Settings → Keyboard → Dictation.

**Install:** unzip, then run `xattr -cr "CapLive.app"` (the app is ad-hoc signed, not notarized) and open it. Grant Screen & System Audio Recording and Speech Recognition when asked, then relaunch.
