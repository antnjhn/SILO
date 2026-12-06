//! The full-library archive: what a portable SILO library contains and how an
//! imported archive is validated before anything is written.
//!
//! # The shipping format
//!
//! Every released SILO's `backup_library` command zipped the application-data
//! directory itself, so an archive has always been a root-level tree:
//!
//! ```text
//! games.json                        library index (schemaVersion + games)
//! settings.json                     settings (optional)
//! sessions.json                     completed sessions (optional)
//! wallpapers/<game>.<ext>           artwork (optional)
//! backups/<game>/<backup>.zip       SaveGuard archives, actual zip files
//! ```
//!
//! Older archives also contain `saves/`, `library-backups/`, `logs/`,
//! `discovery.json` and `art-failures.json`; those are runtime/history copies and
//! are ignored on import. This module additionally writes a manifest,
//! [`MANIFEST_FILE`], beside them. The original files keep their exact names and
//! layout, so an archive produced here is still readable by the old Tauri
//! restore, and an old archive without a manifest is still importable.
//!
//! Nothing in this module reads or writes a file. `silo_platform::library_archive`
//! enumerates, zips, stages and commits; the decisions — inclusion, manifest
//! shape, path safety, conflicts and merging — live here so both frontends apply
//! exactly the same rules.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::game::Game;
use crate::library::{parse_library_json, LIBRARY_SCHEMA_VERSION};
use crate::saveguard::{validate_backup_name, validate_game_id};

/// The manifest written into a new archive. Absent in archives from older SILO
/// builds; those are still accepted as legacy archives.
pub const MANIFEST_FILE: &str = "silo-library.json";
/// Marker so a file with the manifest's name but another purpose is rejected.
pub const LIBRARY_FORMAT: &str = "silo-library";
/// The manifest format, independent of [`LIBRARY_SCHEMA_VERSION`].
pub const LIBRARY_FORMAT_VERSION: u32 = 1;

pub const GAMES_FILE: &str = "games.json";
pub const SETTINGS_FILE: &str = "settings.json";
pub const SESSIONS_FILE: &str = "sessions.json";
pub const WALLPAPERS_DIR: &str = "wallpapers";
pub const BACKUPS_DIR: &str = "backups";

/// Resource limits applied before extraction. They are deliberately generous
/// for a real library, while still refusing an archive that would exhaust the
/// disk or expand pathologically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveLimits {
    pub max_entries: usize,
    pub max_depth: usize,
    pub max_entry_uncompressed: u64,
    pub max_total_uncompressed: u64,
    /// Refuse entries that expand more than this many times their compressed
    /// size (a zip bomb). Files under one megabyte are exempt: tiny text files
    /// legitimately compress far better than this.
    pub max_compression_ratio: u64,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            max_entries: 50_000,
            max_depth: 32,
            max_entry_uncompressed: 4 * 1024 * 1024 * 1024,
            max_total_uncompressed: 20 * 1024 * 1024 * 1024,
            max_compression_ratio: 1_000,
        }
    }
}

/// A library archive failure that can be shown to the user unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryArchiveError {
    Io(String),
    NotAZip(String),
    EmptyArchive,
    UnsafePath(String),
    DuplicatePath(String),
    TooManyEntries(usize),
    PathTooDeep(String),
    EntryTooLarge(String),
    ArchiveTooLarge(u64),
    SuspiciousCompression(String),
    UnsupportedFormat(u32),
    UnsupportedSchema(u32),
    MalformedManifest(String),
    MalformedLibrary(String),
    MissingFile(String),
    SizeMismatch(String),
    ChecksumMismatch(String),
    ManifestMismatch(String),
    InvalidGameId(String),
    InvalidBackupName(String),
    MissingBackup(String),
    CorruptBackup(String),
    InvalidSettings(String),
    DestinationExists(String),
}

impl fmt::Display for LibraryArchiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LibraryArchiveError::Io(detail) => write!(formatter, "{detail}"),
            LibraryArchiveError::NotAZip(detail) => {
                write!(formatter, "This file is not a readable ZIP archive: {detail}")
            }
            LibraryArchiveError::EmptyArchive => {
                write!(formatter, "The archive contains no files.")
            }
            LibraryArchiveError::UnsafePath(path) => {
                write!(formatter, "The archive contains an unsafe path: {path}")
            }
            LibraryArchiveError::DuplicatePath(path) => write!(
                formatter,
                "The archive contains the same path more than once: {path}"
            ),
            LibraryArchiveError::TooManyEntries(count) => write!(
                formatter,
                "The archive contains too many entries ({count}); it is not a SILO library backup."
            ),
            LibraryArchiveError::PathTooDeep(path) => {
                write!(formatter, "The archive path is nested too deeply: {path}")
            }
            LibraryArchiveError::EntryTooLarge(path) => {
                write!(formatter, "An archive entry is too large to import safely: {path}")
            }
            LibraryArchiveError::ArchiveTooLarge(bytes) => write!(
                formatter,
                "The archive would expand to {bytes} bytes, which exceeds the import limit."
            ),
            LibraryArchiveError::SuspiciousCompression(path) => write!(
                formatter,
                "An archive entry expands suspiciously far and was refused: {path}"
            ),
            LibraryArchiveError::UnsupportedFormat(version) => write!(
                formatter,
                "This library archive uses an unsupported format version ({version}). Update SILO first."
            ),
            LibraryArchiveError::UnsupportedSchema(version) => write!(
                formatter,
                "This backup was written by a newer version of SILO (schema {version}). Update SILO first."
            ),
            LibraryArchiveError::MalformedManifest(detail) => {
                write!(formatter, "The archive manifest could not be read: {detail}")
            }
            LibraryArchiveError::MalformedLibrary(detail) => {
                write!(formatter, "games.json could not be read: {detail}")
            }
            LibraryArchiveError::MissingFile(path) => {
                write!(formatter, "The archive is missing a required file: {path}")
            }
            LibraryArchiveError::SizeMismatch(path) => {
                write!(formatter, "An archive entry does not match the manifest's size: {path}")
            }
            LibraryArchiveError::ChecksumMismatch(path) => write!(
                formatter,
                "An archive entry does not match the manifest's checksum: {path}"
            ),
            LibraryArchiveError::ManifestMismatch(detail) => {
                write!(formatter, "The archive manifest does not match its contents: {detail}")
            }
            LibraryArchiveError::InvalidGameId(id) => {
                write!(formatter, "The archive contains an invalid game id: {id}")
            }
            LibraryArchiveError::InvalidBackupName(name) => {
                write!(formatter, "The archive contains an invalid backup name: {name}")
            }
            LibraryArchiveError::MissingBackup(path) => write!(
                formatter,
                "A backup archive referenced by the library is missing: {path}"
            ),
            LibraryArchiveError::CorruptBackup(path) => {
                write!(formatter, "A SaveGuard backup archive is damaged: {path}")
            }
            LibraryArchiveError::InvalidSettings(detail) => {
                write!(formatter, "settings.json in the archive could not be read: {detail}")
            }
            LibraryArchiveError::DestinationExists(path) => {
                write!(formatter, "A file already exists at the export destination: {path}")
            }
        }
    }
}

