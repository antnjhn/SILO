//! Filesystem scanning for game discovery.
//!
//! This is the one implementation of "what counts as a game executable" that
//! both frontends use. It is deliberately the same rule the Tauri command always
//! applied — walk up to five levels, consider `.exe` files of at least 500 KB,
//! skip known installers/redistributables/tools, group by the top-level game
//! folder, pick the best-scoring executable — because changing it would change
//! which games existing users are offered.
//!
//! Discovery identity and duplicate rules live in `silo_core::discovery`. This
//! module only produces candidates from disk; it never touches the library and
//! never launches anything.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use silo_core::discovery::{self, DiscoveryCandidate};
use walkdir::WalkDir;

/// List the immediate subfolders of each root that exists, for "Find on this
/// PC". A root that cannot be read is skipped, not reported: the search is a
/// convenience, and one missing folder must not hide the others.
pub fn save_folders(roots: &[String]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            out.push((name, entry.path().display().to_string()));
        }
    }
    out
}

/// One executable the scan believes is a game.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ScannedGame {
    pub name: String,
    #[serde(rename = "exePath")]
    pub exe_path: String,
}

/// A folder name that describes a build layout rather than a game. When the
/// scan root itself is one of these, the root's own name is the game's name.
const LAYOUT_NAMES: [&str; 11] = [
    "bin", "binaries", "win64", "win32", "x64", "x86", "system32", "game", "shipping", "retail",
    "release",
];

/// Turns a folder or file name into the name a store would use: underscores and
/// dots become spaces, runs of whitespace collapse, the ends are trimmed, and
/// case is left alone.
pub fn clean_game_name(raw: &str) -> String {
    let spaced = raw.replace(['_', '.'], " ");
    let mut out = String::with_capacity(spaced.len());
    let mut last_was_space = false;
    for ch in spaced.chars() {
        if ch.is_whitespace() {
            if !last_was_space && !out.is_empty() {
                out.push(' ');
            }
            last_was_space = true;
        } else {
            out.push(ch);
            last_was_space = false;
        }
    }
    let trimmed = out.trim().to_string();
    if trimmed.is_empty() {
        raw.trim().to_string()
    } else {
        trimmed
    }
}

/// Whether a folder can be registered for scanning. Kept as a plain answer so
/// the UI can explain a refusal; the scan repeats the check because a drive can
/// disappear between settings and scan.
pub fn validate_folder(path: &str) -> Result<PathBuf, String> {
    let path = path.trim();
    if path.is_empty() {
        return Err("Choose a folder first.".to_string());
    }
    let folder = PathBuf::from(path);
    if !folder.is_absolute() {
        return Err("The folder needs a full path.".to_string());
    }
    if !folder.is_dir() {
        return Err("That folder does not exist.".to_string());
    }
    Ok(folder)
}

/// Scan one registered folder for game executables.
pub fn scan_folder(folder_path: &str) -> Result<Vec<ScannedGame>, String> {
    let folder = Path::new(folder_path);
    if !folder.is_dir() {
        return Err("Invalid folder path".to_string());
    }

    struct ExeCandidate {
        path: PathBuf,
        depth: usize,
        group: String,
        display_name: String,
    }

    let mut candidates: Vec<ExeCandidate> = Vec::new();

    for entry in WalkDir::new(folder)
        .max_depth(5)
        .into_iter()
        .filter_map(|entry| entry.ok())
    {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(extension) = path.extension() else {
            continue;
        };
        if !extension.to_string_lossy().eq_ignore_ascii_case("exe") {
            continue;
        }

        let file_name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let stem = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();

        if crate::executable::is_blacklisted_exe(&file_name) {
            continue;
        }
        // Very small executables are installers, launchers or stubs.
        if let Ok(metadata) = std::fs::metadata(path) {
            if metadata.len() < 500_000 {
                continue;
            }
        }

        let Ok(relative) = path.strip_prefix(folder) else {
            continue;
        };
        let components: Vec<_> = relative.components().collect();
        if components.is_empty() {
            continue;
        }

        let group = if components.len() == 1 {
            stem.clone()
        } else {
            components[0].as_os_str().to_string_lossy().to_string()
        };

        // The name the user recognises is the game's own folder under the scan
        // root, never the binary's parent (`bin`, `x64`, …). A loose executable
        // falls back to its own file name.
        let display_name = if components.len() == 1 {
            clean_game_name(&stem)
        } else {
            let top = clean_game_name(&components[0].as_os_str().to_string_lossy());
            if LAYOUT_NAMES.contains(&top.to_lowercase().as_str()) {
                folder
                    .file_name()
                    .map(|name| clean_game_name(&name.to_string_lossy()))
                    .filter(|name| !name.is_empty())
                    .unwrap_or(top)
            } else {
                top
            }
        };

        candidates.push(ExeCandidate {
            path: path.to_path_buf(),
            depth: entry.depth(),
            group: group.to_lowercase(),
            display_name,
        });
    }

    let mut groups: HashMap<String, Vec<ExeCandidate>> = HashMap::new();
    for candidate in candidates {
        groups
            .entry(candidate.group.clone())
            .or_default()
            .push(candidate);
    }

    let mut results = Vec::new();
    for (_group, mut executables) in groups {
        executables.sort_by(|a, b| {
            let score = |candidate: &ExeCandidate| -> i32 {
                let stem = candidate
                    .path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase();
                let size = std::fs::metadata(&candidate.path)
                    .map(|metadata| metadata.len())
                    .unwrap_or(0);
                crate::executable::score_exe_candidate(
                    &stem,
                    &candidate.group,
                    candidate.depth,
                    size,
                )
            };
            score(b).cmp(&score(a))
        });

        if let Some(best) = executables.into_iter().next() {
            results.push(ScannedGame {
                name: best.display_name,
                exe_path: best.path.to_string_lossy().into_owned(),
            });
        }
    }

    results.sort_by_key(|game| game.name.to_lowercase());
    Ok(results)
}

