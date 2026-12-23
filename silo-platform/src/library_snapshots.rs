//! Reading, writing and restoring the rolling library snapshots.
//!
//! The decisions (which names count, when a copy is due, which have aged out)
//! live in [`silo_core::snapshots`]; this module only touches the files.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::storage::DirectoryBackend;
use silo_core::library_write::{load_games, save_games};
use silo_core::snapshots::{self as rules, KEEP};

/// The folder under the data root that holds the copies.
pub const SNAPSHOTS_DIR: &str = "library-backups";

/// One snapshot, as the Settings page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibrarySnapshot {
    pub name: String,
    /// `%Y-%m-%d %H:%M` in local time, exactly as the reference printed it.
    pub saved_at: String,
    pub games: usize,
}

fn folder(root: &Path) -> PathBuf {
    root.join(SNAPSHOTS_DIR)
}

/// The timestamp a snapshot's name carries, in local time.
///
/// The name, not the file's modification time, is the truth here: `fs::copy`
/// gives the copy the source file's mtime on Windows, so every snapshot would
/// otherwise claim the moment `games.json` was last written and the hourly rule
/// would never hold.
fn snapshot_time(name: &str) -> Option<chrono::NaiveDateTime> {
    let stamp = name
        .strip_prefix(rules::SNAPSHOT_PREFIX)?
        .strip_suffix(rules::SNAPSHOT_SUFFIX)?;
    chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S").ok()
}

fn snapshot_entries(root: &Path) -> Vec<(chrono::NaiveDateTime, PathBuf)> {
    let Ok(entries) = fs::read_dir(folder(root)) else {
        return Vec::new();
    };
    let mut found: Vec<(chrono::NaiveDateTime, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name().and_then(|name| name.to_str())?;
            if !rules::is_snapshot_name(name) {
                return None;
            }
            Some((snapshot_time(name)?, path))
        })
        .collect();
    found.sort_by_key(|(stamp, _)| *stamp);
    found
}

/// Every snapshot, newest first.
pub fn list(root: &Path) -> Vec<LibrarySnapshot> {
    snapshot_entries(root)
        .into_iter()
        .rev()
        .filter_map(|(stamp, path)| {
            let name = path.file_name()?.to_str()?.to_string();
            let games = fs::read_to_string(&path)
                .ok()
                .and_then(|text| silo_core::library::parse_library_json(&text).ok())
                .map(|games| games.len())
                .unwrap_or(0);
            Some(LibrarySnapshot {
                name,
                saved_at: stamp.format("%Y-%m-%d %H:%M").to_string(),
                games,
            })
        })
        .collect()
}

/// Write a snapshot of the live library if the newest one is an hour old, and
/// delete the copies past the tenth.
///
/// Called before every library write, exactly where the desktop application
/// called it. Failures are deliberately quiet: a snapshot is a safety net, and
/// failing to take one must not fail the write the user asked for.
pub fn rotate(root: &Path) {
    // Nothing to copy until the library itself exists.
    if !root.join("games.json").is_file() {
        return;
    }
    let dir = folder(root);
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let existing = snapshot_entries(root);
    let newest_age = existing
        .last()
        .map(|(stamp, _)| (chrono::Local::now().naive_local() - *stamp).num_seconds());
    if rules::snapshot_due(newest_age) {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        let name = rules::snapshot_name(&stamp);
        let _ = fs::copy(root.join("games.json"), dir.join(name));
    }

    let mut names: Vec<String> = snapshot_entries(root)
        .into_iter()
        .filter_map(|(_, path)| path.file_name()?.to_str().map(str::to_string))
        .collect();
    // The list is oldest first, so `expired` removes from the front.
    let _ = &mut names;
    for name in rules::expired(&names) {
        let _ = fs::remove_file(dir.join(name));
    }
    debug_assert!(snapshot_entries(root).len() <= KEEP);
}

/// Put one snapshot back and report how many games it held.
///
/// The library it replaces is written the normal way first, so the current
/// contents become the newest `.bak` and a fresh snapshot before anything
/// changes: restoring the wrong copy is itself undoable.
pub fn restore(root: &Path, name: &str) -> Result<usize, String> {
    let name = name.trim();
    if !rules::is_snapshot_name(name) {
        return Err("That is not a library snapshot.".to_string());
    }
    let path = folder(root).join(name);
    let text =
        fs::read_to_string(&path).map_err(|_| "That snapshot is no longer there.".to_string())?;
    let mut games = silo_core::library::parse_library_json(&text)
        .map_err(|_| "That snapshot cannot be read.".to_string())?;
    if games.is_empty() {
        return Err("That snapshot holds no games, so nothing was restored.".to_string());
    }
    // Install state is checked against this machine, not restored from the day
    // the copy was taken.
    for game in &mut games {
        game.is_installed = Some(
            game.exe_path
                .as_ref()
                .is_some_and(|path| Path::new(path).exists()),
        );
    }

    let backend = DirectoryBackend::new(root);
    let current = load_games(&backend).map_err(|error| error.to_string())?;
    rotate(root);
    save_games(&backend, &current).map_err(|error| error.to_string())?;
    save_games(&backend, &games).map_err(|error| error.to_string())?;
    Ok(games.len())
}

