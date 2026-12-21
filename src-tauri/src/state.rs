use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::async_runtime::Mutex as AsyncMutex;
use tauri::{AppHandle, Emitter};

use crate::session::Session;
use crate::settings::Settings;

pub const EVENT_STATUS: &str = "audio-status-changed";
pub const EVENT_PARTIAL: &str = "caption-partial";
pub const EVENT_FINAL: &str = "caption-final";
pub const EVENT_ERROR: &str = "transcription-error";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum AudioStatus {
    Idle,
    Starting,
    Listening,
    Stopping,
    Error { message: String },
}

#[derive(Debug, Clone, Serialize)]
pub struct PartialCaption {
    pub stable: String,
    pub tentative: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FinalCaption {
    pub id: u64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ErrorPayload {
    pub message: String,
}

pub struct AppState {
    pub settings: Mutex<Settings>,
    pub status: Mutex<AudioStatus>,
    /// Serializes start and stop.
    pub session: AsyncMutex<Option<Session>>,
    /// Bumped by "clear" so the worker drops buffered audio and text.
    pub clear_generation: Arc<AtomicU64>,
    pub next_session_id: AtomicU64,
}

impl AppState {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings: Mutex::new(settings),
            status: Mutex::new(AudioStatus::Idle),
            session: AsyncMutex::new(None),
            clear_generation: Arc::new(AtomicU64::new(0)),
            next_session_id: AtomicU64::new(1),
        }
    }

    pub fn set_status(&self, app: &AppHandle, status: AudioStatus) {
        *self.status.lock().unwrap() = status.clone();
        let _ = app.emit(EVENT_STATUS, status);
    }

    /// Reports a failure to the user and moves to the error state.
    pub fn fail(&self, app: &AppHandle, message: String) {
        let _ = app.emit(EVENT_ERROR, ErrorPayload { message: message.clone() });
        self.set_status(app, AudioStatus::Error { message });
    }
}
