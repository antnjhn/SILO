//! SaveGuard's domain: backup records, naming, validation and archive safety.
//!
//! The rules here were extracted from the Tauri command layer without changing
//! the on-disk names: automatic snapshots are `auto_YYYYMMDD_HHMMSS.zip`, manual
//! ones are `manual_YYYYMMDD_HHMMSS[_Custom%20Name].zip`, and legacy
//! `backup_*.zip` files still parse. Nothing in this module reads a file or
//! opens an archive; [`silo_platform::saveguard`] performs the I/O and calls
//! these decisions.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// A SaveGuard failure with a message that can be shown to the user unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveGuardError {
    /// A game id that could leave its backup directory.
    InvalidGameId,
    /// A backup name containing `..`, a separator, or nothing at all.
    InvalidBackupName(&'static str),
    /// The game has no configured save folder.
    NoSavePath,
    /// The configured save folder is not there.
    SaveFolderMissing(String),
    /// The configured save folder exists but is not a folder.
    SaveFolderNotDirectory(String),
    /// No file in the save folder could be read (empty, or all locked).
    NoReadableFiles,
    /// The named backup does not exist.
    BackupMissing(String),
    /// The per-game backups directory does not exist.
    BackupsDirectoryMissing,
    /// The archive is not a readable zip.
    ArchiveUnreadable(String),
    /// The archive has no entries.
    EmptyArchive,
    /// An entry would escape the extraction directory.
    UnsafeArchivePath(String),
    /// The destination name is already used.
    AlreadyExists(String),
    /// The backup could not be written because the disk refused the write.
    Io(String),
}

impl std::fmt::Display for SaveGuardError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveGuardError::InvalidGameId => {
                write!(formatter, "Invalid game id: path traversal characters detected")
            }
            SaveGuardError::InvalidBackupName(reason) => {
                write!(formatter, "Invalid backup name: {reason}")
            }
            SaveGuardError::NoSavePath => write!(formatter, "No save path configured for this game"),
            SaveGuardError::SaveFolderMissing(path) => {
                write!(formatter, "Save folder does not exist: {path}")
            }
            SaveGuardError::SaveFolderNotDirectory(path) => {
                write!(formatter, "Save path is not a folder: {path}")
            }
            SaveGuardError::NoReadableFiles => write!(
                formatter,
                "No files could be read from the save directory - it may be empty or all files are locked"
            ),
            SaveGuardError::BackupMissing(name) => {
                write!(formatter, "Backup file does not exist: {name}")
            }
            SaveGuardError::BackupsDirectoryMissing => {
                write!(formatter, "Backups directory does not exist")
            }
            SaveGuardError::ArchiveUnreadable(reason) => {
                write!(formatter, "Backup could not be read safely: {reason}")
            }
            SaveGuardError::EmptyArchive => write!(formatter, "The backup holds no files"),
            SaveGuardError::UnsafeArchivePath(path) => {
                write!(formatter, "Backup contains an unsafe path: {path}")
            }
            SaveGuardError::AlreadyExists(name) => {
                write!(formatter, "A backup named {name} already exists")
            }
            SaveGuardError::Io(reason) => write!(formatter, "{reason}"),
        }
    }
}

impl std::error::Error for SaveGuardError {}

impl From<SaveGuardError> for String {
    fn from(error: SaveGuardError) -> Self {
        error.to_string()
    }
}

/// One backup archive as the interface displays it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupSnapshot {
    pub name: String,
    pub timestamp: String,
    pub size_bytes: u64,
    pub is_auto: bool,
    pub custom_name: Option<String>,
}