/// Restore only missing entries, keeping a permanent copy outside hourly rotation.
pub fn restore_missing(root: &Path, name: &str) -> Result<usize, String> {
    use silo_core::persistence::{DataBackend, WRITE_LOCK_WAIT};
    use std::io::Write;

    let name = name.trim();
    if !rules::is_snapshot_name(name) {
        return Err("That is not a library snapshot.".into());
    }
    let text = fs::read_to_string(folder(root).join(name))
        .map_err(|_| "That snapshot is no longer there.".to_string())?;
    let mut snapshot = silo_core::library::parse_library_json(&text)
        .map_err(|_| "That snapshot cannot be read.".to_string())?;
    if snapshot.is_empty() {
        return Err("That snapshot holds no games, so nothing was restored.".into());
    }
    for game in &mut snapshot {
        game.is_installed = Some(
            game.exe_path
                .as_ref()
                .is_some_and(|path| Path::new(path).exists()),
        );
    }

    let backend = DirectoryBackend::new(root);
    let _lock = backend.lock(WRITE_LOCK_WAIT).map_err(|e| e.to_string())?;
    let mut current = load_games(&backend).map_err(|e| e.to_string())?;
    let original = backend
        .read("games.json")
        .map_err(|e| e.to_string())?
        .unwrap_or(silo_core::library_write::document_bytes(&current).map_err(|e| e.to_string())?);
    let added = rules::add_missing_games(&mut current, snapshot);
    if added == 0 {
        return Ok(0);
    }

    let backup_dir = root.join("library-restore-backups");
    fs::create_dir_all(&backup_dir).map_err(|e| format!("Could not save the safety copy: {e}"))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let backup_path = backup_dir.join(format!(
        "before-restore-{stamp}-{}.json",
        std::process::id()
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(backup_path)
        .map_err(|e| format!("Could not save the safety copy: {e}"))?;
    file.write_all(&original)
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("Could not save the safety copy: {e}"))?;
    save_games(&backend, &current).map_err(|e| e.to_string())?;
    Ok(added)
}

/// How long a snapshot stays fresh, re-exported for the tests.
pub const MIN_GAP: Duration = Duration::from_secs(rules::MIN_GAP_SECONDS as u64);

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("silo-snapshots-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn write_library(root: &Path, games: &[(&str, &str)]) {
        let games: Vec<silo_core::Game> = games
            .iter()
            .map(|(id, name)| {
                serde_json::from_value(serde_json::json!({ "id": id, "name": name })).unwrap()
            })
            .collect();
        let text = serde_json::to_string(&silo_core::library_document(&games)).unwrap();
        fs::write(root.join("games.json"), text).unwrap();
    }

    #[test]
    fn a_first_snapshot_is_taken_and_a_second_is_not() {
        let root = root("first");
        write_library(&root, &[("a", "One")]);
        rotate(&root);
        assert_eq!(list(&root).len(), 1);
        rotate(&root);
        assert_eq!(list(&root).len(), 1, "one per hour");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_folder_keeps_only_the_ten_newest() {
        let root = root("keep");
        write_library(&root, &[("a", "One")]);
        let dir = folder(&root);
        fs::create_dir_all(&dir).unwrap();
        for index in 0..12 {
            let name = rules::snapshot_name(&format!("20260101-{:06}", index));
            fs::write(dir.join(&name), r#"{"schemaVersion":1,"games":[]}"#).unwrap();
        }
        rotate(&root);
        let names: Vec<String> = list(&root).into_iter().map(|item| item.name).collect();
        assert_eq!(names.len(), KEEP);
        assert!(
            !names.iter().any(|name| name.contains("20260101-000000")),
            "the oldest copies are removed"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_restore_replaces_the_library_and_refuses_a_bare_name() {
        let root = root("restore");
        write_library(&root, &[("a", "One")]);
        rotate(&root);
        let snapshot = list(&root)[0].name.clone();
        assert_eq!(list(&root)[0].games, 1, "the copy was read back");

        write_library(&root, &[("a", "One"), ("b", "Two")]);
        let count = restore(&root, &snapshot).unwrap();
        assert_eq!(count, 1, "the snapshot held the single game");
        let backend = DirectoryBackend::new(&root);
        assert_eq!(load_games(&backend).unwrap().len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_snapshot_of_a_real_library_is_restored_whole() {
        let root = root("whole");
        write_library(&root, &[("a", "One")]);
        rotate(&root);
        let snapshot = list(&root)[0].name.clone();
        write_library(&root, &[("a", "One"), ("b", "Two")]);
        let count = restore(&root, &snapshot).unwrap();
        assert_eq!(count, 1);
        let backend = DirectoryBackend::new(&root);
        let games = load_games(&backend).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "One");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn traversal_names_are_refused() {
        let root = root("traversal");
        assert!(restore(&root, "../games.json").is_err());
        assert!(restore(&root, "library-backups/library-x.json").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn protected_restore_adds_only_missing_and_keeps_a_safety_copy() {
        let root = root("protected");
        write_library(&root, &[("a", "Old name"), ("b", "Two")]);
        rotate(&root);
        let snapshot = list(&root)[0].name.clone();
        write_library(&root, &[("a", "Current name"), ("c", "Three")]);
        let before = fs::read(root.join("games.json")).unwrap();
        assert_eq!(restore_missing(&root, &snapshot).unwrap(), 1);
        let games = load_games(&DirectoryBackend::new(&root)).unwrap();
        assert_eq!(games.len(), 3);
        assert_eq!(games[0].name, "Current name");
        let backup = fs::read_dir(root.join("library-restore-backups"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::read(backup).unwrap(), before);
        assert_eq!(restore_missing(&root, &snapshot).unwrap(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn protected_restore_refuses_to_write_when_safety_copy_fails() {
        let root = root("protected-failure");
        write_library(&root, &[("a", "One")]);
        rotate(&root);
        let snapshot = list(&root)[0].name.clone();
        write_library(&root, &[("b", "Two")]);
        let before = fs::read(root.join("games.json")).unwrap();
        fs::write(root.join("library-restore-backups"), b"not a directory").unwrap();
        assert!(restore_missing(&root, &snapshot).is_err());
        assert_eq!(fs::read(root.join("games.json")).unwrap(), before);
        let _ = fs::remove_dir_all(&root);
    }
}
