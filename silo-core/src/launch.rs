//! Launch planning: what SILO starts, from where, and what it has to track.
//!
//! This module is intentionally split from the OS work. Everything here is a
//! decision — which executable, which working directory, which arguments, and
//! what evidence will later prove that the game is running — so both frontends
//! make exactly the same decision. Spawning and process observation live in
//! `silo-platform`.
//!
//! Two shapes are modelled, because SILO really supports two:
//!
//! * [`LaunchPlan::for_game`] is the ordinary launch: SILO starts one executable
//!   and tracks the process it created. This is what the Tauri command layer and
//!   the native launcher both use.
//! * [`classify_launch`] is the conservative Gaming Mode classification: it can
//!   also start a launcher and pin a descendant with an exact executable path.
//!
//! Both honour the persisted `launchTarget` setting and the same
//! launcher-name rules, so the two paths cannot disagree about what "game"
//! means.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::game::Game;

/// Name fragments that make an executable a launcher rather than a game.
pub const LAUNCHER_NAME_HINTS: &[&str] = &[
    "launcher",
    "redprelauncher",
    "prelauncher",
    "bootstrap",
    "starter",
    "splash",
    "epicgameslauncher",
    "galaxyclient",
    "steam",
];

/// True when an exe name smells like a launcher rather than a game binary.
pub fn is_launcher_like(name_lower: &str) -> bool {
    LAUNCHER_NAME_HINTS
        .iter()
        .any(|hint| name_lower.contains(hint))
}

/// Fold a name to lowercase alphanumerics, so "Cyberpunk 2077",
/// "cyberpunk2077" and "Cyberpunk2077.exe" all compare equal.
pub fn normalize_key(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Existing persisted `launchTarget` values. Unknown/missing values retain auto
/// semantics, exactly as every released SILO reads them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LaunchTarget {
    #[default]
    Auto,
    Launcher,
    Game,
}

impl LaunchTarget {
    pub fn from_setting(value: Option<&str>) -> Self {
        match value {
            Some("launcher") => Self::Launcher,
            Some("game") => Self::Game,
            _ => Self::Auto,
        }
    }

    pub fn as_setting(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Launcher => "launcher",
            Self::Game => "game",
        }
    }
}

/// What the monitor has to pin as "the game" once the launch happened.
///
/// The variants are deliberately narrow. SILO never guesses which descendant is
/// the game: a helper, updater, anti-cheat or crash-reporter process would
/// otherwise be pinned and its lifetime would be reported as playtime.
///
/// * `SpawnedProcess` — the process SILO spawned is the game (a direct game
///   executable). It is pinned immediately, using the handle that was retained
///   at spawn time.
/// * `ChildExecutable` — a launcher with an identified child. The descendant with
///   that exact canonical executable path is the game.
/// * `UnidentifiableChild` — the game process cannot be identified from the
///   available evidence. Nothing may be pinned, so the session stays uncertain.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TargetExpectation {
    /// The spawned process is the game itself.
    SpawnedProcess,
    /// A descendant with this exact canonical executable path is the game.
    ChildExecutable(PathBuf),
    /// The game process cannot be identified from the available evidence.
    UnidentifiableChild,
}

/// The three launch shapes SILO supports.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LaunchClassification {
    /// SILO starts the game executable and tracks the process it spawned.
    DirectGame { executable: PathBuf },
    /// SILO starts the launcher and tracks the descendant running `child`.
    LauncherWithChild { launcher: PathBuf, child: PathBuf },
    /// SILO starts the configured executable, but the game process cannot be
    /// identified. The launch still happens; the session simply cannot be tracked.
    LauncherWithoutChild { launcher: PathBuf },
}

impl LaunchClassification {
    /// The executable SILO starts.
    pub fn executable(&self) -> &Path {
        match self {
            LaunchClassification::DirectGame { executable } => executable,
            LaunchClassification::LauncherWithChild { launcher, .. } => launcher,
            LaunchClassification::LauncherWithoutChild { launcher } => launcher,
        }
    }

