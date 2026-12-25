//! Filesystem and process work for the three removal operations.
//!
//! The decisions live in [`silo_core::removal`]; this module executes them:
//!
//! * [`plan_delete_installation`] resolves the configured executable, scans the
//!   directory without following links and produces the plan the interface shows.
//! * [`delete_installation`] revalidates that plan against the library and the
//!   filesystem, holds a handle on the target, removes entries itself (never
//!   through `remove_dir_all`, which cannot refuse a reparse point) and reports
//!   exactly what was removed.
//! * [`discover_uninstallers`] / [`launch_uninstaller`] preserve SILO's
//!   folder-based discovery and its single-use candidate tokens, and start the
//!   chosen executable with no arguments.
//! * [`remove_from_library`] forgets one record through the shared locked store.
//!
//! Nothing here knows about a window, a message or a dialog.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use silo_core::removal::{
    self, DirectoryContents, FileIdentity, InstallationSite, RemovalAction, RemovalError,
    RemovalPlan, SafetyPolicy,
};
use silo_core::{DataBackend, Game, LibraryStore};

/// A target may not be deeper than this. A real installation is nowhere near it;
/// the guard exists so a cyclic structure cannot run the walk forever.
const MAX_DEPTH: usize = 96;

/// How many individual failures a report keeps before summarising the rest.
const MAX_REPORTED_FAILURES: usize = 25;

/// The uninstaller candidate cache kept the desktop application's limits.
const UNINSTALLER_TTL: Duration = Duration::from_secs(300);
const MAX_CANDIDATES: usize = 512;

/// The safety policy for this machine, with SILO's data directory supplied by
/// the caller. The installation folder is `current_exe`'s parent when the
/// platform reports one.
pub fn safety_policy(application_data: &Path) -> SafetyPolicy {
    let mut policy = SafetyPolicy::from_environment(application_data.to_path_buf());
    policy.application_install = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    policy
}

fn permission_or_failure(path: &Path, error: io::Error, context: &str) -> RemovalError {
    if error.kind() == io::ErrorKind::PermissionDenied {
        RemovalError::PermissionDenied(format!(
            "Windows refused access while {context} {}: {error}",
            path.display()
        ))
    } else {
        RemovalError::OperationFailed(format!("Could not {context} {}: {error}", path.display()))
    }
}

#[cfg(target_os = "windows")]
fn attributes_are_reparse(attributes: u32) -> bool {
    attributes & removal::FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn is_link_like(path: &Path, metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        let _ = path;
        attributes_are_reparse(metadata.file_attributes())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
        false
    }
}

/// Whether any component of `path` is a symbolic link, junction or other
/// reparse point. A path that cannot be inspected counts as linked so callers
/// fail closed.
pub fn has_reparse_component(path: &Path) -> bool {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component.as_os_str());
        #[cfg(target_os = "windows")]
        if matches!(component, std::path::Component::Prefix(_)) {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&current) else {
            return true;
        };
        if metadata.file_type().is_symlink() {
            return true;
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::MetadataExt;
            if attributes_are_reparse(metadata.file_attributes()) {
                return true;
            }
        }
    }
    false
}

/// The canonical executable and installation directory of one record.
///
/// A missing executable, a relative path, a link on the path, or a path that is
/// not a regular file is an error: without them the folder cannot be identified
/// confidently enough to delete.
pub fn resolve_install_site(game: &Game) -> Result<(PathBuf, PathBuf), RemovalError> {
    let raw = game
        .exe_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| {
            RemovalError::MissingInstallation(
                "This library entry has no configured executable path. Set it in Edit first."
                    .to_string(),
            )
        })?;
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err(RemovalError::InvalidPath(
            "Cannot safely establish the installation folder: the executable path is not absolute."
                .to_string(),
        ));
    }
    match fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(RemovalError::MissingInstallation(format!(
                "The configured executable is no longer there: {error}"
            )))
        }
        Err(error) => {
            return Err(permission_or_failure(
                path,
                error,
                "inspecting the executable",
            ))
        }
    }
    if has_reparse_component(path) {
        return Err(RemovalError::InvalidPath(
            "Cannot safely establish the installation folder: a link or reparse point is on the executable path."
                .to_string(),
        ));
    }
    let executable = path.canonicalize().map_err(|error| {
        RemovalError::MissingInstallation(format!(
            "Cannot establish the installation folder from the configured executable: {error}"
        ))
    })?;
    if !executable.is_file() {
        return Err(RemovalError::MissingInstallation(
            "Cannot establish the installation folder: the configured executable is not a file."
                .to_string(),
        ));
    }
    let directory = executable
        .parent()
        .ok_or_else(|| {
            RemovalError::InvalidPath("Cannot establish the installation folder.".to_string())
        })?
        .canonicalize()
        .map_err(|error| {
            RemovalError::MissingInstallation(format!(
                "Cannot resolve the installation folder: {error}"
            ))
        })?;
    if has_reparse_component(&directory) {
        return Err(RemovalError::InvalidPath(
            "Refusing to act on a linked installation folder.".to_string(),
        ));
    }
    Ok((executable, directory))
}

/// Every record's installation site, resolved as far as the filesystem allows.
///
/// A record whose executable path is relative cannot be reasoned about at all,
/// so deletion fails closed rather than guessing: the other game might be inside
/// the folder being deleted.
pub fn installation_sites(games: &[Game]) -> Result<Vec<InstallationSite>, RemovalError> {
    let mut sites = Vec::new();
    for game in games {
        let Some(raw) = game
            .exe_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
        else {
            continue;
        };
        let Some(lexical) = removal::normalize_absolute(Path::new(raw)) else {
            return Err(RemovalError::InvalidPath(format!(
                "Cannot verify another registered game's executable path ({}); correct it before deleting this folder.",
                game.name
            )));
        };
        let resolved = lexical.canonicalize().unwrap_or_else(|_| lexical.clone());
        let directory = resolved
            .parent()
            .ok_or_else(|| {
                RemovalError::InvalidPath(format!(
                    "Cannot establish the installation folder for {}.",
                    game.name
                ))
            })?
            .to_path_buf();
        sites.push(InstallationSite {
            game_id: game.id.clone(),
            game_name: game.name.clone(),
            directory,
            executable: resolved,
        });
    }
    Ok(sites)
}

/// A handle on the directory whose identity has been checked.
struct HeldDirectory {
    file: fs::File,
    identity: FileIdentity,
}

fn open_directory(path: &Path) -> Result<HeldDirectory, RemovalError> {
    #[cfg(target_os = "windows")]
    let file = {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        use windows::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(path)
            .map_err(|error| permission_or_failure(path, error, "opening"))?;
        let metadata = file
            .metadata()
            .map_err(|error| permission_or_failure(path, error, "inspecting"))?;
        if attributes_are_reparse(metadata.file_attributes()) {
            return Err(RemovalError::InvalidPath(
                "The installation folder is a link or reparse point, so it will not be deleted."
                    .to_string(),
            ));
        }
        if !metadata.is_dir() {
            return Err(RemovalError::InvalidPath(
                "The installation target is not a directory.".to_string(),
            ));
        }
        file
    };
    #[cfg(not(target_os = "windows"))]
    let file = {
        let file =
            fs::File::open(path).map_err(|error| permission_or_failure(path, error, "opening"))?;
        let metadata = file
            .metadata()
            .map_err(|error| permission_or_failure(path, error, "inspecting"))?;
        if !metadata.is_dir() {
            return Err(RemovalError::InvalidPath(
                "The installation target is not a directory.".to_string(),
            ));
        }
        file
    };

    let identity = identity_of(&file, path)?;
    Ok(HeldDirectory { file, identity })
}