impl std::error::Error for LibraryArchiveError {}

impl From<LibraryArchiveError> for String {
    fn from(error: LibraryArchiveError) -> Self {
        error.to_string()
    }
}

/// One file as the archive lists it. `crc32` is `None` only while an export plan
/// is being assembled; a written manifest always carries it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManifestEntry {
    pub path: String,
    pub size: u64,
    #[serde(default)]
    pub crc32: Option<u32>,
}

/// One game and the SaveGuard archives that belong to it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManifestGame {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub backups: Vec<String>,
    #[serde(default)]
    pub backup_bytes: u64,
}

/// The verified index written beside the library files.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LibraryManifest {
    pub format: String,
    pub format_version: u32,
    pub library_schema_version: u32,
    pub created_at: String,
    pub games: Vec<ManifestGame>,
    pub files: Vec<ManifestEntry>,
}

impl LibraryManifest {
    pub fn backup_count(&self) -> usize {
        self.games.iter().map(|game| game.backups.len()).sum()
    }

    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|entry| entry.size).sum()
    }

    pub fn validate_shape(&self) -> Result<(), LibraryArchiveError> {
        if self.format != LIBRARY_FORMAT {
            return Err(LibraryArchiveError::MalformedManifest(format!(
                "unexpected format marker {:?}",
                self.format
            )));
        }
        if self.format_version > LIBRARY_FORMAT_VERSION {
            return Err(LibraryArchiveError::UnsupportedFormat(self.format_version));
        }
        if self.library_schema_version > LIBRARY_SCHEMA_VERSION {
            return Err(LibraryArchiveError::UnsupportedSchema(
                self.library_schema_version,
            ));
        }
        Ok(())
    }
}

/// A candidate file found under the data root, before the inclusion policy is
/// applied. Sizes come from filesystem metadata; contents are not read here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportCandidate {
    pub path: String,
    pub size: u64,
}

/// What an export will write, decided before the ZIP is opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPlan {
    pub manifest: LibraryManifest,
    /// Included relative paths, `games.json` first.
    pub included: Vec<String>,
    /// Paths deliberately left out (caches, history copies, orphans).
    pub skipped: Vec<String>,
    pub settings_included: bool,
    pub total_bytes: u64,
    pub backup_bytes: u64,
}

impl ExportPlan {
    pub fn backup_count(&self) -> usize {
        self.manifest.backup_count()
    }
}

/// Normalise one archive entry and refuse anything that is not a plain relative
/// path inside the archive.
///
/// Backslashes are accepted for old Windows-written archives and normalised to
/// `/`. Absolute paths, drive prefixes, `..`, alternate data streams (`:`), the
/// invalid Windows filename characters, control characters, and components that
/// Windows would silently alias (`CON`, a trailing dot or space) are refused.
pub fn normalize_archive_path(raw: &str) -> Result<String, LibraryArchiveError> {
    if raw.is_empty() {
        return Err(LibraryArchiveError::UnsafePath(raw.to_string()));
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(LibraryArchiveError::UnsafePath(raw.to_string()));
    }
    if normalized
        .split('/')
        .next()
        .is_some_and(|first| first.len() >= 2 && first.as_bytes()[1] == b':')
    {
        return Err(LibraryArchiveError::UnsafePath(raw.to_string()));
    }

    let is_directory = normalized.ends_with('/');
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(LibraryArchiveError::UnsafePath(raw.to_string()));
    }

    let mut components = Vec::new();
    for component in trimmed.split('/') {
        if component.is_empty() || component == "." {
            return Err(LibraryArchiveError::UnsafePath(raw.to_string()));
        }
        if component == ".." {
            return Err(LibraryArchiveError::UnsafePath(raw.to_string()));
        }
        if component.len() > 255 {
            return Err(LibraryArchiveError::UnsafePath(raw.to_string()));
        }
        if component.contains(':') {
            return Err(LibraryArchiveError::UnsafePath(raw.to_string()));
        }
        if component.chars().any(|character| character.is_control()) {
            return Err(LibraryArchiveError::UnsafePath(raw.to_string()));
        }
        if component
            .chars()
            .any(|character| matches!(character, '<' | '>' | '"' | '|' | '?' | '*'))
        {
            return Err(LibraryArchiveError::UnsafePath(raw.to_string()));
        }
        let stem = component
            .split_once('.')
            .map(|(stem, _)| stem)
            .unwrap_or(component);
        if component.ends_with('.')
            || component.ends_with(' ')
            || stem.ends_with('.')
            || stem.ends_with(' ')
        {
            return Err(LibraryArchiveError::UnsafePath(raw.to_string()));
        }
        if is_reserved_windows_name(component) {
            return Err(LibraryArchiveError::UnsafePath(raw.to_string()));
        }
        components.push(component);
    }

    let joined = components.join("/");
    Ok(if is_directory {
        format!("{joined}/")
    } else {
        joined
    })
}

