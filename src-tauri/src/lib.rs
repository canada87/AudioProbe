mod audio;
mod mix;
mod record;
mod settings;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(audio::Monitor::default())
        .manage(record::Recorder::default())
        .invoke_handler(tauri::generate_handler![
            audio::list_devices,
            audio::start_monitor,
            record::start_recording,
            record::pause_recording,
            record::stop_recording,
            settings::get_settings,
            settings::save_settings
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