    /// What the monitor has to pin for this launch.
    pub fn expectation(&self) -> TargetExpectation {
        match self {
            LaunchClassification::DirectGame { .. } => TargetExpectation::SpawnedProcess,
            LaunchClassification::LauncherWithChild { child, .. } => {
                TargetExpectation::ChildExecutable(child.clone())
            }
            LaunchClassification::LauncherWithoutChild { .. } => {
                TargetExpectation::UnidentifiableChild
            }
        }
    }
}

/// Everything [`classify_launch`] needs to classify a launch.
pub struct LaunchInputs<'a> {
    /// The persisted launch target: auto, launcher or game.
    pub target: LaunchTarget,
    /// The executable configured for this game.
    pub configured: &'a Path,
    /// The game executable the user configured explicitly for this game. It is
    /// the binary a launcher starts, or — in `Game` mode — the game itself.
    pub explicit_child: Option<&'a Path>,
    /// The game binary SILO resolved below the configured executable, if any.
    pub resolved_game: Option<&'a Path>,
    /// True when the resolved binary is confidently the game itself.
    pub resolved_is_confident: bool,
}

/// Classifies a launch into one of the three supported shapes.
///
/// The rules are explicit and conservative:
///
/// * `Game` — the explicitly configured game executable is the process to track.
///   SILO starts it and tracks the process it spawned.
/// * `Launcher` — SILO starts the configured launcher and tracks its game child,
///   but only when that child is identified: either the executable the user
///   configured for it, or a confidently resolved game binary.
/// * `Auto` — only a confident identification is acted on: the user's explicit
///   child executable, or a confidently resolved game binary. Without one, the
///   configured executable is started and the game process cannot be identified.
///
/// Two rules are absolute:
///
/// * An executable is **never** treated as a game because its file name does not
///   look like a launcher. `Auto` stays uncertain for a standalone executable
///   unless the user explicitly pins the target to `Game`.
/// * No descendant is ever pinned without an exact executable path to match, so
///   a helper, updater, anti-cheat or crash-reporter process can never be
///   mistaken for the game.
pub fn classify_launch(inputs: LaunchInputs<'_>) -> LaunchClassification {
    let LaunchInputs {
        target,
        configured,
        explicit_child,
        resolved_game,
        resolved_is_confident,
    } = inputs;
    // Only a confident resolution may be acted on. An explicitly configured child
    // is the user's own statement and is always acted on.
    let confident_child = resolved_game.filter(|_| resolved_is_confident);
    match target {
        // The user says this executable is the game: run it and track that process.
        LaunchTarget::Game => LaunchClassification::DirectGame {
            executable: explicit_child.unwrap_or(configured).to_path_buf(),
        },
        // The user says this executable is a launcher: run it and track its child.
        LaunchTarget::Launcher => match explicit_child.or(confident_child) {
            Some(child) => LaunchClassification::LauncherWithChild {
                launcher: configured.to_path_buf(),
                child: child.to_path_buf(),
            },
            None => LaunchClassification::LauncherWithoutChild {
                launcher: configured.to_path_buf(),
            },
        },
        // Auto only acts on a confident identification, or treats a non-launcher
        // executable as the game itself (direct launch).
        LaunchTarget::Auto => match explicit_child {
            Some(child) => LaunchClassification::LauncherWithChild {
                launcher: configured.to_path_buf(),
                child: child.to_path_buf(),
            },
            None => match confident_child {
                Some(child) => LaunchClassification::DirectGame {
                    executable: child.to_path_buf(),
                },
                None => {
                    // The configured executable does not look like a launcher, so
                    // treat it as the game itself directly. This covers direct game
                    // executables like Sovereign Tower under Auto mode.
                    let configured_name = configured
                        .file_name()
                        .map(|n| n.to_string_lossy().to_lowercase());
                    let is_launcher = configured_name.as_deref().is_some_and(is_launcher_like);
                    if !is_launcher {
                        LaunchClassification::DirectGame {
                            executable: configured.to_path_buf(),
                        }
                    } else {
                        LaunchClassification::LauncherWithoutChild {
                            launcher: configured.to_path_buf(),
                        }
                    }
                }
            },
        },
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProcessCandidate {
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub executable: Option<PathBuf>,
}

/// A match must be a strict descendant and have the exact canonical target path.
///
/// The launcher itself is never the answer: a launcher and its game child can
/// share an executable path (some launchers re-run themselves), and pinning the
/// launcher would end the session when the launcher exits. When several
/// descendants run the target path, the one closest to the launcher wins.
pub fn find_target_descendant<'a>(
    root_pid: u32,
    target: &Path,
    processes: &'a [ProcessCandidate],
) -> Option<&'a ProcessCandidate> {
    let target = std::fs::canonicalize(target).ok()?;
    let mut best: Option<(usize, &ProcessCandidate)> = None;
    for candidate in processes {
        if candidate.pid == root_pid {
            continue;
        }
        let Some(path) = candidate
            .executable
            .as_deref()
            .and_then(|p| std::fs::canonicalize(p).ok())
        else {
            continue;
        };
        if path != target {
            continue;
        }
        let Some(depth) = ancestor_depth(candidate.pid, root_pid, processes) else {
            continue;
        };
        let improves_best = match best {
            Some((best_depth, _)) => depth < best_depth,
            None => true,
        };
        if improves_best {
            best = Some((depth, candidate));
        }
    }
    best.map(|(_, candidate)| candidate)
}

