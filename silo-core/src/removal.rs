//! What "remove this game" means, and which removal targets are legal.
//!
//! SILO separates three operations that are easy to confuse:
//!
//! * [`RemovalAction::RemoveFromLibrary`] — forget the record. Every file on
//!   disk, every SaveGuard archive and every artwork file stays where it is.
//! * [`RemovalAction::RunUninstaller`] — start the uninstaller shipped inside
//!   the game's own folder. SILO does not supply arguments and does not treat a
//!   started process as a finished uninstall.
//! * [`RemovalAction::DeleteInstallationDirectory`] — permanently delete the
//!   one verified installation folder. This is the only action that removes
//!   files the user did not create through SILO.
//!
//! This module decides *whether* an action is legal. It never touches the
//! filesystem: canonicalisation, file identity, scanning and deletion are
//! `silo-platform`'s job. Keeping the decision here makes it testable without a
//! disk and keeps the same rules in front of Tauri, Iced and any future caller.
//!
//! # The deletion policy
//!
//! An installation directory is only deletable when all of the following hold:
//!
//! 1. the library holds exactly one record with that id;
//! 2. the record has an absolute executable path;
//! 3. the executable resolves to a regular file and its canonical parent is the
//!    canonical target;
//! 4. the target is not a filesystem/volume root;
//! 5. the target is not the SILO application-data directory, the SILO
//!    installation, or the SaveGuard backup storage;
//! 6. the target is not equal to or beneath an OS/system/program-install root,
//!    and not the home folder or one of its well-known user folders;
//! 7. the target's own name is not a generic container name (`Games`,
//!    `steamapps`, `Common`, …);
//! 8. the target's name identifies the game, so a parent container can never be
//!    mistaken for the game's own folder;
//! 9. no other library record shares, contains or is contained by the target;
//! 10. the platform did not find a reparse point on the path to the target.
//!
//! Checks 4–8 are implemented here; 1–3 and 9 are implemented against the paths
//! the platform resolved; 10 is the platform's job because it needs the OS.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use crate::game::Game;

/// The three removal operations, named so they cannot be confused in a log or a
/// dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemovalAction {
    /// Forget the library record. Nothing on disk is touched.
    RemoveFromLibrary,
    /// Start the game's own uninstaller after the user reviewed it.
    RunUninstaller,
    /// Permanently delete the verified installation directory.
    DeleteInstallationDirectory,
}

impl RemovalAction {
    pub fn label(self) -> &'static str {
        match self {
            RemovalAction::RemoveFromLibrary => "Remove from SILO",
            RemovalAction::RunUninstaller => "Run the game's uninstaller",
            RemovalAction::DeleteInstallationDirectory => "Delete the game folder",
        }
    }

    /// Whether the action can delete files outside SILO's own data directory.
    pub fn is_destructive(self) -> bool {
        self == RemovalAction::DeleteInstallationDirectory
    }
}

/// Why a removal was refused, or why it could not finish.
///
/// Every message is written for the user: the dialogs show it verbatim and the
/// Tauri adapter returns it as its error string.
#[derive(Debug)]
pub enum RemovalError {
    /// The recorded path cannot identify a target at all.
    InvalidPath(String),
    /// The target is used by more than one game, or contains another one.
    SharedDirectory(String),
    /// The target is SILO's own data directory or its backup storage.
    ApplicationData(String),
    /// The target is a filesystem root or a protected system location.
    UnsafeRoot(String),
    /// The installation, its executable or the library record is not there.
    MissingInstallation(String),
    /// No uninstaller has been discovered for this game.
    UninstallerUnavailable(String),
    /// A discovered uninstaller is not something SILO will execute.
    InvalidUninstaller(String),
    /// The operating system refused access.
    PermissionDenied(String),
    /// The operation failed for any other reason.
    OperationFailed(String),
    /// The target changed after it was planned, so the plan is void.
    StalePath(String),
}

impl RemovalError {
    pub fn detail(&self) -> &str {
        match self {
            RemovalError::InvalidPath(detail)
            | RemovalError::SharedDirectory(detail)
            | RemovalError::ApplicationData(detail)
            | RemovalError::UnsafeRoot(detail)
            | RemovalError::MissingInstallation(detail)
            | RemovalError::UninstallerUnavailable(detail)
            | RemovalError::InvalidUninstaller(detail)
            | RemovalError::PermissionDenied(detail)
            | RemovalError::OperationFailed(detail)
            | RemovalError::StalePath(detail) => detail,
        }
    }
}

impl fmt::Display for RemovalError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.detail())
    }
}

impl std::error::Error for RemovalError {}

