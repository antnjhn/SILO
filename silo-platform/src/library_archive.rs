//! Full-library ZIP export and transactional import.
//!
//! The decisions — what belongs in an archive, how paths are validated, how
//! conflicts resolve — live in [`silo_core::library_archive`]. This module owns
//! the filesystem and ZIP work:
//!
//! * **Export** enumerates the data root, streams every included file into a
//!   temporary archive beside the destination, writes the manifest with the
//!   checksums it computed, verifies the finished ZIP by reading it back, and
//!   only then renames it into place. A failed export leaves no file that looks
//!   like a valid backup.
//! * **Inspect** validates the archive's paths, limits, manifest, schema and
//!   game/backup relationships without extracting anything.
//! * **Stage** extracts only recognized library files into a temporary directory
//!   outside the live data root, checks every size and checksum, and verifies
//!   that each SaveGuard archive is itself a readable ZIP.
//! * **Commit** takes the data directory's cross-process lock, snapshots the
//!   current `games.json`, copies backups and artwork without overwriting,
//!   writes `games.json` last, and rolls the copied files back if any step fails.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use silo_core::library_archive::{
    archive_contents, build_import_plan, fill_checksums, merge_library, normalize_archive_path,
    parse_archive_library, validate_entries, ArchiveBackup, ArchiveContents, ArchiveEntryMeta,
    ArchiveLimits, Crc32, ExportCandidate, ExportPlan, ImportOptions, LibraryArchiveError,
    LibraryManifest, BACKUPS_DIR, GAMES_FILE, MANIFEST_FILE, SESSIONS_FILE, SETTINGS_FILE,
    WALLPAPERS_DIR,
};
use silo_core::library_write::{document_bytes, load_games, save_games};
use silo_core::saveguard::{normalize_archive_entry, validate_backup_name, validate_game_id};
use silo_core::settings::Settings;
use silo_core::{library_document, DataBackend, Game};
use zip::write::FileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::storage::{write_atomic, DirectoryBackend};

const COPY_BUFFER: usize = 64 * 1024;
const MAX_LIBRARY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;

/// One progress update. `label` is a short, already-human phrase; `done`/`total`
/// are file counts, not bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveProgress {
    pub label: &'static str,
    pub done: usize,
    pub total: usize,
}

impl ArchiveProgress {
    fn new(label: &'static str, done: usize, total: usize) -> Self {
        Self { label, done, total }
    }
}

/// The contents an export would write, without writing anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPreview {
    pub games: usize,
    pub backups: usize,
    pub files: usize,
    pub bytes: u64,
    pub backup_bytes: u64,
    pub skipped: usize,
}

/// A completed export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportOutcome {
    pub path: PathBuf,
    pub games: usize,
    pub backups: usize,
    pub files: usize,
    pub bytes: u64,
}

/// An archive that passed inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPreview {
    pub games: Vec<Game>,
    pub backups: Vec<ArchiveBackup>,
    pub files: usize,
    pub total_bytes: u64,
    pub legacy: bool,
    pub settings_present: bool,
    pub sessions_present: bool,
    pub wallpapers: usize,
    pub skipped_entries: Vec<String>,
}

impl ImportPreview {
    pub fn backup_count(&self) -> usize {
        self.backups.len()
    }

    pub fn backup_count_for(&self, game_id: &str) -> usize {
        self.backups
            .iter()
            .filter(|backup| backup.game_id == game_id)
            .count()
    }
}

/// A staged archive. Dropping it removes the staging directory, so an import
/// that is abandoned or fails cannot leave extracted library data behind.
#[derive(Debug)]
pub struct StagedImport {
    root: PathBuf,
    contents: ArchiveContents,
    manifest: Option<LibraryManifest>,
}

impl StagedImport {
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn contents(&self) -> &ArchiveContents {
        &self.contents
    }

    pub fn manifest(&self) -> Option<&LibraryManifest> {
        self.manifest.as_ref()
    }
}

impl Drop for StagedImport {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// What a commit actually did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportReport {
    pub new_games: usize,
    pub replaced_games: usize,
    pub skipped_games: usize,
    pub imported_backups: usize,
    pub skipped_backups: usize,
    pub wallpapers: usize,
    pub settings_imported: bool,
    pub bytes_copied: u64,
    pub total_games: usize,
}

fn io(error: impl std::fmt::Display) -> LibraryArchiveError {
    LibraryArchiveError::Io(error.to_string())
}

fn unique_sibling(path: &Path, purpose: &str) -> Result<PathBuf, LibraryArchiveError> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .ok_or_else(|| io("the path has no parent directory"))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io("the path has no usable file name"))?;
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    Ok(parent.join(format!(
        ".{name}.silo-{purpose}-{}-{sequence}",
        std::process::id()
    )))
}

/// Every candidate file under `root`, before inclusion rules apply.
///
/// Symlinks are skipped rather than followed: a library archive must not capture
/// a directory outside the data root, even if one is linked into it.
fn export_candidates(
    root: &Path,
) -> Result<(Vec<ExportCandidate>, Option<Vec<u8>>), LibraryArchiveError> {
    let mut candidates = Vec::new();
    let mut settings_bytes = None;

    let games = root.join(GAMES_FILE);
    if games.is_file() {
        candidates.push(ExportCandidate {
            path: GAMES_FILE.to_string(),
            size: fs::metadata(&games).map_err(io)?.len(),
        });
    }

    let settings_path = root.join(SETTINGS_FILE);
    if settings_path.is_file() {
        if let Ok(raw) = fs::read(&settings_path) {
            if let Ok(mut parsed) = serde_json::from_slice::<Settings>(&raw) {
                // A library archive is not a credential store. The SteamGridDB
                // key stays on this machine.
                parsed.sgdb_api_key = None;
                if let Ok(bytes) = serde_json::to_vec_pretty(&parsed) {
                    settings_bytes = Some(bytes);
                    candidates.push(ExportCandidate {
                        path: SETTINGS_FILE.to_string(),
                        size: 0,
                    });
                }
            }
        }
    }

    let sessions = root.join(SESSIONS_FILE);
    if sessions.is_file() {
        candidates.push(ExportCandidate {
            path: SESSIONS_FILE.to_string(),
            size: fs::metadata(&sessions).map_err(io)?.len(),
        });
    }

    for directory in [WALLPAPERS_DIR, BACKUPS_DIR] {
        let base = root.join(directory);
        if !base.is_dir() {
            continue;
        }
        for entry in walkdir::WalkDir::new(&base)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
        {
            if entry.file_type().is_symlink() || !entry.file_type().is_file() {
                continue;
            }
            let relative = match entry.path().strip_prefix(root) {
                Ok(path) => path.to_string_lossy().replace('\\', "/"),
                Err(_) => continue,
            };
            candidates.push(ExportCandidate {
                path: relative,
                size: entry.metadata().map(|meta| meta.len()).map_err(io)?,
            });
        }
    }

    // The settings entry's size is the sanitized document, not the original.
    if let Some(bytes) = &settings_bytes {
        if let Some(entry) = candidates
            .iter_mut()
            .find(|candidate| candidate.path == SETTINGS_FILE)
        {
            entry.size = bytes.len() as u64;
        }
    }

    Ok((candidates, settings_bytes))
}

