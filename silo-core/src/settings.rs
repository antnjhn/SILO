//! `settings.json`: the settings model and its tolerant reader.
//!
//! The shape and every default are the ones the Tauri application has always
//! used. Reading is deliberately forgiving — an unreadable or malformed file
//! falls back to the defaults instead of preventing SILO from starting — while
//! writing is atomic and keeps the previous version as `.bak`.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::persistence::{self, DataBackend, PersistenceError, WRITE_LOCK_WAIT};

pub const SETTINGS_FILE: &str = "settings.json";

/// The longest key SILO will store. SteamGridDB keys are short; the limit keeps
/// a paste accident from turning `settings.json` into a log of clipboard data.
pub const MAX_API_KEY_LENGTH: usize = 256;

/// What happens when the user closes the launcher window.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum CloseBehaviour {
    #[default]
    AskEveryTime,
    MinimiseToTray,
    ExitApplication,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(rename = "sgdbApiKey")]
    pub sgdb_api_key: Option<String>,
    /// Kept so an older settings file still parses; automatic update checks are
    /// off for now, so nothing reads this.
    #[serde(rename = "checkUpdatesOnLaunch")]
    pub check_updates_on_launch: bool,
    #[serde(rename = "showGameTitles")]
    pub show_game_titles: bool,
    #[serde(rename = "gamingModeReleaseWebview")]
    pub gaming_mode_release_webview: bool,
    #[serde(rename = "closeBehaviour")]
    pub close_behaviour: CloseBehaviour,
    /// The four-step first-run setup has been shown and finished or skipped.
    /// Absent in an older file, which reads as "not shown yet"; the reference
    /// keeps the same flag in local storage.
    #[serde(rename = "onboardingDone")]
    pub onboarding_done: bool,
    #[serde(rename = "screensaverEnabled")]
    pub screensaver_enabled: bool,
    #[serde(rename = "screensaverMinutes")]
    pub screensaver_minutes: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            sgdb_api_key: None,
            check_updates_on_launch: true,
            show_game_titles: false,
            gaming_mode_release_webview: true,
            close_behaviour: CloseBehaviour::default(),
            onboarding_done: false,
            screensaver_enabled: true,
            screensaver_minutes: 2.5,
        }
    }
}

impl Settings {
    /// Trim an optional key and drop it when empty, so "no key" has one
    /// spelling in memory and on disk.
    pub fn normalize(&mut self) {
        if ![1.0, 2.5, 5.0, 10.0].contains(&self.screensaver_minutes) {
            self.screensaver_minutes = 2.5;
        }
        self.sgdb_api_key = self
            .sgdb_api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(str::to_string);
    }

    /// Validate values a settings editor can change. The model has no numeric
    /// ranges or free-form enums, so only the key needs a rule; anything that
    /// would be stored but could not be used is refused rather than written.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(key) = self.sgdb_api_key.as_deref() {
            if key.trim().is_empty() {
                return Err("The SteamGridDB key is empty.".to_string());
            }
            if key.chars().count() > MAX_API_KEY_LENGTH {
                return Err(format!(
                    "The SteamGridDB key is longer than {MAX_API_KEY_LENGTH} characters."
                ));
            }
            if key.chars().any(char::is_control) {
                return Err("The SteamGridDB key contains control characters.".to_string());
            }
        }
        Ok(())
    }

    /// The key in the form a provider request needs, if one is configured.
    pub fn api_key(&self) -> Option<&str> {
        self.sgdb_api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
    }
}

/// A settings update that could not be applied.
#[derive(Debug)]
pub enum SettingsError {
    Persistence(PersistenceError),
    /// The edit produced a value that must not be stored.
    Invalid(String),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SettingsError::Persistence(error) => write!(formatter, "{error}"),
            SettingsError::Invalid(detail) => write!(formatter, "{detail}"),
        }
    }
}

impl std::error::Error for SettingsError {}

