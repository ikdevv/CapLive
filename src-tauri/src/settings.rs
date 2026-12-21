use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

pub const MIN_FONT_SIZE: u32 = 16;
pub const MAX_FONT_SIZE: u32 = 96;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Caption text size in CSS pixels.
    pub font_size: u32,
    pub always_on_top: bool,
    /// Whisper model: a file name looked up in the model folders, or an
    /// absolute path. Edit `settings.json` to change it.
    pub model: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self { font_size: 32, always_on_top: true, model: "ggml-base.en.bin".into() }
    }
}

/// Partial update sent by the frontend; absent fields are left unchanged.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsPatch {
    pub font_size: Option<u32>,
    pub always_on_top: Option<bool>,
}

impl Settings {
    pub fn apply(&mut self, patch: SettingsPatch) {
        if let Some(size) = patch.font_size {
            self.font_size = size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        }
        if let Some(on_top) = patch.always_on_top {
            self.always_on_top = on_top;
        }
    }

    fn file(app: &AppHandle) -> Option<PathBuf> {
        app.path().app_config_dir().ok().map(|dir| dir.join("settings.json"))
    }

    /// Falls back to defaults when the file is missing or unreadable.
    pub fn load(app: &AppHandle) -> Self {
        let mut settings: Self = Self::file(app)
            .and_then(|file| fs::read(file).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        settings.font_size = settings.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        settings
    }

    pub fn save(&self, app: &AppHandle) -> Result<(), String> {
        let file = Self::file(app).ok_or("no settings directory")?;
        fs::create_dir_all(file.parent().ok_or("invalid settings path")?).map_err(|e| e.to_string())?;
        let json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        fs::write(file, json).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_is_clamped_and_partial() {
        let mut settings = Settings::default();
        settings.apply(SettingsPatch { font_size: Some(500), always_on_top: None });
        assert_eq!(settings.font_size, MAX_FONT_SIZE);
        assert!(settings.always_on_top);
    }

    #[test]
    fn unknown_or_missing_fields_use_defaults() {
        let settings: Settings = serde_json::from_str(r#"{"fontSize": 40, "extra": 1}"#).unwrap();
        assert_eq!((settings.font_size, settings.model.as_str()), (40, "ggml-base.en.bin"));
    }
}
