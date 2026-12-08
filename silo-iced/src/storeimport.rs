//! Settings → Store: importing the library a store already has installed.
//!
//! The reference read one store at a time, compared what it found with the
//! library by executable and by name, added the games that were new through the
//! ordinary add path, and asked SteamGridDB for each one's artwork. This module
//! is that sequence, minus the reading (which lives in
//! [`silo_platform::stores`]) and the window.

use std::path::Path;
use std::sync::Arc;

use silo_core::DataBackend;
use silo_core::library_write::load_games;
use silo_platform::autoart::{self, ArtworkUpdate};
use silo_platform::stores::{self, Store, StoreCandidate};

use crate::persistence::{self, NewGame};

/// What one store import did, in the terms the status row speaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub store: Store,
    /// Candidates the store reported.
    pub found: usize,
    /// Games that were added.
    pub added: usize,
    /// Games that were already in the library.
    pub already: usize,
    /// Games a store reported but the add path refused (usually no executable).
    pub failed: usize,
}

impl Outcome {
    /// The reference's status line for this outcome.
    pub fn status(&self) -> String {
        let source = self.store.label();
        if self.added > 0 {
            return format!(
                "{} game{} added from {source}.",
                self.added,
                if self.added == 1 { "" } else { "s" }
            );
        }
        if self.already > 0 {
            return format!("Every game in your {source} library is already here.");
        }
        format!("Nothing new found in your {source} library.")
    }
}

/// Read one store and add everything new.
///
/// Blocking: reads the disk, writes the library and may fetch artwork, so it is
/// only ever called from a worker thread.
pub fn import(store: Store, backend: &dyn DataBackend, root: &Path, api_key: &str) -> Outcome {
    run(store, stores::library(store), backend, root, api_key)
}

/// The add half, with the candidates supplied. Split out so the rules can be
/// tested without a store on the machine.
pub fn run(
    store: Store,
    candidates: Vec<StoreCandidate>,
    backend: &dyn DataBackend,
    root: &Path,
    api_key: &str,
) -> Outcome {
    let found = candidates.len();
    let existing = load_games(backend).unwrap_or_default();
    // A store can list a game it cannot point at an executable for. That is not
    // "already here": nothing can be launched, so it is counted as failed.
    let (usable, unusable): (Vec<_>, Vec<_>) = candidates.into_iter().partition(|candidate| {
        candidate
            .exe_path
            .as_deref()
            .map(str::trim)
            .is_some_and(|exe| !exe.is_empty())
    });
    let fresh = stores::fresh_candidates(&existing, &usable);
    let already = usable.len() - fresh.len();

    let mut added = 0;
    let mut failed = unusable.len();
    for candidate in fresh {
        let Some(exe) = candidate
            .exe_path
            .as_deref()
            .map(str::trim)
            .filter(|exe| !exe.is_empty())
            .map(str::to_string)
        else {
            failed += 1;
            continue;
        };
        let new = NewGame {
            name: candidate.name.clone(),
            exe_path: Some(exe),
            // A store does not say where the saves live; discovery does that.
            save_path: String::new(),
            tags: Vec::new(),
            // The reference's `add_game` default.
            backup_count: 5,
            launch_target: "auto".to_string(),
        };
        let Ok(game) = persistence::add_game(backend, new) else {
            failed += 1;
            continue;
        };
        added += 1;
        apply_auto_art(backend, root, api_key, &game);
    }

    Outcome {
        store,
        found,
        added,
        already,
        failed,
    }
}

/// Fetch and store the artwork for one newly added game, then record the paths.
fn apply_auto_art(
    backend: &dyn DataBackend,
    root: &Path,
    api_key: &str,
    game: &silo_core::Game,
) -> Option<ArtworkUpdate> {
    let has_logo = game
        .logo_path
        .as_deref()
        .is_some_and(|path| !path.trim().is_empty());
    let has_wallpaper = game
        .wallpaper
        .as_deref()
        .is_some_and(|path| !path.trim().is_empty());
    if !autoart::should_look_up(api_key, has_logo, has_wallpaper) {
        return None;
    }
    let update = autoart::fetch(
        &root.join("wallpapers"),
        api_key,
        &game.id,
        &game.name,
        !has_logo,
        !has_wallpaper,
    );
    if update.is_empty() {
        return None;
    }
    let patch = silo_core::GamePatch {
        logo_path: update.logo.clone().map(Some),
        wallpaper: update.wallpaper.clone().map(Some),
        ..Default::default()
    };
    let _ = silo_core::LibraryStore::new(backend).update(&game.id, &patch);
    Some(update)
}

