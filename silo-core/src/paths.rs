//! One resolver for every persistent path SILO owns.
//!
//! This module is deliberately platform- and framework-free: it takes a resolved
//! root and derives artifact paths from it. The platform layers decide what that
//! root is — Tauri asks its own path API, the Iced application asks the platform
//! directory — and both then honour the same `SILO_DATA_DIR` override through
//! [`resolve`]. There is exactly one implementation of the override and one
//! description of the layout, which is what keeps the two frontends pointing at
//! the same library.
//!
//! `SILO_DATA_DIR` is an override for automated tests and benchmarks: when it is
//! set to a non-empty value every SILO-owned artifact below is read from and
//! written to that directory instead. When it is absent — a real installation —
//! the platform directory is used exactly as before.
//!
//! What is *not* redirected: paths that belong to other applications, such as
//! SaveGuard's discovery roots (`Documents`, `Saved Games`, `%LOCALAPPDATA%`).
//! Those describe the user's machine, not SILO's storage.

use std::path::{Path, PathBuf};

/// The Windows bundle identifier SILO is installed under.
///
/// The native frontend needs it to find the same application-data directory the
/// Tauri application uses, without depending on Tauri. A test in the Tauri crate
/// asserts this matches `tauri.conf.json`.
pub const APP_IDENTIFIER: &str = "com.silo.launcher";

/// Environment variable that relocates SILO's application-data directory.
pub const DATA_DIR_ENV: &str = "SILO_DATA_DIR";

/// The override, when `SILO_DATA_DIR` is set to a non-empty value.
///
/// A variable that is set but empty is treated as unset: an empty path would
/// otherwise resolve to the process working directory, which is not a stable
/// home for a library.
pub fn env_override() -> Option<PathBuf> {
    let raw = std::env::var_os(DATA_DIR_ENV)?;
    let path = PathBuf::from(raw);
    if path.as_os_str().is_empty() {
        None
    } else {
        Some(path)
    }
}

/// Choose the data root from an already-resolved override.
///
/// Split from [`resolve`] so tests can cover both branches without mutating
/// process-wide environment state.
pub fn resolve_with(default_root: PathBuf, override_dir: Option<PathBuf>) -> PathBuf {
    override_dir.unwrap_or(default_root)
}

/// The data root for this process: `SILO_DATA_DIR` when set, else `default_root`.
pub fn resolve(default_root: PathBuf) -> PathBuf {
    resolve_with(default_root, env_override())
}

/// Every persistent artifact SILO owns, derived from a single root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataPaths {
    root: PathBuf,
}

impl DataPaths {
    /// Layout rooted at an explicit directory (used by tests and fixtures).
    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Layout for the platform default, honouring `SILO_DATA_DIR`.
    pub fn resolve(default_root: impl Into<PathBuf>) -> Self {
        Self::from_root(resolve(default_root.into()))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Any named file directly under the data root.
    pub fn file(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    /// Any named subdirectory under the data root.
    pub fn dir(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    pub fn games_file(&self) -> PathBuf {
        self.file("games.json")
    }

    pub fn settings_file(&self) -> PathBuf {
        self.file("settings.json")
    }

    pub fn sessions_file(&self) -> PathBuf {
        self.file("sessions.json")
    }

    pub fn discovery_file(&self) -> PathBuf {
        self.file("discovery.json")
    }

    /// Titles SteamGridDB could not match, remembered to avoid repeat lookups.
    pub fn art_failures_file(&self) -> PathBuf {
        self.file("art-failures.json")
    }

    /// Artwork: `wallpapers/<game>.<ext>` and `wallpapers/logo_<game>.<ext>`.
    pub fn wallpapers_dir(&self) -> PathBuf {
        self.dir("wallpapers")
    }

    /// Root of the per-game SaveGuard archives.
    pub fn backups_dir(&self) -> PathBuf {
        self.dir("backups")
    }

    pub fn backups_for(&self, game_id: &str) -> PathBuf {
        self.backups_dir().join(game_id)
    }

    /// Root of the per-game save archives (`saves/<game>/<timestamp>.zip`).
    pub fn saves_dir(&self) -> PathBuf {
        self.dir("saves")
    }

    pub fn saves_for(&self, game_id: &str) -> PathBuf {
        self.saves_dir().join(game_id)
    }

    /// Rolling `games.json` copies written before every library mutation.
    pub fn library_snapshots_dir(&self) -> PathBuf {
        self.dir("library-backups")
    }

    /// Where the file logger writes when the override is active.
    pub fn logs_dir(&self) -> PathBuf {
        self.dir("logs")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_wins_and_default_is_kept_when_absent() {
        let default = PathBuf::from(r"C:\Users\me\AppData\Roaming\com.silo.launcher");
        assert_eq!(resolve_with(default.clone(), None), default);
        assert_eq!(
            resolve_with(default, Some(PathBuf::from(r"D:\fixtures\silo"))),
            PathBuf::from(r"D:\fixtures\silo")
        );
    }

    #[test]
    fn every_artifact_lives_under_the_root() {
        let root = PathBuf::from(r"D:\fixtures\silo");
        let paths = DataPaths::from_root(&root);

        for artifact in [
            paths.games_file(),
            paths.settings_file(),
            paths.sessions_file(),
            paths.discovery_file(),
            paths.art_failures_file(),
            paths.wallpapers_dir(),
            paths.backups_dir(),
            paths.backups_for("game-1"),
            paths.saves_dir(),
            paths.saves_for("game-1"),
            paths.library_snapshots_dir(),
            paths.logs_dir(),
        ] {
            assert!(
                artifact.starts_with(&root),
                "{artifact:?} escaped the resolved data root {root:?}"
            );
        }
    }

    #[test]
    fn artifact_names_match_the_existing_on_disk_layout() {
        let paths = DataPaths::from_root("/data/silo");

        assert_eq!(paths.games_file(), PathBuf::from("/data/silo/games.json"));
        assert_eq!(
            paths.settings_file(),
            PathBuf::from("/data/silo/settings.json")
        );
        assert_eq!(
            paths.sessions_file(),
            PathBuf::from("/data/silo/sessions.json")
        );
        assert_eq!(
            paths.discovery_file(),
            PathBuf::from("/data/silo/discovery.json")
        );
        assert_eq!(
            paths.wallpapers_dir(),
            PathBuf::from("/data/silo/wallpapers"),
            "artwork kept its original directory name"
        );
        assert_eq!(
            paths.backups_for("abc"),
            PathBuf::from("/data/silo/backups/abc")
        );
        assert_eq!(
            paths.saves_for("abc"),
            PathBuf::from("/data/silo/saves/abc")
        );
    }
}