fn identity_of(file: &fs::File, path: &Path) -> Result<FileIdentity, RemovalError> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: `file` owns a live handle for the call and `info` is a
        // writable output buffer.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle() as *mut _), &mut info) }
            .map_err(|error| {
                RemovalError::OperationFailed(format!(
                    "Could not read the identity of {}: {error}",
                    path.display()
                ))
            })?;
        if info.dwFileAttributes & 0x400 != 0 {
            return Err(RemovalError::InvalidPath(
                "The installation folder is a link or reparse point, so it will not be deleted."
                    .to_string(),
            ));
        }
        Ok(FileIdentity {
            volume: Some(info.dwVolumeSerialNumber),
            index: Some((u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow)),
            ..FileIdentity::default()
        })
    }
    #[cfg(not(target_os = "windows"))]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = file
            .metadata()
            .map_err(|error| permission_or_failure(path, error, "inspecting"))?;
        Ok(FileIdentity {
            device: Some(metadata.dev()),
            inode: Some(metadata.ino()),
            ..FileIdentity::default()
        })
    }
}

fn directory_identity(path: &Path) -> Result<FileIdentity, RemovalError> {
    let held = open_directory(path)?;
    let identity = held.identity;
    drop(held.file);
    Ok(identity)
}

fn scan_contents(root: &Path) -> Result<(DirectoryContents, Vec<String>), RemovalError> {
    let mut contents = DirectoryContents::default();
    let mut links = Vec::new();
    scan_directory(root, 0, &mut contents, &mut links)?;
    Ok((contents, links))
}

fn scan_directory(
    directory: &Path,
    depth: usize,
    contents: &mut DirectoryContents,
    links: &mut Vec<String>,
) -> Result<(), RemovalError> {
    if depth > MAX_DEPTH {
        return Err(RemovalError::OperationFailed(format!(
            "The folder is nested more deeply than SILO will inspect: {}",
            directory.display()
        )));
    }
    let entries = fs::read_dir(directory)
        .map_err(|error| permission_or_failure(directory, error, "reading"))?;
    for entry in entries {
        let entry = entry.map_err(|error| permission_or_failure(directory, error, "reading"))?;
        let path = entry.path();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                if error.kind() == io::ErrorKind::NotFound {
                    continue;
                }
                return Err(permission_or_failure(&path, error, "inspecting"));
            }
        };
        if is_link_like(&path, &metadata) {
            contents.links += 1;
            links.push(path.to_string_lossy().into_owned());
        } else if metadata.is_dir() {
            scan_directory(&path, depth + 1, contents, links)?;
        } else {
            contents.files += 1;
            contents.bytes = contents.bytes.saturating_add(metadata.len());
        }
    }
    Ok(())
}

/// Build the deletion plan for one game.
///
/// This does all of the filesystem work a confirmation needs: canonical paths,
/// the target's identity, its size, and every link inside it. Nothing is
/// removed.
pub fn plan_delete_installation(
    games: &[Game],
    game_id: &str,
    policy: &SafetyPolicy,
) -> Result<RemovalPlan, RemovalError> {
    let game = removal::requested_game(games, game_id)?;
    let (executable, target) = resolve_install_site(game)?;
    let sites = installation_sites(games)?;
    removal::validate_deletion_target(games, game_id, &executable, &target, &sites, policy)?;

    let identity = directory_identity(&target)?;
    let (contents, links) = scan_contents(&target)?;
    Ok(RemovalPlan {
        game_id: game.id.clone(),
        game_name: game.name.clone(),
        action: RemovalAction::DeleteInstallationDirectory,
        target: Some(target),
        executable: Some(executable),
        contents: Some(contents),
        identity: Some(identity),
        conflicts: links,
    })
}

/// What a deletion actually did.
///
/// `remaining` is read from the filesystem after the walk; a report is only
/// complete when the target is gone, nothing failed and the walk was not
/// cancelled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeletionReport {
    pub game_id: String,
    pub game_name: String,
    pub target: PathBuf,
    pub removed_files: u64,
    pub removed_directories: u64,
    pub bytes: u64,
    pub links_removed: u64,
    pub failures: Vec<String>,
    pub remaining: bool,
    pub cancelled: bool,
}

impl DeletionReport {
    pub fn is_complete(&self) -> bool {
        !self.remaining && self.failures.is_empty() && !self.cancelled
    }
}

struct DeleteState {
    files: u64,
    directories: u64,
    bytes: u64,
    links: u64,
    failures: Vec<String>,
    cancelled: bool,
}

impl DeleteState {
    fn record_failure(&mut self, message: String) {
        if self.failures.len() < MAX_REPORTED_FAILURES {
            self.failures.push(message);
        } else if self.failures.len() == MAX_REPORTED_FAILURES {
            self.failures
                .push("Further failures were not listed.".to_string());
        }
    }
}

/// Remove a link itself, never its destination.
fn remove_link(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    // A junction's own metadata does not report a directory on Windows, so ask
    // the target (a read-only stat, which never follows into the removal) when
    // the link itself is ambiguous.
    let directory = metadata.is_dir()
        || fs::metadata(path)
            .map(|target| target.is_dir())
            .unwrap_or(false);
    if directory {
        match fs::remove_dir(path) {
            Ok(()) => return Ok(()),
            Err(directory_error) => {
                return fs::remove_file(path).map_err(|_| directory_error);
            }
        }
    }
    fs::remove_file(path)
}

fn remove_tree(
    directory: &Path,
    depth: usize,
    state: &mut DeleteState,
    cancel: &AtomicBool,
    total_files: u64,
    progress: &mut dyn FnMut(u64, u64),
) {
    if depth > MAX_DEPTH {
        state.record_failure(format!(
            "Refused to descend further than {MAX_DEPTH} levels at {}.",
            directory.display()
        ));
        return;
    }
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            state.record_failure(format!("Could not read {}: {error}", directory.display()));
            return;
        }
    };

    for entry in entries {
        if cancel.load(Ordering::Relaxed) {
            state.cancelled = true;
            return;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                state.record_failure(format!(
                    "Could not read an entry in {}: {error}",
                    directory.display()
                ));
                continue;
            }
        };
        let path = entry.path();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                state.record_failure(format!("Could not inspect {}: {error}", path.display()));
                continue;
            }
        };

        if is_link_like(&path, &metadata) {
            match remove_link(&path, &metadata) {
                Ok(()) => state.links += 1,
                Err(error) => state.record_failure(format!(
                    "Could not remove the link {} (its destination was not touched): {error}",
                    path.display()
                )),
            }
            progress(state.files, total_files);
            continue;
        }

        if metadata.is_dir() {
            remove_tree(&path, depth + 1, state, cancel, total_files, progress);
            if state.cancelled {
                return;
            }
            match fs::remove_dir(&path) {
                Ok(()) => state.directories += 1,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    state.record_failure(format!("Could not remove {}: {error}", path.display()))
                }
            }
        } else {
            match fs::remove_file(&path) {
                Ok(()) => {
                    state.files += 1;
                    state.bytes = state.bytes.saturating_add(metadata.len());
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    state.record_failure(format!("Could not remove {}: {error}", path.display()))
                }
            }
        }
        progress(state.files, total_files);
    }
}