/// The planned archive, the sanitized settings bytes, and the exact
/// `games.json` bytes that will be written.
type ExportPlanBundle = (ExportPlan, Option<Vec<u8>>, Vec<u8>);

fn plan_for_root(root: &Path, created_at: &str) -> Result<ExportPlanBundle, LibraryArchiveError> {
    // Read games.json once and use exactly these bytes in the archive, so the
    // manifest and the library index cannot disagree if another SILO process
    // writes between planning and zipping. The document is not re-serialized:
    // fields this build does not know about are preserved.
    let games_path = root.join(GAMES_FILE);
    let games_bytes = if games_path.is_file() {
        fs::read(&games_path).map_err(io)?
    } else {
        document_bytes(&[]).map_err(io)?
    };
    let games = parse_archive_library(&String::from_utf8_lossy(&games_bytes))?;
    let (candidates, settings_bytes) = export_candidates(root)?;
    let plan = silo_core::library_archive::plan_export(
        &games,
        candidates,
        created_at,
        silo_core::LIBRARY_SCHEMA_VERSION,
    )?;
    Ok((plan, settings_bytes, games_bytes))
}

/// Inspect what an export would contain. Used by the interface before the user
/// chooses a destination.
pub fn preview_export(root: &Path) -> Result<ExportPreview, LibraryArchiveError> {
    let (plan, _, _) = plan_for_root(root, "preview")?;
    Ok(ExportPreview {
        games: plan.manifest.games.len(),
        backups: plan.backup_count(),
        files: plan.manifest.files.len(),
        bytes: plan.total_bytes,
        backup_bytes: plan.backup_bytes,
        skipped: plan.skipped.len(),
    })
}

fn write_file_entry(
    zip: &mut ZipWriter<File>,
    source: &Path,
    archive_path: &str,
    options: FileOptions,
) -> Result<(u64, u32), LibraryArchiveError> {
    zip.start_file(archive_path, options).map_err(|error| {
        io(format!(
            "could not add {archive_path} to the archive: {error}"
        ))
    })?;
    let mut file = File::open(source)
        .map_err(|error| io(format!("could not read {}: {error}", source.display())))?;
    let mut buffer = vec![0u8; COPY_BUFFER];
    let mut crc = Crc32::new();
    let mut size = 0u64;
    loop {
        let read = file.read(&mut buffer).map_err(io)?;
        if read == 0 {
            break;
        }
        crc.update(&buffer[..read]);
        size += read as u64;
        zip.write_all(&buffer[..read]).map_err(io)?;
    }
    Ok((size, crc.finalize()))
}

fn verify_written_archive(path: &Path, plan: &ExportPlan) -> Result<(), LibraryArchiveError> {
    let file = File::open(path).map_err(io)?;
    let mut archive =
        ZipArchive::new(file).map_err(|error| LibraryArchiveError::NotAZip(error.to_string()))?;
    let mut seen = BTreeMap::new();
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| LibraryArchiveError::NotAZip(error.to_string()))?;
        let name = entry.name().replace('\\', "/");
        if entry.is_dir() {
            continue;
        }
        // Reading to the end makes zip validate the entry's CRC.
        std::io::copy(&mut entry, &mut std::io::sink())
            .map_err(|error| LibraryArchiveError::CorruptBackup(format!("{name}: {error}")))?;
        seen.insert(name, 0u64);
    }
    for expected in &plan.included {
        if !seen.contains_key(expected) {
            return Err(LibraryArchiveError::MissingFile(expected.clone()));
        }
    }
    let mut manifest = archive
        .by_name(MANIFEST_FILE)
        .map_err(|_| LibraryArchiveError::MissingFile(MANIFEST_FILE.to_string()))?;
    let mut text = String::new();
    manifest.read_to_string(&mut text).map_err(io)?;
    let parsed: LibraryManifest = serde_json::from_str(&text)
        .map_err(|error| LibraryArchiveError::MalformedManifest(error.to_string()))?;
    parsed.validate_shape()?;
    Ok(())
}

fn publish_archive(temp: &Path, destination: &Path) -> Result<(), LibraryArchiveError> {
    if destination.exists() {
        let previous = unique_sibling(destination, "previous")?;
        fs::rename(destination, &previous).map_err(|error| {
            io(format!(
                "could not replace {}: {error}",
                destination.display()
            ))
        })?;
        match fs::rename(temp, destination) {
            Ok(()) => {
                let _ = fs::remove_file(&previous);
                Ok(())
            }
            Err(error) => {
                let _ = fs::rename(&previous, destination);
                Err(io(format!(
                    "could not put the archive at {}: {error}",
                    destination.display()
                )))
            }
        }
    } else {
        fs::rename(temp, destination).map_err(|error| {
            io(format!(
                "could not put the archive at {}: {error}",
                destination.display()
            ))
        })
    }
}

/// Write the whole library as a ZIP, verifying it before it becomes visible.
pub fn export_library(
    root: &Path,
    destination: &Path,
    created_at: &str,
    mut progress: impl FnMut(&ArchiveProgress),
) -> Result<ExportOutcome, LibraryArchiveError> {
    if destination.is_dir() {
        return Err(LibraryArchiveError::DestinationExists(
            destination.display().to_string(),
        ));
    }
    let parent = destination
        .parent()
        .ok_or_else(|| io("the export destination has no folder"))?;
    fs::create_dir_all(parent).map_err(io)?;

    let (mut plan, settings_bytes, games_bytes) = plan_for_root(root, created_at)?;
    let total = plan.included.len();
    progress(&ArchiveProgress::new("Preparing archive", 0, total));

    let temp = unique_sibling(destination, "export")?;
    let result = (|| -> Result<(), LibraryArchiveError> {
        let file = File::create(&temp).map_err(io)?;
        let mut zip = ZipWriter::new(file);
        let options = FileOptions::default().compression_method(CompressionMethod::Deflated);
        let mut checksums = BTreeMap::new();

        // games.json first so even a partially-written archive is recognisable
        // as a SILO library; the manifest is written last, once checksums exist.
        let mut ordered = plan.included.clone();
        ordered.sort_by_key(|path| path != GAMES_FILE);
        for (index, relative) in ordered.iter().enumerate() {
            let (size, crc) = if relative == SETTINGS_FILE {
                let bytes = settings_bytes
                    .as_deref()
                    .ok_or_else(|| LibraryArchiveError::MissingFile(SETTINGS_FILE.to_string()))?;
                zip.start_file(SETTINGS_FILE, options).map_err(io)?;
                zip.write_all(bytes).map_err(io)?;
                (bytes.len() as u64, silo_core::library_archive::crc32(bytes))
            } else if relative == GAMES_FILE {
                zip.start_file(GAMES_FILE, options).map_err(io)?;
                zip.write_all(&games_bytes).map_err(io)?;
                (
                    games_bytes.len() as u64,
                    silo_core::library_archive::crc32(&games_bytes),
                )
            } else {
                let source = root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
                if relative.starts_with(&format!("{BACKUPS_DIR}/")) {
                    // Never package a SaveGuard archive that cannot be read back.
                    validate_backup_archive(&source)?;
                }
                write_file_entry(&mut zip, &source, relative, options)?
            };
            checksums.insert(relative.clone(), (size, crc));
            progress(&ArchiveProgress::new("Writing archive", index + 1, total));
        }

        fill_checksums(&mut plan, &checksums);
        let manifest = serde_json::to_vec_pretty(&plan.manifest)
            .map_err(|error| LibraryArchiveError::MalformedManifest(error.to_string()))?;
        zip.start_file(MANIFEST_FILE, options).map_err(io)?;
        zip.write_all(&manifest).map_err(io)?;
        let file = zip.finish().map_err(io)?;
        file.sync_all().map_err(io)?;

        progress(&ArchiveProgress::new("Verifying archive", total, total));
        verify_written_archive(&temp, &plan)?;
        publish_archive(&temp, destination)
    })();

    if let Err(error) = result {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }

    Ok(ExportOutcome {
        path: destination.to_path_buf(),
        games: plan.manifest.games.len(),
        backups: plan.backup_count(),
        files: plan.manifest.files.len(),
        bytes: plan.total_bytes,
    })
}

