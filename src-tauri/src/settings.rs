//! Settings in `settings.json` under the app config dir (%APPDATA%\com.canada87.audioprobe).
//! The UI owns the whole object: it reads it once and saves it whole.

use std::{fs, path::PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Device ids in priority order: the first one present wins over the Windows default at startup.
    preferred_mics: Vec<String>,
    preferred_speakers: Vec<String>,
    /// Where Save delivers the recordings (the folder AudioVault watches). Empty = not chosen yet.
    pub dest_dir: String,
    /// "mkv" or "mp4": the only formats AudioVault accepts.
    pub format: String,
    /// Empty = no vault; only read from (tag and contact suggestions).
    vault_url: String,
    /// Propose recording when a watched app starts using a microphone.
    pub call_detection: bool,
    /// Matched against the exe name of the processes using the microphone, in priority order.
    pub call_apps: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            preferred_mics: vec![],
            preferred_speakers: vec![],
            dest_dir: String::new(),
            format: "mkv".into(),
            vault_url: String::new(),
            call_detection: true,
            // Webex = CiscoCollabHost / atmgr; the browsers cover Meet and the web versions.
            call_apps: ["teams", "zoom", "ciscocollabhost", "atmgr", "webex", "chrome", "msedge", "firefox", "zen"]
                .map(String::from)
                .into(),
        }
    }
}

fn path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_config_dir().map_err(|e| e.to_string())?.join("settings.json"))
}

/// Missing or unreadable file = defaults (the file is left alone until the next save).
#[tauri::command]
pub fn get_settings(app: AppHandle) -> Settings {
    path(&app)
        .ok()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

#[tauri::command]
pub fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    let p = path(&app)?;
    fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    // Write then rename, so a crash mid-write never leaves a half file.
    let tmp = p.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(&settings).unwrap()).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_keys_take_defaults() {
        // An older file without the newer keys must still load.
        let s: Settings = serde_json::from_str(r#"{"preferred_mics":["a"]}"#).unwrap();
        assert_eq!(s.preferred_mics, ["a"]);
        assert!(s.preferred_speakers.is_empty());
        assert_eq!(s.format, "mkv");
        assert!(s.call_detection && s.call_apps.contains(&"teams".into()));
    }
}
