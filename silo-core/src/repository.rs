//! Read-only access to a SILO library directory.
//!
//! The repository takes an already-resolved data root and never discovers one
//! itself: platform path rules stay in the frontends, so Tauri and Iced cannot
//! disagree about where a library lives.
//!
//! It also never writes. Library mutations, `.bak` rotation and library
//! snapshots remain the Tauri application's job until a shared write architecture
//! exists; the native frontend only reads.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::LibraryError;
use crate::game::Game;
use crate::library::parse_library_json;
use crate::paths::DataPaths;

/// Artwork files for one game, resolved to paths that exist right now.
///
/// SILO stores exactly two kinds of artwork per game: a full-screen wallpaper
/// and a transparent logo. There is no separate cover/poster field, and the
/// native frontend must not invent one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Artwork {
    pub wallpaper: Option<PathBuf>,
    pub logo: Option<PathBuf>,
}

impl Artwork {
    pub fn is_empty(&self) -> bool {
        self.wallpaper.is_none() && self.logo.is_none()
    }
}

/// What happened while loading a library.
#[derive(Debug)]
pub enum Recovery {
    /// The primary `games.json` was read.
    Clean,
    /// The primary was missing or unreadable and the previous version in
    /// `games.json.bak` was used instead.
    FromBackup,
    /// There is no library file at all: a fresh installation.
    Missing,
    /// Nothing readable, primary or backup.
    Failed(LibraryError),
}

/// The result of a tolerant load, ready for a UI to display.
#[derive(Debug)]
pub struct LibraryLoad {
    pub games: Vec<Game>,
    pub recovery: Recovery,
}

impl LibraryLoad {
    /// A short reason to show the user, when there is one. A clean load and a
    /// fresh installation say nothing.
    pub fn warning(&self) -> Option<String> {
        match &self.recovery {
            Recovery::Clean | Recovery::Missing => None,
            Recovery::FromBackup => {
                Some("The library was recovered from its backup copy.".to_string())
            }
            Recovery::Failed(error) => Some(error.to_string()),
        }
    }
}

/// A library directory: `games.json` plus the artwork folder beside it.
#[derive(Debug, Clone)]
pub struct LibraryRepository {
    paths: DataPaths,
}