fn is_reserved_windows_name(component: &str) -> bool {
    let stem = component
        .split_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(component);
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit()
            && upper.as_bytes()[3] != b'0')
}

/// One ZIP entry as the archive reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntryMeta {
    pub path: String,
    pub size: u64,
    pub compressed_size: u64,
    pub is_dir: bool,
}

/// Validate every entry before a single byte is extracted.
pub fn validate_entries(
    entries: &[ArchiveEntryMeta],
    limits: &ArchiveLimits,
) -> Result<(), LibraryArchiveError> {
    if entries.is_empty() {
        return Err(LibraryArchiveError::EmptyArchive);
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut total = 0u64;
    let mut files = 0usize;
    for entry in entries {
        let normalized = normalize_archive_path(&entry.path)?;
        let depth = normalized.trim_end_matches('/').split('/').count();
        if depth > limits.max_depth {
            return Err(LibraryArchiveError::PathTooDeep(entry.path.clone()));
        }
        let key = normalized.trim_end_matches('/').to_lowercase();
        if !seen.insert(key) {
            return Err(LibraryArchiveError::DuplicatePath(entry.path.clone()));
        }
        if entry.is_dir {
            continue;
        }
        files += 1;
        if files > limits.max_entries {
            return Err(LibraryArchiveError::TooManyEntries(files));
        }
        if entry.size > limits.max_entry_uncompressed {
            return Err(LibraryArchiveError::EntryTooLarge(entry.path.clone()));
        }
        total = total.saturating_add(entry.size);
        if total > limits.max_total_uncompressed {
            return Err(LibraryArchiveError::ArchiveTooLarge(total));
        }
        if entry.size > 1024 * 1024
            && entry.compressed_size > 0
            && entry.size / entry.compressed_size > limits.max_compression_ratio
        {
            return Err(LibraryArchiveError::SuspiciousCompression(
                entry.path.clone(),
            ));
        }
    }
    Ok(())
}

fn known_game_ids(games: &[Game]) -> Result<BTreeSet<String>, LibraryArchiveError> {
    let mut ids = BTreeSet::new();
    for game in games {
        validate_game_id(&game.id)
            .map_err(|_| LibraryArchiveError::InvalidGameId(game.id.clone()))?;
        if !ids.insert(game.id.clone()) {
            return Err(LibraryArchiveError::MalformedLibrary(format!(
                "the game id {} appears more than once",
                game.id
            )));
        }
    }
    Ok(ids)
}

/// Whether one candidate belongs in the portable library.
///
/// `Ok(true)` means include; `Ok(false)` means it is a runtime artifact and is
/// deliberately left out. `Err` means the path itself is malformed.
pub fn export_decision(path: &str, known: &BTreeSet<String>) -> Result<bool, LibraryArchiveError> {
    let normalized = normalize_archive_path(path)?;
    if normalized.ends_with('/') {
        return Ok(false);
    }
    if normalized
        .split('/')
        .any(|component| component.starts_with('.'))
    {
        return Ok(false);
    }
    if normalized.contains(".tmp-") || normalized.ends_with(".bak") {
        return Ok(false);
    }

    let components: Vec<&str> = normalized.split('/').collect();
    match components.as_slice() {
        [name] if *name == GAMES_FILE || *name == SETTINGS_FILE || *name == SESSIONS_FILE => {
            Ok(true)
        }
        [WALLPAPERS_DIR, file] => Ok(!file.is_empty() && !file.ends_with(".bak")),
        [BACKUPS_DIR, game_id, backup] => {
            if !known.contains(*game_id) {
                return Ok(false);
            }
            validate_game_id(game_id)
                .map_err(|_| LibraryArchiveError::InvalidGameId(game_id.to_string()))?;
            if !backup.to_ascii_lowercase().ends_with(".zip") {
                return Ok(false);
            }
            validate_backup_name(backup)
                .map_err(|_| LibraryArchiveError::InvalidBackupName(backup.to_string()))?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn manifest_game_for(game: &Game, backups: &[String], bytes: u64) -> ManifestGame {
    let mut backups = backups.to_vec();
    backups.sort();
    ManifestGame {
        id: game.id.clone(),
        name: game.name.clone(),
        backups,
        backup_bytes: bytes,
    }
}

/// Decide the complete archive contents from a library snapshot and every file
/// found under its data root. `games.json` is always included, even for an empty
/// library, so the archive remains a library backup.
pub fn plan_export(
    games: &[Game],
    mut candidates: Vec<ExportCandidate>,
    created_at: &str,
    schema_version: u32,
) -> Result<ExportPlan, LibraryArchiveError> {
    let known = known_game_ids(games)?;
    candidates.sort_by(|left, right| left.path.cmp(&right.path));
    candidates.dedup_by(|left, right| left.path.eq_ignore_ascii_case(&right.path));

    let mut included: BTreeMap<String, u64> = BTreeMap::new();
    let mut skipped = Vec::new();
    for candidate in candidates {
        let normalized = normalize_archive_path(&candidate.path)?;
        if export_decision(&normalized, &known)? {
            if included
                .insert(normalized.clone(), candidate.size)
                .is_some()
            {
                return Err(LibraryArchiveError::DuplicatePath(normalized));
            }
        } else {
            skipped.push(normalized);
        }
    }
    if !included.contains_key(GAMES_FILE) {
        included.insert(GAMES_FILE.to_string(), 0);
    }

    let mut backups_by_game: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut backup_bytes = 0u64;
    for (path, size) in &included {
        let components: Vec<&str> = path.split('/').collect();
        if let [BACKUPS_DIR, game_id, backup] = components.as_slice() {
            backups_by_game
                .entry((*game_id).to_string())
                .or_default()
                .push((*backup).to_string());
            backup_bytes += size;
        }
    }

    let manifest_games = games
        .iter()
        .map(|game| {
            let backups = backups_by_game.remove(&game.id).unwrap_or_default();
            let bytes = backups
                .iter()
                .filter_map(|name| {
                    included
                        .get(&format!("{BACKUPS_DIR}/{}/{name}", game.id))
                        .copied()
                })
                .sum();
            manifest_game_for(game, &backups, bytes)
        })
        .collect::<Vec<_>>();

    let total_bytes = included
        .values()
        .copied()
        .fold(0u64, |total, size| total.saturating_add(size));
    let settings_included = included.contains_key(SETTINGS_FILE);
    let files = included
        .iter()
        .map(|(path, size)| ManifestEntry {
            path: path.clone(),
            size: *size,
            crc32: None,
        })
        .collect::<Vec<_>>();
    let manifest = LibraryManifest {
        format: LIBRARY_FORMAT.to_string(),
        format_version: LIBRARY_FORMAT_VERSION,
        library_schema_version: schema_version,
        created_at: created_at.to_string(),
        games: manifest_games,
        files,
    };
    skipped.sort();

    Ok(ExportPlan {
        manifest,
        included: included.keys().cloned().collect(),
        skipped,
        settings_included,
        total_bytes,
        backup_bytes,
    })
}

/// Fill in the checksums the writer computed. The writer calls this once every
/// entry has been streamed, before the manifest itself is written.
pub fn fill_checksums(plan: &mut ExportPlan, checksums: &BTreeMap<String, (u64, u32)>) {
    for entry in &mut plan.manifest.files {
        if let Some((size, crc)) = checksums.get(&entry.path) {
            entry.size = *size;
            entry.crc32 = Some(*crc);
        }
    }
}

/// One SaveGuard archive found in an imported library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveBackup {
    pub game_id: String,
    pub name: String,
    pub size: u64,
}

/// What a validated archive contains, before it is staged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveContents {
    pub games: Vec<Game>,
    pub backups: Vec<ArchiveBackup>,
    pub settings_present: bool,
    pub sessions_present: bool,
    pub wallpapers: usize,
    pub files: usize,
    pub total_bytes: u64,
    pub legacy: bool,
    pub skipped_entries: Vec<String>,
}

impl ArchiveContents {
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

/// Classify a validated archive. The caller has already checked every path and
/// resource limit with [`validate_entries`], parsed `games.json`, and parsed the
/// manifest when one is present.
pub fn archive_contents(
    games: Vec<Game>,
    entries: &[ArchiveEntryMeta],
    manifest: Option<&LibraryManifest>,
) -> Result<ArchiveContents, LibraryArchiveError> {
    let known = known_game_ids(&games)?;
    if let Some(manifest) = manifest {
        validate_manifest(manifest, entries, &games)?;
    }

    let mut backups = Vec::new();
    let mut wallpapers = 0usize;
    let mut settings_present = false;
    let mut sessions_present = false;
    let mut files = 0usize;
    let mut total_bytes = 0u64;
    let mut skipped_entries = Vec::new();

    for entry in entries {
        if entry.is_dir {
            continue;
        }
        files += 1;
        total_bytes = total_bytes.saturating_add(entry.size);
        let path = normalize_archive_path(&entry.path)?;
        let components: Vec<&str> = path.split('/').collect();
        match components.as_slice() {
            [name] if *name == GAMES_FILE => {}
            [name] if *name == SETTINGS_FILE => settings_present = true,
            [name] if *name == SESSIONS_FILE => sessions_present = true,
            [WALLPAPERS_DIR, _] => wallpapers += 1,
            [BACKUPS_DIR, game_id, backup] => {
                if !known.contains(*game_id) {
                    return Err(LibraryArchiveError::MissingBackup(format!(
                        "{BACKUPS_DIR}/{game_id}/{backup} has no game record"
                    )));
                }
                validate_backup_name(backup)
                    .map_err(|_| LibraryArchiveError::InvalidBackupName(backup.to_string()))?;
                backups.push(ArchiveBackup {
                    game_id: (*game_id).to_string(),
                    name: (*backup).to_string(),
                    size: entry.size,
                });
            }
            _ => skipped_entries.push(path),
        }
    }
    if !files_contains(entries, GAMES_FILE) {
        return Err(LibraryArchiveError::MissingFile(GAMES_FILE.to_string()));
    }
    backups.sort_by(|left, right| {
        left.game_id
            .cmp(&right.game_id)
            .then_with(|| left.name.cmp(&right.name))
    });

    Ok(ArchiveContents {
        games,
        backups,
        settings_present,
        sessions_present,
        wallpapers,
        files,
        total_bytes,
        legacy: manifest.is_none(),
        skipped_entries,
    })
}

fn files_contains(entries: &[ArchiveEntryMeta], path: &str) -> bool {
    entries
        .iter()
        .any(|entry| !entry.is_dir && entry.path.trim_end_matches('/') == path)
}

/// Check the manifest against the ZIP's actual entry list and the parsed library.
pub fn validate_manifest(
    manifest: &LibraryManifest,
    entries: &[ArchiveEntryMeta],
    games: &[Game],
) -> Result<(), LibraryArchiveError> {
    manifest.validate_shape()?;
    if manifest.library_schema_version > LIBRARY_SCHEMA_VERSION {
        return Err(LibraryArchiveError::UnsupportedSchema(
            manifest.library_schema_version,
        ));
    }

    let mut listed: BTreeMap<String, &ManifestEntry> = BTreeMap::new();
    for entry in &manifest.files {
        let path = normalize_archive_path(&entry.path)?;
        if path == MANIFEST_FILE {
            return Err(LibraryArchiveError::ManifestMismatch(
                "the manifest lists itself".to_string(),
            ));
        }
        if listed.insert(path.to_lowercase(), entry).is_some() {
            return Err(LibraryArchiveError::DuplicatePath(entry.path.clone()));
        }
    }

    for entry in entries {
        if entry.is_dir {
            continue;
        }
        let path = normalize_archive_path(&entry.path)?;
        if path == MANIFEST_FILE {
            continue;
        }
        let Some(listed) = listed.remove(&path.to_lowercase()) else {
            return Err(LibraryArchiveError::ManifestMismatch(format!(
                "{path} is not listed in the manifest"
            )));
        };
        if listed.size != entry.size {
            return Err(LibraryArchiveError::SizeMismatch(path));
        }
    }
    if let Some((path, _)) = listed.into_iter().next() {
        return Err(LibraryArchiveError::MissingFile(path));
    }

    let manifest_ids: BTreeMap<&str, &ManifestGame> = manifest
        .games
        .iter()
        .map(|game| (game.id.as_str(), game))
        .collect();
    if manifest_ids.len() != manifest.games.len() {
        return Err(LibraryArchiveError::ManifestMismatch(
            "a game id appears more than once".to_string(),
        ));
    }
    let library_ids: BTreeSet<&str> = games.iter().map(|game| game.id.as_str()).collect();
    if manifest_ids.keys().copied().collect::<BTreeSet<_>>() != library_ids {
        return Err(LibraryArchiveError::ManifestMismatch(
            "the manifest's games do not match games.json".to_string(),
        ));
    }

    for game in games {
        let listed_game = manifest_ids
            .get(game.id.as_str())
            .ok_or_else(|| LibraryArchiveError::MissingBackup(game.id.clone()))?;
        if listed_game.name != game.name {
            return Err(LibraryArchiveError::ManifestMismatch(format!(
                "the manifest's name for {} does not match games.json",
                game.id
            )));
        }
        let expected: BTreeSet<String> = listed_game.backups.iter().cloned().collect();
        if expected.len() != listed_game.backups.len() {
            return Err(LibraryArchiveError::DuplicatePath(format!(
                "{BACKUPS_DIR}/{}/",
                game.id
            )));
        }
        let actual: BTreeSet<String> = entries
            .iter()
            .filter(|entry| !entry.is_dir)
            .filter_map(|entry| {
                let path = normalize_archive_path(&entry.path).ok()?;
                let components: Vec<&str> = path.split('/').collect();
                match components.as_slice() {
                    [BACKUPS_DIR, id, backup] if *id == game.id => Some((*backup).to_string()),
                    _ => None,
                }
            })
            .collect();
        if expected != actual {
            return Err(LibraryArchiveError::ManifestMismatch(format!(
                "the manifest's backups for {} do not match the archive",
                game.id
            )));
        }
    }
    Ok(())
}

/// What to do with a game that is already in the live library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExistingGamePolicy {
    /// Keep the live record and import only new games.
    #[default]
    Skip,
    /// Replace the live record's metadata with the archive's, after confirmation.
    Replace,
}

/// The user's import choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImportOptions {
    pub existing: ExistingGamePolicy,
    /// Settings are machine-specific, so they are not imported unless asked.
    pub import_settings: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameAction {
    New,
    Replace,
    Skip,
}

/// One game in the import preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportGame {
    pub game: Game,
    pub action: GameAction,
    pub backups: usize,
}

/// One backup file and the name it will be written under. Existing archives are
/// never overwritten; a collision gains `_2`, `_3`, … exactly as SaveGuard does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportBackup {
    pub game_id: String,
    pub source_name: String,
    pub destination_name: String,
    pub size: u64,
}

