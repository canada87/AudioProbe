mod audio;
mod calls;
mod library;
mod mix;
mod record;
mod settings;

use tauri::{AppHandle, Emitter, Manager, WindowEvent};

/// Shows the main window (hidden, never closed) and tells it to reload the list.
#[tauri::command]
fn show_home(app: AppHandle) {
    if let Some(w) = app.get_webview_window("home") {
        w.unminimize().ok();
        w.show().ok();
        w.set_focus().ok();
    }
    app.emit("recordings-changed", ()).ok();
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, None))
        .manage(audio::Monitor::default())
        .manage(record::Recorder::default())
        .manage(calls::Calls::default())
        .setup(|app| {
            calls::start(app.handle().clone(), app.state::<calls::Calls>().inner().clone());
            Ok(())
        })
        // Closing the main window only hides it: the app lives in the overlay.
        .on_window_event(|w, e| {
            if let WindowEvent::CloseRequested { api, .. } = e {
                if w.label() == "home" {
                    api.prevent_close();
                    w.hide().ok();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            show_home,
            quit,
            audio::list_devices,
            audio::start_monitor,
            record::start_recording,
            record::pause_recording,
            record::stop_recording,
            settings::get_settings,
            settings::save_settings,
            library::list_recordings,
            library::update_recording,
            library::discard_recording,
            library::save_recording
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