impl LibraryRepository {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            paths: DataPaths::from_root(root),
        }
    }

    pub fn from_paths(paths: DataPaths) -> Self {
        Self { paths }
    }

    pub fn root(&self) -> &Path {
        self.paths.root()
    }

    pub fn games_file(&self) -> PathBuf {
        self.paths.games_file()
    }

    pub fn artwork_dir(&self) -> PathBuf {
        self.paths.wallpapers_dir()
    }

    /// Load the library, treating a missing or broken file as an error.
    pub fn load(&self) -> Result<Vec<Game>, LibraryError> {
        let path = self.games_file();
        if !path.exists() {
            return Err(LibraryError::Missing(path));
        }
        let text = fs::read_to_string(&path).map_err(|source| LibraryError::Io {
            path: path.clone(),
            source,
        })?;
        parse_library_json(&text)
    }

    /// Load the library the way the shipping application does: fall back to the
    /// `.bak` copy when the primary file is missing or unreadable.
    ///
    /// Unlike the Tauri path this never writes, never rotates snapshots and
    /// never touches `isInstalled`, so opening the native frontend cannot modify
    /// the user's data.
    pub fn load_with_recovery(&self) -> LibraryLoad {
        match self.load() {
            Ok(games) => LibraryLoad {
                games,
                recovery: Recovery::Clean,
            },
            Err(primary_error) => {
                let backup = self.games_file().with_extension("json.bak");
                if backup.exists() {
                    if let Ok(text) = fs::read_to_string(&backup) {
                        if let Ok(games) = parse_library_json(&text) {
                            return LibraryLoad {
                                games,
                                recovery: Recovery::FromBackup,
                            };
                        }
                    }
                }
                let recovery = match primary_error {
                    LibraryError::Missing(_) => Recovery::Missing,
                    other => Recovery::Failed(other),
                };
                LibraryLoad {
                    games: Vec::new(),
                    recovery,
                }
            }
        }
    }

    /// Look up one game by its stable identifier.
    pub fn get(&self, id: &str) -> Result<Option<Game>, LibraryError> {
        Ok(self.load()?.into_iter().find(|game| game.id == id))
    }

    /// Resolve a game's artwork to files that exist.
    ///
    /// The stored `wallpaper`/`logoPath` are absolute paths chosen when the art
    /// was picked. If one is gone — the game was copied between machines, or the
    /// data folder moved — the conventional file in `wallpapers/` is used
    /// instead, which is where SILO itself copies artwork.
    pub fn artwork(&self, game: &Game) -> Artwork {
        Artwork {
            wallpaper: self.resolve_artwork(game.wallpaper.as_deref(), &game.id, ""),
            logo: self.resolve_artwork(game.logo_path.as_deref(), &game.id, "logo_"),
        }
    }

    fn resolve_artwork(
        &self,
        stored: Option<&str>,
        game_id: &str,
        prefix: &str,
    ) -> Option<PathBuf> {
        if let Some(path) = stored.map(str::trim).filter(|path| !path.is_empty()) {
            let path = Path::new(path);
            if path.is_file() {
                return Some(path.to_path_buf());
            }
        }

        let dir = self.artwork_dir();
        let stem = format!("{prefix}{game_id}");
        // Artwork is copied with the source file's extension, which the library
        // record does not repeat, so the conventional names are probed in the
        // formats SILO accepts.
        for extension in ["png", "jpg", "jpeg", "webp", "gif"] {
            for candidate in [
                dir.join(format!("{stem}.{extension}")),
                dir.join(format!("{stem}.{}", extension.to_uppercase())),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }
}

/// Find a game in an already-loaded library.
pub fn find<'a>(games: &'a [Game], id: &str) -> Option<&'a Game> {
    games.iter().find(|game| game.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        root: PathBuf,
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "silo_core_repo_{}_{}_{}",
                tag,
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir_all(&root).unwrap();
            Self { root }
        }

        fn write(&self, name: &str, text: &str) -> PathBuf {
            let path = self.root.join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&path, text).unwrap();
            path
        }

        fn repo(&self) -> LibraryRepository {
            LibraryRepository::new(&self.root)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_missing_library_reads_as_a_fresh_installation() {
        let fixture = Fixture::new("missing");
        let load = fixture.repo().load_with_recovery();

        assert!(load.games.is_empty());
        assert!(matches!(load.recovery, Recovery::Missing));
        assert_eq!(load.warning(), None);

        assert!(matches!(
            fixture.repo().load(),
            Err(LibraryError::Missing(_))
        ));
    }

    #[test]
    fn a_broken_primary_falls_back_to_the_backup_without_writing() {
        let fixture = Fixture::new("bak");
        fixture.write("games.json", "{ this is not json");
        fixture.write("games.json.bak", r#"[{"id":"g1","name":"Recovered"}]"#);
        let before = fs::read_to_string(fixture.root.join("games.json")).unwrap();

        let load = fixture.repo().load_with_recovery();

        assert_eq!(load.games.len(), 1);
        assert_eq!(load.games[0].name, "Recovered");
        assert!(matches!(load.recovery, Recovery::FromBackup));
        assert!(load.warning().unwrap().contains("backup"));
        assert_eq!(
            fs::read_to_string(fixture.root.join("games.json")).unwrap(),
            before,
            "a read must never repair or rewrite the library"
        );
    }

    #[test]
    fn a_broken_primary_with_no_backup_reports_the_problem() {
        let fixture = Fixture::new("broken");
        fixture.write("games.json", "garbage");

        let load = fixture.repo().load_with_recovery();

        assert!(load.games.is_empty());
        assert!(matches!(load.recovery, Recovery::Failed(_)));
        assert!(load.warning().is_some());
    }

    #[test]
    fn lookup_returns_the_matching_game_only() {
        let fixture = Fixture::new("lookup");
        fixture.write(
            "games.json",
            r#"{"schemaVersion":1,"games":[{"id":"a","name":"A"},{"id":"b","name":"B"}]}"#,
        );
        let repo = fixture.repo();

        assert_eq!(repo.get("b").unwrap().unwrap().name, "B");
        assert!(repo.get("missing").unwrap().is_none());
    }

    #[test]
    fn stored_artwork_paths_win_when_the_files_exist() {
        let fixture = Fixture::new("art-stored");
        let wallpaper = fixture.write("wallpapers/custom.jpg", "x");
        let logo = fixture.write("wallpapers/custom-logo.png", "x");
        let game = Game {
            id: "g1".into(),
            name: "G".into(),
            wallpaper: Some(wallpaper.to_string_lossy().into()),
            logo_path: Some(logo.to_string_lossy().into()),
            ..minimal_game("g1")
        };

        let artwork = fixture.repo().artwork(&game);
        assert_eq!(artwork.wallpaper.as_deref(), Some(wallpaper.as_path()));
        assert_eq!(artwork.logo.as_deref(), Some(logo.as_path()));
    }

    #[test]
    fn missing_stored_paths_fall_back_to_the_conventional_names() {
        let fixture = Fixture::new("art-fallback");
        fixture.write("wallpapers/g1.webp", "x");
        fixture.write("wallpapers/logo_g1.PNG", "x");
        let game = Game {
            wallpaper: Some("C:/gone/g1.jpg".into()),
            logo_path: Some("C:/gone/logo_g1.png".into()),
            ..minimal_game("g1")
        };

        let artwork = fixture.repo().artwork(&game);

        assert_eq!(
            artwork.wallpaper.as_deref(),
            Some(fixture.root.join("wallpapers/g1.webp").as_path())
        );

        // The logo was stored as `logo_g1.PNG`. Windows resolves the lowercase
        // probe against that file, so the returned path names the real file but
        // may not preserve its casing; what matters is that it is the one file.
        let logo = artwork
            .logo
            .expect("the conventional logo file must resolve");
        assert!(logo.is_file());
        assert_eq!(
            logo.file_name().unwrap().to_string_lossy().to_lowercase(),
            "logo_g1.png"
        );
    }

    #[test]
    fn a_game_with_no_artwork_resolves_to_nothing() {
        let fixture = Fixture::new("art-none");
        let artwork = fixture.repo().artwork(&minimal_game("nope"));
        assert!(artwork.is_empty());
    }

    #[test]
    fn find_works_on_an_already_loaded_slice() {
        let games = vec![minimal_game("a"), minimal_game("b")];
        assert_eq!(find(&games, "b").map(|g| g.id.as_str()), Some("b"));
        assert!(find(&games, "c").is_none());
    }

    fn minimal_game(id: &str) -> Game {
        Game {
            id: id.into(),
            name: "G".into(),
            exe_path: None,
            wallpaper: None,
            logo_path: None,
            font_family: None,
            font_color: None,
            playtime_minutes: 0,
            uncertain_playtime_minutes: 0,
            session_count: 0,
            last_played: None,
            status: None,
            added_at: String::new(),
            save_path: None,
            save_path_source: None,
            backup_count: None,
            is_installed: None,
            favorite: false,
            tags: Vec::new(),
            sgdb_id: None,
            launch_target: None,
            launch_child_path: None,
            exe_dir: None,
        }
    }
}
