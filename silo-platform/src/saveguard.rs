//! SaveGuard's filesystem and archive operations.
//!
//! The decisions (names, retention, archive path safety, plans) live in
//! [`silo_core::saveguard`]. This module writes the zips, stages restores,
//! swaps directories and rolls back on failure. Both frontends call it, so a
//! native backup is byte-for-byte the same archive the desktop application
//! writes.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use silo_core::saveguard::{
    self, BackupPlan, BackupSnapshot, PruneCandidate, RestorePlan, SaveGuardError,
};

/// What a completed archive write produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedArchive {
    pub entries: usize,
    pub size_bytes: u64,
}

/// What a restore changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreOutcome {
    /// The pre-restore safety snapshot's file name, when the save folder existed.
    pub safety_backup: Option<String>,
    /// Files present in the save folder after the restore.
    pub files: usize,
}

/// A folder swap's outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaceOutcome {
    pub safety_backup: Option<String>,
}

/// Open every entry of an archive, so a truncated or empty zip is caught before
/// anyone relies on it. Returns the entry count.
pub fn verify_archive(path: &Path) -> Result<usize, SaveGuardError> {
    let file = File::open(path).map_err(|error| SaveGuardError::Io(error.to_string()))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|error| SaveGuardError::ArchiveUnreadable(error.to_string()))?;
    let count = archive.len();
    if count == 0 {
        return Err(SaveGuardError::EmptyArchive);
    }
    for index in 0..count {
        archive.by_index(index).map_err(|error| {
            SaveGuardError::ArchiveUnreadable(format!("entry {index}: {error}"))
        })?;
    }
    Ok(count)
}

/// Compress `source` into `destination`. Unreadable files are skipped so one
/// locked save does not lose the whole backup, but a backup with nothing in it
/// is refused. The archive is written under a temporary name and only appears
/// at `destination` once it has been read back successfully.
pub fn create_archive(source: &Path, destination: &Path) -> Result<CreatedArchive, SaveGuardError> {
    if !source.is_dir() {
        return Err(SaveGuardError::SaveFolderMissing(
            source.display().to_string(),
        ));
    }
    if destination.exists() {
        return Err(SaveGuardError::AlreadyExists(
            destination.display().to_string(),
        ));
    }
    let Some(parent) = destination.parent() else {
        return Err(SaveGuardError::Io(
            "The backup has no parent directory".to_string(),
        ));
    };
    fs::create_dir_all(parent).map_err(|error| {
        SaveGuardError::Io(format!("Could not prepare the backup folder: {error}"))
    })?;
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| SaveGuardError::Io("The backup name is invalid".to_string()))?;
    let partial = parent.join(format!(".{name}.silo-partial"));

    let result = write_archive(source, &partial);
    let entries = match result {
        Ok(entries) => entries,
        Err(error) => {
            let _ = fs::remove_file(&partial);
            return Err(error);
        }
    };

    // A file that opens is not a backup: read it back before it is published.
    if let Err(error) = verify_archive(&partial) {
        let _ = fs::remove_file(&partial);
        return Err(error);
    }
    if let Err(error) = fs::rename(&partial, destination) {
        let _ = fs::remove_file(&partial);
        return Err(SaveGuardError::Io(format!(
            "Could not publish the backup: {error}"
        )));
    }
    let size_bytes = fs::metadata(destination)
        .map(|metadata| metadata.len())
        .unwrap_or_default();
    Ok(CreatedArchive {
        entries,
        size_bytes,
    })
}