impl From<PersistenceError> for SettingsError {
    fn from(error: PersistenceError) -> Self {
        SettingsError::Persistence(error)
    }
}

impl From<SettingsError> for String {
    fn from(error: SettingsError) -> Self {
        error.to_string()
    }
}

/// Read settings the way the application always has: a missing or unreadable
/// file means defaults, never a failed start.
pub fn load_settings(backend: &dyn DataBackend) -> Settings {
    let Ok(Some(bytes)) = backend.read(SETTINGS_FILE) else {
        return Settings::default();
    };
    parse_settings(&bytes).unwrap_or_default()
}

/// Parse a settings document, tolerating the UTF-8 byte-order mark that
/// PowerShell's `Set-Content -Encoding utf8` (and some editors) write.
///
/// Without this a perfectly valid hand-edited file parsed as corrupt, the
/// loader returned defaults, and the next save silently replaced the user's
/// stored key with nothing — found by the native walkthrough.
pub fn parse_settings(bytes: &[u8]) -> Option<Settings> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    serde_json::from_slice(bytes).ok()
}

pub fn save_settings(
    backend: &dyn DataBackend,
    settings: &Settings,
) -> Result<(), PersistenceError> {
    persistence::write_json(backend, SETTINGS_FILE, settings)
}

/// Apply one edit under the data directory's exclusive lock.
///
/// Reading, changing and saving as one locked operation is what lets the Tauri
/// and Iced applications update different fields without one overwriting the
/// other: a whole-object save from either side would silently revert a change
/// the other had just made. The edit returns `Err` to refuse a value, in which
/// case nothing is written. A malformed file is treated as defaults, matching
/// the tolerant loader, so a broken file can be repaired by saving once.
pub fn update_settings(
    backend: &dyn DataBackend,
    edit: impl FnOnce(&mut Settings) -> Result<(), String>,
) -> Result<Settings, SettingsError> {
    update_settings_waiting(backend, WRITE_LOCK_WAIT, edit)
}

