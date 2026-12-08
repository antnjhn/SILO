//! The artwork a newly added game gets without being asked.
//!
//! The reference's `auto_art_for_game` searched SteamGridDB by title, took the
//! first confident match, then fetched one logo (`logos`) and one background
//! (`heroes`), naming them the way the artwork folder already names them. A
//! store import calls it for every game it adds; art is optional, so every
//! failure here is silent.

use std::path::Path;

use silo_core::metadata::{is_confident_title_match, SgdbGame};

use crate::metadata::{store_artwork, SteamGridDb};

/// The artwork a lookup produced, as the paths the library stores.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtworkUpdate {
    pub logo: Option<String>,
    pub wallpaper: Option<String>,
}

impl ArtworkUpdate {
    pub fn is_empty(&self) -> bool {
        self.logo.is_none() && self.wallpaper.is_none()
    }
}

/// Whether a lookup is worth spending a request on.
///
/// No key is not an attempt, and a game that already has both images has
/// nothing to fetch.
pub fn should_look_up(key: &str, has_logo: bool, has_wallpaper: bool) -> bool {
    !key.trim().is_empty() && !(has_logo && has_wallpaper)
}

/// The first search result whose title is a confident match.
///
/// The list arrives best-first; a re-release or spin-off can outrank the game
/// itself, so the first *confident* entry wins rather than the first entry.
pub fn pick_match(name: &str, games: &[SgdbGame]) -> Option<SgdbGame> {
    // `games` is best-first, as `search_games` returns it.
    games
        .iter()
        .find(|game| is_confident_title_match(name, &game.name))
        .cloned()
}

/// Look up and store the artwork for one game. Blocking: call it from a worker
/// thread. A failure is reported as "nothing fetched", never as a hard error.
pub fn fetch(
    wallpapers_dir: &Path,
    key: &str,
    game_id: &str,
    name: &str,
    want_logo: bool,
    want_wallpaper: bool,
) -> ArtworkUpdate {
    let Ok(client) = SteamGridDb::new(key.trim().to_string()) else {
        return ArtworkUpdate::default();
    };
    let Ok(games) = client.search_games(name) else {
        return ArtworkUpdate::default();
    };
    let Some(found) = pick_match(name, &games) else {
        return ArtworkUpdate::default();
    };

    let mut update = ArtworkUpdate::default();
    if want_logo {
        if let Ok(Some(art)) = client.first_static_art(&found.id, "logos") {
            if let Ok(bytes) = client.download(&art.url) {
                if let Ok(path) = store_artwork(wallpapers_dir, game_id, "logo", &art, &bytes) {
                    update.logo = Some(path.to_string_lossy().into_owned());
                }
            }
        }
    }
    if want_wallpaper {
        if let Ok(Some(art)) = client.first_static_art(&found.id, "heroes") {
            if let Ok(bytes) = client.download(&art.url) {
                if let Ok(path) = store_artwork(wallpapers_dir, game_id, "wallpaper", &art, &bytes)
                {
                    update.wallpaper = Some(path.to_string_lossy().into_owned());
                }
            }
        }
    }
    update
}

/// A one-line summary for the caller's status row.
pub fn describe(update: &ArtworkUpdate) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if update.logo.is_some() {
        parts.push("logo".to_string());
    }
    if update.wallpaper.is_some() {
        parts.push("background".to_string());
    }
    (!parts.is_empty()).then(|| format!("Artwork found: {}.", parts.join(" and ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sgdb(id: &str, name: &str) -> SgdbGame {
        SgdbGame {
            id: id.to_string(),
            name: name.to_string(),
            year: None,
        }
    }

    #[test]
    fn a_lookup_needs_a_key_and_something_to_fetch() {
        assert!(!should_look_up("", false, false));
        assert!(!should_look_up("   ", false, false));
        assert!(should_look_up("key", false, false));
        assert!(should_look_up("key", true, false));
        assert!(!should_look_up("key", true, true));
    }

    #[test]
    fn the_first_confident_title_wins_over_a_better_ranked_wrong_one() {
        let games = vec![
            sgdb("1", "Hades II Soundtrack"),
            sgdb("2", "Hades"),
            sgdb("3", "Hades"),
        ];
        let found = pick_match("Hades", &games).expect("a confident match exists");
        assert_eq!(found.id, "2", "the soundtrack is not this game");
    }

    #[test]
    fn a_title_the_catalogue_does_not_have_fetches_nothing() {
        let games = vec![sgdb("1", "Completely Different Game")];
        assert!(pick_match("My Obscure Game", &games).is_none());
    }

    #[test]
    fn the_summary_names_only_what_was_fetched() {
        let both = ArtworkUpdate {
            logo: Some("a".into()),
            wallpaper: Some("b".into()),
        };
        assert_eq!(
            describe(&both).as_deref(),
            Some("Artwork found: logo and background.")
        );
        assert!(describe(&ArtworkUpdate::default()).is_none());
        assert!(both.logo.is_some());
        assert!(ArtworkUpdate::default().is_empty());
    }
}
