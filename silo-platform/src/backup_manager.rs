//! The Backup Manager: every SaveGuard archive across the whole library.
//!
//! The per-game Restore/Backup dialogs only ever look at the selected game's
//! folder. The reference's Backup Manager (`backups.js`) walks `backups/<game>/`
//! for every game at once, names the games, and can restore, delete one archive,
//! delete a game's archives, or read every archive back to check it opens.

use std::fs;
use std::path::Path;

use silo_core::saveguard::BackupSnapshot;
use silo_core::Game;

use crate::saveguard::{backup_path, delete_archive, list_archives, verify_archive};

/// One archive in the whole-library view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupSummary {
    pub game_id: String,
    pub game_name: String,
    pub name: String,
    pub timestamp: String,
    pub size_bytes: u64,
    pub is_auto: bool,
    pub custom_name: Option<String>,
}

impl BackupSummary {
    fn from_snapshot(game_id: &str, game_name: &str, snapshot: BackupSnapshot) -> Self {
        Self {
            game_id: game_id.to_string(),
            game_name: game_name.to_string(),
            name: snapshot.name,
            timestamp: snapshot.timestamp,
            size_bytes: snapshot.size_bytes,
            is_auto: snapshot.is_auto,
            custom_name: snapshot.custom_name,
        }
    }

    /// `2.31 MB` / `845.0 KB`, the reference's size line.
    pub fn size_label(&self) -> String {
        if self.size_bytes >= 1_048_576 {
            format!("{:.2} MB", self.size_bytes as f64 / 1_048_576.0)
        } else {
            format!("{:.1} KB", self.size_bytes as f64 / 1024.0)
        }
    }

    /// The archive's own name, or "(auto)" when it was never named.
    pub fn label(&self) -> &str {
        self.custom_name.as_deref().unwrap_or("(auto)")
    }
}

/// Every archive in the library, newest first.
///
/// A folder whose game is no longer in the library is still listed, under its
/// id: the archives are the user's data, and hiding them would make them
/// unreachable rather than removed.
pub fn all_backups(backups_dir: &Path, games: &[Game]) -> Vec<BackupSummary> {
    let Ok(entries) = fs::read_dir(backups_dir) else {
        return Vec::new();
    };
    let mut summaries = Vec::new();
    for entry in entries.flatten() {
        let game_dir = entry.path();
        if !game_dir.is_dir() {
            continue;
        }
        let game_id = entry.file_name().to_string_lossy().to_string();
        let game_name = games
            .iter()
            .find(|game| game.id == game_id)
            .map(|game| game.name.clone())
            .unwrap_or_else(|| game_id.clone());
        let Ok(archives) = list_archives(&game_dir) else {
            continue;
        };
        for archive in archives {
            summaries.push(BackupSummary::from_snapshot(&game_id, &game_name, archive));
        }
    }
    summaries.sort_by(|left, right| right.timestamp.cmp(&left.timestamp));
    summaries
}

/// What reading every archive found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VerifyReport {
    pub checked: usize,
    pub healthy: usize,
    /// `game id/archive name` for each archive that would not open.
    pub broken: Vec<String>,
}

impl VerifyReport {
    /// The reference's one-line result.
    pub fn status(&self) -> String {
        if self.checked == 0 {
            return "There are no save backups to check yet.".to_string();
        }
        if self.broken.is_empty() {
            return format!("All {} backups read back cleanly.", self.checked);
        }
        format!(
            "{} of {} backups read back cleanly. Could not read: {}",
            self.healthy,
            self.checked,
            self.broken.join(", ")
        )
    }
}

/// Read every archive in the library back.
///
/// A backup written while the disk was full has a plausible name and size, so
/// naming is not evidence; each archive is opened and every entry decompressed.
pub fn verify_all(backups_dir: &Path) -> VerifyReport {
    let mut report = VerifyReport::default();
    let Ok(games) = fs::read_dir(backups_dir) else {
        return report;
    };
    let mut archives: Vec<(String, std::path::PathBuf)> = Vec::new();
    for game in games.flatten() {
        if !game.path().is_dir() {
            continue;
        }
        let game_id = game.file_name().to_string_lossy().to_string();
        let Ok(files) = fs::read_dir(game.path()) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().and_then(|extension| extension.to_str()) == Some("zip") {
                archives.push((game_id.clone(), path));
            }
        }
    }
    archives.sort_by(|left, right| right.1.cmp(&left.1));
    for (game_id, path) in archives {
        report.checked += 1;
        match verify_archive(&path) {
            Ok(_) => report.healthy += 1,
            Err(_) => {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                report.broken.push(format!("{game_id}/{name}"));
            }
        }
    }
    report
}