/// Execute a deletion plan.
///
/// The plan is revalidated from scratch: the library is re-read by the caller
/// (so `games` must be current), the executable is re-resolved, the target must
/// still canonicalise to the planned path and its identity must still match.
/// Only then is anything removed, entry by entry, with links removed as links.
pub fn delete_installation(
    plan: &RemovalPlan,
    games: &[Game],
    policy: &SafetyPolicy,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> Result<DeletionReport, RemovalError> {
    if plan.action != RemovalAction::DeleteInstallationDirectory {
        return Err(RemovalError::InvalidPath(
            "That plan is not a permanent deletion.".to_string(),
        ));
    }
    let target = plan
        .target
        .clone()
        .ok_or_else(|| RemovalError::InvalidPath("The plan names no target.".to_string()))?;
    let expected = plan.identity.ok_or_else(|| {
        RemovalError::StalePath(
            "The plan has no verified target identity; plan the deletion again.".to_string(),
        )
    })?;

    let game = removal::requested_game(games, &plan.game_id)?;
    let (executable, target_now) = resolve_install_site(game)?;
    if target_now != target {
        return Err(RemovalError::StalePath(
            "The installation folder changed after it was reviewed. Review the deletion again."
                .to_string(),
        ));
    }
    let sites = installation_sites(games)?;
    removal::validate_deletion_target(games, &plan.game_id, &executable, &target, &sites, policy)?;

    let held = open_directory(&target)?;
    if expected.is_known() && held.identity != expected {
        return Err(RemovalError::StalePath(
            "The installation folder was replaced after it was reviewed. Review the deletion again."
                .to_string(),
        ));
    }

    let total_files = plan
        .contents
        .map(|contents| contents.files)
        .unwrap_or_default();
    let mut state = DeleteState {
        files: 0,
        directories: 0,
        bytes: 0,
        links: 0,
        failures: Vec::new(),
        cancelled: false,
    };

    remove_tree(&target, 0, &mut state, cancel, total_files, &mut progress);
    drop(held);

    if state.cancelled {
        return Ok(DeletionReport {
            game_id: plan.game_id.clone(),
            game_name: plan.game_name.clone(),
            target: target.clone(),
            removed_files: state.files,
            removed_directories: state.directories,
            bytes: state.bytes,
            links_removed: state.links,
            failures: state.failures,
            remaining: fs::symlink_metadata(&target).is_ok(),
            cancelled: true,
        });
    }

    // The root itself is removed last, and only after the same identity check
    // that guarded the walk. A directory that changed in between is left alone.
    if let Ok(held_again) = open_directory(&target) {
        if expected.is_known() && held_again.identity != expected {
            return Err(RemovalError::StalePath(
                "The installation folder was replaced while it was being deleted; it was left in place."
                    .to_string(),
            ));
        }
        drop(held_again);
        if let Err(error) = fs::remove_dir(&target) {
            if error.kind() != io::ErrorKind::NotFound {
                state.record_failure(format!(
                    "Could not remove the installation folder itself ({}): {error}",
                    target.display()
                ));
            }
        } else {
            state.directories += 1;
        }
    }

    let remaining = fs::symlink_metadata(&target).is_ok();
    Ok(DeletionReport {
        game_id: plan.game_id.clone(),
        game_name: plan.game_name.clone(),
        target,
        removed_files: state.files,
        removed_directories: state.directories,
        bytes: state.bytes,
        links_removed: state.links,
        failures: state.failures,
        remaining,
        cancelled: false,
    })
}

/// A discovered uninstaller offered to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallerOffer {
    /// Opaque, single-use, and worthless outside this process.
    pub candidate_id: String,
    pub file_name: String,
    /// Display path relative to the game's executable directory.
    pub relative_path: String,
}

#[derive(Clone)]
struct Candidate {
    game_id: String,
    exe_dir: PathBuf,
    root: PathBuf,
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
    identity: FileIdentity,
}

fn candidate_store() -> &'static Mutex<HashMap<String, (Instant, Candidate)>> {
    static CANDIDATES: OnceLock<Mutex<HashMap<String, (Instant, Candidate)>>> = OnceLock::new();
    CANDIDATES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn uninstaller_identity(
    path: &Path,
    root: &Path,
) -> Result<(PathBuf, u64, Option<SystemTime>, FileIdentity), RemovalError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        permission_or_failure(path, error, "inspecting the selected uninstaller")
    })?;
    if is_link_like(path, &metadata) {
        return Err(RemovalError::InvalidUninstaller(
            "The selected uninstaller is a link or reparse point.".to_string(),
        ));
    }
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return Err(RemovalError::InvalidUninstaller(
            "The selected uninstaller has no usable name.".to_string(),
        ));
    };
    if !metadata.is_file()
        || !removal::is_executable_file_name(file_name)
        || !removal::is_uninstaller_file_name(file_name)
    {
        return Err(RemovalError::InvalidUninstaller(
            "The selected file is not a supported uninstaller.".to_string(),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(RemovalError::InvalidUninstaller(
                "The selected file is not executable.".to_string(),
            ));
        }
    }
    let canonical = path.canonicalize().map_err(|error| {
        permission_or_failure(path, error, "resolving the selected uninstaller")
    })?;
    if canonical.parent() != Some(root) {
        return Err(RemovalError::InvalidUninstaller(
            "The selected uninstaller is not directly inside the game's folder.".to_string(),
        ));
    }
    let held = fs::File::open(&canonical).map_err(|error| {
        permission_or_failure(&canonical, error, "opening the selected uninstaller")
    })?;
    let identity = identity_of(&held, &canonical)?;
    Ok((
        canonical,
        metadata.len(),
        metadata.modified().ok(),
        identity,
    ))
}

/// How many ancestor folders above the executable's directory discovery checks
/// when searching for an uninstaller (e.g. `Game\Binaries\Win64\game.exe` ->
/// `Game\unins000.exe`).
const MAX_ANCESTOR_LEVELS: usize = 3;

/// How deep inside the executable's directory discovery checks for
/// uninstallers (e.g. `Game\Uninstall\unins000.exe`).
const MAX_DESCENDANT_DEPTH: usize = 2;

/// Folder names that are shared containers rather than a single game's install
/// directory. Walking up stops before entering these so discovery never offers
/// another game's uninstaller.
const GENERIC_CONTAINER_NAMES: &[&str] = &[
    "games",
    "steam",
    "steamapps",
    "common",
    "program files",
    "program files (x86)",
    "programdata",
    "users",
    "desktop",
    "downloads",
    "documents",
    "windows",
    "system32",
    "syswow64",
    "appdata",
    "epic games",
    "gog games",
    "riot games",
    "xboxgames",
];

