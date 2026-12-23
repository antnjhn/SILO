//! Tauri-facing facade over the path resolver in [`silo_core::paths`].
//!
//! The layout and the `SILO_DATA_DIR` override live in `silo_core` so the native
//! frontend resolves exactly the same files. This module adds only what needs a
//! live Tauri application: asking Tauri for the platform directories.
//!
//! Every SILO-owned path in this crate goes through here. What is *not*
//! redirected: paths that belong to other applications, such as the save-folder
//! discovery roots in `saveguard` (`Documents`, `Saved Games`, `%LOCALAPPDATA%`).
//!
//! With no override the platform directory is used exactly as before, so a real
//! installation's library, settings, sessions and backups are untouched.

pub use silo_core::paths::{env_override, resolve, resolve_with, DataPaths, APP_IDENTIFIER, DATA_DIR_ENV};

use std::path::PathBuf;

/// The resolved data root for a live Tauri application.
///
/// Mirrors the previous `app.path().app_data_dir().unwrap()` behaviour: a
/// platform that cannot report an application-data directory is still a hard
/// failure, so an override is the only thing that changes the outcome.
pub fn app_data_dir<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> PathBuf {
    use tauri::Manager;

    let default_root = app
        .path()
        .app_data_dir()
        .expect("the platform did not report an application data directory");
    resolve(default_root)
}

/// [`DataPaths`] for a live Tauri application.
pub fn data_paths<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> DataPaths {
    DataPaths::from_root(app_data_dir(app))
}

/// The log directory for a live Tauri application.
///
/// Without an override this is Tauri's own log directory, exactly as the file
/// logger has always used. With `SILO_DATA_DIR` set it becomes `<root>/logs`, so
/// an isolated run cannot append to the real installation's log.
pub fn logs_dir<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> PathBuf {
    use tauri::Manager;

    if let Some(root) = env_override() {
        return DataPaths::from_root(root).logs_dir();
    }
    app.path()
        .app_log_dir()
        .unwrap_or_else(|_| DataPaths::from_root(app_data_dir(app)).logs_dir())
}