/// Delete one archive, refusing anything that is not a plain name inside the
/// game's folder.
pub fn delete_one(backups_dir: &Path, game_id: &str, name: &str) -> Result<(), String> {
    if silo_core::saveguard::validate_game_id(game_id).is_err() {
        return Err("That is not a game id.".to_string());
    }
    let directory = backups_dir.join(game_id);
    // `backup_path` validates the name; the lookup is what makes the refusal
    // cover traversal as well as the name's shape.
    let target = backup_path(&directory, name).map_err(|error| error.to_string())?;
    if !target.is_file() {
        return Err("That backup is no longer there.".to_string());
    }
    delete_archive(&directory, name).map_err(|error| error.to_string())
}

/// Delete every archive one game has.
pub fn delete_game(backups_dir: &Path, game_id: &str) -> Result<usize, String> {
    if silo_core::saveguard::validate_game_id(game_id).is_err() {
        return Err("That is not a game id.".to_string());
    }
    let directory = backups_dir.join(game_id);
    let Ok(archives) = list_archives(&directory) else {
        return Ok(0);
    };
    let mut removed = 0;
    // Names come from the folder itself, so nothing outside it can be named.
    for archive in archives {
        if delete_archive(&directory, &archive.name).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn workspace(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("silo-backup-manager-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn game(id: &str, name: &str) -> Game {
        serde_json::from_value(serde_json::json!({ "id": id, "name": name })).unwrap()
    }

    fn fake_archive(root: &Path, game_id: &str, name: &str) -> PathBuf {
        let directory = root.join(game_id);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join(name);
        fs::write(&path, b"not really a zip").unwrap();
        path
    }

    #[test]
    fn every_archive_is_listed_with_its_game_name_and_newest_first() {
        let root = workspace("list");
        fake_archive(&root, "one", "auto_20260101_120000.zip");
        fake_archive(&root, "one", "manual_20260102_120000_Mine.zip");
        fake_archive(&root, "gone", "auto_20260103_120000.zip");

        let summaries = all_backups(&root, &[game("one", "Hades")]);
        assert_eq!(summaries.len(), 3);
        assert_eq!(summaries[0].timestamp, "2026-01-03 12:00:00");
        assert_eq!(
            summaries[2].game_name, "Hades",
            "the newest first, and the game is named"
        );
        assert_eq!(
            summaries[0].game_name, "gone",
            "an archive whose game was removed still shows"
        );
        let manual = summaries
            .iter()
            .find(|summary| summary.name.contains("Mine"))
            .unwrap();
        assert_eq!(manual.label(), "Mine");
        assert!(!manual.is_auto);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_size_line_switches_at_a_megabyte() {
        let summary = BackupSummary {
            game_id: "one".into(),
            game_name: "Hades".into(),
            name: "auto_1.zip".into(),
            timestamp: "2026-01-01 12:00:00".into(),
            size_bytes: 1024 * 1024 + 1024,
            is_auto: true,
            custom_name: None,
        };
        assert_eq!(summary.size_label(), "1.00 MB");
        assert_eq!(summary.label(), "(auto)");
        let small = BackupSummary {
            size_bytes: 1536,
            ..summary
        };
        assert_eq!(small.size_label(), "1.5 KB");
    }

    #[test]
    fn verifying_reports_each_archive_that_will_not_open() {
        let root = workspace("verify");
        fake_archive(&root, "one", "auto_20260101_120000.zip");
        let report = verify_all(&root);
        assert_eq!(report.checked, 1);
        assert_eq!(report.healthy, 0);
        assert_eq!(report.broken.len(), 1);
        assert!(report
            .status()
            .contains("Could not read: one/auto_20260101_120000.zip"));

        let empty = verify_all(&workspace("verify-empty"));
        assert_eq!(empty.status(), "There are no save backups to check yet.");
    }

    #[test]
    fn deleting_one_or_all_refuses_paths_that_escape_the_folder() {
        let root = workspace("delete");
        fake_archive(&root, "one", "auto_20260101_120000.zip");
        fake_archive(&root, "one", "manual_20260102_120000_Mine.zip");

        assert!(delete_one(&root, "one", "../games.json").is_err());
        assert!(delete_one(&root, "..", "auto_20260101_120000.zip").is_err());
        assert!(delete_one(&root, "one", "missing.zip").is_err());

        delete_one(&root, "one", "auto_20260101_120000.zip").unwrap();
        assert_eq!(all_backups(&root, &[]).len(), 1);

        assert_eq!(delete_game(&root, "one").unwrap(), 1);
        assert!(all_backups(&root, &[]).is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