/// Compress several save roots into one archive, each beneath its own folder
/// name. This is the Gaming Mode watcher's archive shape and is preserved
/// exactly: `<root name>/<relative path>`.
pub fn create_archive_from_roots(
    roots: &[PathBuf],
    destination: &Path,
) -> Result<CreatedArchive, SaveGuardError> {
    if roots.is_empty() {
        return Err(SaveGuardError::NoSavePath);
    }
    if destination.exists() {
        return Err(SaveGuardError::AlreadyExists(
            destination.display().to_string(),
        ));
    }
    let Some(parent) = destination.parent() else {
        return Err(SaveGuardError::Io(
            "The backup has no parent directory".to_string(),
        ));
    };
    fs::create_dir_all(parent).map_err(|error| {
        SaveGuardError::Io(format!("Could not prepare the backup folder: {error}"))
    })?;
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| SaveGuardError::Io("The backup name is invalid".to_string()))?;
    let partial = parent.join(format!(".{name}.silo-partial"));

    let result = write_archive_from_roots(roots, &partial);
    let entries = match result {
        Ok(entries) => entries,
        Err(error) => {
            let _ = fs::remove_file(&partial);
            return Err(error);
        }
    };
    if let Err(error) = verify_archive(&partial) {
        let _ = fs::remove_file(&partial);
        return Err(error);
    }
    if let Err(error) = fs::rename(&partial, destination) {
        let _ = fs::remove_file(&partial);
        return Err(SaveGuardError::Io(format!(
            "Could not publish the backup: {error}"
        )));
    }
    Ok(CreatedArchive {
        entries,
        size_bytes: fs::metadata(destination)
            .map(|metadata| metadata.len())
            .unwrap_or_default(),
    })
}

fn write_archive_from_roots(
    roots: &[PathBuf],
    destination: &Path,
) -> Result<usize, SaveGuardError> {
    let file = File::create(destination)
        .map_err(|error| SaveGuardError::Io(format!("Could not create the backup: {error}")))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::FileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o755);
    let mut files_added = 0usize;

    for root in roots {
        let Some(root_name) = root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        for entry in walkdir::WalkDir::new(root)
            .into_iter()
            .filter_map(Result::ok)
        {
            let path = entry.path();
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            let suffix = relative.to_string_lossy().replace('\\', "/");
            if entry.file_type().is_dir() {
                if !suffix.is_empty() {
                    let _ = zip.add_directory(format!("{root_name}/{suffix}"), options);
                }
                continue;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let Ok(mut file) = File::open(path) else {
                continue;
            };
            let mut buffer = Vec::new();
            if file.read_to_end(&mut buffer).is_ok()
                && zip
                    .start_file(format!("{root_name}/{suffix}"), options)
                    .is_ok()
                && zip.write_all(&buffer).is_ok()
            {
                files_added += 1;
            }
        }
    }
    if files_added == 0 {
        return Err(SaveGuardError::NoReadableFiles);
    }
    zip.finish()
        .map_err(|error| SaveGuardError::Io(format!("Could not finish the backup: {error}")))?;
    Ok(files_added)
}

fn write_archive(source: &Path, destination: &Path) -> Result<usize, SaveGuardError> {
    let file = File::create(destination)
        .map_err(|error| SaveGuardError::Io(format!("Could not create the backup: {error}")))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::FileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o755);

    let mut files_added = 0usize;
    let mut skipped = 0usize;
    for entry in walkdir::WalkDir::new(source)
        .into_iter()
        .filter_map(Result::ok)
    {
        let path = entry.path();
        let Ok(relative) = path.strip_prefix(source) else {
            continue;
        };
        let name = relative.to_string_lossy().replace('\\', "/");
        if entry.file_type().is_dir() {
            if !name.is_empty() {
                let _ = zip.add_directory(&name, options);
            }
            continue;
        }
        if !entry.file_type().is_file() {
            // A save folder is data, not a filesystem graph: links are skipped
            // rather than followed somewhere outside the game's saves.
            skipped += 1;
            continue;
        }
        let Ok(mut file) = File::open(path) else {
            skipped += 1;
            continue;
        };
        let mut buffer = Vec::new();
        if file.read_to_end(&mut buffer).is_err()
            || zip.start_file(&name, options).is_err()
            || zip.write_all(&buffer).is_err()
        {
            skipped += 1;
        } else {
            files_added += 1;
        }
    }
    if files_added == 0 {
        return Err(SaveGuardError::NoReadableFiles);
    }
    let _ = skipped;
    zip.finish()
        .map_err(|error| SaveGuardError::Io(format!("Could not finish the backup: {error}")))?;
    Ok(files_added)
}

/// Every archive in `directory`, newest first. A missing directory is simply an
/// empty list: a game that has never been backed up is not an error.
pub fn list_archives(directory: &Path) -> Result<Vec<BackupSnapshot>, SaveGuardError> {
    if !directory.is_dir() {
        return Ok(Vec::new());
    }
    let mut snapshots = Vec::new();
    let entries = fs::read_dir(directory)
        .map_err(|error| SaveGuardError::Io(format!("Could not read backups: {error}")))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("zip") {
            continue;
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(mut snapshot) = saveguard::parse_backup_snapshot(&name) else {
            continue;
        };
        if let Ok(metadata) = entry.metadata() {
            snapshot.size_bytes = metadata.len();
        }
        snapshots.push(snapshot);
    }
    saveguard::sort_newest_first(&mut snapshots);
    Ok(snapshots)
}

