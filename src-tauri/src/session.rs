//! One capture session: system audio → bounded queue → recognition worker.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use captions_audio::{ActiveCapture, CaptureEvent, SAMPLE_RATE};
use captions_transcription::{CaptionEvent, Recognizer, Streamer, StreamingConfig, WhisperRecognizer};
use tauri::{AppHandle, Emitter, Manager};

use crate::state::{
    AppState, ErrorPayload, FinalCaption, PartialCaption, EVENT_ERROR, EVENT_FINAL, EVENT_PARTIAL,
};

/// About 25 s of 100 ms buffers; beyond that audio is dropped, not queued.
const QUEUE_DEPTH: usize = 256;
/// With no audio flowing, time still passes so pauses end sentences.
const IDLE_TICK: Duration = Duration::from_millis(100);

enum Message {
    Audio(Vec<f32>),
    Failed(String),
}

pub struct Session {
    pub id: u64,
    capture: Box<dyn ActiveCapture>,
    worker: JoinHandle<()>,
}

impl Session {
    /// Blocking: loads the model and sets up capture.
    pub fn start(app: &AppHandle, id: u64, model: &Path) -> Result<Self, String> {
        let recognizer = WhisperRecognizer::load(model)?;

        let (sender, receiver) = mpsc::sync_channel::<Message>(QUEUE_DEPTH);
        let audio_sender = sender.clone();
        let capture = captions_audio::start_system_capture(Box::new(move |event| match event {
            CaptureEvent::Audio(samples) => {
                // Never block the capture thread; dropping audio is the lesser evil.
                let _ = audio_sender.try_send(Message::Audio(samples));
            }
            CaptureEvent::Stopped(reason) => {
                let _ = audio_sender.send(Message::Failed(reason));
            }
        }))
        .map_err(|e| e.to_string())?;
        drop(sender);

        let generation = app.state::<AppState>().clear_generation.clone();
        let worker_app = app.clone();
        let worker = thread::Builder::new()
            .name("transcription".into())
            .spawn(move || worker(worker_app, id, receiver, recognizer, generation))
            .map_err(|e| e.to_string())?;
        Ok(Self { id, capture, worker })
    }

    /// Blocking: stops capture, lets the worker finalize pending text, joins it.
    pub fn shutdown(mut self) -> Result<(), String> {
        let result = self.capture.stop().map_err(|e| e.to_string());
        drop(self.capture); // drops the audio sender, which ends the worker
        let _ = self.worker.join();
        result
    }
}

fn worker(
    app: AppHandle,
    id: u64,
    receiver: mpsc::Receiver<Message>,
    mut recognizer: impl Recognizer,
    generation: Arc<AtomicU64>,
) {
    let mut streamer = Streamer::new(StreamingConfig::default());
    let mut seen_generation = generation.load(Ordering::SeqCst);
    let mut next_final = 0u64;
    let mut failure = None;
    let silence = vec![0.0f32; SAMPLE_RATE as usize / 10];

    loop {
        let first = receiver.recv_timeout(IDLE_TICK);
        if generation.load(Ordering::SeqCst) != seen_generation {
            seen_generation = generation.load(Ordering::SeqCst);
            streamer.reset();
        }
        let mut disconnected = false;
        match first {
            Ok(message) => {
                handle(message, &mut streamer, &mut failure);
                // Catch up on everything queued while recognition was running.
                while let Ok(message) = receiver.try_recv() {
                    handle(message, &mut streamer, &mut failure);
                }
            }
            Err(RecvTimeoutError::Timeout) => streamer.push(&silence),
            Err(RecvTimeoutError::Disconnected) => disconnected = true,
        }

        let result = if disconnected || failure.is_some() {
            streamer.flush(&mut recognizer)
        } else {
            streamer.process(&mut recognizer)
        };
        match result {
            Ok(events) => {
                // Text recognized before a "clear" must not reappear.
                if generation.load(Ordering::SeqCst) == seen_generation {
                    emit(&app, events, &mut next_final);
                }
            }
            Err(message) => {
                streamer.reset();
                let _ = app.emit(EVENT_ERROR, ErrorPayload { message });
            }
        }
        if disconnected || failure.is_some() {
            break;
        }
    }

    if let Some(message) = failure {
        // Tear the session down from outside this thread, which it must join.
        tauri::async_runtime::spawn(async move {
            let state = app.state::<AppState>();
            let session = {
                let mut guard = state.session.lock().await;
                if guard.as_ref().is_some_and(|s| s.id == id) { guard.take() } else { None }
            };
            if let Some(session) = session {
                let _ = tauri::async_runtime::spawn_blocking(move || session.shutdown()).await;
                state.fail(&app, format!("Audio capture stopped: {message}"));
            }
        });
    }
}

fn handle(message: Message, streamer: &mut Streamer, failure: &mut Option<String>) {
    match message {
        Message::Audio(samples) => streamer.push(&samples),
        Message::Failed(reason) => *failure = Some(reason),
    }
}

fn emit(app: &AppHandle, events: Vec<CaptionEvent>, next_final: &mut u64) {
    for event in events {
        let _ = match event {
            CaptionEvent::Partial { stable, tentative } => {
                app.emit(EVENT_PARTIAL, PartialCaption { stable, tentative })
            }
            CaptionEvent::Final(text) => {
                *next_final += 1;
                app.emit(EVENT_FINAL, FinalCaption { id: *next_final, text })
            }
        };
    }
}

/// Finds the model file, preferring the user's own copy over the bundled one.
pub fn resolve_model(app: &AppHandle, configured: &str) -> Result<PathBuf, String> {
    let name = Path::new(configured);
    let mut searched: Vec<PathBuf> = Vec::new();
    if name.is_absolute() {
        searched.push(name.to_path_buf());
    } else {
        if let Ok(dir) = app.path().app_data_dir() {
            searched.push(dir.join("models").join(name));
        }
        if let Ok(dir) = app.path().resource_dir() {
            searched.push(dir.join("models").join(name));
        }
        if cfg!(debug_assertions) {
            searched.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../models").join(name));
        }
    }
    if let Some(found) = searched.iter().find(|path| path.is_file()) {
        return Ok(found.clone());
    }
    let places: Vec<String> = searched.iter().map(|p| p.display().to_string()).collect();
    Err(format!(
        "Speech model “{configured}” was not found. Run scripts/download-model.sh, or place the file in one of: {}",
        places.join(", ")
    ))
}