/// The complete, reviewable import before anything is committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPlan {
    pub games: Vec<ImportGame>,
    pub backups: Vec<ImportBackup>,
    pub import_settings: bool,
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
}

impl ImportPlan {
    pub fn new_games(&self) -> usize {
        self.games
            .iter()
            .filter(|game| game.action == GameAction::New)
            .count()
    }

    pub fn replaced_games(&self) -> usize {
        self.games
            .iter()
            .filter(|game| game.action == GameAction::Replace)
            .count()
    }

    pub fn skipped_games(&self) -> usize {
        self.games
            .iter()
            .filter(|game| game.action == GameAction::Skip)
            .count()
    }
}

/// Build the import preview against the live library and its existing backup
/// names. No file is touched.
pub fn build_import_plan(
    existing_games: &[Game],
    contents: &ArchiveContents,
    existing_backups: &BTreeMap<String, Vec<String>>,
    options: ImportOptions,
) -> Result<ImportPlan, LibraryArchiveError> {
    let existing_ids: BTreeSet<&str> = existing_games.iter().map(|game| game.id.as_str()).collect();
    let mut games = Vec::new();
    for game in &contents.games {
        let action = if existing_ids.contains(game.id.as_str()) {
            match options.existing {
                ExistingGamePolicy::Skip => GameAction::Skip,
                ExistingGamePolicy::Replace => GameAction::Replace,
            }
        } else {
            GameAction::New
        };
        games.push(ImportGame {
            game: game.clone(),
            action,
            backups: contents.backup_count_for(&game.id),
        });
    }

    let mut reserved: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (game_id, names) in existing_backups {
        reserved.insert(game_id.clone(), names.clone());
    }
    let mut backups = Vec::new();
    for backup in &contents.backups {
        let taken = reserved.entry(backup.game_id.clone()).or_default();
        let destination_name = unique_import_backup_name(taken, &backup.name);
        // Reserve it so a second source with the same name cannot also claim it.
        taken.push(destination_name.clone());
        backups.push(ImportBackup {
            game_id: backup.game_id.clone(),
            source_name: backup.name.clone(),
            destination_name,
            size: backup.size,
        });
    }

    let mut warnings = Vec::new();
    if !contents.legacy {
        warnings.push("The archive was verified against its manifest before import.".to_string());
    } else {
        warnings.push(
            "This is a legacy archive without a manifest; its structure was validated instead."
                .to_string(),
        );
    }
    if contents.sessions_present {
        warnings.push(
            "Session history is kept in the archive but is not merged on import.".to_string(),
        );
    }
    if !contents.skipped_entries.is_empty() {
        warnings.push(format!(
            "{} runtime or history file(s) in the archive are not imported.",
            contents.skipped_entries.len()
        ));
    }
    if contents.settings_present && !options.import_settings {
        warnings.push("settings.json is in the archive but will be left untouched.".to_string());
    }

    Ok(ImportPlan {
        games,
        backups,
        import_settings: options.import_settings && contents.settings_present,
        skipped: contents.skipped_entries.clone(),
        warnings,
    })
}

