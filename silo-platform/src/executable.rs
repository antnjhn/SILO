//! Launcher-aware executable discovery.
//!
//! A library record points at an executable. When that executable is a launcher,
//! the game is usually another binary below it — `Cyberpunk2077.exe` two levels
//! below `REDprelauncher.exe`, a sibling executable beside a helper launcher.
//! Finding it is a filesystem question, so it lives here, and both frontends ask
//! the same code.
//!
//! Two rules protect the user from SILO guessing:
//!
//! * only a launcher-like configured name is searched below at all;
//! * the result is only *confident* when the candidate's name relates to the
//!   install folder, so "auto" never bypasses a launcher on file size alone.

use std::fs;
use std::path::{Path, PathBuf};

/// Expanded blacklist of non-game executables, shared by folder scanning,
/// library import and launcher discovery.
pub const EXE_BLACKLIST: &[&str] = &[
    "unins",
    "setup",
    "crash",
    "redist",
    "dxwebsetup",
    "vcredist",
    "cef",
    "bootstrap",
    "dotnet",
    "directx",
    "dxsetup",
    "installer",
    "updater",
    "reporter",
    "helper",
    "service",
    "vc_redist",
    "oalinst",
    "physx",
    "easyanticheat",
    "battleye",
    "beclient",
    "beservice",
    "eac_launcher",
    "ue4prereqsetup",
    "unrealcefsubprocess",
    "steamwebhelper",
];

pub fn is_blacklisted_exe(lowercase_file_name: &str) -> bool {
    EXE_BLACKLIST
        .iter()
        .any(|blacklisted| lowercase_file_name.contains(blacklisted))
}

/// Scores a candidate game executable — higher is better.
pub fn score_exe_candidate(stem: &str, game_dir: &str, depth: usize, size_bytes: u64) -> i32 {
    let mut score: i32 = 0;

    // Prefer exe name matching the game folder name
    if stem == game_dir || game_dir.contains(stem) || stem.contains(game_dir) {
        score += 50;
    }

    // Prefer shallower depth
    score -= (depth as i32) * 5;

    // Deprioritize variant suffixes
    let deprioritize = [
        "_be",
        "_dx12",
        "_dx11",
        "_vulkan",
        "_debug",
        "_server",
        "_shipping",
        "_launcher",
        "-win64",
        "-shipping",
        "dedicated",
    ];
    for suffix in &deprioritize {
        if stem.contains(suffix) {
            score -= 30;
        }
    }

    // Prefer larger files (likely the main game binary)
    score += (size_bytes / (10 * 1024 * 1024)) as i32; // +1 per 10MB

    score
}

/// Folders inside a game install that never hold the game binary. Pruning them
/// keeps the search quick and stops redistributables from out-ranking the game.
const INSTALL_NOISE_DIRS: &[&str] = &[
    "redist",
    "redistributables",
    "_commonredist",
    "support",
    "docs",
    "documentation",
    "installers",
    "mods",
    "cache",
    "tools",
    "crashreporter",
    "dxsetup",
    "directx",
    "dotnet",
];

/// How far below the configured exe the real game binary may sit. One level
/// covers `bin\Game.exe`; two covers `bin\x64\Game.exe`, which is where
/// Cyberpunk 2077 keeps Cyberpunk2077.exe under REDprelauncher.exe.
const MAX_GAME_EXE_DEPTH: usize = 3;

/// What discovery found below the configured executable.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExecutableResolution {
    /// The binary that most likely is the game, if the configured one is a
    /// launcher.
    pub candidate: Option<PathBuf>,
    /// True when the candidate's name relates to the install folder, which is
    /// the only evidence strong enough to bypass a launcher under "auto".
    pub confident: bool,
}

impl ExecutableResolution {
    /// Discovery found nothing (for example, the configured exe is already the
    /// game).
    pub fn none() -> Self {
        Self::default()
    }
}

/// Resolves the game binary a configured executable points at.
pub fn resolve_game_executable(configured: &Path) -> ExecutableResolution {
    let candidate = find_real_game_exe(configured);
    let confident = candidate
        .as_deref()
        .is_some_and(|candidate| is_confident_game_exe(candidate, configured));
    ExecutableResolution {
        candidate,
        confident,
    }
}

