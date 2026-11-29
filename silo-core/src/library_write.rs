//! Shared, locked writes to `games.json`.
//!
//! Both frontends mutate the library through [`LibraryStore`]. It takes the
//! data directory's exclusive lock around the whole read-modify-write, so two
//! processes cannot both load the same document and have the second save quietly
//! discard the first one's change.
//!
//! A patch is typed ([`GamePatch`]) and only touches the fields it names. Every
//! other stored field — known or not yet used by this build — is serialised back
//! exactly as it was read, which is the same field preservation the Tauri
//! `update_game` command already had.

use std::time::Duration;

use crate::game::Game;
use crate::library::{library_document, parse_library_json};
use crate::persistence::{json_bytes, write_json, DataBackend, PersistenceError, WRITE_LOCK_WAIT};

pub const GAMES_FILE: &str = "games.json";

/// Read the library exactly as every released SILO wrote it.
///
/// A missing file is an empty library (a fresh installation); a malformed one is
/// an error, never silently replaced.
pub fn load_games(backend: &dyn DataBackend) -> Result<Vec<Game>, PersistenceError> {
    let Some(bytes) = backend.read(GAMES_FILE)? else {
        return Ok(Vec::new());
    };
    let text = String::from_utf8_lossy(&bytes);
    parse_library_json(&text)
        .map_err(|error| PersistenceError::malformed(GAMES_FILE, error.to_string()))
}

/// Serialise the library in its current document shape and replace it atomically.
pub fn save_games(backend: &dyn DataBackend, games: &[Game]) -> Result<(), PersistenceError> {
    write_json(backend, GAMES_FILE, &library_document(games))
}

/// One set of changes to one game.
///
/// `None` means "leave this field alone"; an inner `None` means "clear the
/// optional field". That is the distinction the Tauri command's JSON patch made
/// with an absent key versus an explicit `null`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GamePatch {
    pub name: Option<String>,
    pub exe_path: Option<Option<String>>,
    pub wallpaper: Option<Option<String>>,
    pub logo_path: Option<Option<String>>,
    pub font_family: Option<Option<String>>,
    pub font_color: Option<Option<String>>,
    pub status: Option<Option<String>>,
    pub launch_target: Option<Option<String>>,
    pub launch_child_path: Option<Option<String>>,
    /// Clearing this also clears `savePathSource`, exactly as `update_game` does.
    pub save_path: Option<Option<String>>,
    pub backup_count: Option<u32>,
    pub favorite: Option<bool>,
    pub tags: Option<Vec<String>>,
}

impl GamePatch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Apply the patch to one record, leaving every unnamed field untouched.
    pub fn apply(&self, game: &mut Game) {
        if let Some(name) = &self.name {
            game.name = name.clone();
        }
        apply_optional(&self.exe_path, &mut game.exe_path);
        apply_optional(&self.wallpaper, &mut game.wallpaper);
        apply_optional(&self.logo_path, &mut game.logo_path);
        apply_optional(&self.font_family, &mut game.font_family);
        apply_optional(&self.font_color, &mut game.font_color);
        apply_optional(&self.status, &mut game.status);
        apply_optional(&self.launch_target, &mut game.launch_target);
        apply_optional(&self.launch_child_path, &mut game.launch_child_path);

        if let Some(path) = &self.save_path {
            match path {
                Some(path) => {
                    game.save_path = Some(path.clone());
                    game.save_path_source = Some("manual".to_string());
                }
                None => {
                    game.save_path = None;
                    game.save_path_source = None;
                }
            }
        }
        if let Some(count) = self.backup_count {
            game.backup_count = Some(count);
        }
        if let Some(favorite) = self.favorite {
            game.favorite = favorite;
        }
        if let Some(tags) = &self.tags {
            game.tags = tags.clone();
        }
    }
}

fn apply_optional(value: &Option<Option<String>>, target: &mut Option<String>) {
    if let Some(value) = value {
        *target = value.clone();
    }
}

/// A locked view of one data directory's library.
pub struct LibraryStore<'a> {
    backend: &'a dyn DataBackend,
}

impl<'a> LibraryStore<'a> {
    pub fn new(backend: &'a dyn DataBackend) -> Self {
        Self { backend }
    }

    pub fn load(&self) -> Result<Vec<Game>, PersistenceError> {
        load_games(self.backend)
    }

    /// Replace the whole library under the lock. Used by adapters that already
    /// computed a complete document (add, delete, artwork).
    pub fn replace(&self, games: &[Game]) -> Result<(), PersistenceError> {
        let _guard = self.lock()?;
        save_games(self.backend, games)
    }