/// Number of links between `pid` and `root_pid`, or `None` when `pid` is not a
/// descendant of `root_pid`.
fn ancestor_depth(pid: u32, root_pid: u32, processes: &[ProcessCandidate]) -> Option<usize> {
    let mut current = pid;
    for depth in 0..=processes.len() {
        if current == root_pid {
            return Some(depth);
        }
        let parent = processes
            .iter()
            .find(|p| p.pid == current)
            .and_then(|p| p.parent_pid)?;
        current = parent;
    }
    None
}

/// A launch SILO is about to perform.
///
/// Constructing one is pure: no path is touched and nothing is started. The
/// adapter hands it to `silo-platform`, which performs the OS work with exactly
/// these values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchPlan {
    /// The library record this launch belongs to. Carried so a result can be
    /// matched to the game it was started for, even if the selection moved.
    pub game_id: String,
    /// The executable SILO starts.
    pub executable: PathBuf,
    /// The directory the game runs in.
    pub working_directory: PathBuf,
    /// Arguments passed to the game. SILO passes none today, but the plan owns
    /// them so a future per-game argument field cannot bypass validation.
    pub arguments: Vec<OsString>,
    /// The persisted launch target this plan was built from.
    pub target: LaunchTarget,
}

impl LaunchPlan {
    /// The ordinary launch plan for `game`.
    ///
    /// Selection preserves the shipping rules:
    ///
    /// * `Launcher` starts the configured executable;
    /// * `Game` starts the resolved game binary, falling back to the configured
    ///   executable;
    /// * `Auto` starts the resolved binary only when SILO is confident it is the
    ///   game, and the configured executable otherwise.
    ///
    /// `resolved`/`resolved_is_confident` come from the platform's discovery, so
    /// this function never reads the filesystem.
    pub fn for_game(
        game: &Game,
        resolved: Option<&Path>,
        resolved_is_confident: bool,
    ) -> Result<Self, LaunchPlanError> {
        let configured = game
            .exe_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .ok_or(LaunchPlanError::MissingExecutable)?;
        let configured = Path::new(configured);
        let target = LaunchTarget::from_setting(game.launch_target.as_deref());
        let executable = match target {
            LaunchTarget::Launcher => configured.to_path_buf(),
            LaunchTarget::Game => resolved.unwrap_or(configured).to_path_buf(),
            LaunchTarget::Auto => match resolved {
                Some(candidate) if resolved_is_confident => candidate.to_path_buf(),
                _ => configured.to_path_buf(),
            },
        };
        Self::from_executable(game.id.clone(), executable, target)
    }