/// Resolve a name inside a game's backup directory, refusing anything that
/// escapes it — including through a link.
pub fn backup_path(directory: &Path, name: &str) -> Result<PathBuf, SaveGuardError> {
    saveguard::validate_backup_name(name)?;
    if !directory.is_dir() {
        return Err(SaveGuardError::BackupsDirectoryMissing);
    }
    let canonical_directory = directory
        .canonicalize()
        .map_err(|error| SaveGuardError::Io(format!("Invalid backups directory: {error}")))?;
    let target = directory.join(name);
    if target.exists() {
        let canonical_target = target
            .canonicalize()
            .map_err(|error| SaveGuardError::Io(format!("Invalid backup file: {error}")))?;
        if !canonical_target.starts_with(&canonical_directory) {
            return Err(SaveGuardError::InvalidBackupName(
                "path outside backup directory",
            ));
        }
    }
    Ok(target)
}

/// Remove one backup. A name that is already gone is not an error, matching the
/// desktop application.
pub fn delete_archive(directory: &Path, name: &str) -> Result<(), SaveGuardError> {
    let path = backup_path(directory, name)?;
    if path.exists() {
        fs::remove_file(&path)
            .map_err(|error| SaveGuardError::Io(format!("Could not remove the backup: {error}")))?;
    }
    Ok(())
}

/// Keep at most `max_backups` automatic archives. Manual ones are never pruned.
pub fn prune_auto_archives(
    directory: &Path,
    max_backups: usize,
) -> Result<Vec<String>, SaveGuardError> {
    if !directory.is_dir() {
        return Ok(Vec::new());
    }
    let mut candidates = Vec::new();
    let entries = fs::read_dir(directory)
        .map_err(|error| SaveGuardError::Io(format!("Could not read backups: {error}")))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("zip") {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("auto_") {
            continue;
        }
        let Some(modified) = entry
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok())
        else {
            continue;
        };
        let modified_ms = modified
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or_default();
        candidates.push(PruneCandidate {
            name,
            modified_ms,
            is_auto: true,
        });
    }
    let remove = saveguard::prune_plan(candidates, max_backups);
    for name in &remove {
        let _ = fs::remove_file(directory.join(name));
    }
    Ok(remove)
}

fn timestamp() -> String {
    chrono::Local::now().format("%Y%m%d_%H%M%S").to_string()
}

fn existing_names(directory: &Path) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(entries) = fs::read_dir(directory) {
        for entry in entries.flatten() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    names
}

/// Create one manual backup according to `plan`, returning the archive that was
/// written. Never overwrites: a name collision gains a numeric suffix.
pub fn create_manual_backup(plan: &BackupPlan) -> Result<BackupSnapshot, SaveGuardError> {
    if !plan.save_path.is_dir() {
        return Err(SaveGuardError::SaveFolderMissing(
            plan.save_path.display().to_string(),
        ));
    }
    fs::create_dir_all(&plan.backups_dir).map_err(|error| {
        SaveGuardError::Io(format!("Could not prepare the backup folder: {error}"))
    })?;
    let proposed = saveguard::manual_backup_file_name(plan.custom_name.as_deref(), &timestamp());
    let name = saveguard::unique_file_name(&existing_names(&plan.backups_dir), &proposed);
    let created = create_archive(&plan.save_path, &plan.backups_dir.join(&name))?;
    let _ = prune_auto_archives(&plan.backups_dir, plan.limit);
    let mut snapshot = saveguard::parse_backup_snapshot(&name)
        .ok_or_else(|| SaveGuardError::Io("The backup name could not be read back".to_string()))?;
    snapshot.size_bytes = created.size_bytes;
    Ok(snapshot)
}

