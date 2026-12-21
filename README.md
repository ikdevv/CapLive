# Live Captions

A small, fully offline macOS app that shows live captions for **whatever your Mac is playing**,
for people who are deaf or hard of hearing.

* **Rust + Slint** — no WebView, no JavaScript, no Swift/Objective-C source files.
* **ScreenCaptureKit** captures *system audio only* (never the microphone, no video frames used).
* **Apple's on-device speech recognition** transcribes it. No third-party model, no cloud.
* Requires **macOS 26 or newer**.

> **Status:** the macOS code compiles against the real bindings (`cargo check --target
> aarch64-apple-darwin`) and the caption logic is unit-tested, but it has **not yet been run on a
> Mac**. Phases 3–6 of the plan (audio validation, offline verification, profiling, long-session
> soak) must be done on a real macOS 26 machine. See [Validation checklist](#validation-checklist).

## Feasibility findings (read this first)

The brief asked for `SpeechAnalyzer` / `SpeechTranscriber`. Result of the investigation:

| API | Reachable from Rust without Swift? | Why |
|---|---|---|
| ScreenCaptureKit (`SCStream`, `SCStreamConfiguration`, `SCStreamOutput`) | **Yes** | Objective-C API; complete bindings in `objc2-screen-capture-kit`. Audio-only capture, 16 kHz mono, async delivery on our own queue. |
| `SpeechAnalyzer`, `SpeechTranscriber` (macOS 26) | **No** | Swift-only: async/await, actors, Swift structs/`AsyncSequence`. They are not exposed in Apple's Objective-C headers, so they are not in the `objc2-speech` bindings (we grepped the generated sources: no match) and are unreachable through the Objective-C runtime. Calling them needs Swift code or a Swift-built shim — both prohibited. |
| `SFSpeechRecognizer` (+ `SFSpeechAudioBufferRecognitionRequest`) | **Yes** | Objective-C API, fully bound in `objc2-speech`. |

Per the brief, no Swift, cloud service or third-party engine was substituted. The app uses
**`SFSpeechRecognizer` with `requiresOnDeviceRecognition = true`**, which is the only native
route available from pure Rust. Evaluation:

* **Offline guarantee** — with `requiresOnDeviceRecognition` the framework must not use Apple's
  servers; if the on-device model for the language is missing, the app **refuses to start** and
  explains how to install it rather than falling back to the network.
* **Streaming** — good: `shouldReportPartialResults` gives cumulative partial results and a
  final result; `appendAudioSampleBuffer` accepts ScreenCaptureKit's `CMSampleBuffer` directly,
  so no audio is copied or converted by us.
* **macOS 26 compatibility** — `SFSpeechRecognizer` is not deprecated and keeps working on 26,
  but it is the *older* engine: accuracy and latency are generally below `SpeechAnalyzer`.
* **Limits** — one language (the system language); recognition tasks are time-limited, so the app
  rotates tasks (see below); silence ends a task; no word-level volatile/finalized ranges like
  `SpeechTranscriber` provides.

**Recommended alternatives if this is not accurate enough** (each needs a decision from you):
1. Keep Rust UI/capture and add a *tiny* Swift static library exposing `SpeechAnalyzer` over a C
   ABI (violates the "no Swift source" rule, but is the supported way to reach the new API).
2. Wait for/contribute Objective-C-visible wrappers — Apple has not announced any.
3. Ship a third-party on-device engine (Whisper.cpp etc.) — also prohibited by the brief.

## Architecture

```
ScreenCaptureKit (system audio, 16 kHz mono Float32, private serial queue)
        │  CMSampleBuffer  (no copies)
        ▼
SFSpeechAudioBufferRecognitionRequest ──► on-device recognizer
        │  result blocks (partial / final, tagged with task id)
        ▼
EventSink ─► CaptionManager (Mutex) ─► one coalesced refresh ─► Slint UI thread
                                                        ├─ MainWindow
                                                        └─ FloatingWindow (always on top)
```

```
ui/                      Slint only: main.slint, floating.slint, components/*
src/main.rs, app.rs      window wiring, Start/Stop/Clear state machine (Idle→Starting→Running→Stopping)
src/captions/            platform-neutral: events + CaptionManager (unit-tested)
src/platform/macos/      screen_capture.rs  SCStream audio-only session
                         speech_api.rs      SFSpeechRecognizer task rotation
                         permissions.rs     Screen Recording + Speech authorization
                         window.rs          NSWindow level / all Spaces for the floating window
src/platform/unsupported.rs   non-macOS: returns an honest error, never fakes capture
resources/Info.plist     usage strings, LSMinimumSystemVersion 26.0
scripts/bundle.sh        builds "Live Captions.app" (ad-hoc signed)
```

Deviations from the suggested layout: no `audio/` buffer module (ScreenCaptureKit buffers go
straight into the recognizer — a copy/queue would only add latency and memory), no `commands/`
(there is no IPC layer), and `speech/` + `audio/` are folded into `platform/macos/` because
everything in them is macOS-specific.

**Caption correctness.** Each recognition task has an increasing id. A *partial* replaces the
previous partial of the same task; a *final* removes it and is appended permanently. Partials
are always listed after finals in id order, so a late final from a rotated task can't reorder
or duplicate text. Tasks rotate on final/error/Clear, at the first pause after 45 s, and
forcibly at 55 s. Clear raises an id floor so the running task's cumulative partial can't bring
cleared text back. At most 200 finalized lines are kept in memory.

**Lifecycle.** Start/Stop run on worker threads (native completion handlers block); a phase
machine refuses Start while Starting/Running/Stopping, so sessions cannot overlap. Stop ends
capture, then recognition, and flushes the last words. Closing the window stops the session
and releases the stream, queue and recognizer. If the system stops capture, the UI shows the
error and tears down.

## Technology stack

Rust 2021, [Slint](https://slint.dev) (winit backend, **software renderer** — no GPU context, low idle
cost), `objc2` + `objc2-screen-capture-kit` / `objc2-speech` / `objc2-core-media` /
`objc2-app-kit` / `block2` / `dispatch2`. No async runtime, no other dependencies.

## Build

### macOS (target platform)

Requirements: macOS 26+, **Xcode 26 command-line tools/SDK** (so ScreenCaptureKit and Speech link
and the OS reports its real version), Rust stable (`rustup`).

```sh
cargo run --release          # quick run; permissions are attributed to your terminal app
scripts/bundle.sh            # builds target/release/Live Captions.app (recommended)
open "target/release/Live Captions.app"
```

`build.rs` embeds `resources/Info.plist` into the binary so even `cargo run` has the Speech
usage string (macOS aborts a process that uses Speech Recognition without one).

### Linux (UI development only)

You can build and iterate on the Slint UI and run the caption-manager tests. Capture is **not**
emulated: pressing Start shows "needs macOS 26".

```sh
sudo apt install libfontconfig1-dev libxkbcommon-dev libwayland-dev   # Debian/Ubuntu/Mint
cargo test
cargo run
```

Type-check the macOS code from Linux (no linking, no execution):

```sh
rustup target add aarch64-apple-darwin
cargo check --target aarch64-apple-darwin
```

## Permissions

| Permission | Why | Prompt |
|---|---|---|
| Screen & System Audio Recording | ScreenCaptureKit requires it even for audio-only capture. No video is used. | System prompt on first Start; after granting, **relaunch** the app (macOS applies it to new processes). |
| Speech Recognition | `SFSpeechRecognizer` authorization. | System prompt on first Start. |

**Not requested:** microphone (no `NSMicrophoneUsageDescription`; no microphone output or
`captureMicrophone` is ever enabled). No audio is written to disk, no temp files, no network
code, no analytics, nothing records in the background — capture exists only between Start and
Stop. Denial shows an explanation with the exact Settings path.

## Offline speech assets

Recognition is on-device, but the language model must be installed once:
**System Settings → Keyboard → Dictation → turn on and download your language**. That download
needs internet. Afterwards captions work with networking disabled. If the model is missing the
app says so and does not start (it never silently uses the cloud). Only the current system
language is supported.

## Validation checklist

To complete on a real macOS 26 machine — **none of this has been verified yet**:

- [ ] Start → play audio → captions appear; partials update in place, finals persist.
- [ ] Microphone indicator never lights up; speaking into the mic produces no captions.
- [ ] Airplane mode (after model install): captions still work.
- [ ] Audio buffer format: confirm ScreenCaptureKit really delivers 16 kHz mono and
      `appendAudioSampleBuffer` accepts it (if not, convert to `AVAudioPCMBuffer`).
- [ ] Task rotation at ~45–55 s: no lost/duplicated words at the seam.
- [ ] Clear mid-speech; Stop/Start repeatedly; quit while running (no leaked threads/streams).
- [ ] 1–2 h soak: memory flat, idle CPU near zero (Activity Monitor / `leaks`).
- [ ] Floating window stays above full-screen apps and in all Spaces.

## Known limitations

* `SFSpeechRecognizer`, not `SpeechAnalyzer` (see above): lower accuracy, system language only.
* A word spoken exactly at a task-rotation seam can be split or lost.
* ScreenCaptureKit logs "dropping frame" noise to stderr because we deliberately attach no
  video consumer.
* The audio of this app itself is excluded from capture.
* Not signed/notarized; `scripts/bundle.sh` ad-hoc signs only.
* The software renderer favours low resource use over animation smoothness.