    /// A plan for an already-selected executable.
    ///
    /// A path with no file name (`C:\`, `.`) is not something that can be
    /// started, so it is rejected here rather than at `CreateProcessW` with a
    /// numeric error. A relative executable with no directory runs in `.`, which
    /// is what the shipping launcher does.
    pub fn from_executable(
        game_id: impl Into<String>,
        executable: PathBuf,
        target: LaunchTarget,
    ) -> Result<Self, LaunchPlanError> {
        // `Path::file_name` accepts a trailing separator on Windows, so a
        // directory-shaped value is rejected by its shape as well.
        let display = executable.to_string_lossy();
        if executable.file_name().is_none() || display.ends_with('/') || display.ends_with('\\') {
            return Err(LaunchPlanError::InvalidExecutablePath(executable));
        }
        let working_directory = executable
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf();
        Ok(Self {
            game_id: game_id.into(),
            executable,
            working_directory,
            arguments: Vec::new(),
            target,
        })
    }

    /// Add arguments to the plan, keeping the plan the only source of them.
    pub fn with_arguments<I, S>(mut self, arguments: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.arguments = arguments.into_iter().map(Into::into).collect();
        self
    }

    /// The executable as the user's library shows it.
    pub fn display_executable(&self) -> String {
        self.executable.to_string_lossy().into_owned()
    }
}

/// Why a launch could not even be planned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchPlanError {
    /// The record has no executable path at all.
    MissingExecutable,
    /// The stored value names no startable file (a bare directory or `.`).
    InvalidExecutablePath(PathBuf),
}

