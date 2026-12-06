//! The game record exactly as SILO has always written it.
//!
//! This type is the single source of truth for `games.json` entries. It was
//! moved out of `src-tauri/src/commands.rs` without changing a single serde
//! attribute: every field name, rename, default and optional behaviour is the
//! one the existing library files already use. Reading a library written by any
//! released SILO must not require a migration, so `silo_core` tests pin the
//! literal JSON shapes.

use serde::{Deserialize, Serialize};

/// One game in the library.
///
/// Serialization is camelCase by explicit per-field renames, matching
/// `games.json` on disk. Missing fields fall back to `Default` values, which is
/// how libraries written by older versions stay readable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Game {
    pub id: String,
    pub name: String,
    #[serde(rename = "exePath", default)]
    pub exe_path: Option<String>,
    #[serde(default)]
    pub wallpaper: Option<String>,
    #[serde(rename = "logoPath", default)]
    pub logo_path: Option<String>,
    #[serde(rename = "fontFamily", default)]
    pub font_family: Option<String>,
    #[serde(rename = "fontColor", default)]
    pub font_color: Option<String>,
    #[serde(rename = "playtimeMinutes", default)]
    pub playtime_minutes: u32,
    /// Playtime that is only a lower bound, because it was reconstructed from
    /// durable checkpoints after an app restart. It is kept out of
    /// `playtimeMinutes` so the exact total is never inflated by a guess.
    #[serde(rename = "uncertainPlaytimeMinutes", default)]
    pub uncertain_playtime_minutes: u32,
    #[serde(rename = "sessionCount", default)]
    pub session_count: u32,
    #[serde(rename = "lastPlayed", default)]
    pub last_played: Option<String>,
    /// The game's stage: `Backlog`, `Playing`, `On Hold`, `Completed` or
    /// `Dropped`. Absent means the UI's default, `Playing`.
    #[serde(default)]
    pub status: Option<String>,
    #[serde(rename = "addedAt", default)]
    pub added_at: String,
    #[serde(rename = "savePath", default)]
    pub save_path: Option<String>,
    #[serde(rename = "savePathSource", default)]
    pub save_path_source: Option<String>,
    #[serde(rename = "backupCount", default)]
    pub backup_count: Option<u32>,
    #[serde(rename = "isInstalled", default)]
    pub is_installed: Option<bool>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    /// The SteamGridDB game this title was matched to, once the user has picked
    /// one. With an id stored here the artwork sweep stops guessing by name and
    /// asks for this game's art directly.
    #[serde(rename = "sgdbId", default)]
    pub sgdb_id: Option<String>,
    /// What the exePath points at, as chosen in the Edit modal: "auto" (SILO's
    /// guess, resolved per-launch), "launcher", or "game".
    #[serde(rename = "launchTarget", default)]
    pub launch_target: Option<String>,
    /// The game executable this entry launches, when the user configured it
    /// explicitly. In `launcher` mode it is the game the launcher starts; in
    /// `game` mode it is the game itself.
    #[serde(rename = "launchChildPath", default)]
    pub launch_child_path: Option<String>,
    /// Directory containing the executable. Reserved for future per-game exe
    /// caching; not currently read, and never written.
    #[serde(default, skip_serializing)]
    #[allow(dead_code)]
    pub exe_dir: Option<String>,
}

impl Game {
    /// The stage shown in the UI: the stored status, or SILO's default.
    pub fn stage(&self) -> &str {
        self.status
            .as_deref()
            .map(str::trim)
            .filter(|status| !status.is_empty())
            .unwrap_or("Playing")
    }

    /// Whether the recorded executable exists right now.
    ///
    /// The Tauri application stores its own `isInstalled` flag on every read; the
    /// native frontend asks this instead so it never writes to the library.
    pub fn executable_exists(&self) -> bool {
        self.exe_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(|path| std::path::Path::new(path).exists())
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minimal_record_only_needs_an_id_and_a_name() {
        let game: Game = serde_json::from_str(r#"{"id":"g1","name":"Hollow Knight"}"#).unwrap();

        assert_eq!(game.id, "g1");
        assert_eq!(game.name, "Hollow Knight");
        assert_eq!(game.playtime_minutes, 0);
        assert_eq!(game.session_count, 0);
        assert_eq!(game.last_played, None);
        assert_eq!(game.wallpaper, None);
        assert!(!game.favorite);
        assert!(game.tags.is_empty());
    }

    #[test]
    fn unknown_fields_from_a_newer_build_are_ignored_not_fatal() {
        let game: Game = serde_json::from_str(
            r#"{"id":"g1","name":"Celeste","somethingFromTheFuture":true,"nested":{"a":1}}"#,
        )
        .unwrap();
        assert_eq!(game.name, "Celeste");
    }

    #[test]
    fn camel_case_names_round_trip_without_changing() {
        let game: Game = serde_json::from_str(
            r#"{
                "id":"g1",
                "name":"Disco Elysium",
                "exePath":"C:\\Games\\DE\\de.exe",
                "wallpaper":"C:\\SILO\\wallpapers\\g1.jpg",
                "logoPath":"C:\\SILO\\wallpapers\\logo_g1.png",
                "playtimeMinutes":412,
                "uncertainPlaytimeMinutes":7,
                "sessionCount":9,
                "lastPlayed":"2026-11-01T20:15:00Z",
                "status":"Completed",
                "addedAt":"2026-01-02T10:00:00Z",
                "savePath":"C:\\Saves\\DE",
                "savePathSource":"auto",
                "backupCount":3,
                "isInstalled":true,
                "favorite":true,
                "tags":["rpg","noir"],
                "sgdbId":"12345",
                "launchTarget":"game",
                "launchChildPath":"C:\\Games\\DE\\de.exe"
            }"#,
        )
        .unwrap();

        let written = serde_json::to_value(&game).unwrap();
        for key in [
            "exePath",
            "logoPath",
            "playtimeMinutes",
            "uncertainPlaytimeMinutes",
            "sessionCount",
            "lastPlayed",
            "addedAt",
            "savePath",
            "savePathSource",
            "backupCount",
            "isInstalled",
            "sgdbId",
            "launchTarget",
            "launchChildPath",
        ] {
            assert!(
                written.get(key).is_some(),
                "{key} must keep its on-disk name"
            );
        }
        assert!(
            written.get("exe_dir").is_none() && written.get("exeDir").is_none(),
            "exe_dir is read-only and must never be written back"
        );
        assert_eq!(written["id"], "g1");
        assert_eq!(written["name"], "Disco Elysium");
        assert_eq!(written["favorite"], true);
        assert_eq!(written["tags"][1], "noir");
    }

    #[test]
    fn a_record_round_trips_through_json_unchanged() {
        let original: Game = serde_json::from_str(
            r#"{"id":"g","name":"N","playtimeMinutes":5,"tags":["a"],"favorite":true}"#,
        )
        .unwrap();
        let json = serde_json::to_string(&original).unwrap();
        let again: Game = serde_json::from_str(&json).unwrap();

        assert_eq!(again.id, original.id);
        assert_eq!(again.playtime_minutes, original.playtime_minutes);
        assert_eq!(again.tags, original.tags);
        assert_eq!(again.favorite, original.favorite);
    }

    #[test]
    fn stage_falls_back_to_playing_and_ignores_blank_values() {
        let mut game: Game = serde_json::from_str(r#"{"id":"g","name":"N"}"#).unwrap();
        assert_eq!(game.stage(), "Playing");

        game.status = Some("Completed".into());
        assert_eq!(game.stage(), "Completed");

        game.status = Some("   ".into());
        assert_eq!(game.stage(), "Playing");
    }
}
