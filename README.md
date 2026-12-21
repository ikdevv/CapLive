# Live Captions

A small, offline macOS utility that shows live captions of the sound playing on your Mac,
for deaf and hard-of-hearing people. System audio only: no microphone, no screen capture,
no network.

- **Capture:** ScreenCaptureKit (macOS 13+), audio output only, 16 kHz mono.
- **Recognition:** [whisper.cpp](https://github.com/ggml-org/whisper.cpp) via `whisper-rs`,
  Metal-accelerated on Apple Silicon. Default model `base.en`.
- **UI:** Tauri 2 + React + TypeScript + Tailwind, a floating always-on-top window.

## Privacy

- No network code. The CSP only allows the local IPC channel, and no HTTP crate is a dependency.
- Audio is held in memory only (≤ ~28 s) and never written to disk. Captions are not logged.
- The model is a local file. The only download is `scripts/download-model.sh`, run by you at development time.
- While capturing, the header shows a pulsing red dot and "Capturing system audio"; macOS also shows its own recording indicator.

## Layout

```
src/                         React UI
  components/                CaptionWindow, CaptionDisplay, CaptionControls
  hooks/useCaptions.ts       Tauri events/commands -> React state (captionState.ts = reducer)
src-tauri/
  src/                       commands.rs, session.rs, settings.rs, state.rs, lib.rs
  crates/audio/              AudioCapture interface; macos.rs (ScreenCaptureKit), unsupported.rs
  crates/transcription/      streaming.rs (rolling window logic), whisper.rs (whisper.cpp)
models/                      speech models (bundled into the app)
scripts/download-model.sh
```

Audio and transcription are separate crates so the macOS-only code is isolated and the streaming
logic can be tested anywhere.

### How streaming works

The recognizer only sees audio that is not yet finalized (never the whole history).

1. Capture → bounded queue (audio is dropped, not buffered, if recognition falls behind) → worker thread.
2. Every 0.7 s of new speech the window is re-recognized. Words that two consecutive passes agree on
   are **stable**; the rest are **tentative** (shown dimmer).
3. A line becomes **final** at a sentence end (once speech continues after it), after a 0.7 s pause,
   or when the window reaches 14 s. The window is then trimmed, keeping 0.2 s of overlap so no word is clipped;
   repeats caused by the overlap are removed by timestamp and text.
4. Silence is detected before recognition, so nothing runs while no audio plays.

Events: `audio-status-changed`, `caption-partial`, `caption-final`, `transcription-error`.
Commands: `start_capture`, `stop_capture`, `clear_captions`, `get_status`, `get_settings`, `update_settings`.

## Setup

Both platforms: Rust (stable), Node 20+, pnpm, CMake, then

```sh
pnpm install
scripts/download-model.sh base.en
```

### macOS (M2 MacBook): build and run

Requires macOS 13+, Xcode Command Line Tools (`xcode-select --install`) and `brew install cmake`.

```sh
pnpm tauri dev      # run
pnpm tauri build    # .app and .dmg in src-tauri/target/release/bundle
```

**Permission:** the first Start asks for *Screen & System Audio Recording* (ScreenCaptureKit needs it
even for audio only; the app never receives video). Allow it in System Settings → Privacy & Security,
then **quit and reopen** the app: macOS applies the permission on the next launch. With `pnpm tauri dev`
the permission belongs to your terminal app. Unsigned/ad-hoc rebuilds may ask again.

Known macOS notes:
- The Console may log "stream output NOT found. Dropping frame": expected, since no video output is registered.
- The window floats over normal windows and across Spaces. Floating over another app's *full-screen* Space needs an `NSPanel` and is not implemented.
- Menu: View → Always on Top. Shortcuts: ⌘↩ start/stop, ⌘K clear, ⌘+ / ⌘− font size.

### Linux (development)

Install Tauri's system packages, e.g. on Mint/Ubuntu 24.04:

```sh
sudo apt install build-essential cmake libclang-dev pkg-config libwebkit2gtk-4.1-dev \
  libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libssl-dev
pnpm tauri dev
```

The UI and recognition pipeline run, but **Start reports that system audio capture is unsupported**.
Linux capture is deliberately not implemented, and the microphone is never used as a stand-in.
Without `libclang-dev`, set `WHISPER_DONT_GENERATE_BINDINGS=1` to use whisper-rs's bundled bindings.

## Tests and checks

```sh
cd src-tauri && cargo test -p captions-audio -p captions-transcription   # streaming logic, resampler, whisper helpers
pnpm test                                                                 # caption reducer
cd src-tauri && cargo run --release -p captions-transcription --example transcribe_wav -- \
    ../models/ggml-base.en.bin some-16kHz-mono.wav                        # real model on a WAV, same pipeline as the app
```

Settings live in `~/Library/Application Support/app.livecaptions.desktop`'s config dir as `settings.json`
(`fontSize`, `alwaysOnTop`, `model`). Set `model` to another file name (e.g. `ggml-small.en.bin`)
or an absolute path; the app looks in its app-data `models/` folder, then the bundled one. Multilingual
models (names without `.en`) auto-detect the language.