impl From<RemovalError> for String {
    fn from(error: RemovalError) -> Self {
        error.to_string()
    }
}

/// The identity of a filesystem object, as the operating system reports it.
///
/// Windows uses volume serial plus file index; Unix uses device plus inode. A
/// target that was replaced between planning and deletion has a different
/// identity even when its path, size and timestamp happen to match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FileIdentity {
    pub volume: Option<u32>,
    pub index: Option<u64>,
    pub device: Option<u64>,
    pub inode: Option<u64>,
}

impl FileIdentity {
    /// Whether the platform was able to observe an identity at all. An unknown
    /// identity cannot be compared, so deletion must not claim to have verified
    /// it.
    pub fn is_known(&self) -> bool {
        (self.volume.is_some() && self.index.is_some())
            || (self.device.is_some() && self.inode.is_some())
    }
}

/// What a directory holds, measured without following links.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirectoryContents {
    pub files: u64,
    pub bytes: u64,
    /// Directories that are links or reparse points. They are listed in the plan
    /// so the user sees them before confirming; deletion removes the link itself
    /// and never walks into its destination.
    pub links: u64,
}

/// One game's installation, as the platform resolved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallationSite {
    pub game_id: String,
    pub game_name: String,
    pub directory: PathBuf,
    pub executable: PathBuf,
}

/// What a removal will do, and to what.
///
/// `target`, `executable`, `contents` and `identity` are present for the
/// filesystem actions and absent for [`RemovalAction::RemoveFromLibrary`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovalPlan {
    pub game_id: String,
    pub game_name: String,
    pub action: RemovalAction,
    pub target: Option<PathBuf>,
    pub executable: Option<PathBuf>,
    pub contents: Option<DirectoryContents>,
    pub identity: Option<FileIdentity>,
    /// Paths inside the target that are links. They are shown, never followed.
    pub conflicts: Vec<String>,
}

impl RemovalPlan {
    pub fn target(&self) -> Option<&Path> {
        self.target.as_deref()
    }
}

/// The roots permanent deletion must stay away from.
///
/// The caller supplies the application-data root; the platform fills the OS
/// roots and the home folder from the environment. Tests build a policy
/// explicitly, so no test depends on the machine it runs on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SafetyPolicy {
    /// `%USERPROFILE%` (or `$HOME`).
    pub home: Option<PathBuf>,
    /// Operating-system and program-installation roots.
    pub protected_roots: Vec<PathBuf>,
    /// SILO's own data directory (library, artwork, sessions, backups).
    pub application_data: Option<PathBuf>,
    /// Where SILO is installed, when known.
    pub application_install: Option<PathBuf>,
    /// SaveGuard backup storage, normally inside the application-data folder.
    pub backup_storage: Option<PathBuf>,
}

