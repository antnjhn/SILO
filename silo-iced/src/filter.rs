//! The library filter panel and its search field.
//!
//! `#filter-panel` holds two controls — installation status and tags — and the
//! navigation's `#search-input` narrows by name. The rules are `library.js`'s:
//!
//! * installation status and tags refine **All games** only, so a filtered
//!   library never hides Favourites, Recently played or a genre;
//! * several tags match a game that has **any** of them;
//! * the search applies to every category and is a case-insensitive substring of
//!   the game's name.
//!
//! `library.js` reads installation status from a backend check. The shell has no
//! such list, so the same question is answered directly: a game is installed when
//! it records an executable and that file is still there.

use std::collections::BTreeSet;
use std::path::Path;

use silo_core::Game;

/// `data-install-filter`: ALL / INSTALLED / UNINSTALLED.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Installation {
    #[default]
    All,
    Installed,
    Uninstalled,
}

impl Installation {
    pub const ALL: [Installation; 3] = [
        Installation::All,
        Installation::Installed,
        Installation::Uninstalled,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Installation::All => "ALL",
            Installation::Installed => "INSTALLED",
            Installation::Uninstalled => "UNINSTALLED",
        }
    }
}

/// Is the game's recorded executable still on disk?
pub fn installed(game: &Game) -> bool {
    game.exe_path
        .as_deref()
        .is_some_and(|path| !path.trim().is_empty() && Path::new(path).is_file())
}

/// What the panel and the search field hold.
#[derive(Debug, Clone, Default)]
pub struct LibraryFilter {
    pub installation: Installation,
    /// Tag names, compared without case; the panel shows the library's spelling.
    pub tags: BTreeSet<String>,
    /// The search field's text, already trimmed and lower-cased.
    pub search: String,
}

impl LibraryFilter {
    /// How many controls the badge counts: the installation choice and each tag.
    pub fn active(&self) -> usize {
        let installation = usize::from(self.installation != Installation::All);
        installation + self.tags.len()
    }

    /// `#btn-clear-filters`: the search field is cleared by its own handler in
    /// the reference, so it stays.
    pub fn clear(&mut self) {
        self.installation = Installation::All;
        self.tags.clear();
    }

    /// Does this game pass, given whether the library is on All games?
    pub fn matches(&self, game: &Game, all_games: bool) -> bool {
        let query = self.search.trim().to_lowercase();
        if !query.is_empty() && !game.name.to_lowercase().contains(&query) {
            return false;
        }
        if all_games {
            let wants_installed = match self.installation {
                Installation::All => true,
                Installation::Installed => installed(game),
                Installation::Uninstalled => !installed(game),
            };
            if !wants_installed {
                return false;
            }
            if !self.tags.is_empty()
                && !game
                    .tags
                    .iter()
                    .any(|tag| self.tags.contains(&tag.to_lowercase()))
            {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: &str, name: &str, tags: &[&str], exe: Option<&str>) -> Game {
        let mut value = serde_json::json!({ "id": id, "name": name, "tags": tags });
        if let Some(exe) = exe {
            value["exePath"] = serde_json::json!(exe);
        }
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn the_search_is_a_case_insensitive_substring_of_the_name() {
        let filter = LibraryFilter {
            search: "cel".to_string(),
            ..LibraryFilter::default()
        };
        assert!(filter.matches(&game("1", "Celeste", &[], None), true));
        assert!(!filter.matches(&game("2", "Hades", &[], None), true));
        assert!(
            filter.matches(&game("3", "Celeste", &[], None), false),
            "the search applies to every category"
        );
    }

    #[test]
    fn several_tags_match_any_of_them() {
        let filter = LibraryFilter {
            tags: ["action".to_string(), "puzzle".to_string()]
                .into_iter()
                .collect(),
            ..LibraryFilter::default()
        };
        assert!(filter.matches(&game("1", "Hades", &["Action"], None), true));
        assert!(filter.matches(&game("2", "Baba", &["puzzle"], None), true));
        assert!(!filter.matches(&game("3", "Tunic", &["adventure"], None), true));
        assert_eq!(filter.active(), 2, "one per tag");
    }

    #[test]
    fn the_installation_and_tag_choices_stay_out_of_the_other_categories() {
        let filter = LibraryFilter {
            installation: Installation::Installed,
            tags: ["action".to_string()].into_iter().collect(),
            ..LibraryFilter::default()
        };
        let missing = game("1", "Hades", &["action"], None);
        assert!(
            !filter.matches(&missing, true),
            "not installed on All games"
        );
        assert!(
            filter.matches(&missing, false),
            "Favourites and genres ignore them"
        );
    }

    #[test]
    fn installed_means_the_executable_is_still_there() {
        let dir = std::env::temp_dir().join(format!("silo-filter-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("game.exe");
        std::fs::write(&exe, b"MZ").unwrap();

        let present = game("1", "Tunic", &[], Some(&exe.to_string_lossy()));
        let gone = game("2", "Braid", &[], Some("/nowhere/braid.exe"));
        assert!(installed(&present));
        assert!(!installed(&gone));
        assert!(!installed(&game("3", "No path", &[], None)));

        let only_missing = LibraryFilter {
            installation: Installation::Uninstalled,
            ..LibraryFilter::default()
        };
        assert!(!only_missing.matches(&present, true));
        assert!(only_missing.matches(&gone, true));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clearing_keeps_the_search_and_drops_the_rest() {
        let mut filter = LibraryFilter {
            installation: Installation::Uninstalled,
            tags: ["action".to_string()].into_iter().collect(),
            search: "hades".to_string(),
        };
        filter.clear();
        assert_eq!(filter.installation, Installation::All);
        assert!(filter.tags.is_empty());
        assert_eq!(filter.search, "hades");
        assert_eq!(filter.active(), 0);
    }
}