/// The store a settings row asks for.
pub fn store_for(row: crate::settings::Row) -> Option<Store> {
    match row {
        crate::settings::Row::StoreSteam => Some(Store::Steam),
        crate::settings::Row::StoreEpic => Some(Store::Epic),
        crate::settings::Row::StoreGog => Some(Store::Gog),
        _ => None,
    }
}

/// A shared backend for the imports (the app hands out `Arc<dyn DataBackend>`).
pub type Backend = Arc<dyn DataBackend>;

#[cfg(test)]
mod tests {
    use super::*;
    use silo_core::MemoryBackend;

    fn candidate(name: &str, exe: &str) -> StoreCandidate {
        StoreCandidate {
            name: name.to_string(),
            source: "Steam".to_string(),
            app_id: None,
            exe_path: Some(exe.to_string()),
        }
    }

    fn backend_with(games: &[(&str, &str)]) -> MemoryBackend {
        let backend = MemoryBackend::new();
        let games: Vec<silo_core::Game> = games
            .iter()
            .map(|(id, name)| {
                serde_json::from_value(serde_json::json!({ "id": id, "name": name })).unwrap()
            })
            .collect();
        backend.put(
            "games.json",
            serde_json::to_vec(&silo_core::library_document(&games)).unwrap(),
        );
        backend
    }

    #[test]
    fn the_status_line_matches_the_reference_wording() {
        let added = Outcome {
            store: Store::Steam,
            found: 3,
            added: 2,
            already: 1,
            failed: 0,
        };
        assert_eq!(added.status(), "2 games added from Steam.");

        let one = Outcome {
            added: 1,
            ..added.clone()
        };
        assert_eq!(one.status(), "1 game added from Steam.");

        let known = Outcome {
            added: 0,
            already: 3,
            ..added.clone()
        };
        assert_eq!(
            known.status(),
            "Every game in your Steam library is already here."
        );

        let nothing = Outcome {
            found: 0,
            added: 0,
            already: 0,
            failed: 0,
            store: Store::Gog,
        };
        assert_eq!(nothing.status(), "Nothing new found in your GOG library.");
    }

    #[test]
    fn only_the_new_games_are_added_and_the_rest_are_counted() {
        let backend = backend_with(&[("one", "Hades")]);
        let candidates = vec![
            candidate("Hades", r"D:\Steam\Hades\hades.exe"),
            candidate("Celeste", r"D:\Steam\Celeste\Celeste.exe"),
        ];
        // No API key: artwork is skipped, the add still happens.
        let outcome = run(Store::Steam, candidates, &backend, Path::new("fixture"), "");
        assert_eq!(outcome.found, 2);
        assert_eq!(outcome.added, 1);
        assert_eq!(outcome.already, 1);
        assert_eq!(outcome.failed, 0);

        let games = load_games(&backend).unwrap();
        assert_eq!(games.len(), 2);
        let celeste = games.iter().find(|game| game.name == "Celeste").unwrap();
        assert_eq!(
            celeste.exe_path.as_deref(),
            Some(r"D:\Steam\Celeste\Celeste.exe")
        );
        assert_eq!(celeste.backup_count, Some(5), "the reference's default");
        assert_eq!(celeste.launch_target.as_deref(), Some("auto"));
    }

    #[test]
    fn a_candidate_the_add_path_refuses_is_counted_not_swallowed() {
        let backend = backend_with(&[]);
        let candidates = vec![candidate("No Exe", "")];
        let outcome = run(Store::Epic, candidates, &backend, Path::new("fixture"), "");
        assert_eq!(outcome.added, 0);
        assert_eq!(outcome.failed, 1);
        assert!(load_games(&backend).unwrap().is_empty());
    }

    #[test]
    fn every_store_row_maps_to_its_store() {
        use crate::settings::Row;
        assert_eq!(store_for(Row::StoreSteam), Some(Store::Steam));
        assert_eq!(store_for(Row::StoreEpic), Some(Store::Epic));
        assert_eq!(store_for(Row::StoreGog), Some(Store::Gog));
        assert_eq!(store_for(Row::OpenLogs), None);
    }
}