/// Scan every registered folder and turn what was found into candidates.
///
/// An unreadable folder is skipped, not fatal: a disconnected drive must not
/// stop the other folders from being scanned. `own_exe` and `own_dirs` keep SILO
/// itself out of the results.
pub fn scan_candidates(
    folders: &[String],
    own_exe: Option<&Path>,
    own_dirs: &[PathBuf],
) -> Vec<DiscoveryCandidate> {
    let mut found = Vec::new();
    for folder in folders {
        let root = PathBuf::from(folder);
        let Ok(games) = scan_folder(folder) else {
            continue;
        };
        for game in games {
            let exe_path = PathBuf::from(&game.exe_path);
            if discovery::is_launcher_itself(&exe_path, own_exe, own_dirs) {
                continue;
            }
            let install_dir = discovery::install_dir_for(&root, &exe_path);
            found.push(DiscoveryCandidate {
                key: discovery::candidate_key(&install_dir, &exe_path),
                name: game.name,
                exe_path: game.exe_path,
                install_dir: install_dir.to_string_lossy().into_owned(),
                folder: folder.clone(),
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos());
            let path = std::env::temp_dir().join(format!(
                "silo-discovery-{tag}-{}-{nonce}",
                std::process::id()
            ));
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

    fn write_exe(path: &Path, bytes: usize) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, vec![0u8; bytes]).unwrap();
    }

    #[test]
    fn a_nested_game_is_named_after_its_top_level_folder() {
        let dir = TempDir::new("nested");
        write_exe(&dir.path().join("Cyberpunk 2077/bin/x64/game.exe"), 600_000);
        let games = scan_folder(dir.path().to_str().unwrap()).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "Cyberpunk 2077");
    }

    #[test]
    fn a_loose_executable_is_named_after_itself() {
        let dir = TempDir::new("loose");
        write_exe(&dir.path().join("Hades_II.exe"), 600_000);
        let games = scan_folder(dir.path().to_str().unwrap()).unwrap();
        // The shipped scanner lowercases the stem before cleaning it; the shape
        // must stay identical so existing discovery decisions still match.
        assert_eq!(games[0].name, "hades ii");
    }

    #[test]
    fn small_and_blacklisted_executables_are_not_games() {
        let dir = TempDir::new("filter");
        // "game" is one of the layout folder names, so the fixture folder is
        // called something else; this test is about the executable filters.
        write_exe(&dir.path().join("Fixt/Fixt.exe"), 600_000);
        write_exe(&dir.path().join("Fixt/installer.exe"), 10_000);
        write_exe(&dir.path().join("Fixt/unins000.exe"), 600_000);
        write_exe(&dir.path().join("Fixt/readme.txt"), 600_000);
        let games = scan_folder(dir.path().to_str().unwrap()).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "Fixt");
    }

    #[test]
    fn one_game_folder_yields_the_best_executable_only() {
        let dir = TempDir::new("best");
        write_exe(&dir.path().join("Hades/bin/Hades.exe"), 900_000);
        write_exe(&dir.path().join("Hades/bin/helper.exe"), 600_000);
        let games = scan_folder(dir.path().to_str().unwrap()).unwrap();
        assert_eq!(games.len(), 1, "{games:?}");
        assert!(games[0].exe_path.ends_with("Hades.exe"));
    }

    #[test]
    fn results_are_sorted_and_a_missing_folder_is_an_error() {
        let dir = TempDir::new("sort");
        write_exe(&dir.path().join("Zelda/Zelda.exe"), 600_000);
        write_exe(&dir.path().join("Amnesia/Amnesia.exe"), 600_000);
        let games = scan_folder(dir.path().to_str().unwrap()).unwrap();
        assert_eq!(
            games
                .iter()
                .map(|game| game.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Amnesia", "Zelda"]
        );
        assert!(scan_folder("C:\\__silo_no_such_folder__").is_err());
    }

    #[test]
    fn folder_validation_explains_a_refusal() {
        assert!(validate_folder("").is_err());
        assert!(validate_folder("relative/folder").is_err());
        assert!(validate_folder("C:\\__silo_no_such_folder__").is_err());

        let dir = TempDir::new("valid");
        assert!(validate_folder(dir.path().to_str().unwrap()).is_ok());
    }

    #[test]
    fn candidates_carry_identity_install_folder_and_source_folder() {
        let dir = TempDir::new("candidates");
        write_exe(&dir.path().join("Hades/Hades.exe"), 600_000);
        write_exe(&dir.path().join("Celeste/Celeste.exe"), 600_000);
        let root = dir.path().to_string_lossy().into_owned();
        let candidates = scan_candidates(std::slice::from_ref(&root), None, &[]);
        assert_eq!(candidates.len(), 2);
        for candidate in &candidates {
            assert_eq!(candidate.folder, root);
            assert!(candidate.key.contains('|'));
            assert!(Path::new(&candidate.install_dir).is_dir());
        }
    }

    #[test]
    fn an_unreadable_folder_does_not_stop_the_others() {
        let dir = TempDir::new("resilient");
        write_exe(&dir.path().join("Hades/Hades.exe"), 600_000);
        let candidates = scan_candidates(
            &[
                "C:\\__silo_no_such_folder__".to_string(),
                dir.path().to_string_lossy().into_owned(),
            ],
            None,
            &[],
        );
        assert_eq!(candidates.len(), 1);
    }
}