/// Create an automatic snapshot named from the supplied timestamp.
pub fn create_auto_backup(
    save_path: &Path,
    backups_dir: &Path,
    timestamp: &str,
    limit: usize,
) -> Result<BackupSnapshot, SaveGuardError> {
    if !save_path.is_dir() {
        return Err(SaveGuardError::SaveFolderMissing(
            save_path.display().to_string(),
        ));
    }
    fs::create_dir_all(backups_dir).map_err(|error| {
        SaveGuardError::Io(format!("Could not prepare the backup folder: {error}"))
    })?;
    let proposed = saveguard::auto_backup_file_name(timestamp);
    let name = saveguard::unique_file_name(&existing_names(backups_dir), &proposed);
    let created = create_archive(save_path, &backups_dir.join(&name))?;
    let _ = prune_auto_archives(backups_dir, limit);
    let mut snapshot = saveguard::parse_backup_snapshot(&name)
        .ok_or_else(|| SaveGuardError::Io("The backup name could not be read back".to_string()))?;
    snapshot.size_bytes = created.size_bytes;
    Ok(snapshot)
}

/// Count files under `path` (not directories). Missing folders count as zero.
pub fn count_files(path: &Path) -> usize {
    if !path.is_dir() {
        return 0;
    }
    walkdir::WalkDir::new(path)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .count()
}

/// Extract a save archive into `destination`, refusing any entry that would
/// escape it. A single wrapping folder, as written by older SILO versions, is
/// stripped so the contents land directly in the save folder.
pub fn extract_archive(zip_path: &Path, destination: &Path) -> Result<usize, SaveGuardError> {
    let file = File::open(zip_path).map_err(|error| SaveGuardError::Io(error.to_string()))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|error| SaveGuardError::ArchiveUnreadable(error.to_string()))?;

    let mut names = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|error| {
            SaveGuardError::ArchiveUnreadable(format!("entry {index}: {error}"))
        })?;
        let Some(normalized) = saveguard::normalize_archive_entry(entry.name()) else {
            return Err(SaveGuardError::UnsafeArchivePath(entry.name().to_string()));
        };
        names.push(normalized);
    }
    let common_root = saveguard::common_root(&names);
    let mut files = 0usize;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| {
            SaveGuardError::ArchiveUnreadable(format!("entry {index}: {error}"))
        })?;
        let Some(relative) =
            saveguard::relative_archive_entry(entry.name(), common_root.as_deref())
        else {
            continue;
        };
        let relative = relative.trim_end_matches('/');
        if relative.is_empty() {
            continue;
        }
        let target = destination.join(relative);
        if !target.starts_with(destination) {
            return Err(SaveGuardError::UnsafeArchivePath(entry.name().to_string()));
        }
        if entry.is_dir() || entry.name().ends_with('/') {
            fs::create_dir_all(&target).map_err(|error| {
                SaveGuardError::Io(format!("Could not create {}: {error}", target.display()))
            })?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                SaveGuardError::Io(format!("Could not create {}: {error}", parent.display()))
            })?;
        }
        let mut output = File::create(&target).map_err(|error| {
            SaveGuardError::Io(format!("Could not write {}: {error}", target.display()))
        })?;
        std::io::copy(&mut entry, &mut output).map_err(|error| {
            SaveGuardError::Io(format!("Could not write {}: {error}", target.display()))
        })?;
        files += 1;
    }
    if files == 0 {
        return Err(SaveGuardError::EmptyArchive);
    }
    Ok(files)
}

/// Copy a save folder's files and folders into an empty staging folder. Links
/// are skipped rather than followed.
pub fn copy_directory(from: &Path, into: &Path) -> Result<usize, SaveGuardError> {
    let mut copied = 0usize;
    for entry in walkdir::WalkDir::new(from).min_depth(1) {
        let entry = entry.map_err(|error| {
            SaveGuardError::Io(format!("Could not read {}: {error}", from.display()))
        })?;
        let relative = entry.path().strip_prefix(from).map_err(|error| {
            SaveGuardError::Io(format!(
                "Could not place {}: {error}",
                entry.path().display()
            ))
        })?;
        let target = into.join(relative);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target).map_err(|error| {
                SaveGuardError::Io(format!("Could not create {}: {error}", target.display()))
            })?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    SaveGuardError::Io(format!("Could not create {}: {error}", parent.display()))
                })?;
            }
            fs::copy(entry.path(), &target).map_err(|error| {
                SaveGuardError::Io(format!(
                    "Could not copy {}: {error}",
                    entry.path().display()
                ))
            })?;
            copied += 1;
        }
    }
    if copied == 0 {
        return Err(SaveGuardError::Io(format!(
            "{} holds no files to bring across",
            from.display()
        )));
    }
    Ok(copied)
}

