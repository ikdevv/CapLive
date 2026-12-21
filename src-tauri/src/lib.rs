mod commands;
mod session;
mod settings;
mod state;

use tauri::{Manager, RunEvent};
use tauri_plugin_window_state::StateFlags;

use crate::settings::{Settings, SettingsPatch};
use crate::state::AppState;

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(StateFlags::POSITION | StateFlags::SIZE)
                .build(),
        )
        .setup(|app| {
            let settings = Settings::load(app.handle());
            if let Some(window) = app.get_webview_window("main") {
                window.set_always_on_top(settings.always_on_top)?;
            }
            app.manage(AppState::new(settings.clone()));
            #[cfg(target_os = "macos")]
            menu::install(app, settings.always_on_top)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_status,
            commands::get_settings,
            commands::update_settings,
            commands::start_capture,
            commands::stop_capture,
            commands::clear_captions,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Live Captions");

    app.run(|app, event| {
        // Never leave system audio capture running after the app is gone.
        if let RunEvent::ExitRequested { .. } = event {
            let state = app.state::<AppState>();
            tauri::async_runtime::block_on(commands::stop(app, &state)).ok();
        }
    });
}

#[cfg(target_os = "macos")]
mod menu {
    use tauri::menu::{CheckMenuItem, Menu, PredefinedMenuItem, Submenu};
    use tauri::{App, Manager};

    use super::{commands, SettingsPatch};
    use crate::state::AppState;

    pub fn install(app: &App, always_on_top: bool) -> tauri::Result<()> {
        let handle = app.handle();
        let on_top = CheckMenuItem::with_id(handle, "always-on-top", "Always on Top", true, always_on_top, None::<&str>)?;
        let menu = Menu::with_items(
            handle,
            &[
                &Submenu::with_items(
                    handle,
                    "Live Captions",
                    true,
                    &[
                        &PredefinedMenuItem::about(handle, None, None)?,
                        &PredefinedMenuItem::separator(handle)?,
                        &PredefinedMenuItem::hide(handle, None)?,
                        &PredefinedMenuItem::hide_others(handle, None)?,
                        &PredefinedMenuItem::separator(handle)?,
                        &PredefinedMenuItem::quit(handle, None)?,
                    ],
                )?,
                &Submenu::with_items(
                    handle,
                    "Edit",
                    true,
                    &[&PredefinedMenuItem::copy(handle, None)?, &PredefinedMenuItem::select_all(handle, None)?],
                )?,
                &Submenu::with_items(handle, "View", true, &[&on_top])?,
                &Submenu::with_items(
                    handle,
                    "Window",
                    true,
                    &[&PredefinedMenuItem::minimize(handle, None)?, &PredefinedMenuItem::close_window(handle, None)?],
                )?,
            ],
        )?;
        app.set_menu(menu)?;
        app.on_menu_event(move |app, event| {
            if event.id() == "always-on-top" {
                let patch = SettingsPatch { always_on_top: on_top.is_checked().ok(), ..Default::default() };
                let _ = commands::update_settings(app.clone(), app.state::<AppState>(), patch);
            }
        });
        Ok(())
    }
}