/// A collision-safe name for an imported backup. Unlike SaveGuard's own helper,
/// this compares case-insensitively: `Manual_1.zip` and `manual_1.ZIP` are the
/// same file on Windows, and an import must not overwrite one with the other.
pub fn unique_import_backup_name(existing: &[String], proposed: &str) -> String {
    let exists = |candidate: &str| {
        existing
            .iter()
            .any(|name| name.eq_ignore_ascii_case(candidate))
    };
    if !exists(proposed) {
        return proposed.to_string();
    }
    let (stem, extension) = match proposed.rsplit_once('.') {
        Some((stem, extension)) => (stem, format!(".{extension}")),
        None => (proposed, String::new()),
    };
    for suffix in 2..=9999 {
        let candidate = format!("{stem}_{suffix}{extension}");
        if !exists(&candidate) {
            return candidate;
        }
    }
    format!("{stem}_{}{extension}", uuid_like_suffix())
}

fn uuid_like_suffix() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.subsec_nanos());
    format!("{}{}", std::process::id(), nanos)
}

/// Apply the plan's game decisions to a library, preserving existing order.
/// New games are appended in archive order.
pub fn merge_library(existing: &[Game], plan: &ImportPlan) -> Vec<Game> {
    let mut merged = existing.to_vec();
    for entry in &plan.games {
        match entry.action {
            GameAction::Skip => {}
            GameAction::New => merged.push(entry.game.clone()),
            GameAction::Replace => {
                if let Some(slot) = merged.iter_mut().find(|game| game.id == entry.game.id) {
                    *slot = entry.game.clone();
                } else {
                    merged.push(entry.game.clone());
                }
            }
        }
    }
    merged
}