/// A candidate's name-relatedness to the install folder, folded so that
/// "Cyberpunk2077.exe" still scores against the "Cyberpunk 2077" folder.
fn game_exe_name_bonus(stem: &str, install_dir: &str) -> i32 {
    let stem_key = silo_core::launch::normalize_key(stem);
    let dir_key = silo_core::launch::normalize_key(install_dir);
    if stem_key.is_empty() || dir_key.is_empty() {
        0
    } else if stem_key == dir_key {
        60
    } else if stem_key.len() >= 4 && (dir_key.contains(&stem_key) || stem_key.contains(&dir_key)) {
        40
    } else {
        0
    }
}

fn is_exe(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .map(|extension| extension.eq_ignore_ascii_case("exe"))
            .unwrap_or(false)
}

/// Returns the exe that most likely is the real game when the configured exe is
/// a launcher.
///
/// Searches the launcher's own folder first, then a few levels below it, because
/// launchers often sit beside the game (sibling .exe) or above it
/// (`REDprelauncher.exe` next to `bin\x64\Cyberpunk2077.exe`).
/// Signals: name-relatedness to the install folder, shallowness, and size — with
/// the biggest plausible binary as a last resort so a direct-to-game option still
/// exists when no name lines up.
pub fn find_real_game_exe(configured: &Path) -> Option<PathBuf> {
    use walkdir::WalkDir;

    let dir = configured.parent()?;
    let configured_lower = configured.file_name()?.to_string_lossy().to_lowercase();
    if !silo_core::launch::is_launcher_like(&configured_lower) {
        return None;
    }
    let dir_name = dir.file_name()?.to_string_lossy().to_lowercase();

    // Named matches win outright; the biggest binary is only a fallback and has
    // to be plausibly a game (a redistributable is never 20MB or more).
    let mut named: Option<(i32, PathBuf)> = None;
    let mut biggest: Option<(u64, PathBuf)> = None;

    let mut consider = |path: &Path, depth: usize| {
        if !is_exe(path) {
            return;
        }
        let name_lower = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        if name_lower == configured_lower
            || is_blacklisted_exe(&name_lower)
            || silo_core::launch::is_launcher_like(&name_lower)
        {
            return;
        }
        let stem = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let size = fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        let bonus = game_exe_name_bonus(&stem, &dir_name);
        if bonus > 0 {
            let score = bonus + score_exe_candidate(&stem, &dir_name, depth, size);
            if named.as_ref().is_none_or(|(best, _)| score > *best) {
                named = Some((score, path.to_path_buf()));
            }
        }
        if depth <= 2
            && size >= 20 * 1024 * 1024
            && biggest.as_ref().is_none_or(|(best, _)| size > *best)
        {
            biggest = Some((size, path.to_path_buf()));
        }
    };

    // Siblings of the launcher.
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            consider(&entry.path(), 0);
        }
    }

    // And the install's subfolders, pruning the noise ones wholesale.
    let noise = |name: &str| INSTALL_NOISE_DIRS.contains(&name);
    for entry in WalkDir::new(dir)
        .min_depth(1)
        .max_depth(MAX_GAME_EXE_DEPTH)
        .into_iter()
        .filter_entry(|entry| !noise(&entry.file_name().to_string_lossy().to_lowercase()))
        .flatten()
    {
        consider(entry.path(), entry.depth());
    }

    named
        .map(|(_, path)| path)
        .or_else(|| biggest.map(|(_, path)| path))
}

