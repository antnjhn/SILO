//! How a save folder recorded on another machine relates to this one.
//!
//! A library backup carries absolute save paths, so a library made on another PC
//! brings paths that describe *that* machine: `C:\Users\Old\Documents\My Games\X`
//! usually does not exist here. The Tauri application classifies each stored path
//! before it restores anything (`stored_path_verdict_of` in `commands.rs`); this
//! module is that decision, with no filesystem access of its own.
//!
//! The rules are pure: everything the decision needs about the disk is passed in,
//! so each case can be tested without a window, a real profile or a second PC.

use std::path::{Component, Path, PathBuf};

/// Which operating system wrote a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    Windows,
    Unix,
}

impl Host {
    pub fn current() -> Self {
        if cfg!(windows) {
            Host::Windows
        } else {
            Host::Unix
        }
    }
}

impl std::fmt::Display for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Host::Windows => write!(f, "Windows"),
            Host::Unix => write!(f, "Linux or macOS"),
        }
    }
}

/// How a recorded save folder relates to the machine running now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The folder is here.
    Usable,
    /// Under another account's profile that does not exist here: the signature
    /// of a library made on another machine.
    ForeignProfile(String),
    /// Written by the other operating system, so it cannot exist here.
    ForeignOs(Host),
    /// The drive or volume the path lives on is not present.
    RootUnavailable,
    /// Not an absolute path, so there is nothing to anchor it to.
    NotAbsolute,
}

/// Directory names that hold user profiles.
const PROFILE_PARENTS: [&str; 3] = ["users", "home", "documents and settings"];

/// A Windows path, however its separators are written and whichever host reads
/// it: a drive letter, a UNC share, or a tree written with backslashes.
pub fn is_windows_shaped(recorded: &str) -> bool {
    let bytes = recorded.as_bytes();
    let drive_letter = bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let unc = recorded.starts_with("\\\\");
    let backslash_tree = recorded.contains('\\') && !recorded.contains('/');
    drive_letter || unc || backslash_tree
}

/// Whether a recorded path was written by the other operating system.
pub fn foreign_os_shape(recorded: &str, host: Host) -> Option<Host> {
    let recorded = recorded.trim();
    match host {
        Host::Unix if is_windows_shaped(recorded) => Some(Host::Windows),
        Host::Windows if recorded.starts_with('/') && !recorded.starts_with("//") => {
            Some(Host::Unix)
        }
        _ => None,
    }
}

/// Split a path at its profile directory: the prefix up to and including the
/// profile name (`C:\Users\Old`) and everything below it.
pub fn split_at_profile(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let components: Vec<Component> = path.components().collect();
    let parent = components.iter().position(|component| match component {
        Component::Normal(name) => PROFILE_PARENTS
            .iter()
            .any(|candidate| name.to_string_lossy().eq_ignore_ascii_case(candidate)),
        _ => false,
    })?;
    if !matches!(components.get(parent + 1), Some(Component::Normal(_))) {
        return None;
    }
    let mut prefix = PathBuf::new();
    for component in &components[..=parent + 1] {
        prefix.push(component.as_os_str());
    }
    let mut tail = PathBuf::new();
    for component in &components[parent + 2..] {
        tail.push(component.as_os_str());
    }
    Some((prefix, tail))
}

/// What the disk is asked about a candidate destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Disk {
    /// The candidate folder itself exists.
    pub exists: bool,
    /// The root the candidate lives on exists (`C:\` or `/`).
    pub root_available: bool,
    /// The profile the candidate sits under exists (a second account, `Public`).
    pub profile_exists: bool,
}

/// Classify a recorded save folder against this machine.
///
/// `exists` answers for a path; `root_available` answers for the path's root.
pub fn classify(
    recorded: &str,
    host: Host,
    current_user: &str,
    exists: &dyn Fn(&Path) -> bool,
    root_available: &dyn Fn(&Path) -> bool,
) -> Verdict {
    if let Some(other) = foreign_os_shape(recorded, host) {
        return Verdict::ForeignOs(other);
    }
    let path = Path::new(recorded);
    if !path.is_absolute() {
        return Verdict::NotAbsolute;
    }
    if !root_available(path) {
        return Verdict::RootUnavailable;
    }
    if exists(path) {
        return Verdict::Usable;
    }
    if let Some((profile, _)) = split_at_profile(path) {
        let name = profile
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !name.is_empty() && !name.eq_ignore_ascii_case(current_user) && !exists(&profile) {
            return Verdict::ForeignProfile(name);
        }
    }
    // Absolute, on a live drive, not another account's profile, and not there:
    // the folder was recorded but this machine does not have it.
    Verdict::RootUnavailable
}

/// Rewrite a path under another machine's profile so it points at this one,
/// keeping everything below the profile directory.
pub fn remap_onto_profile(recorded: &str, profile: &Path) -> Option<PathBuf> {
    let (_, tail) = split_at_profile(Path::new(recorded))?;
    if tail.as_os_str().is_empty() {
        return None;
    }
    Some(profile.join(tail))
}