fn unique_sibling(path: &Path, purpose: &str) -> Result<PathBuf, SaveGuardError> {
    let parent = path
        .parent()
        .ok_or_else(|| SaveGuardError::Io("Save folder has no parent directory".to_string()))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| SaveGuardError::Io("Save folder name is invalid".to_string()))?;
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S_%3f");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos())
        .unwrap_or_default();
    Ok(parent.join(format!(".{name}_silo_{purpose}_{stamp}_{nanos}")))
}

/// Build a folder beside the save folder, then swap it into place. The current
/// contents are snapshotted into `backups_dir` first, and nothing replaces the
/// live folder until the staged one is complete. A failure in `populate` or the
/// swap leaves the live folder exactly as it was.
pub fn replace_directory(
    save_path: &Path,
    backups_dir: &Path,
    purpose: &str,
    populate: impl FnOnce(&Path) -> Result<(), SaveGuardError>,
) -> Result<ReplaceOutcome, SaveGuardError> {
    if save_path.exists() && !save_path.is_dir() {
        return Err(SaveGuardError::SaveFolderNotDirectory(
            save_path.display().to_string(),
        ));
    }
    let parent = save_path
        .parent()
        .ok_or_else(|| SaveGuardError::Io("Save folder has no parent directory".to_string()))?;
    fs::create_dir_all(parent)
        .map_err(|error| SaveGuardError::Io(format!("Could not prepare save folder: {error}")))?;

    let staging_dir = unique_sibling(save_path, &format!("{purpose}_staging"))?;
    fs::create_dir(&staging_dir).map_err(|error| {
        SaveGuardError::Io(format!(
            "Could not create {purpose} staging folder: {error}"
        ))
    })?;

    if let Err(error) = populate(&staging_dir) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(error);
    }

    let mut safety_backup = None;
    if save_path.is_dir() {
        fs::create_dir_all(backups_dir).map_err(|error| {
            SaveGuardError::Io(format!("Could not prepare backup folder: {error}"))
        })?;
        let proposed = format!("manual_{}_Before%20{}.zip", timestamp(), purpose);
        let name = saveguard::unique_file_name(&existing_names(backups_dir), &proposed);
        if let Err(error) = create_archive(save_path, &backups_dir.join(&name)) {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(SaveGuardError::Io(format!(
                "Could not create the pre-{purpose} safety backup: {error}"
            )));
        }
        safety_backup = Some(name);
    }

    let previous_dir = unique_sibling(save_path, &format!("{purpose}_previous"))?;
    let had_existing_save = save_path.is_dir();
    if had_existing_save {
        if let Err(error) = fs::rename(save_path, &previous_dir) {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(SaveGuardError::Io(format!(
                "Could not prepare current save for {purpose}. Is the game still running? {error}"
            )));
        }
    }

    if let Err(error) = fs::rename(&staging_dir, save_path) {
        if had_existing_save {
            let _ = fs::rename(&previous_dir, save_path);
        }
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(SaveGuardError::Io(format!(
            "Could not apply {purpose}d save: {error}"
        )));
    }

    if had_existing_save {
        let _ = fs::remove_dir_all(&previous_dir);
    }
    Ok(ReplaceOutcome { safety_backup })
}