fn is_safe_ancestor_dir(dir: &Path) -> bool {
    let normal_count = dir
        .components()
        .filter(|component| matches!(component, std::path::Component::Normal(_)))
        .count();
    if normal_count < 2 {
        return false;
    }
    let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    !GENERIC_CONTAINER_NAMES.contains(&lower.as_str())
}

fn format_relative_path(base: &Path, target: &Path) -> String {
    if let Ok(rel) = target.strip_prefix(base) {
        return rel.to_string_lossy().replace('/', "\\");
    }
    // Build a simple `..\` relative path for ancestor locations.
    let base_parts: Vec<_> = base.components().collect();
    let target_parts: Vec<_> = target.components().collect();
    let mut common = 0usize;
    while common < base_parts.len()
        && common < target_parts.len()
        && base_parts[common] == target_parts[common]
    {
        common += 1;
    }
    let mut parts = Vec::new();
    for _ in common..base_parts.len() {
        parts.push("..".to_string());
    }
    for part in &target_parts[common..] {
        parts.push(part.as_os_str().to_string_lossy().into_owned());
    }
    parts.join("\\")
}

fn collect_uninstaller_dirs(exe_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![exe_dir.to_path_buf()];

    // Walk down up to MAX_DESCENDANT_DEPTH inside exe_dir.
    let mut queue = vec![(exe_dir.to_path_buf(), 0usize)];
    while let Some((current, depth)) = queue.pop() {
        if depth >= MAX_DESCENDANT_DEPTH {
            continue;
        }
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_link_like(&path, &metadata) || !metadata.is_dir() {
                continue;
            }
            if let Ok(canonical) = path.canonicalize() {
                if !dirs.contains(&canonical) {
                    dirs.push(canonical.clone());
                    queue.push((canonical, depth + 1));
                }
            }
        }
    }

    // Walk up up to MAX_ANCESTOR_LEVELS, stopping before drive roots or shared
    // container folders like `Games`, `steamapps\common`, or `Program Files`.
    let mut cursor = exe_dir.to_path_buf();
    for _ in 0..MAX_ANCESTOR_LEVELS {
        let Some(parent) = cursor.parent() else {
            break;
        };
        if !is_safe_ancestor_dir(parent) {
            break;
        }
        if has_reparse_component(parent) {
            break;
        }
        let Ok(canonical) = parent.canonicalize() else {
            break;
        };
        if !dirs.contains(&canonical) {
            dirs.push(canonical.clone());
        }
        cursor = canonical;
    }

    dirs
}

/// Find executable uninstaller-looking files inside the game folder, nearby
/// subdirectories, and safe ancestor installation directories (stopping before
/// drive roots and generic container folders).
///
/// Nothing is executed. Each scan invalidates that game's previous tokens.
pub fn discover_uninstallers(
    game_id: &str,
    games: &[Game],
) -> Result<Vec<UninstallerOffer>, RemovalError> {
    let game = removal::requested_game(games, game_id)?;
    let (_, exe_dir) = resolve_install_site(game)?;
    let search_dirs = collect_uninstaller_dirs(&exe_dir);

    let mut seen_paths = std::collections::HashSet::new();
    let mut found = Vec::new();
    for root in search_dirs {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            let Some(file_name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !removal::is_executable_file_name(&file_name)
                || !removal::is_uninstaller_file_name(&file_name)
            {
                continue;
            }
            let Ok((canonical, len, modified, identity)) = uninstaller_identity(&path, &root)
            else {
                continue;
            };
            if !seen_paths.insert(canonical.clone()) {
                continue;
            }
            let relative_path = format_relative_path(&exe_dir, &canonical);
            found.push((
                file_name,
                relative_path,
                Candidate {
                    game_id: game_id.to_string(),
                    exe_dir: exe_dir.clone(),
                    root: root.clone(),
                    path: canonical,
                    len,
                    modified,
                    identity,
                },
            ));
        }
    }
    found.sort_by_key(|(name, rel, _)| (rel.to_lowercase(), name.to_lowercase()));
    found.truncate(MAX_CANDIDATES);

    let mut candidates = candidate_store().lock().map_err(|_| {
        RemovalError::OperationFailed("The candidate store is unavailable.".to_string())
    })?;
    candidates.retain(|_, (created, _)| created.elapsed() < UNINSTALLER_TTL);
    candidates.retain(|_, (_, candidate)| candidate.game_id != game_id);
    while candidates.len().saturating_add(found.len()) > MAX_CANDIDATES {
        let Some(oldest) = candidates
            .iter()
            .min_by_key(|(_, (created, _))| *created)
            .map(|(id, _)| id.clone())
        else {
            break;
        };
        candidates.remove(&oldest);
    }

    let mut offers = Vec::with_capacity(found.len());
    for (file_name, relative_path, candidate) in found {
        let candidate_id = uuid::Uuid::new_v4().to_string();
        candidates.insert(candidate_id.clone(), (Instant::now(), candidate));
        offers.push(UninstallerOffer {
            candidate_id,
            file_name,
            relative_path,
        });
    }
    Ok(offers)
}

enum SpawnedUninstaller {
    Std(Child),
    #[cfg(target_os = "windows")]
    Elevated(isize),
}

impl Drop for SpawnedUninstaller {
    fn drop(&mut self) {
        #[cfg(target_os = "windows")]
        if let SpawnedUninstaller::Elevated(raw) = *self {
            if raw != 0 {
                unsafe {
                    let _ = windows::Win32::Foundation::CloseHandle(
                        windows::Win32::Foundation::HANDLE(raw as *mut _),
                    );
                }
            }
        }
    }
}

/// A started uninstaller. The child belongs to the caller so it can wait for
/// the exit without blocking the interface thread.
pub struct UninstallerProcess {
    pub game_id: String,
    pub file_name: String,
    pub path: PathBuf,
    pub pid: u32,
    child: SpawnedUninstaller,
}

impl std::fmt::Debug for UninstallerProcess {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("UninstallerProcess")
            .field("game_id", &self.game_id)
            .field("file_name", &self.file_name)
            .field("path", &self.path)
            .field("pid", &self.pid)
            .finish()
    }
}

/// What an uninstaller process did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallerReport {
    pub game_id: String,
    pub file_name: String,
    pub path: PathBuf,
    pub exit_code: Option<i32>,
}

impl UninstallerReport {
    /// Whether the uninstaller itself reported success. This says nothing about
    /// whether the game was actually removed; the caller re-checks the
    /// installation afterwards.
    pub fn succeeded(&self) -> bool {
        self.exit_code == Some(0)
    }
}