/// Read a `games.json` from an archive, translating its schema errors into the
/// archive vocabulary.
pub fn parse_archive_library(text: &str) -> Result<Vec<Game>, LibraryArchiveError> {
    parse_library_json(text).map_err(|error| match error {
        crate::error::LibraryError::UnsupportedSchema(version) => {
            LibraryArchiveError::UnsupportedSchema(version)
        }
        other => LibraryArchiveError::MalformedLibrary(other.to_string()),
    })
}

/// CRC-32 (IEEE), the checksum ZIP itself uses. Implemented here so the manifest
/// does not add a dependency to the domain crate.
#[derive(Debug, Clone, Copy, Default)]
pub struct Crc32 {
    value: u32,
}

impl Crc32 {
    pub fn new() -> Self {
        Self { value: 0xffff_ffff }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        for byte in bytes {
            let mut value = (self.value ^ u32::from(*byte)) & 0xff;
            for _ in 0..8 {
                value = if value & 1 != 0 {
                    (value >> 1) ^ 0xedb8_8320
                } else {
                    value >> 1
                };
            }
            self.value = (self.value >> 8) ^ value;
        }
    }

    pub fn finalize(&self) -> u32 {
        self.value ^ 0xffff_ffff
    }
}

/// Convenience for the tests and for small manifest files.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = Crc32::new();
    crc.update(bytes);
    crc.finalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: &str, name: &str) -> Game {
        serde_json::from_value(serde_json::json!({ "id": id, "name": name })).unwrap()
    }

    fn entry(path: &str, size: u64) -> ArchiveEntryMeta {
        ArchiveEntryMeta {
            path: path.to_string(),
            size,
            compressed_size: size.max(1),
            is_dir: false,
        }
    }

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn traversal_absolute_and_windows_names_are_refused() {
        for path in [
            "../outside.txt",
            "backups/../../outside.zip",
            "/etc/passwd",
            "C:/Windows/system32/file.dll",
            "C:\\Windows\\file.dll",
            "\\\\server\\share\\file",
            "backups/game/name.zip:stream",
            "foo/bar.txt.",
            "foo/bar .txt",
            "CON",
            "backups/COM1/x.zip",
            "foo\u{0}.txt",
        ] {
            assert!(
                normalize_archive_path(path).is_err(),
                "{path} must be refused"
            );
        }
    }

    #[test]
    fn windows_separators_are_normalised_for_legacy_archives() {
        assert_eq!(
            normalize_archive_path("backups\\g1\\manual_1.zip").unwrap(),
            "backups/g1/manual_1.zip"
        );
    }

    #[test]
    fn duplicate_paths_collide_case_insensitively() {
        let entries = vec![
            entry("backups/G1/One.zip", 10),
            entry("backups/g1/one.ZIP", 10),
        ];
        assert!(matches!(
            validate_entries(&entries, &ArchiveLimits::default()),
            Err(LibraryArchiveError::DuplicatePath(_))
        ));
    }

    #[test]
    fn limits_refuse_excessive_depth_size_and_expansion() {
        let limits = ArchiveLimits {
            max_entries: 2,
            max_depth: 2,
            max_entry_uncompressed: 100,
            max_total_uncompressed: 150,
            max_compression_ratio: 10,
        };
        assert!(validate_entries(&[entry("a/b/c.txt", 1)], &limits).is_err());
        assert!(validate_entries(&[entry("a.txt", 101)], &limits).is_err());
        assert!(validate_entries(&[entry("a.txt", 80), entry("b.txt", 80)], &limits).is_err());
        assert!(validate_entries(
            &[ArchiveEntryMeta {
                path: "big.txt".into(),
                size: 2 * 1024 * 1024,
                compressed_size: 1024,
                is_dir: false,
            }],
            &limits
        )
        .is_err());
        assert!(validate_entries(
            &[entry("a.txt", 1), entry("b.txt", 1), entry("c.txt", 1)],
            &limits
        )
        .is_err());
    }

    #[test]
    fn the_export_plan_keeps_the_library_and_real_backups_but_drops_caches() {
        let games = vec![game("g1", "One")];
        let candidates = vec![
            ExportCandidate {
                path: "games.json".into(),
                size: 20,
            },
            ExportCandidate {
                path: "settings.json".into(),
                size: 10,
            },
            ExportCandidate {
                path: "sessions.json".into(),
                size: 5,
            },
            ExportCandidate {
                path: "wallpapers/g1.jpg".into(),
                size: 30,
            },
            ExportCandidate {
                path: "backups/g1/manual_20260101_120000.zip".into(),
                size: 40,
            },
            ExportCandidate {
                path: "backups/g1/auto_20260101_120000.zip".into(),
                size: 50,
            },
            ExportCandidate {
                path: "backups/orphan/old.zip".into(),
                size: 60,
            },
            ExportCandidate {
                path: "saves/g1/123.zip".into(),
                size: 70,
            },
            ExportCandidate {
                path: "library-backups/manual.json".into(),
                size: 80,
            },
            ExportCandidate {
                path: "logs/silo.log".into(),
                size: 90,
            },
            ExportCandidate {
                path: "games.json.bak".into(),
                size: 20,
            },
            ExportCandidate {
                path: "gaming-session.json".into(),
                size: 2,
            },
        ];

        let plan = plan_export(&games, candidates, "2026-01-01T00:00:00Z", 1).unwrap();
        assert_eq!(plan.backup_count(), 2);
        assert_eq!(plan.backup_bytes, 90);
        assert!(plan.included.contains(&"games.json".to_string()));
        assert!(plan
            .included
            .contains(&"backups/g1/manual_20260101_120000.zip".to_string()));
        for excluded in [
            "backups/orphan/old.zip",
            "saves/g1/123.zip",
            "library-backups/manual.json",
            "logs/silo.log",
            "gaming-session.json",
            "games.json.bak",
        ] {
            assert!(
                !plan.included.contains(&excluded.to_string()),
                "{excluded} must not be exported"
            );
        }
        let manifest_game = &plan.manifest.games[0];
        assert_eq!(manifest_game.id, "g1");
        assert_eq!(manifest_game.backups.len(), 2);
        assert_eq!(manifest_game.backup_bytes, 90);
    }

    #[test]
    fn an_empty_library_still_exports_games_json() {
        let plan = plan_export(
            &[],
            vec![ExportCandidate {
                path: "settings.json".into(),
                size: 3,
            }],
            "now",
            1,
        )
        .unwrap();
        assert_eq!(plan.manifest.games.len(), 0);
        assert!(plan.included.contains(&"games.json".to_string()));
    }

    #[test]
    fn duplicate_game_ids_are_refused() {
        let games = vec![game("g1", "One"), game("g1", "Again")];
        assert!(matches!(
            plan_export(&games, Vec::new(), "now", 1),
            Err(LibraryArchiveError::MalformedLibrary(_))
        ));
    }

    #[test]
    fn a_manifest_must_match_every_entry_and_backup() {
        let games = vec![game("g1", "One")];
        let entries = vec![
            entry("games.json", 10),
            entry("backups/g1/manual_1.zip", 20),
        ];
        let manifest = LibraryManifest {
            format: LIBRARY_FORMAT.into(),
            format_version: 1,
            library_schema_version: 1,
            created_at: "now".into(),
            games: vec![ManifestGame {
                id: "g1".into(),
                name: "One".into(),
                backups: vec!["manual_1.zip".into()],
                backup_bytes: 20,
            }],
            files: vec![
                ManifestEntry {
                    path: "games.json".into(),
                    size: 10,
                    crc32: Some(1),
                },
                ManifestEntry {
                    path: "backups/g1/manual_1.zip".into(),
                    size: 20,
                    crc32: Some(2),
                },
            ],
        };
        validate_manifest(&manifest, &entries, &games).unwrap();

        let mut missing = manifest.clone();
        missing.files.pop();
        assert!(validate_manifest(&missing, &entries, &games).is_err());

        let mut wrong_backups = manifest.clone();
        wrong_backups.games[0].backups.clear();
        assert!(validate_manifest(&wrong_backups, &entries, &games).is_err());

        let mut newer = manifest;
        newer.format_version = 99;
        assert!(matches!(
            validate_manifest(&newer, &entries, &games),
            Err(LibraryArchiveError::UnsupportedFormat(99))
        ));
    }

    #[test]
    fn archive_contents_pairs_every_backup_with_a_game() {
        let entries = vec![
            entry("games.json", 10),
            entry("backups/g1/manual_1.zip", 20),
            entry("backups/unknown/manual_1.zip", 20),
        ];
        assert!(matches!(
            archive_contents(vec![game("g1", "One")], &entries, None),
            Err(LibraryArchiveError::MissingBackup(_))
        ));
        let contents = archive_contents(vec![game("g1", "One")], &entries[..2], None).unwrap();
        assert_eq!(contents.backups.len(), 1);
        assert_eq!(contents.backups[0].game_id, "g1");
        assert!(contents.legacy);
    }

    #[test]
    fn conflicts_skip_or_replace_and_never_overwrite_a_backup() {
        let contents = ArchiveContents {
            games: vec![game("g1", "Imported"), game("g2", "New")],
            backups: vec![
                ArchiveBackup {
                    game_id: "g1".into(),
                    name: "manual_1.zip".into(),
                    size: 10,
                },
                ArchiveBackup {
                    game_id: "g2".into(),
                    name: "auto_1.zip".into(),
                    size: 20,
                },
            ],
            settings_present: true,
            sessions_present: false,
            wallpapers: 0,
            files: 4,
            total_bytes: 30,
            legacy: false,
            skipped_entries: Vec::new(),
        };
        let existing = vec![game("g1", "Live")];
        let backups = BTreeMap::from([("g1".to_string(), vec!["manual_1.zip".to_string()])]);

        let plan =
            build_import_plan(&existing, &contents, &backups, ImportOptions::default()).unwrap();
        assert_eq!(plan.new_games(), 1);
        assert_eq!(plan.skipped_games(), 1);
        assert_eq!(plan.replaced_games(), 0);
        assert_eq!(plan.backups[0].destination_name, "manual_1_2.zip");
        assert_eq!(plan.backups[1].destination_name, "auto_1.zip");
        assert!(!plan.import_settings);

        let merged = merge_library(&existing, &plan);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].name, "Live", "existing metadata is kept");
        assert_eq!(merged[1].name, "New");

        let replaced = build_import_plan(
            &existing,
            &contents,
            &backups,
            ImportOptions {
                existing: ExistingGamePolicy::Replace,
                import_settings: true,
            },
        )
        .unwrap();
        let merged = merge_library(&existing, &replaced);
        assert_eq!(merged[0].name, "Imported");
        assert!(replaced.import_settings);
    }

    #[test]
    fn duplicate_backup_names_inside_one_archive_are_disambiguated() {
        let contents = ArchiveContents {
            games: vec![game("g1", "One")],
            backups: vec![
                ArchiveBackup {
                    game_id: "g1".into(),
                    name: "manual_1.zip".into(),
                    size: 1,
                },
                ArchiveBackup {
                    game_id: "g1".into(),
                    name: "manual_1.zip".into(),
                    size: 1,
                },
            ],
            settings_present: false,
            sessions_present: false,
            wallpapers: 0,
            files: 3,
            total_bytes: 2,
            legacy: false,
            skipped_entries: Vec::new(),
        };
        let plan =
            build_import_plan(&[], &contents, &BTreeMap::new(), ImportOptions::default()).unwrap();
        assert_eq!(plan.backups[0].destination_name, "manual_1.zip");
        assert_eq!(plan.backups[1].destination_name, "manual_1_2.zip");

        let existing = BTreeMap::from([("g1".to_string(), vec!["MANUAL_1.ZIP".to_string()])]);
        let plan = build_import_plan(&[], &contents, &existing, ImportOptions::default()).unwrap();
        assert_eq!(
            plan.backups[0].destination_name, "manual_1_2.zip",
            "a case-insensitive collision is still a collision"
        );
    }

    #[test]
    fn archive_library_parsing_reports_a_newer_schema_as_schema() {
        assert!(matches!(
            parse_archive_library(r#"{"schemaVersion":99,"games":[]}"#),
            Err(LibraryArchiveError::UnsupportedSchema(99))
        ));
        assert!(matches!(
            parse_archive_library("not json"),
            Err(LibraryArchiveError::MalformedLibrary(_))
        ));
    }
}