/// Parse a backup file name into its snapshot metadata. The caller fills in
/// `size_bytes` from filesystem metadata.
pub fn parse_backup_snapshot(filename: &str) -> Option<BackupSnapshot> {
    if !filename.ends_with(".zip") {
        return None;
    }

    // auto_YYYYMMDD_HHMMSS.zip or manual_YYYYMMDD_HHMMSS_CustomName.zip
    let is_auto = filename.starts_with("auto_");
    let mut custom_name = None;

    let name_without_ext = filename.strip_suffix(".zip").unwrap_or(filename);
    let parts: Vec<&str> = name_without_ext.splitn(4, '_').collect();

    let timestamp_str = if parts.len() >= 3 {
        format!("{}_{}", parts[1], parts[2])
    } else if name_without_ext.starts_with("backup_") {
        name_without_ext.replace("backup_", "") // Legacy backups
    } else {
        "Unknown Time".to_string()
    };

    let mut formatted_time = timestamp_str.clone();
    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(&timestamp_str, "%Y%m%d_%H%M%S") {
        formatted_time = dt.format("%Y-%m-%d %H:%M:%S").to_string();
    }

    if parts.len() == 4 && !is_auto {
        let decoded =
            urlencoding::decode(parts[3]).unwrap_or_else(|_| std::borrow::Cow::Borrowed(parts[3]));
        custom_name = Some(decoded.into_owned());
    }

    Some(BackupSnapshot {
        name: filename.to_string(),
        timestamp: formatted_time,
        size_bytes: 0,
        is_auto,
        custom_name,
    })
}

/// Newest first, exactly as the desktop application orders snapshots.
pub fn sort_newest_first(snapshots: &mut [BackupSnapshot]) {
    snapshots.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
}

/// The stored backup limit, clamped to the value the Edit dialog accepts.
pub fn backup_limit(configured: Option<u32>) -> usize {
    configured.unwrap_or(5).clamp(1, 50) as usize
}

/// Check a game id before it is used as a directory name.
pub fn validate_game_id(game_id: &str) -> Result<(), SaveGuardError> {
    if game_id.trim().is_empty()
        || game_id.contains('/')
        || game_id.contains('\\')
        || game_id.contains("..")
    {
        return Err(SaveGuardError::InvalidGameId);
    }
    Ok(())
}

/// Check a backup file name. The platform layer additionally verifies that the
/// resolved file stays inside the game's backup directory.
pub fn validate_backup_name(name: &str) -> Result<(), SaveGuardError> {
    if name.trim().is_empty() {
        return Err(SaveGuardError::InvalidBackupName("the name is empty"));
    }
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return Err(SaveGuardError::InvalidBackupName(
            "path traversal characters detected",
        ));
    }
    Ok(())
}

/// `manual_YYYYMMDD_HHMMSS[_encoded name].zip`, the format the desktop
/// application has always written.
pub fn manual_backup_file_name(custom_name: Option<&str>, timestamp: &str) -> String {
    match custom_name.map(str::trim) {
        Some(name) if !name.is_empty() => {
            let encoded = urlencoding::encode(name);
            format!("manual_{timestamp}_{encoded}.zip")
        }
        _ => format!("manual_{timestamp}.zip"),
    }
}

/// `auto_YYYYMMDD_HHMMSS.zip`.
pub fn auto_backup_file_name(timestamp: &str) -> String {
    format!("auto_{timestamp}.zip")
}

/// Avoid silently replacing an existing archive: `manual_x.zip` becomes
/// `manual_x_2.zip`, then `_3`, and so on.
pub fn unique_file_name(existing: &[String], proposed: &str) -> String {
    if !existing.iter().any(|name| name == proposed) {
        return proposed.to_string();
    }
    let (stem, extension) = proposed
        .rsplit_once('.')
        .map(|(stem, extension)| (stem, format!(".{extension}")))
        .unwrap_or((proposed, String::new()));
    for suffix in 2..=9999 {
        let candidate = format!("{stem}_{suffix}{extension}");
        if !existing.iter().any(|name| name == &candidate) {
            return candidate;
        }
    }
    format!("{stem}_{}{extension}", uuid::Uuid::new_v4())
}

/// A backup file discovered on disk, used only to decide what retention removes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruneCandidate {
    pub name: String,
    /// Milliseconds since the Unix epoch, so the plan is testable without clocks.
    pub modified_ms: u64,
    pub is_auto: bool,
}

/// Names to delete so at most `max_backups` automatic snapshots remain. Manual
/// backups are never pruned, matching the desktop application.
pub fn prune_plan(mut candidates: Vec<PruneCandidate>, max_backups: usize) -> Vec<String> {
    candidates.retain(|candidate| candidate.is_auto);
    candidates.sort_by_key(|candidate| candidate.modified_ms);
    let remove_count = candidates.len().saturating_sub(max_backups);
    candidates
        .into_iter()
        .take(remove_count)
        .map(|candidate| candidate.name)
        .collect()
}

/// The files an operation would touch, described before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupPlan {
    pub save_path: PathBuf,
    pub backups_dir: PathBuf,
    pub custom_name: Option<String>,
    pub limit: usize,
}