    /// Apply `patch` to one game and return the stored record.
    ///
    /// `Ok(None)` means the id is not in the library; the file is not rewritten.
    pub fn update(
        &self,
        game_id: &str,
        patch: &GamePatch,
    ) -> Result<Option<Game>, PersistenceError> {
        self.mutate(|games| {
            let Some(game) = games.iter_mut().find(|game| game.id == game_id) else {
                return Ok(None);
            };
            patch.apply(game);
            Ok(Some(game.clone()))
        })
    }

    /// Flip one game's Favourite flag and return the stored record.
    pub fn toggle_favorite(&self, game_id: &str) -> Result<Option<Game>, PersistenceError> {
        self.mutate(|games| {
            let Some(game) = games.iter_mut().find(|game| game.id == game_id) else {
                return Ok(None);
            };
            game.favorite = !game.favorite;
            Ok(Some(game.clone()))
        })
    }

    /// Load, mutate and save while holding the data directory's write lock.
    ///
    /// Nothing is written when `mutate` returns `None` or an error, so a failed
    /// or refused operation cannot damage the existing library.
    pub fn mutate<T>(
        &self,
        mutate: impl FnOnce(&mut Vec<Game>) -> Result<Option<T>, PersistenceError>,
    ) -> Result<Option<T>, PersistenceError> {
        let _guard = self.lock()?;
        let mut games = load_games(self.backend)?;
        let Some(result) = mutate(&mut games)? else {
            return Ok(None);
        };
        save_games(self.backend, &games)?;
        Ok(Some(result))
    }

    fn lock(&self) -> Result<Box<dyn crate::persistence::WriteGuard + '_>, PersistenceError> {
        self.backend.lock(lock_wait())
    }
}

fn lock_wait() -> Duration {
    WRITE_LOCK_WAIT
}