fn read_small_entry(
    archive: &mut ZipArchive<File>,
    name: &str,
    limit: u64,
) -> Result<Option<Vec<u8>>, LibraryArchiveError> {
    let mut entry = match archive.by_name(name) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(error) => return Err(io(error)),
    };
    if entry.size() > limit {
        return Err(LibraryArchiveError::EntryTooLarge(name.to_string()));
    }
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes).map_err(io)?;
    Ok(Some(bytes))
}

fn archive_entries(
    path: &Path,
) -> Result<(Vec<ArchiveEntryMeta>, ZipArchive<File>), LibraryArchiveError> {
    let file = File::open(path).map_err(io)?;
    let mut archive =
        ZipArchive::new(file).map_err(|error| LibraryArchiveError::NotAZip(error.to_string()))?;
    if archive.is_empty() {
        return Err(LibraryArchiveError::EmptyArchive);
    }
    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|error| {
            LibraryArchiveError::NotAZip(format!("entry {} is unreadable: {error}", index + 1))
        })?;
        let path = normalize_archive_path(entry.name())?;
        entries.push(ArchiveEntryMeta {
            path,
            size: entry.size(),
            compressed_size: entry.compressed_size(),
            is_dir: entry.is_dir(),
        });
    }
    Ok((entries, archive))
}

/// Validate an archive and describe it, without extracting anything.
pub fn inspect_archive(path: &Path) -> Result<ImportPreview, LibraryArchiveError> {
    inspect_archive_with_limits(path, &ArchiveLimits::default())
}

pub fn inspect_archive_with_limits(
    path: &Path,
    limits: &ArchiveLimits,
) -> Result<ImportPreview, LibraryArchiveError> {
    let (entries, mut archive) = archive_entries(path)?;
    validate_entries(&entries, limits)?;

    let manifest = match read_small_entry(&mut archive, MANIFEST_FILE, MAX_MANIFEST_BYTES)? {
        Some(bytes) => {
            let manifest: LibraryManifest = serde_json::from_slice(&bytes)
                .map_err(|error| LibraryArchiveError::MalformedManifest(error.to_string()))?;
            Some(manifest)
        }
        None => None,
    };

    let library_bytes = read_small_entry(&mut archive, GAMES_FILE, MAX_LIBRARY_BYTES)?
        .ok_or_else(|| LibraryArchiveError::MissingFile(GAMES_FILE.to_string()))?;
    let library_text = String::from_utf8_lossy(&library_bytes);
    let games = parse_archive_library(&library_text)?;
    let contents = archive_contents(games, &entries, manifest.as_ref())?;

    Ok(ImportPreview {
        games: contents.games,
        backups: contents.backups,
        files: contents.files,
        total_bytes: contents.total_bytes,
        legacy: contents.legacy,
        settings_present: contents.settings_present,
        sessions_present: contents.sessions_present,
        wallpapers: contents.wallpapers,
        skipped_entries: contents.skipped_entries,
    })
}

fn is_staged_path(relative: &str) -> Option<&'static str> {
    let components: Vec<&str> = relative.trim_end_matches('/').split('/').collect();
    match components.as_slice() {
        [name] if *name == GAMES_FILE => Some("library"),
        [name] if *name == SETTINGS_FILE => Some("settings"),
        [name] if *name == SESSIONS_FILE => Some("sessions"),
        [WALLPAPERS_DIR, file] if !file.is_empty() => Some("artwork"),
        [BACKUPS_DIR, game_id, backup]
            if !game_id.is_empty() && backup.to_ascii_lowercase().ends_with(".zip") =>
        {
            Some("backup")
        }
        _ => None,
    }
}

/// Extract a validated archive into an isolated staging directory and verify
/// the extracted library and every SaveGuard archive.
pub fn stage_archive(path: &Path) -> Result<StagedImport, LibraryArchiveError> {
    stage_archive_with_limits(path, &ArchiveLimits::default(), |_| {})
}

