Eighth beta: fixes captions being cut off at the bottom edge — the newest caption now stays pinned to the bottom and the view auto-scrolls as text arrives. Otherwise unchanged from v0.0.7beta. Still untested end-to-end on a Mac.

**Beta: the macOS capture and speech pipeline compiles and links on macOS 26 in CI but has not been run end-to-end on a real Mac yet.** Expect rough edges and please report what you see.

- System audio only via a Core Audio tap, so only the "System Audio Recording Only" permission (no screen access); the microphone is never used.
- Apple's on-device `SFSpeechRecognizer` (offline once your language's Dictation model is installed). `SpeechAnalyzer` is Swift-only and not reachable from Rust; see the README.
- One always-on-top caption panel shown at launch, with play/pause and settings icons; settings (text size, clear captions) open in a second window.

**Requirements:** macOS 26+, Apple Silicon. The language model must be downloaded once in System Settings → Keyboard → Dictation.

**Install:** unzip, then run `xattr -cr "CapLive.app"` (the app is ad-hoc signed, not notarized) and open it. Grant System Audio Recording and Speech Recognition when asked.