impl BackupPlan {
    pub fn new(
        game_id: &str,
        save_path: PathBuf,
        backups_dir: PathBuf,
        configured_limit: Option<u32>,
        custom_name: Option<String>,
    ) -> Result<Self, SaveGuardError> {
        validate_game_id(game_id)?;
        if save_path.as_os_str().is_empty() {
            return Err(SaveGuardError::NoSavePath);
        }
        Ok(Self {
            save_path,
            backups_dir,
            custom_name,
            limit: backup_limit(configured_limit),
        })
    }
}

/// What a restore will do to the live save folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePlan {
    pub backup_name: String,
    pub save_path: PathBuf,
    pub backups_dir: PathBuf,
}

impl RestorePlan {
    pub fn new(
        game_id: &str,
        backup_name: &str,
        save_path: PathBuf,
        backups_dir: PathBuf,
    ) -> Result<Self, SaveGuardError> {
        validate_game_id(game_id)?;
        validate_backup_name(backup_name)?;
        if save_path.as_os_str().is_empty() {
            return Err(SaveGuardError::NoSavePath);
        }
        Ok(Self {
            backup_name: backup_name.to_string(),
            save_path,
            backups_dir,
        })
    }
}

/// Replace Windows separators and reject anything that is not a plain relative
/// path: absolute names, drive prefixes and `..` are all refused. Paths that
/// pass still have to be joined under the staging directory by the caller.
pub fn normalize_archive_entry(raw: &str) -> Option<String> {
    let normalized = raw.replace('\\', "/");
    if normalized.is_empty() || normalized.starts_with('/') {
        return None;
    }
    if normalized
        .split('/')
        .next()
        .is_some_and(|first| first.len() >= 2 && first.as_bytes()[1] == b':')
    {
        return None;
    }
    let is_directory = normalized.ends_with('/');
    let mut parts = Vec::new();
    for component in normalized.split('/') {
        match component {
            "" | "." => continue,
            ".." => return None,
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return None;
    }
    let joined = parts.join("/");
    Some(if is_directory {
        format!("{joined}/")
    } else {
        joined
    })
}

/// The single wrapping folder some older backups were written with, if every
/// entry lives under it.
pub fn common_root(entries: &[String]) -> Option<String> {
    let mut root: Option<String> = None;
    for entry in entries {
        let is_directory_entry = entry.ends_with('/');
        let mut components = entry.trim_end_matches('/').split('/');
        let first = components.next()?;
        if components.next().is_none() && !is_directory_entry {
            return None;
        }
        match &root {
            None => root = Some(first.to_string()),
            Some(existing) if existing == first => {}
            Some(_) => return None,
        }
    }
    root
}

/// Normalise an entry and strip the archive's single wrapping folder, producing
/// the path relative to the save folder.
pub fn relative_archive_entry(raw: &str, common_root: Option<&str>) -> Option<String> {
    let normalized = normalize_archive_entry(raw)?;
    let is_directory = normalized.ends_with('/');
    let trimmed = normalized.trim_end_matches('/');
    let relative = match common_root {
        Some(root) => {
            if trimmed == root {
                return None;
            }
            trimmed.strip_prefix(&format!("{root}/")).unwrap_or(trimmed)
        }
        None => trimmed,
    };
    if relative.is_empty() {
        return None;
    }
    Some(if is_directory {
        format!("{relative}/")
    } else {
        relative.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_parse_the_existing_names() {
        let auto = parse_backup_snapshot("auto_20240101_120000.zip").unwrap();
        assert!(auto.is_auto);
        assert_eq!(auto.timestamp, "2024-01-01 12:00:00");
        assert_eq!(auto.custom_name, None);

        let manual = parse_backup_snapshot("manual_20240101_120000_My%20Save.zip").unwrap();
        assert!(!manual.is_auto);
        assert_eq!(manual.custom_name.as_deref(), Some("My Save"));

        let without = parse_backup_snapshot("manual_20240101_120000.zip").unwrap();
        assert_eq!(without.custom_name, None);

        let legacy = parse_backup_snapshot("backup_20240101.zip").unwrap();
        assert_eq!(
            legacy.timestamp, "20240101",
            "legacy names keep their raw date"
        );

        let garbage = parse_backup_snapshot("random_thing.zip").unwrap();
        assert_eq!(garbage.timestamp, "Unknown Time");

        assert!(parse_backup_snapshot("auto_20240101_120000.txt").is_none());
        assert!(parse_backup_snapshot("").is_none());
    }

    #[test]
    fn manual_names_keep_the_existing_format_and_encode_custom_names() {
        assert_eq!(
            manual_backup_file_name(None, "20240101_120000"),
            "manual_20240101_120000.zip"
        );
        assert_eq!(
            manual_backup_file_name(Some("   "), "20240101_120000"),
            "manual_20240101_120000.zip"
        );
        assert_eq!(
            manual_backup_file_name(Some(" My Save "), "20240101_120000"),
            "manual_20240101_120000_My%20Save.zip"
        );
    }

    #[test]
    fn unique_names_never_replace_an_existing_archive() {
        let existing = vec!["manual_x.zip".to_string()];
        assert_eq!(unique_file_name(&existing, "manual_y.zip"), "manual_y.zip");
        assert_eq!(
            unique_file_name(&existing, "manual_x.zip"),
            "manual_x_2.zip"
        );
        let existing = vec!["a.zip".to_string(), "a_2.zip".to_string()];
        assert_eq!(unique_file_name(&existing, "a.zip"), "a_3.zip");
    }

    #[test]
    fn names_with_separators_are_refused() {
        assert!(validate_game_id("game").is_ok());
        for bad in ["../game", "a/b", "a\\b", ""] {
            assert!(validate_game_id(bad).is_err(), "{bad:?}");
        }
        assert!(validate_backup_name("manual_x.zip").is_ok());
        for bad in ["../x.zip", "a/b.zip", "a\\b.zip", "  "] {
            assert!(validate_backup_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn retention_only_removes_the_oldest_automatic_snapshots() {
        let candidates = vec![
            PruneCandidate {
                name: "new.zip".into(),
                modified_ms: 300,
                is_auto: true,
            },
            PruneCandidate {
                name: "old.zip".into(),
                modified_ms: 100,
                is_auto: true,
            },
            PruneCandidate {
                name: "manual.zip".into(),
                modified_ms: 50,
                is_auto: false,
            },
            PruneCandidate {
                name: "mid.zip".into(),
                modified_ms: 200,
                is_auto: true,
            },
        ];
        assert_eq!(prune_plan(candidates.clone(), 2), vec!["old.zip"]);
        assert!(prune_plan(candidates, 5).is_empty());
    }

    #[test]
    fn the_limit_matches_the_edit_dialog() {
        assert_eq!(backup_limit(None), 5);
        assert_eq!(backup_limit(Some(0)), 1);
        assert_eq!(backup_limit(Some(50)), 50);
        assert_eq!(backup_limit(Some(500)), 50);
    }

    #[test]
    fn archive_entries_cannot_escape_their_destination() {
        assert_eq!(
            normalize_archive_entry("Saves\\a\\b.sav").as_deref(),
            Some("Saves/a/b.sav")
        );
        assert_eq!(
            normalize_archive_entry("./Saves/a.sav").as_deref(),
            Some("Saves/a.sav")
        );
        for bad in [
            "../evil.sav",
            "a/../../evil",
            "/etc/passwd",
            "C:\\Windows\\x",
            "",
        ] {
            assert!(normalize_archive_entry(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn a_single_wrapping_folder_is_stripped() {
        let entries = vec![
            "Saves/".to_string(),
            "Saves/a.sav".to_string(),
            "Saves/nested/b.sav".to_string(),
        ];
        let root = common_root(&entries);
        assert_eq!(root.as_deref(), Some("Saves"));
        assert_eq!(
            relative_archive_entry("Saves/a.sav", root.as_deref()).as_deref(),
            Some("a.sav")
        );
        assert_eq!(
            relative_archive_entry("Saves/nested/b.sav", root.as_deref()).as_deref(),
            Some("nested/b.sav")
        );
        assert_eq!(relative_archive_entry("Saves/", root.as_deref()), None);

        // A top-level file means there is no wrapping folder to strip.
        let flat = vec!["a.sav".to_string(), "nested/b.sav".to_string()];
        assert_eq!(common_root(&flat), None);
        assert_eq!(
            relative_archive_entry("nested/b.sav", None).as_deref(),
            Some("nested/b.sav")
        );
    }
}