/// Restore one archive over the game's save folder.
pub fn restore_backup(plan: &RestorePlan) -> Result<RestoreOutcome, SaveGuardError> {
    let backup = backup_path(&plan.backups_dir, &plan.backup_name)?;
    if !backup.is_file() {
        return Err(SaveGuardError::BackupMissing(plan.backup_name.clone()));
    }
    let outcome = replace_directory(&plan.save_path, &plan.backups_dir, "restore", |staging| {
        extract_archive(&backup, staging)
            .map(|_| ())
            .map_err(|error| {
                SaveGuardError::Io(format!("Backup could not be extracted safely: {error}"))
            })
    })?;
    Ok(RestoreOutcome {
        safety_backup: outcome.safety_backup,
        files: count_files(&plan.save_path),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "silo-saveguard-{label}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    #[test]
    fn a_backup_contains_nested_files_and_restores_them() {
        let root = temp_dir("roundtrip");
        let saves = root.join("saves");
        write(&saves.join("profile.sav"), "first");
        write(&saves.join("nested/options.ini"), "second");
        let backups = root.join("backups");
        fs::create_dir_all(&backups).unwrap();

        let plan = BackupPlan::new("game", saves.clone(), backups.clone(), Some(5), None).unwrap();
        let snapshot = create_manual_backup(&plan).unwrap();
        assert!(snapshot.name.starts_with("manual_"));
        assert!(!snapshot.is_auto);
        assert!(snapshot.size_bytes > 0);
        assert!(backups.join(&snapshot.name).is_file());

        // The archive really holds the save files.
        let file = File::open(backups.join(&snapshot.name)).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut names: Vec<String> = (0..archive.len())
            .map(|index| archive.by_index(index).unwrap().name().to_string())
            .collect();
        names.sort();
        // Directories are written explicitly, exactly as the desktop archive did.
        assert_eq!(names, vec!["nested/", "nested/options.ini", "profile.sav"]);

        write(&saves.join("profile.sav"), "changed");
        let restore =
            RestorePlan::new("game", &snapshot.name, saves.clone(), backups.clone()).unwrap();
        let outcome = restore_backup(&restore).unwrap();
        assert_eq!(outcome.files, 2);
        assert!(outcome.safety_backup.is_some());
        assert_eq!(
            fs::read_to_string(saves.join("profile.sav")).unwrap(),
            "first"
        );
        assert_eq!(
            fs::read_to_string(saves.join("nested/options.ini")).unwrap(),
            "second"
        );
        // The pre-restore contents are recoverable from the safety snapshot.
        let safety = backups.join(outcome.safety_backup.unwrap());
        assert!(safety.is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_multi_root_archive_keeps_each_root_name_and_nested_structure() {
        let root = temp_dir("roots");
        let first = root.join("One");
        let second = root.join("Two");
        write(&first.join("a.sav"), "a");
        write(&second.join("nested/b.ini"), "b");
        let destination = root.join("auto_20240101_120000.zip");

        let created = create_archive_from_roots(&[first, second], &destination).unwrap();
        assert_eq!(created.entries, 2);
        let file = File::open(&destination).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut names: Vec<String> = (0..archive.len())
            .map(|index| archive.by_index(index).unwrap().name().to_string())
            .collect();
        names.sort();
        // The root itself is implied by its files, exactly as the watcher wrote it.
        assert_eq!(names, vec!["One/a.sav", "Two/nested/", "Two/nested/b.ini"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_second_backup_in_the_same_second_does_not_overwrite() {
        let root = temp_dir("unique");
        let saves = root.join("saves");
        write(&saves.join("a.sav"), "data");
        let backups = root.join("backups");
        let plan = BackupPlan::new("game", saves, backups.clone(), Some(5), None).unwrap();
        let first = create_manual_backup(&plan).unwrap();
        let second = create_manual_backup(&plan).unwrap();
        assert_ne!(first.name, second.name);
        assert_eq!(list_archives(&backups).unwrap().len(), 2);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_empty_or_missing_save_folder_is_refused() {
        let root = temp_dir("empty");
        let saves = root.join("saves");
        fs::create_dir_all(&saves).unwrap();
        let backups = root.join("backups");
        let plan = BackupPlan::new("game", saves.clone(), backups.clone(), None, None).unwrap();
        assert_eq!(
            create_manual_backup(&plan).unwrap_err(),
            SaveGuardError::NoReadableFiles
        );
        let missing = root.join("missing");
        let plan = BackupPlan::new("game", missing, backups, None, None).unwrap();
        assert!(matches!(
            create_manual_backup(&plan).unwrap_err(),
            SaveGuardError::SaveFolderMissing(_)
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_corrupt_backup_is_rejected_before_the_live_save_is_touched() {
        let root = temp_dir("corrupt");
        let saves = root.join("saves");
        write(&saves.join("profile.sav"), "live");
        let backups = root.join("backups");
        fs::create_dir_all(&backups).unwrap();
        fs::write(backups.join("manual_20240101_120000.zip"), b"not a zip").unwrap();

        let plan = RestorePlan::new(
            "game",
            "manual_20240101_120000.zip",
            saves.clone(),
            backups.clone(),
        )
        .unwrap();
        assert!(restore_backup(&plan).is_err());
        assert_eq!(
            fs::read_to_string(saves.join("profile.sav")).unwrap(),
            "live"
        );
        // No staging or previous folders were left beside the save folder.
        let leftovers: Vec<_> = fs::read_dir(root.join(""))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".saves_silo_")
            })
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_zip_slip_entry_is_refused() {
        let root = temp_dir("zipslip");
        let zip_path = root.join("evil.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            zip.start_file("../escape.sav", zip::write::FileOptions::default())
                .unwrap();
            zip.write_all(b"escape").unwrap();
            zip.finish().unwrap();
        }
        let destination = root.join("destination");
        fs::create_dir_all(&destination).unwrap();
        assert!(matches!(
            extract_archive(&zip_path, &destination).unwrap_err(),
            SaveGuardError::UnsafeArchivePath(_)
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_older_archive_with_one_wrapping_folder_lands_flat() {
        let root = temp_dir("wrapped");
        let zip_path = root.join("wrapped.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            zip.add_directory("Saves/", zip::write::FileOptions::default())
                .unwrap();
            zip.start_file("Saves/profile.sav", zip::write::FileOptions::default())
                .unwrap();
            zip.write_all(b"wrapped").unwrap();
            zip.start_file(
                "Saves/nested/options.ini",
                zip::write::FileOptions::default(),
            )
            .unwrap();
            zip.write_all(b"nested").unwrap();
            zip.finish().unwrap();
        }
        let destination = root.join("destination");
        fs::create_dir_all(&destination).unwrap();
        assert_eq!(extract_archive(&zip_path, &destination).unwrap(), 2);
        assert_eq!(
            fs::read_to_string(destination.join("profile.sav")).unwrap(),
            "wrapped"
        );
        assert_eq!(
            fs::read_to_string(destination.join("nested/options.ini")).unwrap(),
            "nested"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn retention_keeps_manual_backups_and_the_newest_automatic_ones() {
        let root = temp_dir("prune");
        let saves = root.join("saves");
        write(&saves.join("a.sav"), "data");
        let backups = root.join("backups");
        fs::create_dir_all(&backups).unwrap();
        for name in [
            "auto_20240101_010101.zip",
            "auto_20240102_010101.zip",
            "auto_20240103_010101.zip",
            "manual_20240104_010101.zip",
        ] {
            let _ = create_archive(&saves, &backups.join(name)).unwrap();
        }
        let removed = prune_auto_archives(&backups, 1).unwrap();
        assert_eq!(removed.len(), 2);
        let names: Vec<String> = list_archives(&backups)
            .unwrap()
            .into_iter()
            .map(|snapshot| snapshot.name)
            .collect();
        assert!(names.contains(&"manual_20240104_010101.zip".to_string()));
        assert_eq!(
            names
                .iter()
                .filter(|name| name.starts_with("auto_"))
                .count(),
            1
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_backup_name_cannot_reach_outside_the_backup_folder() {
        let root = temp_dir("names");
        let backups = root.join("backups");
        fs::create_dir_all(&backups).unwrap();
        assert!(matches!(
            backup_path(&backups, "../outside.zip").unwrap_err(),
            SaveGuardError::InvalidBackupName(_)
        ));
        assert!(matches!(
            backup_path(&root.join("missing"), "x.zip").unwrap_err(),
            SaveGuardError::BackupsDirectoryMissing
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_locked_save_file_is_skipped_but_the_rest_is_backed_up() {
        use std::os::windows::fs::OpenOptionsExt;

        let root = temp_dir("locked");
        let saves = root.join("saves");
        write(&saves.join("available.sav"), "readable");
        write(&saves.join("locked.sav"), "locked");
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(saves.join("locked.sav"))
            .unwrap();

        let backups = root.join("backups");
        let plan = BackupPlan::new("game", saves, backups.clone(), None, None).unwrap();
        let snapshot = create_manual_backup(&plan).unwrap();
        let file = File::open(backups.join(snapshot.name)).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let names: Vec<String> = (0..archive.len())
            .map(|index| archive.by_index(index).unwrap().name().to_string())
            .collect();
        assert!(names.contains(&"available.sav".to_string()));
        assert!(!names.contains(&"locked.sav".to_string()));
        drop(locked);
        let _ = fs::remove_dir_all(&root);
    }
}