pub fn stage_archive_with_limits(
    path: &Path,
    limits: &ArchiveLimits,
    mut progress: impl FnMut(&ArchiveProgress),
) -> Result<StagedImport, LibraryArchiveError> {
    let preview = inspect_archive_with_limits(path, limits)?;
    let (entries, mut archive) = archive_entries(path)?;

    let file_paths: Vec<String> = entries
        .iter()
        .filter(|entry| !entry.is_dir)
        .map(|entry| entry.path.trim_end_matches('/').to_string())
        .collect();
    let common_root = silo_core::saveguard::common_root(&file_paths);
    let manifest = match read_small_entry(&mut archive, MANIFEST_FILE, MAX_MANIFEST_BYTES)? {
        Some(bytes) => Some(
            serde_json::from_slice::<LibraryManifest>(&bytes)
                .map_err(|error| LibraryArchiveError::MalformedManifest(error.to_string()))?,
        ),
        None => None,
    };
    let checksums: BTreeMap<String, u32> = manifest
        .as_ref()
        .map(|manifest| {
            manifest
                .files
                .iter()
                .filter_map(|entry| entry.crc32.map(|crc| (entry.path.clone(), crc)))
                .collect()
        })
        .unwrap_or_default();

    let staging = std::env::temp_dir().join(format!(
        "silo-import-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    ));
    fs::create_dir_all(&staging).map_err(io)?;

    let result = (|| -> Result<StagedImport, LibraryArchiveError> {
        let total = entries.iter().filter(|entry| !entry.is_dir).count();
        let mut done = 0usize;
        for (index, meta) in entries.iter().enumerate() {
            let mut entry = archive.by_index(index).map_err(io)?;
            let name = normalize_archive_path(entry.name())?;
            if entry.is_dir() {
                continue;
            }
            let relative = match &common_root {
                Some(root) => name
                    .trim_end_matches('/')
                    .strip_prefix(&format!("{root}/"))
                    .unwrap_or(name.trim_end_matches('/'))
                    .to_string(),
                None => name.trim_end_matches('/').to_string(),
            };
            // Runtime files from an old archive are ignored, never extracted.
            if is_staged_path(&relative).is_none() {
                done += 1;
                continue;
            }
            let outpath = staging.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
            if !outpath.starts_with(&staging) {
                return Err(LibraryArchiveError::UnsafePath(name));
            }
            if let Some(parent) = outpath.parent() {
                fs::create_dir_all(parent).map_err(io)?;
            }
            let mut output = File::create(&outpath).map_err(io)?;
            let mut buffer = vec![0u8; COPY_BUFFER];
            let mut crc = Crc32::new();
            let mut size = 0u64;
            loop {
                let read = entry.read(&mut buffer).map_err(io)?;
                if read == 0 {
                    break;
                }
                size += read as u64;
                if size > limits.max_entry_uncompressed {
                    return Err(LibraryArchiveError::EntryTooLarge(relative));
                }
                crc.update(&buffer[..read]);
                output.write_all(&buffer[..read]).map_err(io)?;
            }
            output.sync_all().map_err(io)?;
            if size != meta.size {
                return Err(LibraryArchiveError::SizeMismatch(relative));
            }
            if let Some(expected) = checksums.get(&name) {
                if crc.finalize() != *expected {
                    return Err(LibraryArchiveError::ChecksumMismatch(relative));
                }
            }
            done += 1;
            progress(&ArchiveProgress::new("Extracting archive", done, total));
        }

        let staged_games = staging.join(GAMES_FILE);
        if !staged_games.is_file() {
            return Err(LibraryArchiveError::MissingFile(GAMES_FILE.to_string()));
        }
        let text = fs::read_to_string(&staged_games).map_err(io)?;
        let games = parse_archive_library(&text)?;
        let staged_settings = staging.join(SETTINGS_FILE);
        if staged_settings.is_file() {
            let bytes = fs::read(&staged_settings).map_err(io)?;
            serde_json::from_slice::<serde_json::Value>(&bytes)
                .map_err(|error| LibraryArchiveError::InvalidSettings(error.to_string()))?;
        }

        let backups = staging.join(BACKUPS_DIR);
        let mut backup_count = 0usize;
        if backups.is_dir() {
            for game_entry in fs::read_dir(&backups).map_err(io)? {
                let game_entry = game_entry.map_err(io)?;
                if !game_entry.file_type().map_err(io)?.is_dir() {
                    return Err(LibraryArchiveError::MalformedManifest(
                        "the staging folder holds a non-directory backup entry".to_string(),
                    ));
                }
                let game_id = game_entry.file_name().to_string_lossy().to_string();
                validate_game_id(&game_id)
                    .map_err(|_| LibraryArchiveError::InvalidGameId(game_id.clone()))?;
                for backup in fs::read_dir(game_entry.path()).map_err(io)? {
                    let backup = backup.map_err(io)?;
                    let name = backup.file_name().to_string_lossy().to_string();
                    validate_backup_name(&name)
                        .map_err(|_| LibraryArchiveError::InvalidBackupName(name.clone()))?;
                    validate_backup_archive(&backup.path())?;
                    backup_count += 1;
                }
            }
        }
        if backup_count != preview.backups.len() {
            return Err(LibraryArchiveError::MissingBackup(format!(
                "expected {} SaveGuard archive(s), extracted {backup_count}",
                preview.backups.len()
            )));
        }
        progress(&ArchiveProgress::new("Validated archive", total, total));

        let contents = ArchiveContents {
            games,
            backups: preview.backups,
            settings_present: preview.settings_present,
            sessions_present: preview.sessions_present,
            wallpapers: preview.wallpapers,
            files: preview.files,
            total_bytes: preview.total_bytes,
            legacy: preview.legacy,
            skipped_entries: preview.skipped_entries,
        };
        Ok(StagedImport {
            root: staging.clone(),
            contents,
            manifest,
        })
    })();

    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// A SaveGuard archive must be a readable ZIP with at least one safe file.
fn validate_backup_archive(path: &Path) -> Result<(), LibraryArchiveError> {
    let file = File::open(path).map_err(io)?;
    let mut archive = ZipArchive::new(file).map_err(|error| {
        LibraryArchiveError::CorruptBackup(format!(
            "{}: {error}",
            path.file_name().unwrap_or_default().to_string_lossy()
        ))
    })?;
    let mut files = 0usize;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| LibraryArchiveError::CorruptBackup(error.to_string()))?;
        if entry.is_dir() {
            continue;
        }
        if normalize_archive_entry(entry.name()).is_none() {
            return Err(LibraryArchiveError::UnsafePath(entry.name().to_string()));
        }
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            if mode & 0o170000 == 0o120000 {
                return Err(LibraryArchiveError::UnsafePath(entry.name().to_string()));
            }
        }
        files += 1;
    }
    if files == 0 {
        return Err(LibraryArchiveError::CorruptBackup(format!(
            "{} holds no files",
            path.file_name().unwrap_or_default().to_string_lossy()
        )));
    }
    Ok(())
}

fn backup_names(root: &Path) -> Result<BTreeMap<String, Vec<String>>, LibraryArchiveError> {
    let mut names = BTreeMap::new();
    let dir = root.join(BACKUPS_DIR);
    if !dir.is_dir() {
        return Ok(names);
    }
    for entry in fs::read_dir(&dir).map_err(io)? {
        let entry = entry.map_err(io)?;
        if !entry.file_type().map_err(io)?.is_dir() {
            continue;
        }
        let game_id = entry.file_name().to_string_lossy().to_string();
        let mut files = Vec::new();
        for file in fs::read_dir(entry.path()).map_err(io)? {
            let file = file.map_err(io)?;
            if file.file_type().map_err(io)?.is_file() {
                files.push(file.file_name().to_string_lossy().to_string());
            }
        }
        names.insert(game_id, files);
    }
    Ok(names)
}

struct Rollback {
    files: Vec<PathBuf>,
    directories: Vec<PathBuf>,
    settings_previous: Option<Option<Vec<u8>>>,
    backend: DirectoryBackend,
}

impl Rollback {
    fn new(root: &Path) -> Self {
        Self {
            files: Vec::new(),
            directories: Vec::new(),
            settings_previous: None,
            backend: DirectoryBackend::new(root),
        }
    }

    fn undo(self) {
        if let Some(previous) = self.settings_previous {
            match previous {
                Some(bytes) => {
                    let _ = self.backend.write(SETTINGS_FILE, &bytes);
                }
                None => {
                    let _ = self.backend.remove(SETTINGS_FILE);
                }
            }
        }
        for file in self.files.iter().rev() {
            let _ = fs::remove_file(file);
        }
        for directory in self.directories.iter().rev() {
            let _ = fs::remove_dir(directory);
        }
    }
}