/// [`update_settings`] with an explicit lock wait, for tests and for a caller
/// that must fail rather than block.
pub fn update_settings_waiting(
    backend: &dyn DataBackend,
    wait: Duration,
    edit: impl FnOnce(&mut Settings) -> Result<(), String>,
) -> Result<Settings, SettingsError> {
    let guard = backend.lock(wait)?;
    let mut settings = match backend.read(SETTINGS_FILE) {
        Ok(Some(bytes)) => parse_settings(&bytes).unwrap_or_default(),
        Ok(None) => Settings::default(),
        Err(error) => return Err(SettingsError::Persistence(error)),
    };
    edit(&mut settings).map_err(SettingsError::Invalid)?;
    settings.normalize();
    settings.validate().map_err(SettingsError::Invalid)?;
    persistence::write_json(backend, SETTINGS_FILE, &settings)?;
    drop(guard);
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::MemoryBackend;

    #[test]
    fn defaults_have_updates_on_launch_enabled() {
        let settings = Settings::default();
        assert!(settings.check_updates_on_launch);
        assert_eq!(settings.sgdb_api_key, None);
        assert!(settings.gaming_mode_release_webview);
        assert_eq!(settings.close_behaviour, CloseBehaviour::AskEveryTime);
    }

    #[test]
    fn missing_and_malformed_files_fall_back_to_defaults() {
        let backend = MemoryBackend::new();
        assert_eq!(
            load_settings(&backend).show_game_titles,
            Settings::default().show_game_titles
        );

        backend.put(SETTINGS_FILE, "{ not json");
        assert!(load_settings(&backend).check_updates_on_launch);

        backend.put(SETTINGS_FILE, "{}");
        let settings = load_settings(&backend);
        assert!(settings.check_updates_on_launch);
        assert_eq!(settings.close_behaviour, CloseBehaviour::AskEveryTime);
    }

    #[test]
    fn legacy_settings_parse_with_their_camel_case_names() {
        let backend = MemoryBackend::new();
        backend.put(
            SETTINGS_FILE,
            r#"{"sgdbApiKey":"legacy-key","checkUpdatesOnLaunch":false,"showGameTitles":true}"#,
        );
        let settings = load_settings(&backend);
        assert_eq!(settings.sgdb_api_key.as_deref(), Some("legacy-key"));
        assert!(!settings.check_updates_on_launch);
        assert!(settings.show_game_titles);
        assert!(settings.gaming_mode_release_webview);
    }

    #[test]
    fn saving_round_trips_every_field() {
        let backend = MemoryBackend::new();
        let settings = Settings {
            sgdb_api_key: Some("k".into()),
            check_updates_on_launch: false,
            show_game_titles: true,
            gaming_mode_release_webview: false,
            close_behaviour: CloseBehaviour::MinimiseToTray,
            onboarding_done: true,
            screensaver_enabled: false,
            screensaver_minutes: 5.0,
            ..Settings::default()
        };
        save_settings(&backend, &settings).unwrap();

        let back = load_settings(&backend);
        assert_eq!(back.sgdb_api_key.as_deref(), Some("k"));
        assert!(!back.check_updates_on_launch);
        assert!(back.show_game_titles);
        assert!(!back.gaming_mode_release_webview);
        assert_eq!(back.close_behaviour, CloseBehaviour::MinimiseToTray);
        assert!(back.onboarding_done, "the flag round-trips");

        let raw = String::from_utf8(backend.get(SETTINGS_FILE).unwrap()).unwrap();
        assert!(
            raw.contains("\"closeBehaviour\": \"minimiseToTray\""),
            "{raw}"
        );
    }

    #[test]
    fn a_whole_object_save_keeps_camel_case_names_and_optional_key() {
        let backend = MemoryBackend::new();
        save_settings(&backend, &Settings::default()).unwrap();
        let raw = String::from_utf8(backend.get(SETTINGS_FILE).unwrap()).unwrap();
        for field in [
            "\"sgdbApiKey\"",
            "\"checkUpdatesOnLaunch\"",
            "\"showGameTitles\"",
            "\"gamingModeReleaseWebview\"",
            "\"closeBehaviour\"",
        ] {
            assert!(raw.contains(field), "{field} missing from {raw}");
        }
        assert!(raw.contains("\"sgdbApiKey\": null"), "{raw}");
    }

    #[test]
    fn a_locked_update_changes_one_field_and_keeps_the_rest() {
        let backend = MemoryBackend::new();
        let original = Settings {
            sgdb_api_key: Some("keep-me".into()),
            close_behaviour: CloseBehaviour::MinimiseToTray,
            ..Settings::default()
        };
        save_settings(&backend, &original).unwrap();

        let updated = update_settings(&backend, |settings| {
            settings.show_game_titles = true;
            Ok(())
        })
        .unwrap();

        assert!(updated.show_game_titles);
        assert_eq!(updated.sgdb_api_key.as_deref(), Some("keep-me"));
        assert_eq!(updated.close_behaviour, CloseBehaviour::MinimiseToTray);
        assert!(load_settings(&backend).show_game_titles);
    }

    #[test]
    fn concurrent_updates_to_different_fields_both_survive() {
        use std::sync::Arc;

        let backend = Arc::new(MemoryBackend::new());
        save_settings(&*backend, &Settings::default()).unwrap();

        let a = Arc::clone(&backend);
        let first = std::thread::spawn(move || {
            update_settings(&*a, |settings| {
                settings.show_game_titles = true;
                Ok(())
            })
        });
        let b = Arc::clone(&backend);
        let second = std::thread::spawn(move || {
            update_settings(&*b, |settings| {
                settings.close_behaviour = CloseBehaviour::ExitApplication;
                Ok(())
            })
        });
        first.join().unwrap().unwrap();
        second.join().unwrap().unwrap();

        let stored = load_settings(&*backend);
        assert!(stored.show_game_titles, "the first update survived");
        assert_eq!(
            stored.close_behaviour,
            CloseBehaviour::ExitApplication,
            "the second update survived"
        );
    }

    #[test]
    fn an_invalid_edit_is_refused_without_writing() {
        let backend = MemoryBackend::new();
        let original = Settings::default();
        save_settings(&backend, &original).unwrap();

        let refused = update_settings(&backend, |_| Err("nope".to_string()));
        assert!(matches!(refused, Err(SettingsError::Invalid(_))));
        assert!(!load_settings(&backend).show_game_titles);

        let too_long = "k".repeat(MAX_API_KEY_LENGTH + 1);
        let error = update_settings(&backend, |settings| {
            settings.sgdb_api_key = Some(too_long);
            Ok(())
        });
        assert!(matches!(error, Err(SettingsError::Invalid(_))));
        assert_eq!(load_settings(&backend).sgdb_api_key, None);
    }

    #[test]
    fn an_empty_key_normalises_to_absent() {
        let backend = MemoryBackend::new();
        let saved = update_settings(&backend, |settings| {
            settings.sgdb_api_key = Some("   ".into());
            Ok(())
        });
        // The edit is accepted and the value is normalised: an empty key means
        // "not configured", which is what the provider code already expects.
        assert_eq!(saved.unwrap().sgdb_api_key, None);

        let saved = update_settings(&backend, |settings| {
            settings.sgdb_api_key = Some("  abc  ".into());
            Ok(())
        })
        .unwrap();
        assert_eq!(saved.sgdb_api_key.as_deref(), Some("abc"));
    }

    #[test]
    fn a_utf8_bom_does_not_discard_the_stored_settings() {
        let backend = MemoryBackend::new();
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(br#"{"sgdbApiKey":"kept","showGameTitles":true}"#);
        backend.put(SETTINGS_FILE, bytes);

        let settings = load_settings(&backend);
        assert_eq!(settings.sgdb_api_key.as_deref(), Some("kept"));
        assert!(settings.show_game_titles);

        let saved = update_settings(&backend, |settings| {
            settings.check_updates_on_launch = false;
            Ok(())
        })
        .unwrap();
        assert_eq!(saved.sgdb_api_key.as_deref(), Some("kept"));
        assert!(saved.show_game_titles);
        assert!(!saved.check_updates_on_launch);
    }

    #[test]
    fn a_malformed_settings_file_is_repaired_by_the_next_update() {
        let backend = MemoryBackend::new();
        backend.put(SETTINGS_FILE, "{ broken");

        let saved = update_settings(&backend, |settings| {
            settings.show_game_titles = true;
            Ok(())
        })
        .unwrap();
        assert!(saved.show_game_titles);
        assert!(load_settings(&backend).show_game_titles);
        let raw = String::from_utf8(backend.get(SETTINGS_FILE).unwrap()).unwrap();
        assert!(raw.starts_with('{'), "{raw}");
    }

    #[test]
    fn a_lock_timeout_is_reported_and_writes_nothing() {
        let backend = MemoryBackend::new();
        let held = backend.lock(Duration::from_millis(0)).unwrap();
        let result = update_settings_waiting(&backend, Duration::from_millis(0), |settings| {
            settings.show_game_titles = true;
            Ok(())
        });
        assert!(matches!(result, Err(SettingsError::Persistence(_))));
        drop(held);
        assert!(!load_settings(&backend).show_game_titles);
    }

    #[test]
    fn a_failed_save_keeps_the_previous_settings() {
        let backend = MemoryBackend::new();
        save_settings(&backend, &Settings::default()).unwrap();
        backend.set_fail_writes(true);
        assert!(save_settings(
            &backend,
            &Settings {
                show_game_titles: true,
                ..Settings::default()
            }
        )
        .is_err());
        assert!(!load_settings(&backend).show_game_titles);
    }
}