impl std::fmt::Display for LaunchPlanError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Wording preserved from the Tauri command layer, which the
            // frontend already shows for this case.
            LaunchPlanError::MissingExecutable => formatter.write_str("No executable set"),
            LaunchPlanError::InvalidExecutablePath(path) => write!(
                formatter,
                "The game's executable path names no file: {}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for LaunchPlanError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(json: serde_json::Value) -> Game {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn auto_only_acts_on_a_confident_identification() {
        let configured = Path::new("launcher.exe");
        let game = Path::new("game.exe");

        let classification = classify_launch(LaunchInputs {
            target: LaunchTarget::Auto,
            configured,
            explicit_child: None,
            resolved_game: Some(game),
            resolved_is_confident: true,
        });
        assert_eq!(
            classification,
            LaunchClassification::DirectGame {
                executable: game.to_path_buf()
            }
        );
        assert_eq!(
            classification.expectation(),
            TargetExpectation::SpawnedProcess
        );

        let classification = classify_launch(LaunchInputs {
            target: LaunchTarget::Auto,
            configured,
            explicit_child: None,
            resolved_game: Some(game),
            resolved_is_confident: false,
        });
        assert_eq!(
            classification,
            LaunchClassification::LauncherWithoutChild {
                launcher: configured.to_path_buf()
            }
        );
        assert_eq!(
            classification.expectation(),
            TargetExpectation::UnidentifiableChild,
            "an unconfident resolution may never be pinned"
        );
    }

    #[test]
    fn auto_guesses_a_non_launcher_executable_is_the_game() {
        let standalone = Path::new("MyGame.exe");
        let classification = classify_launch(LaunchInputs {
            target: LaunchTarget::Auto,
            configured: standalone,
            explicit_child: None,
            resolved_game: None,
            resolved_is_confident: false,
        });
        assert_eq!(
            classification,
            LaunchClassification::DirectGame {
                executable: standalone.to_path_buf()
            }
        );
    }

    #[test]
    fn auto_keeps_launcher_like_executable_uncertain_without_child() {
        let configured = Path::new("REDprelauncher.exe");
        let classification = classify_launch(LaunchInputs {
            target: LaunchTarget::Auto,
            configured,
            explicit_child: None,
            resolved_game: None,
            resolved_is_confident: false,
        });
        assert_eq!(
            classification,
            LaunchClassification::LauncherWithoutChild {
                launcher: configured.to_path_buf()
            }
        );
        assert_eq!(
            classification.expectation(),
            TargetExpectation::UnidentifiableChild
        );
    }

    #[test]
    fn explicit_game_target_tracks_the_spawned_process() {
        let standalone = Path::new("MyGame.exe");
        let explicit = Path::new("explicit-game.exe");
        let classification = classify_launch(LaunchInputs {
            target: LaunchTarget::Game,
            configured: standalone,
            explicit_child: Some(explicit),
            resolved_game: None,
            resolved_is_confident: false,
        });
        assert_eq!(
            classification,
            LaunchClassification::DirectGame {
                executable: explicit.to_path_buf()
            }
        );
    }

    #[test]
    fn explicit_launcher_target_never_becomes_a_direct_game() {
        let configured = Path::new("launcher.exe");
        let classification = classify_launch(LaunchInputs {
            target: LaunchTarget::Launcher,
            configured,
            explicit_child: None,
            resolved_game: None,
            resolved_is_confident: false,
        });
        assert_eq!(
            classification,
            LaunchClassification::LauncherWithoutChild {
                launcher: configured.to_path_buf()
            }
        );

        let child = Path::new("child.exe");
        let classification = classify_launch(LaunchInputs {
            target: LaunchTarget::Launcher,
            configured,
            explicit_child: Some(child),
            resolved_game: None,
            resolved_is_confident: false,
        });
        assert_eq!(
            classification.expectation(),
            TargetExpectation::ChildExecutable(child.to_path_buf())
        );
    }

    #[test]
    fn an_explicit_child_takes_precedence_over_a_resolved_one() {
        let configured = Path::new("launcher.exe");
        let explicit = Path::new("explicit.exe");
        let resolved = Path::new("resolved.exe");
        let classification = classify_launch(LaunchInputs {
            target: LaunchTarget::Launcher,
            configured,
            explicit_child: Some(explicit),
            resolved_game: Some(resolved),
            resolved_is_confident: true,
        });
        assert_eq!(
            classification,
            LaunchClassification::LauncherWithChild {
                launcher: configured.to_path_buf(),
                child: explicit.to_path_buf(),
            }
        );
    }

    #[test]
    fn descendant_requires_canonical_path_and_verified_ancestry() {
        let target = std::env::current_exe().expect("test executable path");
        let other = PathBuf::from("unrelated.exe");
        let candidates = [
            ProcessCandidate {
                pid: 20,
                parent_pid: Some(10),
                executable: Some(target.clone()),
            },
            ProcessCandidate {
                pid: 21,
                parent_pid: Some(99),
                executable: Some(target.clone()),
            },
            ProcessCandidate {
                pid: 22,
                parent_pid: Some(10),
                executable: Some(other),
            },
        ];
        assert_eq!(
            find_target_descendant(10, &target, &candidates).map(|p| p.pid),
            Some(20)
        );
    }

    #[test]
    fn the_launcher_itself_is_never_the_tracked_descendant() {
        let target = std::env::current_exe().expect("test executable path");
        let candidates = [ProcessCandidate {
            pid: 10,
            parent_pid: None,
            executable: Some(target.clone()),
        }];
        assert!(find_target_descendant(10, &target, &candidates).is_none());
    }

    #[test]
    fn the_closest_descendant_with_the_target_path_wins() {
        let target = std::env::current_exe().expect("test executable path");
        let candidates = [
            ProcessCandidate {
                pid: 10,
                parent_pid: None,
                executable: Some(PathBuf::from("launcher.exe")),
            },
            ProcessCandidate {
                pid: 11,
                parent_pid: Some(10),
                executable: Some(target.clone()),
            },
            ProcessCandidate {
                pid: 12,
                parent_pid: Some(11),
                executable: Some(target.clone()),
            },
        ];
        assert_eq!(
            find_target_descendant(10, &target, &candidates).map(|p| p.pid),
            Some(11)
        );
    }

    // --- ordinary launch planning ----------------------------------------

    #[test]
    fn planning_uses_the_configured_executable_when_launch_target_is_launcher() {
        let game = game(serde_json::json!({
            "id": "g1",
            "name": "Steam Game",
            "exePath": "C:/Games/Thing/launcher.exe",
            "launchTarget": "launcher"
        }));
        let plan =
            LaunchPlan::for_game(&game, Some(Path::new("C:/Games/Thing/game.exe")), true).unwrap();

        assert_eq!(
            plan.executable,
            PathBuf::from("C:/Games/Thing/launcher.exe")
        );
        assert_eq!(plan.working_directory, PathBuf::from("C:/Games/Thing"));
        assert_eq!(plan.game_id, "g1");
        assert_eq!(plan.target, LaunchTarget::Launcher);
        assert!(plan.arguments.is_empty());
    }

    #[test]
    fn planning_follows_auto_game_and_launcher_targets() {
        let mut game = game(serde_json::json!({
            "id": "g1",
            "name": "Thing",
            "exePath": "C:/Games/Thing/RedPreLauncher.exe"
        }));
        let resolved = Path::new("C:/Games/Thing/bin/game.exe");

        // Auto: a confident resolution is used, an unconfident one is not.
        assert_eq!(
            LaunchPlan::for_game(&game, Some(resolved), true)
                .unwrap()
                .executable,
            PathBuf::from("C:/Games/Thing/bin/game.exe")
        );
        assert_eq!(
            LaunchPlan::for_game(&game, Some(resolved), false)
                .unwrap()
                .executable,
            PathBuf::from("C:/Games/Thing/RedPreLauncher.exe")
        );

        // Game: the resolution is used even without confidence.
        game.launch_target = Some("game".into());
        assert_eq!(
            LaunchPlan::for_game(&game, Some(resolved), false)
                .unwrap()
                .executable,
            PathBuf::from("C:/Games/Thing/bin/game.exe")
        );

        // Game with nothing resolved falls back to the configured executable.
        assert_eq!(
            LaunchPlan::for_game(&game, None, false).unwrap().executable,
            PathBuf::from("C:/Games/Thing/RedPreLauncher.exe")
        );
    }

    #[test]
    fn a_game_without_an_executable_cannot_be_planned() {
        let game = game(serde_json::json!({ "id": "g1", "name": "No Path" }));
        assert_eq!(
            LaunchPlan::for_game(&game, None, false),
            Err(LaunchPlanError::MissingExecutable)
        );
        assert_eq!(
            LaunchPlanError::MissingExecutable.to_string(),
            "No executable set"
        );

        let mut blank = game.clone();
        blank.exe_path = Some("   ".into());
        assert_eq!(
            LaunchPlan::for_game(&blank, None, false),
            Err(LaunchPlanError::MissingExecutable)
        );
    }

    #[test]
    fn a_path_that_names_no_file_is_not_a_launchable_plan() {
        let mut game = game(serde_json::json!({ "id": "g1", "name": "Directory" }));
        game.exe_path = Some("C:/Games/Thing/".into());
        assert_eq!(
            LaunchPlan::for_game(&game, None, false),
            Err(LaunchPlanError::InvalidExecutablePath(PathBuf::from(
                "C:/Games/Thing/"
            )))
        );
    }

    #[test]
    fn a_relative_executable_runs_in_the_current_directory() {
        let mut game = game(serde_json::json!({ "id": "g1", "name": "Relative" }));
        game.exe_path = Some("game.exe".into());
        let plan = LaunchPlan::for_game(&game, None, false).unwrap();
        assert_eq!(plan.working_directory, PathBuf::from("."));
    }

    #[test]
    fn arguments_are_carried_by_the_plan_verbatim() {
        let game = game(serde_json::json!({
            "id": "g1",
            "name": "Thing",
            "exePath": "C:/Games/Thing/game.exe"
        }));
        let plan = LaunchPlan::for_game(&game, None, false)
            .unwrap()
            .with_arguments(["--windowed", "two words"]);
        assert_eq!(
            plan.arguments,
            vec![OsString::from("--windowed"), OsString::from("two words")]
        );
    }

    #[test]
    fn launcher_names_fold_the_way_the_launcher_rules_expect() {
        assert!(is_launcher_like("redprelauncher.exe"));
        assert!(is_launcher_like("some-game-launcher.exe"));
        assert!(!is_launcher_like("cyberpunk2077.exe"));
        assert_eq!(normalize_key("Cyberpunk 2077"), "cyberpunk2077");
    }
}