impl UninstallerProcess {
    pub fn wait(mut self) -> Result<UninstallerReport, RemovalError> {
        let exit_code = match &mut self.child {
            SpawnedUninstaller::Std(child) => {
                let status = child.wait().map_err(|error| {
                    RemovalError::OperationFailed(format!(
                        "Could not wait for {} to finish: {error}",
                        self.file_name
                    ))
                })?;
                status.code()
            }
            #[cfg(target_os = "windows")]
            SpawnedUninstaller::Elevated(raw) => {
                use windows::Win32::Foundation::{HANDLE, WAIT_FAILED};
                use windows::Win32::System::Threading::{
                    GetExitCodeProcess, WaitForSingleObject, INFINITE,
                };
                let handle = HANDLE(*raw as *mut _);
                let wait_result = unsafe { WaitForSingleObject(handle, INFINITE) };
                if wait_result == WAIT_FAILED {
                    return Err(RemovalError::OperationFailed(format!(
                        "Could not wait for {} to finish: {}",
                        self.file_name,
                        io::Error::last_os_error()
                    )));
                }
                let mut code = 0u32;
                let ok = unsafe { GetExitCodeProcess(handle, &mut code) }.is_ok();
                if ok {
                    Some(code as i32)
                } else {
                    None
                }
            }
        };
        Ok(UninstallerReport {
            game_id: self.game_id,
            file_name: self.file_name,
            path: self.path,
            exit_code,
        })
    }
}

#[cfg(target_os = "windows")]
fn spawn_uninstaller_elevated(executable: &Path, cwd: &Path) -> Result<(isize, u32), io::Error> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Threading::GetProcessId;
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let file: Vec<u16> = executable
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let dir: Vec<u16> = cwd.as_os_str().encode_wide().chain(Some(0)).collect();
    let verb: Vec<u16> = "runas".encode_utf16().chain(Some(0)).collect();

    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = windows::core::PCWSTR(verb.as_ptr());
    info.lpFile = windows::core::PCWSTR(file.as_ptr());
    info.lpParameters = windows::core::PCWSTR::null();
    info.lpDirectory = windows::core::PCWSTR(dir.as_ptr());
    info.nShow = SW_SHOWNORMAL.0;

    if unsafe { ShellExecuteExW(&mut info) }.is_err() {
        return Err(io::Error::last_os_error());
    }
    if info.hProcess == HANDLE::default() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "elevated uninstaller process handle missing",
        ));
    }
    let pid = unsafe { GetProcessId(info.hProcess) };
    Ok((info.hProcess.0 as isize, pid))
}

/// Start a discovered uninstaller after re-verifying the exact object.
///
/// The token is consumed first, the game folder must be unchanged, and the file
/// must still have the size, timestamp and identity it had when it was offered.
/// No arguments are passed and no shell is involved (except Windows UAC
/// elevation retry via `ShellExecuteExW` with the `runas` verb when Windows
/// returns `ERROR_ELEVATION_REQUIRED`).
pub fn launch_uninstaller(
    game_id: &str,
    games: &[Game],
    policy: &SafetyPolicy,
    candidate_id: &str,
) -> Result<UninstallerProcess, RemovalError> {
    let (created, candidate) = candidate_store()
        .lock()
        .map_err(|_| {
            RemovalError::OperationFailed("The candidate store is unavailable.".to_string())
        })?
        .remove(candidate_id)
        .ok_or_else(|| {
            RemovalError::UninstallerUnavailable(
                "That uninstaller is no longer available; scan the game folder again.".to_string(),
            )
        })?;
    if created.elapsed() >= UNINSTALLER_TTL || candidate.game_id != game_id {
        return Err(RemovalError::UninstallerUnavailable(
            "That uninstaller is no longer available; scan the game folder again.".to_string(),
        ));
    }

    let game = removal::requested_game(games, game_id)?;
    let (_, exe_dir) = resolve_install_site(game)?;
    if exe_dir != candidate.exe_dir {
        return Err(RemovalError::StalePath(
            "The game folder changed; scan for uninstallers again.".to_string(),
        ));
    }
    let root = candidate.root.clone();
    if !collect_uninstaller_dirs(&exe_dir).contains(&root) {
        return Err(RemovalError::StalePath(
            "The uninstaller folder is no longer in the game's search scope; scan again."
                .to_string(),
        ));
    }
    let plan = removal::plan_run_uninstaller(games, game_id, &root, &candidate.path, policy)?;
    let executable = plan.executable.clone().ok_or_else(|| {
        RemovalError::InvalidUninstaller("The plan names no uninstaller.".to_string())
    })?;

    let (path, len, modified, identity) = uninstaller_identity(&executable, &root)?;
    if path != candidate.path
        || len != candidate.len
        || modified != candidate.modified
        || identity != candidate.identity
    {
        return Err(RemovalError::InvalidUninstaller(
            "The selected uninstaller changed; scan the game folder again.".to_string(),
        ));
    }

    // Hold the verified file open while the process is created. On Windows the
    // share mode denies writes and delete/rename replacement for that window.
    #[cfg(target_os = "windows")]
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(&path)
            .map_err(|error| permission_or_failure(&path, error, "opening the uninstaller"))?
    };
    #[cfg(not(target_os = "windows"))]
    let held = fs::File::open(&path)
        .map_err(|error| permission_or_failure(&path, error, "opening the uninstaller"))?;
    if identity_of(&held, &path)? != candidate.identity {
        return Err(RemovalError::InvalidUninstaller(
            "The selected uninstaller changed; scan the game folder again.".to_string(),
        ));
    }

    // Direct process creation: no shell, no command string, no arguments.
    // On Windows, retry via ShellExecuteExW("runas") if the uninstaller
    // manifest requires administrator privileges (ERROR_ELEVATION_REQUIRED = 740).
    let (child, pid) = match Command::new(&path)
        .current_dir(&root)
        .stdin(Stdio::null())
        .spawn()
    {
        Ok(child) => {
            let pid = child.id();
            (SpawnedUninstaller::Std(child), pid)
        }
        #[cfg(target_os = "windows")]
        Err(error) if error.raw_os_error() == Some(740) => {
            drop(held);
            let (raw_handle, pid) = spawn_uninstaller_elevated(&path, &root)
                .map_err(|e| permission_or_failure(&path, e, "starting the uninstaller"))?;
            return Ok(UninstallerProcess {
                game_id: game_id.to_string(),
                file_name: path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path,
                pid,
                child: SpawnedUninstaller::Elevated(raw_handle),
            });
        }
        Err(error) => {
            return Err(permission_or_failure(
                &path,
                error,
                "starting the uninstaller",
            ));
        }
    };
    drop(held);

    Ok(UninstallerProcess {
        game_id: game_id.to_string(),
        file_name: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path,
        pid,
        child,
    })
}

/// Whether the game's installation still resolves to an existing executable and
/// folder. This is the fact the interface uses after an uninstaller exits.
pub fn installation_present(games: &[Game], game_id: &str) -> bool {
    match removal::requested_game(games, game_id) {
        Ok(game) => resolve_install_site(game).is_ok(),
        Err(_) => false,
    }
}

