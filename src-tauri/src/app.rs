//! Tauri glue: builds the app and holds the state later commands use.

use std::path::PathBuf;

use tauri::Manager;

use crate::secrets::KeyringStore;

/// Shared app state. `secrets` must only be used from blocking threads (sync commands or
/// `spawn_blocking`), never inside an async task: see `KeyringStore`.
pub struct AppState {
    /// Holds `rooms.json`.
    pub config_dir: PathBuf,
    /// Holds the data package cache.
    pub cache_dir: PathBuf,
    pub secrets: KeyringStore,
}

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let path = app.path();
            let state = AppState {
                config_dir: path.app_config_dir()?,
                cache_dir: path.app_cache_dir()?,
                secrets: KeyringStore,
            };
            app.manage(state);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running the Tauri application");
}