fn create_dir_tracked(path: &Path, rollback: &mut Rollback) -> Result<(), LibraryArchiveError> {
    if path.is_dir() {
        return Ok(());
    }
    let mut missing = Vec::new();
    let mut current = path;
    while !current.exists() {
        missing.push(current.to_path_buf());
        current = current
            .parent()
            .ok_or_else(|| io("a directory has no parent"))?;
    }
    fs::create_dir_all(path).map_err(io)?;
    rollback.directories.extend(missing);
    Ok(())
}

fn copy_file_tracked(
    source: &Path,
    destination: &Path,
    rollback: &mut Rollback,
) -> Result<u64, LibraryArchiveError> {
    if destination.exists() {
        return Err(LibraryArchiveError::Io(format!(
            "refusing to overwrite {} during import",
            destination.display()
        )));
    }
    fs::copy(source, destination).map_err(io)?;
    rollback.files.push(destination.to_path_buf());
    fs::metadata(destination).map(|meta| meta.len()).map_err(io)
}

fn snapshot_library(root: &Path, games: &[Game]) -> Result<(), LibraryArchiveError> {
    let dir = root.join("library-backups");
    fs::create_dir_all(&dir).map_err(io)?;
    let timestamp = chrono::Local::now().format("%Y%m%d_%H%M%S_%3f");
    let bytes = serde_json::to_vec_pretty(&library_document(games)).map_err(io)?;
    write_atomic(&dir.join(format!("import_{timestamp}.json")), &bytes).map_err(io)
}

fn sanitized_settings(bytes: &[u8]) -> Result<Vec<u8>, LibraryArchiveError> {
    let mut settings: Settings = serde_json::from_slice(bytes)
        .map_err(|error| LibraryArchiveError::InvalidSettings(error.to_string()))?;
    // Never import a credential from an untrusted archive.
    settings.sgdb_api_key = None;
    serde_json::to_vec_pretty(&settings).map_err(io)
}

/// Commit a staged archive into a live data root.
///
/// Everything happens under the data directory's cross-process lock. Backups and
/// artwork are added, never replaced; `games.json` is written last. Any failure
/// before that removes the files copied by this import, so the live library is
/// left exactly as it was.
pub fn commit_import(
    staged: &StagedImport,
    root: &Path,
    options: ImportOptions,
) -> Result<ImportReport, LibraryArchiveError> {
    commit_import_with_progress(staged, root, options, |_| {})
}