impl SafetyPolicy {
    /// The policy for this machine, with `application_data` supplied by the
    /// caller because only the application knows it.
    pub fn from_environment(application_data: PathBuf) -> Self {
        let mut policy = SafetyPolicy {
            backup_storage: Some(application_data.join("backups")),
            application_data: Some(application_data),
            ..SafetyPolicy::default()
        };

        #[cfg(target_os = "windows")]
        {
            for key in [
                "ProgramFiles",
                "ProgramFiles(x86)",
                "ProgramW6432",
                "SystemRoot",
                "windir",
                "ProgramData",
            ] {
                if let Ok(value) = std::env::var(key) {
                    let value = value.trim();
                    if !value.is_empty() {
                        policy.protected_roots.push(PathBuf::from(value));
                    }
                }
            }
            if let Ok(home) = std::env::var("USERPROFILE") {
                policy.home = Some(PathBuf::from(home));
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            // A filesystem root is rejected by `path_is_protected` before this
            // list is consulted; listing `/` here would protect every path.
            for root in [
                "/etc", "/usr", "/var", "/bin", "/sbin", "/lib", "/lib64", "/boot", "/proc",
                "/sys", "/dev", "/run",
            ] {
                policy.protected_roots.push(PathBuf::from(root));
            }
            if let Ok(home) = std::env::var("HOME") {
                policy.home = Some(PathBuf::from(home));
            }
        }

        policy
    }
}

/// The user folders a deletion must never target, even beneath a home folder
/// that is otherwise allowed to contain a games directory.
const USER_FOLDERS: &[&str] = &[
    "Desktop",
    "Documents",
    "Downloads",
    "Videos",
    "Pictures",
    "Music",
];

/// Container names that are shared by design. A folder with one of these names
/// is never a single game's installation, whatever the library claims.
pub const GENERIC_LEAF_NAMES: &[&str] = &[
    "games",
    "game",
    "program files",
    "program files (x86)",
    "steamapps",
    "common",
    "applications",
    "apps",
    "software",
    "library",
    "libraries",
    "users",
    "home",
    "documents and settings",
];

const WINDOWS_REPARSE_POINT: u32 = 0x400;

/// Why the platform refused to establish a target, in the vocabulary the user
/// sees.
pub fn invalid_path(detail: impl Into<String>) -> RemovalError {
    RemovalError::InvalidPath(detail.into())
}

/// Normalise an absolute path lexically: `.` is dropped and `..` is applied to
/// the preceding component. A `..` that would escape the root makes the path
/// unusable, as does a relative path.
pub fn normalize_absolute(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return None;
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    Some(normalized)
}

fn components_equal(left: Component<'_>, right: Component<'_>) -> bool {
    if std::mem::discriminant(&left) != std::mem::discriminant(&right) {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        // Windows paths are case-insensitive. The platform canonicalises both
        // sides, so ASCII folding is enough here; non-ASCII names compare
        // exactly, which can only make the check stricter.
        left.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
    }
    #[cfg(not(target_os = "windows"))]
    {
        left == right
    }
}

/// Remove a Windows verbatim (`\\?\`) prefix so a canonicalised path compares
/// with an environment path.
///
/// `canonicalize` returns `\\?\C:\Games\Title`, while `%ProgramFiles%` and the
/// files recorded by the user are `C:\...`. Comparing them without normalising
/// the prefix would silently miss every protection check, so this happens before
/// any containment comparison.
pub fn comparable(path: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

/// Whether `path` is `root` itself or lies anywhere beneath it.
///
/// Comparison is component-wise, never a string prefix: `C:\Games2` is not
/// beneath `C:\Games`, and `/srv/games-old` is not beneath `/srv/games`.
pub fn is_equal_or_beneath(path: &Path, root: &Path) -> bool {
    let path = comparable(path);
    let root = comparable(root);
    let mut path_components = path.components();
    for root_component in root.components() {
        let Some(path_component) = path_components.next() else {
            return false;
        };
        if !components_equal(path_component, root_component) {
            return false;
        }
    }
    true
}

/// A path carrying an alternate data stream (`name:stream`) or a Windows device
/// name cannot be validated as an ordinary directory.
fn has_stream_or_device_syntax(path: &Path) -> bool {
    #[cfg(target_os = "windows")]
    {
        for component in path.components() {
            if matches!(component, Component::Prefix(_)) {
                continue;
            }
            let text = component.as_os_str().to_string_lossy();
            if text.contains(':') {
                return true;
            }
            let stem = text
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end_matches(' ')
                .to_ascii_uppercase();
            if matches!(
                stem.as_str(),
                "CON"
                    | "PRN"
                    | "AUX"
                    | "NUL"
                    | "COM1"
                    | "COM2"
                    | "COM3"
                    | "COM4"
                    | "COM5"
                    | "COM6"
                    | "COM7"
                    | "COM8"
                    | "COM9"
                    | "LPT1"
                    | "LPT2"
                    | "LPT3"
                    | "LPT4"
                    | "LPT5"
                    | "LPT6"
                    | "LPT7"
                    | "LPT8"
                    | "LPT9"
            ) {
                return true;
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
    }
    false
}

fn lower_leaf(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// The comparison key used to tie a folder name to a game name: lowercase,
/// ignoring spaces, dashes and underscores.
fn name_key(name: &str) -> String {
    name.chars()
        .filter(|character| !matches!(character, ' ' | '-' | '_'))
        .flat_map(char::to_lowercase)
        .collect()
}

fn path_is_protected(path: &Path, policy: &SafetyPolicy) -> Option<&'static str> {
    if path.file_name().is_none() || path.parent().is_none() {
        return Some("a filesystem or volume root");
    }
    if let Some(application_data) = &policy.application_data {
        if is_equal_or_beneath(path, application_data) {
            return Some("SILO's application-data folder");
        }
    }
    if let Some(backups) = &policy.backup_storage {
        if is_equal_or_beneath(path, backups) {
            return Some("SILO's SaveGuard backup folder");
        }
    }
    if let Some(install) = &policy.application_install {
        if is_equal_or_beneath(path, install) {
            return Some("the SILO installation folder");
        }
    }
    if let Some(home) = &policy.home {
        if path == home {
            return Some("the user profile folder");
        }
        if USER_FOLDERS
            .iter()
            .any(|folder| is_equal_or_beneath(path, &home.join(folder)))
        {
            return Some("a well-known user folder");
        }
    }
    if policy
        .protected_roots
        .iter()
        .any(|root| is_equal_or_beneath(path, root))
    {
        return Some("an operating-system or program-installation folder");
    }
    None
}

/// Whether a canonical path may hold a process SILO is about to start.
///
/// This is the root check for the uninstaller action. It refuses SILO's own
/// storage and the operating system, but not a container folder: discovery has
/// always worked for a game whose executable sits directly in `Games`, and
/// starting the game's own uninstaller does not delete anything itself.
pub fn validate_process_root(root: &Path, policy: &SafetyPolicy) -> Result<(), RemovalError> {
    if !root.is_absolute() {
        return Err(invalid_path(
            "The installation folder is not an absolute path, so it cannot be verified.",
        ));
    }
    if has_stream_or_device_syntax(root) {
        return Err(invalid_path(
            "The installation folder contains a Windows stream or device syntax and cannot be used.",
        ));
    }
    if let Some(reason) = path_is_protected(root, policy) {
        let message = format!("Refusing to run an uninstaller from {reason}.");
        if matches!(
            reason,
            "SILO's application-data folder"
                | "SILO's SaveGuard backup folder"
                | "the SILO installation folder"
        ) {
            return Err(RemovalError::ApplicationData(message));
        }
        return Err(RemovalError::UnsafeRoot(message));
    }
    Ok(())
}

/// Whether a canonical path may be the root of a SILO-managed installation.
///
/// This is the shared part of the deletion and uninstaller rules: both act on
/// an installation directory, so both refuse roots, SILO's own storage and
/// generic containers. Deletion additionally checks ownership and name.
pub fn validate_install_root(target: &Path, policy: &SafetyPolicy) -> Result<(), RemovalError> {
    if !target.is_absolute() {
        return Err(invalid_path(
            "The installation folder is not an absolute path, so it cannot be verified.",
        ));
    }
    if has_stream_or_device_syntax(target) {
        return Err(invalid_path(
            "The installation folder contains a Windows stream or device syntax and cannot be used.",
        ));
    }
    if let Some(reason) = path_is_protected(target, policy) {
        let message = format!("Refusing to act on {reason}.");
        if matches!(
            reason,
            "SILO's application-data folder"
                | "SILO's SaveGuard backup folder"
                | "the SILO installation folder"
        ) {
            return Err(RemovalError::ApplicationData(message));
        }
        return Err(RemovalError::UnsafeRoot(message));
    }
    let leaf = lower_leaf(target);
    if GENERIC_LEAF_NAMES.contains(&leaf.as_str()) {
        return Err(RemovalError::SharedDirectory(
            "Refusing to act on a shared container folder. Configure the executable inside the game's own folder."
                .to_string(),
        ));
    }
    Ok(())
}

/// Look up the one record with `game_id`.
///
/// Two records sharing an id make "this game's folder" ambiguous, so the
/// operation fails closed instead of picking one.
pub fn requested_game<'a>(games: &'a [Game], game_id: &str) -> Result<&'a Game, RemovalError> {
    if game_id.trim().is_empty() {
        return Err(invalid_path("No game was identified."));
    }
    let matches = games.iter().filter(|game| game.id == game_id).count();
    match matches {
        0 => Err(RemovalError::MissingInstallation(
            "Game not found in the library.".to_string(),
        )),
        1 => Ok(games
            .iter()
            .find(|game| game.id == game_id)
            .expect("exactly one match")),
        _ => Err(invalid_path(
            "This library holds more than one record with this identifier; fix the duplicate before removing anything.",
        )),
    }
}

/// The plan for forgetting a record. It deliberately names no filesystem target.
pub fn plan_remove_from_library(
    games: &[Game],
    game_id: &str,
) -> Result<RemovalPlan, RemovalError> {
    let game = requested_game(games, game_id)?;
    Ok(RemovalPlan {
        game_id: game.id.clone(),
        game_name: game.name.clone(),
        action: RemovalAction::RemoveFromLibrary,
        target: None,
        executable: None,
        contents: None,
        identity: None,
        conflicts: Vec::new(),
    })
}

fn check_leaf_identifies_game(game: &Game, target: &Path) -> Result<(), RemovalError> {
    let leaf = name_key(&lower_leaf(target));
    let game_key = name_key(&game.name);
    if game_key.is_empty() || !leaf.contains(&game_key) {
        return Err(invalid_path(
            "Cannot confirm this is a game-specific folder. Rename or reconfigure the installation folder so it clearly identifies this game.",
        ));
    }
    Ok(())
}

fn check_other_sites(
    game_id: &str,
    target: &Path,
    sites: &[InstallationSite],
) -> Result<(), RemovalError> {
    for site in sites.iter().filter(|site| site.game_id != game_id) {
        if is_equal_or_beneath(&site.directory, target) {
            return Err(RemovalError::SharedDirectory(format!(
                "Refusing to delete this folder because it also contains {} ({}) .",
                site.game_name,
                site.directory.display()
            )));
        }
        if is_equal_or_beneath(target, &site.directory) {
            return Err(RemovalError::SharedDirectory(format!(
                "Refusing to delete this folder because it is part of {}'s installation ({}).",
                site.game_name,
                site.directory.display()
            )));
        }
    }
    Ok(())
}

/// Validate a deletion target that the platform has already canonicalised.
///
/// `executable` and `target` must both be canonical absolute paths, and `sites`
/// must describe every other library record whose executable path could be
/// resolved. `game_id` identifies the record being removed.
#[allow(clippy::too_many_arguments)]
pub fn validate_deletion_target(
    games: &[Game],
    game_id: &str,
    executable: &Path,
    target: &Path,
    sites: &[InstallationSite],
    policy: &SafetyPolicy,
) -> Result<(), RemovalError> {
    let game = requested_game(games, game_id)?;
    validate_install_root(target, policy)?;
    if executable.parent() != Some(target) {
        return Err(invalid_path(
            "The configured executable is not inside the folder being deleted.",
        ));
    }
    check_leaf_identifies_game(game, target)?;
    check_other_sites(game_id, target, sites)
}

/// Validate the plan for running a shipped uninstaller.
///
/// `root` and `candidate` are canonical; `candidate` must be a regular
/// executable file directly inside `root`, and its name must look like an
/// uninstaller. No command line is accepted, so no argument can be injected.
pub fn plan_run_uninstaller(
    games: &[Game],
    game_id: &str,
    root: &Path,
    candidate: &Path,
    policy: &SafetyPolicy,
) -> Result<RemovalPlan, RemovalError> {
    let game = requested_game(games, game_id)?;
    validate_process_root(root, policy)?;
    let file_name = candidate
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| {
            RemovalError::InvalidUninstaller("The selected uninstaller has no name.".to_string())
        })?;
    if candidate.parent() != Some(root) {
        return Err(RemovalError::InvalidUninstaller(
            "The selected uninstaller is not directly inside the game's folder.".to_string(),
        ));
    }
    if !is_uninstaller_file_name(&file_name) || !is_executable_file_name(&file_name) {
        return Err(RemovalError::InvalidUninstaller(
            "The selected file does not look like an uninstaller.".to_string(),
        ));
    }
    Ok(RemovalPlan {
        game_id: game.id.clone(),
        game_name: game.name.clone(),
        action: RemovalAction::RunUninstaller,
        target: Some(root.to_path_buf()),
        executable: Some(candidate.to_path_buf()),
        contents: None,
        identity: None,
        conflicts: Vec::new(),
    })
}

/// Whether a file name uses an extension SILO will execute.
pub fn is_executable_file_name(file_name: &str) -> bool {
    let Some(extension) = Path::new(file_name)
        .extension()
        .and_then(|ext| ext.to_str())
    else {
        return false;
    };
    #[cfg(target_os = "windows")]
    {
        extension.eq_ignore_ascii_case("exe")
    }
    #[cfg(not(target_os = "windows"))]
    {
        matches!(extension.to_ascii_lowercase().as_str(), "bin" | "appimage")
    }
}

/// Whether a file name looks like an uninstaller.
///
/// The rule is the one the desktop application has always used: an
/// alphanumeric-separated part of the stem starts with `uninstall`,
/// `uninstaller`, `unins` or `remove`. It is a filter for *offering* a file, not
/// proof that the file is safe; the platform re-validates the object it is
/// about to start.
pub fn is_uninstaller_file_name(file_name: &str) -> bool {
    let Some(stem) = Path::new(file_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
    else {
        return false;
    };
    stem.split(|character: char| !character.is_ascii_alphanumeric())
        .any(|part| {
            let part = part.to_ascii_lowercase();
            ["uninstall", "uninstaller", "unins", "remove"]
                .iter()
                .any(|prefix| part.starts_with(prefix))
        })
}

/// The Windows reparse-point file attribute, exposed so the platform and its
/// tests agree on the bit.
pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = WINDOWS_REPARSE_POINT;

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: &str, name: &str, directory: &str) -> Game {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": name,
            "exePath": format!("{directory}/game.exe")
        }))
        .unwrap()
    }

    fn policy(app_data: &str) -> SafetyPolicy {
        SafetyPolicy {
            home: Some(PathBuf::from(if cfg!(windows) {
                "C:\\Users\\Player"
            } else {
                "/home/player"
            })),
            protected_roots: vec![PathBuf::from(if cfg!(windows) {
                "C:\\Windows"
            } else {
                "/usr"
            })],
            application_data: Some(PathBuf::from(app_data)),
            application_install: Some(PathBuf::from(if cfg!(windows) {
                "C:\\Program Files\\SILO"
            } else {
                "/opt/silo"
            })),
            backup_storage: Some(PathBuf::from(format!("{app_data}/backups"))),
        }
    }

    fn site(id: &str, name: &str, directory: &str) -> InstallationSite {
        InstallationSite {
            game_id: id.to_string(),
            game_name: name.to_string(),
            directory: PathBuf::from(directory),
            executable: PathBuf::from(format!("{directory}/game.exe")),
        }
    }

    #[test]
    fn containment_is_component_wise_not_a_string_prefix() {
        let base = if cfg!(windows) {
            "C:\\Games"
        } else {
            "/srv/games"
        };
        let sibling = if cfg!(windows) {
            "C:\\Games2\\Title"
        } else {
            "/srv/games-old/Title"
        };
        assert!(is_equal_or_beneath(Path::new(base), Path::new(base)));
        assert!(!is_equal_or_beneath(Path::new(sibling), Path::new(base)));
        assert!(is_equal_or_beneath(
            &Path::new(base).join("Title"),
            Path::new(base)
        ));
        assert!(!is_equal_or_beneath(
            Path::new(base),
            &Path::new(base).join("Title")
        ));
    }

    #[cfg(windows)]
    #[test]
    fn containment_is_case_insensitive_on_windows() {
        assert!(is_equal_or_beneath(
            Path::new("c:\\games\\title"),
            Path::new("C:\\Games")
        ));
    }

    #[test]
    fn relative_and_escaping_paths_are_not_normalisable() {
        assert!(normalize_absolute(Path::new("Games/Title")).is_none());
        assert!(normalize_absolute(Path::new("../Title")).is_none());
    }

    #[test]
    fn normalisation_drops_dot_and_resolves_parent() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        let path = Path::new(root)
            .join("Games")
            .join(".")
            .join("..")
            .join("Other");
        assert_eq!(
            normalize_absolute(&path),
            Some(Path::new(root).join("Other"))
        );
    }

    #[test]
    fn a_drive_root_is_never_an_install_root() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        let error = validate_install_root(Path::new(root), &policy("/tmp/silo")).unwrap_err();
        assert!(matches!(error, RemovalError::UnsafeRoot(_)), "{error:?}");
    }

    #[test]
    fn system_and_program_folders_are_refused() {
        let base = if cfg!(windows) {
            "C:\\Windows\\System32"
        } else {
            "/usr/bin"
        };
        let error = validate_install_root(Path::new(base), &policy("/tmp/silo")).unwrap_err();
        assert!(matches!(error, RemovalError::UnsafeRoot(_)), "{error:?}");
    }

    #[test]
    fn silo_application_data_and_backups_are_refused() {
        let data = if cfg!(windows) {
            "C:\\SILO"
        } else {
            "/tmp/silo"
        };
        let policy = policy(data);
        for target in [
            PathBuf::from(data),
            PathBuf::from(format!("{data}/backups")),
            PathBuf::from(format!("{data}/wallpapers")),
        ] {
            let error = validate_install_root(&target, &policy).unwrap_err();
            assert!(
                matches!(error, RemovalError::ApplicationData(_)),
                "{target:?}: {error:?}"
            );
        }
    }

    #[test]
    fn the_home_folder_and_its_user_folders_are_refused_but_a_games_child_is_not_generic() {
        let policy = policy("/tmp/silo");
        let home = policy.home.clone().unwrap();
        for target in [home.clone(), home.join("Downloads"), home.join("Documents")] {
            let error = validate_install_root(&target, &policy).unwrap_err();
            assert!(
                matches!(
                    error,
                    RemovalError::UnsafeRoot(_) | RemovalError::SharedDirectory(_)
                ),
                "{target:?}: {error:?}"
            );
        }
        // A normal games folder beneath home is allowed by the root rule.
        let allowed = home.join("Games").join("Hollow Knight");
        assert!(validate_install_root(&allowed, &policy).is_ok());
    }

    #[test]
    fn generic_container_names_are_refused() {
        let policy = policy("/tmp/silo");
        let base = if cfg!(windows) { "D:\\" } else { "/mnt/d/" };
        for leaf in ["Games", "steamapps", "Common", "Program Files", "Library"] {
            let target = Path::new(base).join(leaf);
            let error = validate_install_root(&target, &policy).unwrap_err();
            assert!(
                matches!(error, RemovalError::SharedDirectory(_)),
                "{leaf}: {error:?}"
            );
        }
    }

    #[test]
    fn remove_from_library_names_no_target_and_requires_one_record() {
        let games = vec![game("g1", "Tunic", "D:/Games/Tunic")];
        let plan = plan_remove_from_library(&games, "g1").unwrap();
        assert_eq!(plan.action, RemovalAction::RemoveFromLibrary);
        assert_eq!(plan.target, None);
        assert!(!plan.action.is_destructive());

        assert!(matches!(
            plan_remove_from_library(&games, "missing").unwrap_err(),
            RemovalError::MissingInstallation(_)
        ));
        assert!(plan_remove_from_library(&games, "  ").is_err());
    }

    #[test]
    fn duplicate_identifiers_fail_closed() {
        let games = vec![
            game("dup", "One", "D:/Games/One"),
            game("dup", "Two", "D:/Games/Two"),
        ];
        assert!(matches!(
            plan_remove_from_library(&games, "dup").unwrap_err(),
            RemovalError::InvalidPath(_)
        ));
    }

    #[test]
    fn a_valid_dedicated_folder_is_accepted() {
        let base = if cfg!(windows) {
            "D:\\Games"
        } else {
            "/mnt/d/games"
        };
        let games = vec![game(
            "g1",
            "Hollow Knight",
            &format!("{base}/Hollow Knight"),
        )];
        let target = PathBuf::from(format!("{base}/Hollow Knight"));
        let sites = vec![site("g1", "Hollow Knight", target.to_str().unwrap())];
        assert!(validate_deletion_target(
            &games,
            "g1",
            &target.join("game.exe"),
            &target,
            &sites,
            &policy("/tmp/silo")
        )
        .is_ok());
    }

    #[test]
    fn a_folder_that_does_not_name_the_game_is_refused() {
        let base = if cfg!(windows) {
            "D:\\Games"
        } else {
            "/mnt/d/games"
        };
        let games = vec![game("g1", "Hollow Knight", &format!("{base}/HK"))];
        let target = PathBuf::from(format!("{base}/HK"));
        let error = validate_deletion_target(
            &games,
            "g1",
            &target.join("game.exe"),
            &target,
            &[],
            &policy("/tmp/silo"),
        )
        .unwrap_err();
        assert!(matches!(error, RemovalError::InvalidPath(_)), "{error:?}");
    }

    #[test]
    fn the_executable_must_live_in_the_target() {
        let base = if cfg!(windows) {
            "D:\\Games"
        } else {
            "/mnt/d/games"
        };
        let games = vec![game("g1", "Tunic", &format!("{base}/Tunic"))];
        let target = PathBuf::from(format!("{base}/Tunic"));
        let error = validate_deletion_target(
            &games,
            "g1",
            Path::new(base).join("Other").join("other.exe").as_path(),
            &target,
            &[],
            &policy("/tmp/silo"),
        )
        .unwrap_err();
        assert!(matches!(error, RemovalError::InvalidPath(_)), "{error:?}");
    }

    #[test]
    fn a_folder_containing_another_game_is_refused() {
        let base = if cfg!(windows) {
            "D:\\Games"
        } else {
            "/mnt/d/games"
        };
        let games = vec![
            game("g1", "Bundle", &format!("{base}/Bundle")),
            game("g2", "Celeste", &format!("{base}/Bundle/Celeste")),
        ];
        let target = PathBuf::from(format!("{base}/Bundle"));
        let sites = vec![
            site("g1", "Bundle", target.to_str().unwrap()),
            site("g2", "Celeste", &format!("{base}/Bundle/Celeste")),
        ];
        let error = validate_deletion_target(
            &games,
            "g1",
            &target.join("game.exe"),
            &target,
            &sites,
            &policy("/tmp/silo"),
        )
        .unwrap_err();
        assert!(
            matches!(error, RemovalError::SharedDirectory(_)),
            "{error:?}"
        );
    }

    #[test]
    fn a_folder_shared_by_two_records_is_refused() {
        let base = if cfg!(windows) {
            "D:\\Games"
        } else {
            "/mnt/d/games"
        };
        let shared = format!("{base}/Shared");
        let games = vec![game("g1", "Shared", &shared), game("g2", "Shared", &shared)];
        let sites = vec![site("g1", "Shared", &shared), site("g2", "Shared", &shared)];
        let error = validate_deletion_target(
            &games,
            "g1",
            &PathBuf::from(&shared).join("game.exe"),
            &PathBuf::from(&shared),
            &sites,
            &policy("/tmp/silo"),
        )
        .unwrap_err();
        assert!(
            matches!(error, RemovalError::SharedDirectory(_)),
            "{error:?}"
        );
    }

    #[test]
    fn a_folder_nested_inside_another_installation_is_refused() {
        let base = if cfg!(windows) {
            "D:\\Games"
        } else {
            "/mnt/d/games"
        };
        let parent = format!("{base}/Celeste");
        let nested = format!("{parent}/Celeste");
        let games = vec![
            game("g1", "Celeste", &nested),
            game("g2", "Celeste", &parent),
        ];
        let sites = vec![
            site("g1", "Celeste", &nested),
            site("g2", "Celeste", &parent),
        ];
        let error = validate_deletion_target(
            &games,
            "g1",
            &PathBuf::from(&nested).join("game.exe"),
            &PathBuf::from(&nested),
            &sites,
            &policy("/tmp/silo"),
        )
        .unwrap_err();
        assert!(
            matches!(error, RemovalError::SharedDirectory(_)),
            "{error:?}"
        );
    }

    #[test]
    fn installer_names_are_recognised_and_game_binaries_are_not() {
        for name in [
            "Uninstall.exe",
            "unins000.exe",
            "game-uninstaller.exe",
            "Remove Game.bin",
        ] {
            assert!(is_uninstaller_file_name(name), "{name}");
        }
        for name in ["game.exe", "launcher.bin", "MyGame.AppImage"] {
            assert!(!is_uninstaller_file_name(name), "{name}");
        }
    }

    #[test]
    fn an_uninstaller_must_be_inside_the_game_folder_and_named_like_one() {
        let base = if cfg!(windows) {
            "D:\\Games"
        } else {
            "/mnt/d/games"
        };
        let root = PathBuf::from(format!("{base}/Tunic"));
        let games = vec![game("g1", "Tunic", root.to_str().unwrap())];
        let policy = policy("/tmp/silo");

        let candidate = if cfg!(windows) {
            root.join("unins000.exe")
        } else {
            root.join("unins000.bin")
        };
        let plan = plan_run_uninstaller(&games, "g1", &root, &candidate, &policy).unwrap();
        assert_eq!(plan.action, RemovalAction::RunUninstaller);
        assert_eq!(plan.executable.as_deref(), Some(candidate.as_path()));

        let outside = if cfg!(windows) {
            Path::new(base).join("unins000.exe")
        } else {
            Path::new(base).join("unins000.bin")
        };
        assert!(matches!(
            plan_run_uninstaller(&games, "g1", &root, &outside, &policy).unwrap_err(),
            RemovalError::InvalidUninstaller(_)
        ));

        let wrong_name = if cfg!(windows) {
            root.join("game.exe")
        } else {
            root.join("game.bin")
        };
        assert!(matches!(
            plan_run_uninstaller(&games, "g1", &root, &wrong_name, &policy).unwrap_err(),
            RemovalError::InvalidUninstaller(_)
        ));
    }

    #[test]
    fn a_shared_uninstaller_root_is_refused_only_for_silo_storage() {
        let base = if cfg!(windows) {
            "D:\\Games"
        } else {
            "/mnt/d/games"
        };
        let root = PathBuf::from(base).join("Games");
        let games = vec![game("g1", "Games", root.to_str().unwrap())];
        let candidate = if cfg!(windows) {
            root.join("unins000.exe")
        } else {
            root.join("unins000.bin")
        };
        // Discovery has always accepted a game whose executable sits directly in
        // a container folder; running its uninstaller is not SILO deleting it.
        assert!(
            plan_run_uninstaller(&games, "g1", &root, &candidate, &policy("/tmp/silo")).is_ok()
        );
        let data = if cfg!(windows) {
            "C:\\SILO"
        } else {
            "/tmp/silo"
        };
        let shared = PathBuf::from(data).join("unins000.exe");
        assert!(matches!(
            plan_run_uninstaller(&games, "g1", Path::new(data), &shared, &policy(data))
                .unwrap_err(),
            RemovalError::ApplicationData(_)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn windows_stream_syntax_is_not_a_directory() {
        let policy = policy("C:\\SILO");
        assert!(validate_install_root(Path::new("D:\\Games\\Tunic:secret"), &policy).is_err());
        assert!(validate_install_root(Path::new("D:\\Games\\CON"), &policy).is_err());
        assert!(validate_install_root(Path::new("D:\\Games\\Tunic"), &policy).is_ok());
    }
}
