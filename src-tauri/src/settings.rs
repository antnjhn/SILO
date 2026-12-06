//! Tauri-facing settings: the shared model, the one startup migration and the
//! commands the renderer calls.
//!
//! `settings.json`, its camelCase field names and its defaults live in
//! `silo_core`, which writes it through the same atomic replace and `.bak`
//! rotation as the library. This module adds only what the existing application
//! needs: reading it without an `AppHandle` round-trip, and the one-time
//! migration of `gamingModeReleaseWebview`.

use tauri::AppHandle;

pub use silo_core::settings::{CloseBehaviour, Settings};

fn backend(app: &AppHandle) -> silo_platform::storage::DirectoryBackend {
    silo_platform::storage::DirectoryBackend::new(crate::data_paths::data_paths(app).root())
}

/// Reads settings from disk without going through a Tauri command.
///
/// Used by the command handler and by the window-close policy, both of which
/// need the current close behaviour without a frontend round-trip.
pub fn load_settings(app: &AppHandle) -> Settings {
    let backend = backend(app);
    let mut settings = silo_core::settings::load_settings(&backend);
    // Migration: WebView2 release during gaming is now enabled by default.
    // Existing configurations that opted out (false) are migrated to enabled
    // so the feature is active even after the Settings toggle disappears.
    // This runs once and is idempotent: once true, no further migration.
    if !settings.gaming_mode_release_webview {
        settings.gaming_mode_release_webview = true;
        let _ = silo_core::settings::save_settings(&backend, &settings);
    }
    settings
}

pub(crate) fn save_settings_atomic(app: &AppHandle, settings: &Settings) -> Result<(), String> {
    silo_core::settings::save_settings(&backend(app), settings).map_err(String::from)
}

#[tauri::command]
pub fn get_settings(app: AppHandle) -> Settings {
    load_settings(&app)
}

// Whole-object update: the frontend sends the full Settings object.
#[tauri::command]
pub fn set_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    save_settings_atomic(&app, &settings)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_have_updates_on_launch_enabled() {
        let s = Settings::default();
        assert!(s.check_updates_on_launch);
        assert_eq!(s.sgdb_api_key, None);
    }

    #[test]
    fn settings_serde_round_trip() {
        let s = Settings {
            sgdb_api_key: Some("abc".to_string()),
            check_updates_on_launch: false,
            ..Default::default()
        };
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.sgdb_api_key.as_deref(), Some("abc"));
        assert!(!back.check_updates_on_launch);
    }

    #[test]
    fn missing_fields_deserialize_to_defaults() {
        let back: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(back.sgdb_api_key, None);
        assert!(back.check_updates_on_launch);
        assert!(back.gaming_mode_release_webview);
    }

    #[test]
    fn legacy_settings_deserialize_with_gaming_preference_disabled() {
        let back: Settings =
            serde_json::from_str(r#"{"sgdbApiKey":"legacy-key","checkUpdatesOnLaunch":false,"showGameTitles":true}"#)
                .unwrap();

        assert!(back.gaming_mode_release_webview);
        assert_eq!(back.sgdb_api_key.as_deref(), Some("legacy-key"));
        assert!(!back.check_updates_on_launch);
        assert!(back.show_game_titles);
    }

    #[test]
    fn close_behaviour_defaults_to_ask_every_time() {
        assert_eq!(CloseBehaviour::default(), CloseBehaviour::AskEveryTime);
        assert_eq!(Settings::default().close_behaviour, CloseBehaviour::AskEveryTime);
    }

    #[test]
    fn close_behaviour_round_trips() {
        for behaviour in [
            CloseBehaviour::AskEveryTime,
            CloseBehaviour::MinimiseToTray,
            CloseBehaviour::ExitApplication,
        ] {
            let settings = Settings {
                close_behaviour: behaviour,
                ..Default::default()
            };
            let json = serde_json::to_string(&settings).unwrap();
            let back: Settings = serde_json::from_str(&json).unwrap();
            assert_eq!(back.close_behaviour, behaviour, "{json}");
        }
    }

    #[test]
    fn close_behaviour_serializes_to_camel_case() {
        assert_eq!(
            serde_json::to_string(&CloseBehaviour::MinimiseToTray).unwrap(),
            r#""minimiseToTray""#
        );
        assert_eq!(
            serde_json::to_string(&CloseBehaviour::ExitApplication).unwrap(),
            r#""exitApplication""#
        );
        assert_eq!(
            serde_json::to_string(&CloseBehaviour::AskEveryTime).unwrap(),
            r#""askEveryTime""#
        );
    }
}