/// True when the found binary's name lines up with the install folder — i.e. the
/// launcher genuinely sits above its own game (`REDprelauncher.exe` above
/// `bin\x64\Cyberpunk2077.exe`) rather than us guessing from file size.
///
/// "Auto" only bypasses a launcher on this stronger signal, so a launcher that is
/// required (account checks, DRM) is never skipped on a hunch.
pub fn is_confident_game_exe(candidate: &Path, configured: &Path) -> bool {
    let (Some(stem), Some(install)) = (
        candidate
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_lowercase()),
        configured
            .parent()
            .and_then(|parent| parent.file_name())
            .map(|name| name.to_string_lossy().to_lowercase()),
    ) else {
        return false;
    };
    game_exe_name_bonus(&stem, &install) > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "silo_platform_exe_{}_{}_{}",
                tag,
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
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

    /// Sparse file of the given length: `set_len` avoids writing real bytes, so
    /// the size thresholds these tests exercise cost nothing to set up.
    fn write_exe(path: &Path, size: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::File::create(path).unwrap().set_len(size).unwrap();
    }

    #[test]
    fn find_real_game_exe_finds_the_game_nested_below_a_prelauncher() {
        let temp = TempDir::new("launcher_nested");
        let install = temp.path().join("Cyberpunk 2077");
        let prelauncher = install.join("REDprelauncher.exe");
        write_exe(&prelauncher, 1_024);
        let game = install.join("bin").join("x64").join("Cyberpunk2077.exe");
        write_exe(&game, 30 * 1024 * 1024);
        write_exe(
            &install.join("bin").join("x64").join("CrashReporter.exe"),
            40 * 1024 * 1024,
        );
        write_exe(
            &install.join("redist").join("vc_redist.x64.exe"),
            45 * 1024 * 1024,
        );

        assert_eq!(find_real_game_exe(&prelauncher), Some(game.clone()));
        let resolution = resolve_game_executable(&prelauncher);
        assert_eq!(resolution.candidate, Some(game));
        assert!(resolution.confident, "the folder and binary names agree");
    }

    #[test]
    fn find_real_game_exe_prefers_a_sibling_over_a_deeper_binary() {
        let temp = TempDir::new("launcher_sibling");
        let install = temp.path().join("Some Game");
        let launcher = install.join("SomeGameLauncher.exe");
        write_exe(&launcher, 1_024);
        let game = install.join("SomeGame.exe");
        write_exe(&game, 25 * 1024 * 1024);
        let helper = install.join("sub").join("SomeGameTool.exe");
        write_exe(&helper, 60 * 1024 * 1024);

        // The shallower, name-related binary wins over the bigger helper.
        assert_eq!(find_real_game_exe(&launcher), Some(game));
    }

    #[test]
    fn find_real_game_exe_falls_back_to_the_biggest_binary_without_a_name_match() {
        let temp = TempDir::new("launcher_fallback");
        let install = temp.path().join("install");
        let launcher = install.join("ThingLauncher.exe");
        write_exe(&launcher, 1_024);
        let game = install.join("bin").join("TotallyDifferentName.exe");
        write_exe(&game, 40 * 1024 * 1024);

        assert_eq!(find_real_game_exe(&launcher), Some(game.clone()));
        assert!(
            !resolve_game_executable(&launcher).confident,
            "a size-only guess may never bypass a launcher under auto"
        );
    }

    #[test]
    fn find_real_game_exe_returns_none_for_a_normal_game_exe() {
        let temp = TempDir::new("launcher_plain");
        let game = temp.path().join("SomeGame.exe");
        write_exe(&game, 25 * 1024 * 1024);

        assert_eq!(find_real_game_exe(&game), None);
        assert_eq!(resolve_game_executable(&game), ExecutableResolution::none());
    }

    #[test]
    fn find_real_game_exe_ignores_redistributables_only() {
        let temp = TempDir::new("launcher_redist");
        let install = temp.path().join("install");
        let launcher = install.join("GameLauncher.exe");
        write_exe(&launcher, 1_024);
        write_exe(
            &install.join("redist").join("huge_setup.exe"),
            45 * 1024 * 1024,
        );
        write_exe(
            &install.join("Support").join("CrashReporter.exe"),
            45 * 1024 * 1024,
        );

        assert_eq!(find_real_game_exe(&launcher), None);
    }

    #[test]
    fn blacklisted_tools_are_never_game_executables() {
        assert!(is_blacklisted_exe("vc_redist.x64.exe"));
        assert!(is_blacklisted_exe("crashreporter.exe"));
        assert!(!is_blacklisted_exe("hollowknight.exe"));
    }

    #[test]
    fn scores_prefer_name_shallowness_and_size() {
        let matching = score_exe_candidate("witcher3", "witcher3", 1, 100_000_000);
        let unrelated = score_exe_candidate("witcher3", "somethingelse", 1, 100_000_000);
        assert!(matching > unrelated);

        let shallow = score_exe_candidate("game", "game", 1, 100_000_000);
        let deep = score_exe_candidate("game", "game", 4, 100_000_000);
        assert!(shallow > deep);

        let bigger = score_exe_candidate("game", "game", 1, 200_000_000);
        let smaller = score_exe_candidate("game", "game", 1, 100_000_000);
        assert!(bigger > smaller);
    }
}
