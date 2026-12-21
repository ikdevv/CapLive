use std::sync::atomic::Ordering;

use tauri::{AppHandle, Manager, State};

use crate::session::{self, Session};
use crate::settings::{Settings, SettingsPatch};
use crate::state::{AppState, AudioStatus};

#[tauri::command]
pub fn get_status(state: State<'_, AppState>) -> AudioStatus {
    state.status.lock().unwrap().clone()
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings.lock().unwrap().clone()
}

#[tauri::command]
pub fn update_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    patch: SettingsPatch,
) -> Result<Settings, String> {
    let settings = {
        let mut settings = state.settings.lock().unwrap();
        settings.apply(patch);
        settings.clone()
    };
    if let Some(window) = app.get_webview_window("main") {
        window.set_always_on_top(settings.always_on_top).map_err(|e| e.to_string())?;
    }
    settings.save(&app)?;
    Ok(settings)
}

#[tauri::command]
pub async fn start_capture(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let mut slot = state.session.lock().await;
    if slot.is_some() {
        return Ok(());
    }
    state.set_status(&app, AudioStatus::Starting);

    let model = state.settings.lock().unwrap().model.clone();
    let model = match session::resolve_model(&app, &model) {
        Ok(path) => path,
        Err(message) => {
            state.fail(&app, message.clone());
            return Err(message);
        }
    };

    let id = state.next_session_id.fetch_add(1, Ordering::SeqCst);
    let handle = app.clone();
    let started = tauri::async_runtime::spawn_blocking(move || Session::start(&handle, id, &model))
        .await
        .map_err(|e| e.to_string())
        .and_then(|result| result);
    match started {
        Ok(session) => {
            *slot = Some(session);
            state.set_status(&app, AudioStatus::Listening);
            Ok(())
        }
        Err(message) => {
            state.fail(&app, message.clone());
            Err(message)
        }
    }
}

#[tauri::command]
pub async fn stop_capture(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    stop(&app, &state).await
}

pub async fn stop(app: &AppHandle, state: &AppState) -> Result<(), String> {
    let session = state.session.lock().await.take();
    let Some(session) = session else {
        return Ok(());
    };
    state.set_status(app, AudioStatus::Stopping);
    let result = tauri::async_runtime::spawn_blocking(move || session.shutdown())
        .await
        .map_err(|e| e.to_string())
        .and_then(|result| result);
    match &result {
        Ok(()) => state.set_status(app, AudioStatus::Idle),
        Err(message) => state.fail(app, message.clone()),
    }
    result
}

/// Drops buffered audio and unfinished text. The frontend clears its own list.
#[tauri::command]
pub fn clear_captions(state: State<'_, AppState>) {
    state.clear_generation.fetch_add(1, Ordering::SeqCst);
}