pub fn commit_import_with_progress(
    staged: &StagedImport,
    root: &Path,
    options: ImportOptions,
    mut progress: impl FnMut(&ArchiveProgress),
) -> Result<ImportReport, LibraryArchiveError> {
    fs::create_dir_all(root).map_err(io)?;
    let backend = DirectoryBackend::new(root);
    let _guard = backend
        .lock(Duration::from_secs(10))
        .map_err(|error| LibraryArchiveError::Io(error.to_string()))?;

    let existing = load_games(&backend)
        .map_err(|error| LibraryArchiveError::MalformedLibrary(format!("{GAMES_FILE}: {error}")))?;
    let names = backup_names(root)?;
    let plan = build_import_plan(&existing, staged.contents(), &names, options)?;
    snapshot_library(root, &existing)?;

    let mut rollback = Rollback::new(root);
    let steps = plan.backups.len();
    let mut bytes_copied = 0u64;
    let mut wallpapers_copied = 0usize;

    let result = (|| -> Result<(), LibraryArchiveError> {
        for (index, backup) in plan.backups.iter().enumerate() {
            let source = staged.root().join(
                format!("{BACKUPS_DIR}/{}/{}", backup.game_id, backup.source_name)
                    .replace('/', std::path::MAIN_SEPARATOR_STR),
            );
            let directory = root.join(BACKUPS_DIR).join(&backup.game_id);
            create_dir_tracked(&directory, &mut rollback)?;
            let destination = directory.join(&backup.destination_name);
            bytes_copied += copy_file_tracked(&source, &destination, &mut rollback)?;
            validate_backup_archive(&destination)?;
            progress(&ArchiveProgress::new("Importing backups", index + 1, steps));
        }

        let staged_wallpapers = staged.root().join(WALLPAPERS_DIR);
        if staged_wallpapers.is_dir() {
            let target = root.join(WALLPAPERS_DIR);
            for entry in fs::read_dir(&staged_wallpapers).map_err(io)? {
                let entry = entry.map_err(io)?;
                if !entry.file_type().map_err(io)?.is_file() {
                    continue;
                }
                let name = entry.file_name();
                let destination = target.join(&name);
                // Artwork is not overwritten: the live library may already point
                // at its own copy, and an import must not silently restyle a game.
                if destination.exists() {
                    continue;
                }
                create_dir_tracked(&target, &mut rollback)?;
                bytes_copied += copy_file_tracked(&entry.path(), &destination, &mut rollback)?;
                wallpapers_copied += 1;
            }
        }

        if plan.import_settings {
            let staged_settings = staged.root().join(SETTINGS_FILE);
            if staged_settings.is_file() {
                let bytes = fs::read(&staged_settings).map_err(io)?;
                let sanitized = sanitized_settings(&bytes)?;
                rollback.settings_previous = Some(
                    backend
                        .read(SETTINGS_FILE)
                        .map_err(|error| LibraryArchiveError::Io(error.to_string()))?,
                );
                backend.write(SETTINGS_FILE, &sanitized).map_err(|error| {
                    LibraryArchiveError::Io(format!(
                        "{SETTINGS_FILE} could not be written: {error}"
                    ))
                })?;
            }
        }

        let merged = merge_library(&existing, &plan);
        save_games(&backend, &merged).map_err(|error| {
            LibraryArchiveError::Io(format!("{GAMES_FILE} could not be written: {error}"))
        })?;
        progress(&ArchiveProgress::new("Library saved", 1, 1));
        Ok(())
    })();

    match result {
        Ok(()) => {
            let merged = merge_library(&existing, &plan);
            Ok(ImportReport {
                new_games: plan.new_games(),
                replaced_games: plan.replaced_games(),
                skipped_games: plan.skipped_games(),
                imported_backups: plan.backups.len(),
                skipped_backups: 0,
                wallpapers: wallpapers_copied,
                settings_imported: plan.import_settings,
                bytes_copied,
                total_games: merged.len(),
            })
        }
        Err(error) => {
            rollback.undo();
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use silo_core::saveguard::manual_backup_file_name;
    use silo_core::LibraryRepository;
    use std::time::{SystemTime, UNIX_EPOCH};
    use zip::write::FileOptions;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos());
            let path = std::env::temp_dir()
                .join(format!("silo-archive-{tag}-{}-{nanos}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    fn game(id: &str, name: &str) -> Game {
        serde_json::from_value(serde_json::json!({ "id": id, "name": name })).unwrap()
    }

    fn seed_library(root: &Path, games: &[Game]) {
        write(
            &root.join("games.json"),
            &serde_json::to_string_pretty(&library_document(games)).unwrap(),
        );
    }

    /// Write a real SaveGuard backup (a nested ZIP) through the shipping archive
    /// shape, then leave the live save files beside it.
    fn seed_backup(root: &Path, game_id: &str, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let directory = root.join("backups").join(game_id);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join(name);
        let file = File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        let options = FileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, contents) in files {
            zip.start_file(*name, options).unwrap();
            zip.write_all(contents.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    fn backup_contents(path: &Path) -> BTreeMap<String, String> {
        let file = File::open(path).unwrap();
        let mut archive = ZipArchive::new(file).unwrap();
        let mut contents = BTreeMap::new();
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).unwrap();
            let name = entry.name().to_string();
            let mut text = String::new();
            entry.read_to_string(&mut text).unwrap();
            contents.insert(name, text);
        }
        contents
    }

    fn assert_restorable(root: &Path, game_id: &str, backup: &str, files: &[(&str, &str)]) {
        let restored = root.join("restored-saves");
        let outcome = crate::saveguard::restore_backup(
            &silo_core::saveguard::RestorePlan::new(
                game_id,
                backup,
                restored.clone(),
                root.join("backups").join(game_id),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(outcome.files, files.len());
        for (name, contents) in files {
            assert_eq!(
                fs::read_to_string(restored.join(name)).unwrap(),
                *contents,
                "{name} restored"
            );
        }
    }

    #[test]
    fn an_exported_library_contains_its_real_backups_and_round_trips() {
        let source = TempDir::new("source");
        let root = source.path();
        let games = vec![game("g1", "One"), game("g2", "Two")];
        seed_library(root, &games);
        write(
            &root.join("settings.json"),
            r#"{"sgdbApiKey":"secret","showGameTitles":true}"#,
        );
        write(&root.join("sessions.json"), "[]");
        write(&root.join("wallpapers/g1.jpg"), "art");
        write(&root.join("saves/g1/123.zip"), "derived cache");
        write(&root.join("logs/silo.log"), "log");
        let manual = seed_backup(
            root,
            "g1",
            &manual_backup_file_name(None, "20260101_120000"),
            &[
                ("profile.sav", "save one"),
                ("nested/options.ini", "options"),
            ],
        );
        seed_backup(
            root,
            "g1",
            "auto_20260101_130000.zip",
            &[("profile.sav", "save two")],
        );
        let imported_archive = seed_backup(
            root,
            "g2",
            "backup_legacy.zip",
            &[("slot1.sav", "legacy save")],
        );
        assert!(manual.is_file() && imported_archive.is_file());

        let destination = root.join("exports/silo_backup.zip");
        let outcome = export_library(root, &destination, "2026-11-22T12:00:00Z", |_| {}).unwrap();
        assert_eq!(outcome.games, 2);
        assert_eq!(outcome.backups, 3);
        assert!(destination.is_file());

        // Inspect the archive entries directly, not just the filesystem.
        let file = File::open(&destination).unwrap();
        let mut zip = ZipArchive::new(file).unwrap();
        let names: Vec<String> = (0..zip.len())
            .map(|index| zip.by_index(index).unwrap().name().to_string())
            .collect();
        assert!(names.contains(&"games.json".to_string()));
        assert!(names.contains(&"settings.json".to_string()));
        assert!(names.contains(&"silo-library.json".to_string()));
        assert!(names.contains(&"backups/g1/manual_20260101_120000.zip".to_string()));
        assert!(names.contains(&"backups/g2/backup_legacy.zip".to_string()));
        assert!(!names.iter().any(|name| name.starts_with("saves/")));
        assert!(!names.iter().any(|name| name.starts_with("logs/")));

        // The exported settings must not carry the API key.
        let exported_games = {
            let mut entry = zip.by_name("games.json").unwrap();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            bytes
        };
        assert_eq!(
            exported_games,
            fs::read(root.join("games.json")).unwrap(),
            "the exact library document is preserved"
        );
        let settings_text = {
            let mut entry = zip.by_name("settings.json").unwrap();
            let mut text = String::new();
            entry.read_to_string(&mut text).unwrap();
            text
        };
        assert!(!settings_text.contains("secret"), "{settings_text}");
        assert!(settings_text.contains("showGameTitles"), "{settings_text}");

        // The nested saves really are inside the backup archive in the export.
        let mut backup_entry = zip
            .by_name("backups/g1/manual_20260101_120000.zip")
            .unwrap();
        let mut backup_bytes = Vec::new();
        backup_entry.read_to_end(&mut backup_bytes).unwrap();
        let nested_copy = root.join("nested-copy.zip");
        fs::write(&nested_copy, &backup_bytes).unwrap();
        let contents = backup_contents(&nested_copy);
        assert_eq!(
            contents.get("profile.sav").map(String::as_str),
            Some("save one")
        );
        assert_eq!(
            contents.get("nested/options.ini").map(String::as_str),
            Some("options")
        );

        // Import into a completely separate fixture root.
        let target = TempDir::new("target");
        let preview = inspect_archive(&destination).unwrap();
        assert_eq!(preview.games.len(), 2);
        assert_eq!(preview.backup_count(), 3);
        assert!(!preview.legacy);

        let staged = stage_archive(&destination).unwrap();
        let report = commit_import(&staged, target.path(), ImportOptions::default()).unwrap();
        assert_eq!(report.new_games, 2);
        assert_eq!(report.imported_backups, 3);
        assert!(!report.settings_imported);

        let imported_games = LibraryRepository::new(target.path()).load().unwrap();
        assert_eq!(imported_games.len(), 2);
        assert_eq!(imported_games[0].id, "g1");
        assert_eq!(imported_games[0].name, "One");
        assert_eq!(imported_games[1].name, "Two");

        // Backup contents survived the round trip and can be restored by SaveGuard.
        let imported_backup = target.path().join("backups/g1/manual_20260101_120000.zip");
        assert_eq!(
            backup_contents(&imported_backup)
                .get("nested/options.ini")
                .map(String::as_str),
            Some("options")
        );
        assert_restorable(
            target.path(),
            "g1",
            "manual_20260101_120000.zip",
            &[
                ("profile.sav", "save one"),
                ("nested/options.ini", "options"),
            ],
        );
        let legacy = target.path().join("backups/g2/backup_legacy.zip");
        assert_restorable(
            target.path(),
            "g2",
            "backup_legacy.zip",
            &[("slot1.sav", "legacy save")],
        );
        assert!(legacy.is_file());
        // settings were not imported by default.
        assert!(!target.path().join("settings.json").exists());
    }

    #[test]
    fn preview_counts_and_replacing_an_existing_destination_work() {
        let source = TempDir::new("preview");
        let root = source.path();
        seed_library(root, &[game("g1", "One")]);
        seed_backup(root, "g1", "manual_1.zip", &[("a.sav", "1")]);
        let preview = preview_export(root).unwrap();
        assert_eq!(preview.games, 1);
        assert_eq!(preview.backups, 1);
        assert!(preview.files >= 2);

        let destination = root.join("library.zip");
        fs::write(&destination, b"an older archive").unwrap();
        export_library(root, &destination, "now", |_| {}).unwrap();
        assert!(inspect_archive(&destination).is_ok());

        assert!(matches!(
            export_library(root, root, "now", |_| {}),
            Err(LibraryArchiveError::DestinationExists(_))
        ));
    }

    #[test]
    fn an_empty_library_exports_and_imports() {
        let source = TempDir::new("empty-source");
        let destination = source.path().join("empty.zip");
        let outcome = export_library(source.path(), &destination, "now", |_| {}).unwrap();
        assert_eq!(outcome.games, 0);
        assert_eq!(outcome.backups, 0);
        let preview = inspect_archive(&destination).unwrap();
        assert!(preview.games.is_empty());
        let target = TempDir::new("empty-target");
        let staged = stage_archive(&destination).unwrap();
        commit_import(&staged, target.path(), ImportOptions::default()).unwrap();
        assert!(LibraryRepository::new(target.path())
            .load()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_legacy_archive_without_a_manifest_is_still_importable() {
        let source = TempDir::new("legacy");
        let legacy = source.path().join("old.zip");
        let file = File::create(&legacy).unwrap();
        let mut zip = ZipWriter::new(file);
        let options = FileOptions::default().compression_method(CompressionMethod::Deflated);
        let games = vec![game("g1", "One")];
        let document = serde_json::to_vec_pretty(&library_document(&games)).unwrap();
        zip.start_file("games.json", options).unwrap();
        zip.write_all(&document).unwrap();
        // Old exports also carried derived saves and caches; these are ignored.
        zip.start_file("saves/g1/old.zip", options).unwrap();
        zip.write_all(b"cache").unwrap();
        zip.start_file("backups/g1/manual_1.zip", options).unwrap();
        let mut inner = std::io::Cursor::new(Vec::new());
        {
            let mut inner_zip = ZipWriter::new(&mut inner);
            inner_zip.start_file("profile.sav", options).unwrap();
            inner_zip.write_all(b"legacy").unwrap();
            inner_zip.finish().unwrap();
        }
        zip.write_all(inner.get_ref()).unwrap();
        zip.finish().unwrap();

        let preview = inspect_archive(&legacy).unwrap();
        assert!(preview.legacy);
        assert_eq!(preview.backup_count(), 1);
        let target = TempDir::new("legacy-target");
        let staged = stage_archive(&legacy).unwrap();
        let report = commit_import(&staged, target.path(), ImportOptions::default()).unwrap();
        assert_eq!(report.new_games, 1);
        assert_eq!(report.imported_backups, 1);
        assert!(
            !target.path().join("saves").exists(),
            "ignored files are not extracted"
        );
        assert_restorable(
            target.path(),
            "g1",
            "manual_1.zip",
            &[("profile.sav", "legacy")],
        );
    }

    #[test]
    fn existing_games_are_skipped_or_replaced_and_backups_never_overwrite() {
        let source = TempDir::new("conflict-source");
        let root = source.path();
        seed_library(root, &[game("g1", "Imported"), game("g2", "New")]);
        seed_backup(root, "g1", "manual_1.zip", &[("profile.sav", "import")]);
        let destination = root.join("library.zip");
        export_library(root, &destination, "now", |_| {}).unwrap();

        let target = TempDir::new("conflict-target");
        seed_library(target.path(), &[game("g1", "Live")]);
        seed_backup(
            target.path(),
            "g1",
            "manual_1.zip",
            &[("profile.sav", "live")],
        );

        let staged = stage_archive(&destination).unwrap();
        let report = commit_import(&staged, target.path(), ImportOptions::default()).unwrap();
        assert_eq!(report.skipped_games, 1);
        assert_eq!(report.new_games, 1);
        assert_eq!(report.imported_backups, 1);
        let games = LibraryRepository::new(target.path()).load().unwrap();
        assert_eq!(games[0].name, "Live");
        assert_eq!(games.len(), 2);
        let original = target.path().join("backups/g1/manual_1.zip");
        assert_eq!(
            backup_contents(&original)
                .get("profile.sav")
                .map(String::as_str),
            Some("live")
        );
        let renamed = target.path().join("backups/g1/manual_1_2.zip");
        assert_eq!(
            backup_contents(&renamed)
                .get("profile.sav")
                .map(String::as_str),
            Some("import")
        );

        let target = TempDir::new("replace-target");
        seed_library(target.path(), &[game("g1", "Live")]);
        let staged = stage_archive(&destination).unwrap();
        commit_import(
            &staged,
            target.path(),
            ImportOptions {
                existing: silo_core::library_archive::ExistingGamePolicy::Replace,
                import_settings: false,
            },
        )
        .unwrap();
        assert_eq!(
            LibraryRepository::new(target.path()).load().unwrap()[0].name,
            "Imported"
        );
    }

    #[test]
    fn settings_are_imported_only_on_request_and_never_with_a_key() {
        let source = TempDir::new("settings-source");
        let root = source.path();
        seed_library(root, &[game("g1", "One")]);
        write(
            &root.join("settings.json"),
            r#"{"sgdbApiKey":"secret","showGameTitles":true}"#,
        );
        let destination = root.join("library.zip");
        export_library(root, &destination, "now", |_| {}).unwrap();

        let target = TempDir::new("settings-target");
        seed_library(target.path(), &[game("g1", "One")]);
        write(
            &target.path().join("settings.json"),
            r#"{"showGameTitles":false}"#,
        );
        let staged = stage_archive(&destination).unwrap();
        commit_import(
            &staged,
            target.path(),
            ImportOptions {
                existing: silo_core::library_archive::ExistingGamePolicy::Skip,
                import_settings: true,
            },
        )
        .unwrap();
        let settings: Settings =
            serde_json::from_slice(&fs::read(target.path().join("settings.json")).unwrap())
                .unwrap();
        assert!(settings.show_game_titles);
        assert_eq!(settings.sgdb_api_key, None);
    }

    #[test]
    fn a_failed_commit_rolls_back_copied_backups_and_keeps_the_library() {
        let source = TempDir::new("rollback-source");
        seed_library(source.path(), &[game("g1", "One"), game("g2", "Two")]);
        seed_backup(source.path(), "g1", "manual_1.zip", &[("a.sav", "1")]);
        seed_backup(source.path(), "g2", "manual_1.zip", &[("b.sav", "2")]);
        let destination = source.path().join("library.zip");
        export_library(source.path(), &destination, "now", |_| {}).unwrap();

        let target = TempDir::new("rollback-target");
        seed_library(target.path(), &[game("live", "Live")]);
        // A file where g2's backup directory must be makes the second copy fail,
        // after g1's backup has already been written.
        write(&target.path().join("backups/g2"), "not a directory");

        let staged = stage_archive(&destination).unwrap();
        let error = commit_import(&staged, target.path(), ImportOptions::default()).unwrap_err();
        assert!(!error.to_string().is_empty());
        let games = LibraryRepository::new(target.path()).load().unwrap();
        assert_eq!(games.len(), 1, "games.json was never rewritten");
        assert_eq!(games[0].id, "live");
        assert!(
            !target.path().join("backups/g1/manual_1.zip").exists(),
            "the partially copied backup was removed"
        );
    }

    #[test]
    fn path_traversal_and_absolute_paths_are_refused_before_extraction() {
        let source = TempDir::new("unsafe");
        for (tag, name) in [
            ("traversal", "../outside.txt"),
            ("absolute", "/tmp/outside.txt"),
            ("drive", "C:/outside.txt"),
            ("ads", "games.json:stream"),
        ] {
            let path = source.path().join(format!("{tag}.zip"));
            let file = File::create(&path).unwrap();
            let mut zip = ZipWriter::new(file);
            let options = FileOptions::default();
            zip.start_file(name, options).unwrap();
            zip.write_all(b"{}").unwrap();
            zip.finish().unwrap();
            assert!(inspect_archive(&path).is_err(), "{name} must be refused");
        }
    }

    #[test]
    fn duplicate_and_case_colliding_entries_are_refused() {
        let source = TempDir::new("duplicates");
        let path = source.path().join("dupe.zip");
        let file = File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        let options = FileOptions::default();
        zip.start_file("games.json", options).unwrap();
        zip.write_all(b"{}").unwrap();
        zip.start_file("GAMES.JSON", options).unwrap();
        zip.write_all(b"{}").unwrap();
        zip.finish().unwrap();
        assert!(matches!(
            inspect_archive(&path),
            Err(LibraryArchiveError::DuplicatePath(_))
        ));
    }

    #[test]
    fn missing_manifest_targets_and_newer_schemas_are_refused() {
        let source = TempDir::new("missing");
        let path = source.path().join("bad.zip");
        let file = File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        let options = FileOptions::default();
        zip.start_file("games.json", options).unwrap();
        zip.write_all(br#"{"schemaVersion":99,"games":[]}"#)
            .unwrap();
        zip.finish().unwrap();
        assert!(matches!(
            inspect_archive(&path),
            Err(LibraryArchiveError::UnsupportedSchema(99))
        ));

        let path = source.path().join("no-library.zip");
        let file = File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        zip.start_file("readme.txt", options).unwrap();
        zip.write_all(b"hi").unwrap();
        zip.finish().unwrap();
        assert!(matches!(
            inspect_archive(&path),
            Err(LibraryArchiveError::MissingFile(_))
        ));

        let path = source.path().join("not-a-zip.zip");
        fs::write(&path, b"plain text").unwrap();
        assert!(matches!(
            inspect_archive(&path),
            Err(LibraryArchiveError::NotAZip(_))
        ));
    }

    #[test]
    fn a_corrupted_backup_is_refused_at_staging() {
        let source = TempDir::new("corrupt");
        let root = source.path();
        seed_library(root, &[game("g1", "One")]);
        let directory = root.join("backups/g1");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("manual_1.zip"), b"this is not a zip").unwrap();
        let destination = root.join("library.zip");
        // Export refuses to package a corrupt SaveGuard archive in the first place.
        assert!(export_library(root, &destination, "now", |_| {}).is_err());

        // An archive can still be forged by hand; staging must reject it.
        let legacy = source.path().join("forged.zip");
        let file = File::create(&legacy).unwrap();
        let mut zip = ZipWriter::new(file);
        let options = FileOptions::default();
        zip.start_file("games.json", options).unwrap();
        zip.write_all(&serde_json::to_vec(&library_document(&[game("g1", "One")])).unwrap())
            .unwrap();
        zip.start_file("backups/g1/manual_1.zip", options).unwrap();
        zip.write_all(b"not a zip").unwrap();
        zip.finish().unwrap();

        let error = stage_archive(&legacy).unwrap_err();
        assert!(matches!(error, LibraryArchiveError::CorruptBackup(_)));
    }

    #[test]
    fn excessive_expansion_limits_are_enforced() {
        let source = TempDir::new("limits");
        let path = source.path().join("big.zip");
        let file = File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        let options = FileOptions::default().compression_method(CompressionMethod::Deflated);
        let games = serde_json::to_vec(&library_document(&[])).unwrap();
        zip.start_file("games.json", options).unwrap();
        zip.write_all(&games).unwrap();
        zip.start_file("wallpapers/huge.bin", options).unwrap();
        zip.write_all(&vec![0u8; 2 * 1024 * 1024]).unwrap();
        zip.finish().unwrap();

        let limits = ArchiveLimits {
            max_entry_uncompressed: 1024,
            ..ArchiveLimits::default()
        };
        assert!(matches!(
            inspect_archive_with_limits(&path, &limits),
            Err(LibraryArchiveError::EntryTooLarge(_))
        ));
    }

    #[test]
    fn an_interrupted_export_leaves_no_archive_and_keeps_an_existing_one() {
        let source = TempDir::new("interrupted");
        let root = source.path();
        seed_library(root, &[game("g1", "One")]);
        let destination = root.join("library.zip");
        fs::write(&destination, b"existing archive").unwrap();
        // A corrupt backup makes the export fail after the temp file is opened.
        let directory = root.join("backups/g1");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("manual_1.zip"), b"broken").unwrap();

        assert!(export_library(root, &destination, "now", |_| {}).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"existing archive");
        let leftovers: Vec<_> = fs::read_dir(root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .contains(".silo-export-")
            })
            .collect();
        assert!(leftovers.is_empty(), "no temporary archive is left behind");
    }

    #[test]
    fn a_manifest_checksum_mismatch_is_refused() {
        let source = TempDir::new("checksum");
        let root = source.path();
        seed_library(root, &[game("g1", "One")]);
        let destination = root.join("library.zip");
        export_library(root, &destination, "now", |_| {}).unwrap();

        // Rewrite the ZIP with a manifest whose checksum is wrong but sizes match.
        let file = File::open(&destination).unwrap();
        let mut archive = ZipArchive::new(file).unwrap();
        let mut manifest: LibraryManifest = {
            let mut entry = archive.by_name(MANIFEST_FILE).unwrap();
            let mut text = String::new();
            entry.read_to_string(&mut text).unwrap();
            serde_json::from_str(&text).unwrap()
        };
        for entry in &mut manifest.files {
            if entry.path == GAMES_FILE {
                entry.crc32 = Some(entry.crc32.unwrap_or(0) ^ 0xffff_ffff);
            }
        }
        let tampered = root.join("tampered.zip");
        let file = File::create(&tampered).unwrap();
        let mut writer = ZipWriter::new(file);
        let options = FileOptions::default().compression_method(CompressionMethod::Deflated);
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).unwrap();
            let name = entry.name().to_string();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            if name == MANIFEST_FILE {
                bytes = serde_json::to_vec_pretty(&manifest).unwrap();
            }
            writer.start_file(name, options).unwrap();
            writer.write_all(&bytes).unwrap();
        }
        writer.finish().unwrap();

        let error = stage_archive(&tampered).unwrap_err();
        assert!(matches!(error, LibraryArchiveError::ChecksumMismatch(_)));
    }
}