/// Forget one record through the shared locked store. Nothing on disk is
/// touched: installation files, SaveGuard archives and artwork all stay.
pub fn remove_from_library(
    backend: &dyn DataBackend,
    game_id: &str,
) -> Result<Option<Vec<Game>>, RemovalError> {
    let store = LibraryStore::new(backend);
    let games = store
        .load()
        .map_err(|error| RemovalError::OperationFailed(error.to_string()))?;
    match removal::requested_game(&games, game_id) {
        Ok(_) => {}
        // Removing a record that is already gone is not a failure: the caller
        // asked for the end state, and it holds.
        Err(RemovalError::MissingInstallation(_)) => return Ok(None),
        Err(other) => return Err(other),
    }
    let removed = store
        .mutate(|games| {
            let before = games.len();
            games.retain(|game| game.id != game_id);
            Ok((games.len() != before).then(|| games.clone()))
        })
        .map_err(|error| RemovalError::OperationFailed(error.to_string()))?;
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use silo_core::removal::{self as core_removal, RemovalAction};
    use std::sync::atomic::AtomicBool;

    struct Fixture {
        root: PathBuf,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "silo-removal-{label}-{}-{unique}",
                std::process::id()
            ));
            fs::create_dir_all(&root).unwrap();
            Fixture { root }
        }

        fn game_dir(&self, name: &str) -> PathBuf {
            self.root.join("Games").join(name)
        }

        fn install(&self, name: &str) -> PathBuf {
            let dir = self.game_dir(name);
            fs::create_dir_all(dir.join("data")).unwrap();
            fs::write(dir.join("game.exe"), b"MZ").unwrap();
            fs::write(dir.join("data").join("pak.bin"), b"payload").unwrap();
            dir
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn game(id: &str, name: &str, dir: &Path) -> Game {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": name,
            "exePath": dir.join("game.exe").to_string_lossy()
        }))
        .unwrap()
    }

    fn no_cancel() -> AtomicBool {
        AtomicBool::new(false)
    }

    #[test]
    fn a_plan_names_the_canonical_folder_and_its_contents() {
        let fixture = Fixture::new("plan");
        let dir = fixture.install("Tunic");
        let games = vec![game("g1", "Tunic", &dir)];
        let policy = safety_policy(&fixture.root.join("app-data"));

        let plan = plan_delete_installation(&games, "g1", &policy).unwrap();
        assert_eq!(plan.action, RemovalAction::DeleteInstallationDirectory);
        assert_eq!(plan.target(), Some(dir.canonicalize().unwrap().as_path()));
        assert_eq!(plan.contents.unwrap().files, 2);
        assert!(
            plan.identity.unwrap().is_known(),
            "the platform must supply an identity to compare before deletion"
        );
        assert!(dir.exists(), "planning never deletes");
    }

    #[test]
    fn deletion_removes_only_the_target_and_reports_counts() {
        let fixture = Fixture::new("delete");
        let dir = fixture.install("Tunic");
        let neighbour = fixture.game_dir("Neighbour");
        fs::create_dir_all(&neighbour).unwrap();
        fs::write(neighbour.join("keep.txt"), b"keep").unwrap();
        let games = vec![game("g1", "Tunic", &dir)];
        let policy = safety_policy(&fixture.root.join("app-data"));

        let plan = plan_delete_installation(&games, "g1", &policy).unwrap();
        let report = delete_installation(&plan, &games, &policy, &no_cancel(), |_, _| {}).unwrap();

        assert!(report.is_complete(), "{report:?}");
        assert_eq!(report.removed_files, 2);
        assert!(!report.remaining);
        assert!(!dir.exists());
        assert!(neighbour.join("keep.txt").exists(), "adjacent folder kept");
        assert!(fixture.root.exists());
    }

    #[test]
    fn a_target_replaced_after_planning_is_refused() {
        let fixture = Fixture::new("stale");
        let dir = fixture.install("Tunic");
        let games = vec![game("g1", "Tunic", &dir)];
        let policy = safety_policy(&fixture.root.join("app-data"));
        let plan = plan_delete_installation(&games, "g1", &policy).unwrap();

        fs::remove_dir_all(&dir).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("game.exe"), b"MZ").unwrap();

        let error =
            delete_installation(&plan, &games, &policy, &no_cancel(), |_, _| {}).unwrap_err();
        assert!(matches!(error, RemovalError::StalePath(_)), "{error:?}");
        assert!(dir.exists(), "the replacement is left alone");
    }

    #[test]
    fn an_executable_that_no_longer_exists_cannot_be_planned() {
        let fixture = Fixture::new("missing");
        let dir = fixture.game_dir("Tunic");
        fs::create_dir_all(&dir).unwrap();
        let games = vec![game("g1", "Tunic", &dir)];
        let policy = safety_policy(&fixture.root.join("app-data"));
        assert!(matches!(
            plan_delete_installation(&games, "g1", &policy).unwrap_err(),
            RemovalError::MissingInstallation(_)
        ));
    }

    #[test]
    fn a_relative_executable_path_is_refused() {
        let fixture = Fixture::new("relative");
        let mut record = game("g1", "Tunic", &fixture.install("Tunic"));
        record.exe_path = Some("Games/Tunic/game.exe".into());
        let games = vec![record];
        let policy = safety_policy(&fixture.root.join("app-data"));
        assert!(matches!(
            plan_delete_installation(&games, "g1", &policy).unwrap_err(),
            RemovalError::InvalidPath(_)
        ));
    }

    #[test]
    fn two_records_in_one_folder_are_refused_as_shared() {
        let fixture = Fixture::new("shared");
        let dir = fixture.install("Bundle");
        let games = vec![game("g1", "Bundle", &dir), game("g2", "Bundle", &dir)];
        let policy = safety_policy(&fixture.root.join("app-data"));
        assert!(matches!(
            plan_delete_installation(&games, "g1", &policy).unwrap_err(),
            RemovalError::SharedDirectory(_)
        ));
    }

    #[test]
    fn a_folder_that_contains_another_game_is_refused() {
        let fixture = Fixture::new("nested");
        let outer = fixture.install("Bundle");
        let inner = outer.join("Celeste");
        fs::create_dir_all(&inner).unwrap();
        fs::write(inner.join("game.exe"), b"MZ").unwrap();
        let games = vec![game("g1", "Bundle", &outer), game("g2", "Celeste", &inner)];
        let policy = safety_policy(&fixture.root.join("app-data"));
        let error = plan_delete_installation(&games, "g1", &policy).unwrap_err();
        assert!(
            matches!(error, RemovalError::SharedDirectory(_)),
            "{error:?}"
        );
    }

    #[test]
    fn the_application_data_folder_is_never_a_target() {
        let fixture = Fixture::new("appdata");
        let data = fixture.root.join("app-data");
        let dir = data.join("Tunic");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("game.exe"), b"MZ").unwrap();
        let games = vec![game("g1", "Tunic", &dir)];
        let policy = safety_policy(&data);
        assert!(matches!(
            plan_delete_installation(&games, "g1", &policy).unwrap_err(),
            RemovalError::ApplicationData(_)
        ));
    }

    #[test]
    fn cancellation_stops_the_walk_and_reports_the_partial_state() {
        let fixture = Fixture::new("cancel");
        let dir = fixture.install("Tunic");
        let games = vec![game("g1", "Tunic", &dir)];
        let policy = safety_policy(&fixture.root.join("app-data"));
        let plan = plan_delete_installation(&games, "g1", &policy).unwrap();

        let cancel = AtomicBool::new(true);
        let report = delete_installation(&plan, &games, &policy, &cancel, |_, _| {}).unwrap();
        assert!(report.cancelled);
        assert!(!report.is_complete());
        assert!(report.remaining);
        assert!(dir.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_inside_the_target_is_removed_without_following_it() {
        let fixture = Fixture::new("symlink");
        let dir = fixture.install("Tunic");
        let outside = fixture.root.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("precious.txt"), b"precious").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("linked")).unwrap();

        let games = vec![game("g1", "Tunic", &dir)];
        let policy = safety_policy(&fixture.root.join("app-data"));
        let plan = plan_delete_installation(&games, "g1", &policy).unwrap();
        assert_eq!(plan.contents.unwrap().links, 1);
        assert_eq!(plan.conflicts.len(), 1);

        let report = delete_installation(&plan, &games, &policy, &no_cancel(), |_, _| {}).unwrap();
        assert!(report.is_complete(), "{report:?}");
        assert_eq!(report.links_removed, 1);
        assert!(
            outside.join("precious.txt").exists(),
            "the link's destination must survive"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_inside_the_target_is_removed_without_following_it() {
        let fixture = Fixture::new("junction");
        let dir = fixture.install("Tunic");
        let outside = fixture.root.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("precious.txt"), b"precious").unwrap();
        let junction = dir.join("linked");
        let created = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&outside)
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false);
        if !created {
            eprintln!("skipped: this account cannot create junctions");
            return;
        }

        let games = vec![game("g1", "Tunic", &dir)];
        let policy = safety_policy(&fixture.root.join("app-data"));
        let plan = plan_delete_installation(&games, "g1", &policy).unwrap();
        assert_eq!(plan.contents.unwrap().links, 1);

        let report = delete_installation(&plan, &games, &policy, &no_cancel(), |_, _| {}).unwrap();
        assert!(report.is_complete(), "{report:?}");
        assert_eq!(report.links_removed, 1);
        assert!(
            outside.join("precious.txt").exists(),
            "a junction must never be traversed"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_target_that_is_a_junction_is_refused() {
        let fixture = Fixture::new("junction-target");
        let real = fixture.install("Tunic");
        let link = fixture.game_dir("Linked");
        let created = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&real)
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false);
        if !created {
            eprintln!("skipped: this account cannot create junctions");
            return;
        }
        let games = vec![game("g1", "Linked", &link)];
        let policy = safety_policy(&fixture.root.join("app-data"));
        let error = plan_delete_installation(&games, "g1", &policy).unwrap_err();
        assert!(matches!(error, RemovalError::InvalidPath(_)), "{error:?}");
        assert!(real.join("game.exe").exists());
    }

    #[test]
    fn a_permission_failure_is_reported_and_the_target_remains() {
        let fixture = Fixture::new("locked");
        let dir = fixture.install("Tunic");
        let games = vec![game("g1", "Tunic", &dir)];
        let policy = safety_policy(&fixture.root.join("app-data"));
        let plan = plan_delete_installation(&games, "g1", &policy).unwrap();

        // Hold the payload file without delete sharing so removal must fail.
        #[cfg(windows)]
        let _lock = {
            use std::os::windows::fs::OpenOptionsExt;
            use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
            fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ.0)
                .open(dir.join("data").join("pak.bin"))
                .unwrap()
        };
        #[cfg(unix)]
        let _lock = {
            use std::os::unix::fs::PermissionsExt;
            let payload = dir.join("data").join("pak.bin");
            fs::set_permissions(&payload, fs::Permissions::from_mode(0o444)).unwrap();
            fs::set_permissions(dir.join("data"), fs::Permissions::from_mode(0o555)).unwrap();
            ()
        };

        let report = delete_installation(&plan, &games, &policy, &no_cancel(), |_, _| {}).unwrap();
        assert!(!report.is_complete(), "{report:?}");
        assert!(report.remaining, "{report:?}");
        assert!(!report.failures.is_empty());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(dir.join("data"), fs::Permissions::from_mode(0o755));
        }
    }

    #[test]
    fn removing_from_the_library_keeps_backups_and_installation() {
        use silo_core::{library_document, MemoryBackend};

        let fixture = Fixture::new("library");
        let install = fixture.install("Tunic");
        let backend = MemoryBackend::new();
        let games = vec![game("g1", "Tunic", &install)];
        backend.put(
            "games.json",
            serde_json::to_vec_pretty(&library_document(&games)).unwrap(),
        );
        backend.put("backups/g1/manual_1.zip", b"archive");
        backend.put("wallpapers/g1.jpg", b"art");
        assert_eq!(
            silo_core::library_write::load_games(&backend)
                .unwrap()
                .len(),
            1,
            "the fixture library must be readable before the removal is tested"
        );

        let remaining = remove_from_library(&backend, "g1").unwrap().unwrap();
        assert!(remaining.is_empty());
        assert!(
            backend.contains("backups/g1/manual_1.zip"),
            "SaveGuard archives are preserved"
        );
        assert!(backend.contains("wallpapers/g1.jpg"));
        assert!(install.join("game.exe").exists());
        assert!(remove_from_library(&backend, "g1").unwrap().is_none());
    }

    #[test]
    fn removal_plans_carry_the_action_that_was_chosen() {
        let fixture = Fixture::new("action");
        let dir = fixture.install("Tunic");
        let games = vec![game("g1", "Tunic", &dir)];
        let plan = core_removal::plan_remove_from_library(&games, "g1").unwrap();
        assert_eq!(plan.action, RemovalAction::RemoveFromLibrary);
    }

    // --- uninstallers ------------------------------------------------------

    fn fixture_program(dir: &Path) -> Option<PathBuf> {
        #[cfg(unix)]
        {
            let path = dir.join("unins000.bin");
            fs::write(
                &path,
                "#!/bin/sh\nprintf '%s' \"$*\" > \"$(dirname \"$0\")/args.txt\"\n\
                 exit \"$(cat \"$(dirname \"$0\")/exit-code.txt\" 2>/dev/null || echo 0)\"\n",
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            Some(path)
        }
        #[cfg(windows)]
        {
            let cached = compiled_fixture()?;
            let path = dir.join("unins000.exe");
            fs::copy(cached, &path).unwrap();
            Some(path)
        }
    }

    #[cfg(windows)]
    fn compiled_fixture() -> Option<PathBuf> {
        static CACHED: OnceLock<Option<PathBuf>> = OnceLock::new();
        CACHED
            .get_or_init(|| {
                let dir = std::env::temp_dir().join(format!("silo-fixture-{}", std::process::id()));
                fs::create_dir_all(&dir).ok()?;
                let source = dir.join("fixture.rs");
                fs::write(
                    &source,
                    r#"
fn main() {
    let exe = std::env::current_exe().expect("exe");
    let dir = exe.parent().expect("dir");
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::fs::write(dir.join("args.txt"), args.join("|")).expect("args");
    let code: i32 = std::fs::read_to_string(dir.join("exit-code.txt"))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0);
    std::process::exit(code);
}
"#,
                )
                .ok()?;
                let output = Command::new("rustc")
                    .arg("-O")
                    .arg("-o")
                    .arg(dir.join("fixture.exe"))
                    .arg(&source)
                    .output()
                    .ok()?;
                if !output.status.success() {
                    eprintln!(
                        "fixture compiler failed: {}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                    return None;
                }
                Some(dir.join("fixture.exe"))
            })
            .clone()
    }

    #[test]
    fn discovery_offers_only_uninstaller_looking_executables() {
        let fixture = Fixture::new("discover");
        let dir = fixture.install("Tunic");
        let candidate = dir.join(if cfg!(windows) {
            "unins000.exe"
        } else {
            "unins000.bin"
        });
        fs::write(&candidate, b"MZ").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&candidate, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let games = vec![game("g1", "Tunic", &dir)];

        let offers = discover_uninstallers("g1", &games).unwrap();
        assert_eq!(offers.len(), 1);
        assert_eq!(
            offers[0].file_name,
            candidate.file_name().unwrap().to_string_lossy()
        );
        assert!(!offers[0].candidate_id.is_empty());

        let second = discover_uninstallers("g1", &games).unwrap();
        assert_ne!(
            offers[0].candidate_id, second[0].candidate_id,
            "a new scan invalidates the previous tokens"
        );
        assert!(matches!(
            launch_uninstaller(
                "g1",
                &games,
                &safety_policy(&fixture.root),
                &offers[0].candidate_id
            )
            .unwrap_err(),
            RemovalError::UninstallerUnavailable(_)
        ));
    }

    #[test]
    fn a_missing_uninstaller_token_is_refused() {
        let fixture = Fixture::new("notoken");
        let dir = fixture.install("Tunic");
        let games = vec![game("g1", "Tunic", &dir)];
        assert!(matches!(
            launch_uninstaller("g1", &games, &safety_policy(&fixture.root), "nope").unwrap_err(),
            RemovalError::UninstallerUnavailable(_)
        ));
    }

    #[test]
    fn an_uninstaller_runs_with_no_arguments_and_reports_its_exit_code() {
        let fixture = Fixture::new("run");
        let dir = fixture.install("Tunic");
        let Some(program) = fixture_program(&dir) else {
            eprintln!("skipped: no fixture compiler available");
            return;
        };
        let games = vec![game("g1", "Tunic", &dir)];
        let offers = discover_uninstallers("g1", &games).unwrap();
        assert_eq!(offers.len(), 1, "the fixture must be offered");
        assert_eq!(
            offers[0].file_name,
            program.file_name().unwrap().to_string_lossy()
        );

        fs::write(dir.join("exit-code.txt"), b"0").unwrap();
        let process = launch_uninstaller(
            "g1",
            &games,
            &safety_policy(&fixture.root.join("app-data")),
            &offers[0].candidate_id,
        )
        .unwrap();
        assert!(process.pid > 0);
        let report = process.wait().unwrap();
        assert_eq!(report.exit_code, Some(0));
        assert!(report.succeeded());
        assert_eq!(
            fs::read_to_string(dir.join("args.txt")).unwrap(),
            "",
            "SILO must not pass arguments to an uninstaller"
        );
        assert!(fs::read_to_string(dir.join("args.txt")).unwrap().is_empty());
    }

    #[test]
    fn a_failing_uninstaller_is_not_reported_as_success() {
        let fixture = Fixture::new("exit");
        let dir = fixture.install("Tunic");
        if fixture_program(&dir).is_none() {
            eprintln!("skipped: no fixture compiler available");
            return;
        }
        let games = vec![game("g1", "Tunic", &dir)];
        fs::write(dir.join("exit-code.txt"), b"3").unwrap();
        let offers = discover_uninstallers("g1", &games).unwrap();
        let process = launch_uninstaller(
            "g1",
            &games,
            &safety_policy(&fixture.root.join("app-data")),
            &offers[0].candidate_id,
        )
        .unwrap();
        let report = process.wait().unwrap();
        assert_eq!(report.exit_code, Some(3));
        assert!(!report.succeeded());
    }

    #[test]
    fn a_candidate_that_changed_after_discovery_is_refused() {
        let fixture = Fixture::new("changed");
        let dir = fixture.install("Tunic");
        let candidate = dir.join(if cfg!(windows) {
            "unins000.exe"
        } else {
            "unins000.bin"
        });
        fs::write(&candidate, b"first").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&candidate, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let games = vec![game("g1", "Tunic", &dir)];
        let offers = discover_uninstallers("g1", &games).unwrap();

        fs::write(&candidate, b"replacement").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&candidate, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let error = launch_uninstaller(
            "g1",
            &games,
            &safety_policy(&fixture.root.join("app-data")),
            &offers[0].candidate_id,
        )
        .unwrap_err();
        assert!(
            matches!(
                error,
                RemovalError::InvalidUninstaller(_) | RemovalError::StalePath(_)
            ),
            "{error:?}"
        );
    }

    #[test]
    fn installation_presence_follows_the_executable() {
        let fixture = Fixture::new("presence");
        let dir = fixture.install("Tunic");
        let games = vec![game("g1", "Tunic", &dir)];
        assert!(installation_present(&games, "g1"));
        fs::remove_file(dir.join("game.exe")).unwrap();
        assert!(!installation_present(&games, "g1"));
    }

    #[test]
    fn discovery_finds_uninstaller_in_parent_and_subdir_but_stops_at_container() {
        let fixture = Fixture::new("nested-uninstall");
        let games_container = fixture.root.join("Games");
        let install_root = games_container.join("MyGame");
        let bin_dir = install_root.join("Binaries").join("Win64");
        let sub_dir = bin_dir.join("Uninstall");
        fs::create_dir_all(&sub_dir).unwrap();
        let exe = bin_dir.join("game.exe");
        fs::write(&exe, b"game").unwrap();

        let ext = if cfg!(windows) { "exe" } else { "bin" };
        let parent_unins = install_root.join(format!("unins000.{ext}"));
        let sub_unins = sub_dir.join(format!("remove.{ext}"));
        let container_unins = games_container.join(format!("unins_other.{ext}"));
        for path in [&parent_unins, &sub_unins, &container_unins] {
            fs::write(path, b"stub").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }

        let g: Game = serde_json::from_value(serde_json::json!({
            "id": "g1",
            "name": "MyGame",
            "exePath": exe.to_string_lossy(),
        }))
        .unwrap();
        let offers = discover_uninstallers("g1", &[g]).unwrap();
        let names: Vec<&str> = offers.iter().map(|o| o.file_name.as_str()).collect();
        assert!(
            names.contains(&format!("unins000.{ext}").as_str()),
            "should find parent uninstaller: {offers:?}"
        );
        assert!(
            names.contains(&format!("remove.{ext}").as_str()),
            "should find subdir uninstaller: {offers:?}"
        );
        assert!(
            !names.contains(&format!("unins_other.{ext}").as_str()),
            "must NOT walk up into generic Games container: {offers:?}"
        );
    }
}