/// The document shape, for adapters that need to seed or inspect a fixture.
pub fn document_bytes(games: &[Game]) -> Result<Vec<u8>, PersistenceError> {
    json_bytes(&library_document(games))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::MemoryBackend;
    use std::sync::Arc;

    fn backend_with(games: serde_json::Value) -> MemoryBackend {
        let backend = MemoryBackend::new();
        backend.put(GAMES_FILE, serde_json::to_vec_pretty(&games).unwrap());
        backend
    }

    fn stored(backend: &MemoryBackend) -> Vec<Game> {
        load_games(backend).unwrap()
    }

    #[test]
    fn a_missing_library_is_empty_and_updates_write_nothing() {
        let backend = MemoryBackend::new();
        let store = LibraryStore::new(&backend);
        assert!(store.load().unwrap().is_empty());
        assert!(store
            .update(
                "nope",
                &GamePatch {
                    favorite: Some(true),
                    ..GamePatch::default()
                }
            )
            .unwrap()
            .is_none());
        assert!(!backend.contains(GAMES_FILE));
    }

    #[test]
    fn updating_one_field_preserves_every_other_stored_field() {
        let backend = backend_with(serde_json::json!({
            "schemaVersion": 1,
            "games": [{
                "id": "g1",
                "name": "Tunic",
                "exePath": "C:/Games/Tunic.exe",
                "playtimeMinutes": 90,
                "sessionCount": 4,
                "favorite": false,
                "tags": ["puzzle"],
                "status": "Playing",
                "launchTarget": "auto",
                "somethingFromTheFuture": true
            }, {
                "id": "g2",
                "name": "Celeste"
            }]
        }));
        let store = LibraryStore::new(&backend);

        let updated = store
            .update(
                "g1",
                &GamePatch {
                    favorite: Some(true),
                    ..GamePatch::default()
                },
            )
            .unwrap()
            .expect("game exists");

        assert!(updated.favorite);
        assert_eq!(updated.playtime_minutes, 90);
        assert_eq!(updated.name, "Tunic");
        let games = stored(&backend);
        assert_eq!(games[0].exe_path.as_deref(), Some("C:/Games/Tunic.exe"));
        assert_eq!(games[0].tags, vec!["puzzle"]);
        assert_eq!(games[0].status.as_deref(), Some("Playing"));
        assert_eq!(games[0].launch_target.as_deref(), Some("auto"));
        assert_eq!(games[1].name, "Celeste");
        assert!(!games[1].favorite);
    }

    #[test]
    fn clear_and_leave_alone_are_different_patch_values() {
        let backend = backend_with(serde_json::json!({
            "schemaVersion": 1,
            "games": [
                {"id":"g1","name":"A","wallpaper":"w.jpg","savePath":"C:/Saves","savePathSource":"manual"},
                {"id":"g2","name":"B","wallpaper":"w2.jpg","savePath":"C:/Saves2","savePathSource":"auto"}
            ]
        }));
        let store = LibraryStore::new(&backend);

        store
            .update(
                "g1",
                &GamePatch {
                    wallpaper: Some(None),
                    save_path: Some(None),
                    ..GamePatch::default()
                },
            )
            .unwrap();
        let games = stored(&backend);
        assert_eq!(games[0].wallpaper, None);
        assert_eq!(games[0].save_path, None);
        assert_eq!(
            games[0].save_path_source, None,
            "clearing save path clears its source"
        );
        assert_eq!(
            games[1].wallpaper.as_deref(),
            Some("w2.jpg"),
            "other games untouched"
        );
        assert_eq!(games[1].save_path_source.as_deref(), Some("auto"));
    }

    #[test]
    fn toggling_favourite_round_trips_and_is_visible_afterwards() {
        let backend = backend_with(serde_json::json!({
            "schemaVersion": 1,
            "games": [{"id":"g1","name":"A","favorite":false}]
        }));
        let store = LibraryStore::new(&backend);

        assert!(store.toggle_favorite("g1").unwrap().unwrap().favorite);
        assert!(stored(&backend)[0].favorite);
        assert!(!store.toggle_favorite("g1").unwrap().unwrap().favorite);
        assert!(!stored(&backend)[0].favorite);
    }

    #[test]
    fn a_failed_write_leaves_the_previous_document_intact() {
        let backend = backend_with(serde_json::json!({
            "schemaVersion": 1,
            "games": [{"id":"g1","name":"A","favorite":false}]
        }));
        let store = LibraryStore::new(&backend);
        backend.set_fail_writes(true);

        assert!(store.toggle_favorite("g1").is_err());
        let raw = String::from_utf8(backend.get(GAMES_FILE).unwrap()).unwrap();
        assert!(raw.contains("\"favorite\": false"), "{raw}");
    }

    #[test]
    fn a_corrupt_library_is_reported_and_never_overwritten() {
        let backend = MemoryBackend::new();
        backend.put(GAMES_FILE, "{ broken");
        let store = LibraryStore::new(&backend);

        let error = store
            .update(
                "g1",
                &GamePatch {
                    favorite: Some(true),
                    ..GamePatch::default()
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains(GAMES_FILE), "{error}");
        assert_eq!(backend.get(GAMES_FILE).unwrap(), b"{ broken");
    }

    #[test]
    fn a_bare_schema_zero_library_still_writes_the_current_document() {
        let backend = MemoryBackend::new();
        backend.put(GAMES_FILE, r#"[{"id":"g1","name":"Old"}]"#);
        let store = LibraryStore::new(&backend);

        store
            .update(
                "g1",
                &GamePatch {
                    name: Some("Renamed".into()),
                    ..GamePatch::default()
                },
            )
            .unwrap();

        let document: serde_json::Value =
            serde_json::from_slice(&backend.get(GAMES_FILE).unwrap()).unwrap();
        assert_eq!(document["schemaVersion"], 1);
        assert_eq!(document["games"][0]["name"], "Renamed");
    }

    #[test]
    fn two_store_instances_serialise_their_read_modify_writes() {
        let backend = backend_with(serde_json::json!({
            "schemaVersion": 1,
            "games": [{"id":"g1","name":"A"},{"id":"g2","name":"B"}]
        }));
        let backend = Arc::new(backend);

        let first = {
            let backend = Arc::clone(&backend);
            std::thread::spawn(move || {
                LibraryStore::new(&*backend)
                    .update(
                        "g1",
                        &GamePatch {
                            favorite: Some(true),
                            ..GamePatch::default()
                        },
                    )
                    .unwrap();
            })
        };
        let second = {
            let backend = Arc::clone(&backend);
            std::thread::spawn(move || {
                LibraryStore::new(&*backend)
                    .update(
                        "g2",
                        &GamePatch {
                            favorite: Some(true),
                            ..GamePatch::default()
                        },
                    )
                    .unwrap();
            })
        };
        first.join().unwrap();
        second.join().unwrap();

        let games = stored(&backend);
        assert!(
            games[0].favorite && games[1].favorite,
            "neither update was lost"
        );
    }

    #[test]
    fn an_empty_patch_rewrites_the_same_document_without_changes() {
        let backend = backend_with(serde_json::json!({
            "schemaVersion": 1,
            "games": [{"id":"g1","name":"A","favorite":true}]
        }));
        let before = stored(&backend);
        LibraryStore::new(&backend)
            .update("g1", &GamePatch::new())
            .unwrap();
        assert_eq!(stored(&backend), before);
    }
}