/// The part of a Windows path below the Windows profile, so it can be looked for
/// inside a Proton or Wine prefix on this machine.
pub fn windows_tail(recorded: &str) -> Option<PathBuf> {
    let components: Vec<&str> = recorded
        .split(['\\', '/'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let start = match components.first() {
        Some(part) if part.ends_with(':') => 1,
        _ => 0,
    };
    let mut rest = components.get(start..)?;
    if let Some(parent) = rest.iter().position(|part| {
        PROFILE_PARENTS
            .iter()
            .any(|name| part.eq_ignore_ascii_case(name))
    }) {
        rest = rest.get(parent + 2..)?;
    }
    if rest.is_empty() {
        return None;
    }
    Some(rest.iter().collect())
}

/// The app id a path names outright: `…/compatdata/<appid>/…`.
pub fn steam_app_id_in(recorded: &str) -> Option<String> {
    let parts: Vec<&str> = recorded
        .split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .collect();
    let id = parts
        .iter()
        .position(|part| part.eq_ignore_ascii_case("compatdata"))
        .and_then(|at| parts.get(at + 1))?;
    (!id.is_empty() && id.chars().all(|c| c.is_ascii_digit())).then(|| (*id).to_string())
}

/// The install directory a path names: `…/steamapps/common/<dir>/…`.
pub fn steam_install_dir_in(recorded: &str) -> Option<String> {
    let parts: Vec<&str> = recorded
        .split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .collect();
    let at = parts
        .iter()
        .position(|part| part.eq_ignore_ascii_case("steamapps"))?;
    match parts.get(at + 1) {
        Some(next) if next.eq_ignore_ascii_case("common") => {
            parts.get(at + 2).map(|dir| (*dir).to_string())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nothing(_: &Path) -> bool {
        false
    }

    fn everything(_: &Path) -> bool {
        true
    }

    #[test]
    fn a_folder_that_is_here_is_usable() {
        let verdict = classify(
            "C:\\Users\\New\\Documents\\My Games\\X",
            Host::Windows,
            "New",
            &everything,
            &everything,
        );
        assert_eq!(verdict, Verdict::Usable);
    }

    #[test]
    fn another_accounts_missing_profile_is_named() {
        let verdict = classify(
            "C:\\Users\\Old\\Documents\\My Games\\X",
            Host::Windows,
            "New",
            &nothing,
            &everything,
        );
        assert_eq!(verdict, Verdict::ForeignProfile("Old".into()));
    }

    #[test]
    fn a_second_account_that_exists_here_is_not_foreign() {
        let profile_exists = |path: &Path| path.to_string_lossy().ends_with("Old");
        let verdict = classify(
            "C:\\Users\\Old\\Documents\\X",
            Host::Windows,
            "New",
            &profile_exists,
            &everything,
        );
        assert_ne!(verdict, Verdict::ForeignProfile("Old".into()));
    }

    #[test]
    fn the_other_operating_system_is_named_first() {
        assert_eq!(
            classify(
                "C:\\Users\\Old\\Documents\\X",
                Host::Unix,
                "new",
                &nothing,
                &everything
            ),
            Verdict::ForeignOs(Host::Windows)
        );
        assert_eq!(
            classify(
                "/home/old/Documents/X",
                Host::Windows,
                "New",
                &nothing,
                &everything
            ),
            Verdict::ForeignOs(Host::Unix)
        );
    }

    #[test]
    fn a_missing_drive_and_a_relative_path_are_both_named() {
        assert_eq!(
            classify("D:\\Saves\\X", Host::Windows, "New", &nothing, &nothing),
            Verdict::RootUnavailable
        );
        assert_eq!(
            classify("saves/X", Host::Windows, "New", &nothing, &everything),
            Verdict::NotAbsolute
        );
    }

    #[test]
    fn a_foreign_profile_is_remapped_onto_this_one() {
        let remapped = remap_onto_profile(
            "C:\\Users\\Old\\Documents\\My Games\\X",
            Path::new("C:\\Users\\New"),
        );
        assert_eq!(
            remapped,
            Some(PathBuf::from("C:\\Users\\New\\Documents\\My Games\\X"))
        );
        assert_eq!(
            remap_onto_profile("C:\\Saves\\X", Path::new("C:\\New")),
            None
        );
    }

    #[test]
    fn the_windows_tail_drops_the_drive_and_the_users_folder() {
        assert_eq!(
            windows_tail("C:\\Users\\Old\\Documents\\My Games\\X"),
            Some(PathBuf::from("Documents").join("My Games").join("X"))
        );
        assert_eq!(
            windows_tail("C:\\Saves\\X"),
            Some(PathBuf::from("Saves").join("X"))
        );
        assert_eq!(windows_tail("C:\\Users\\Old"), None);
    }

    #[test]
    fn steam_paths_name_an_app_id_and_an_install_dir() {
        assert_eq!(
            steam_app_id_in("/home/x/.steam/steam/steamapps/compatdata/367520/pfx/drive_c/x"),
            Some("367520".into())
        );
        assert_eq!(steam_app_id_in("/home/x/.wine/drive_c/x"), None);
        assert_eq!(
            steam_install_dir_in("D:\\SteamLibrary\\steamapps\\common\\Hollow Knight\\saves"),
            Some("Hollow Knight".into())
        );
        assert_eq!(
            steam_install_dir_in("/mnt/games/steamapps/common/Celeste"),
            Some("Celeste".into())
        );
    }
}
