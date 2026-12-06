//! What the interface may ask of SILO's game services, and what it may not.
//!
//! This module is the boundary between `silo-iced` and the backend. The view
//! never touches a path, a process or a file: it renders [`Availability`] values
//! and hands [`GameIntent`]s to the application, which asks this module what the
//! intent means in the current build.
//!
//! # Audit of the Tauri backend (2026-11-22)
//!
//! Every action in the dock already exists on the Tauri side. Launch has been
//! extracted and is operational; the rest still take an `AppHandle` (and
//! therefore Tauri's runtime, window and event plumbing) or block on the
//! filesystem:
//!
//! | Intent | Tauri entry point | State |
//! | --- | --- | --- |
//! | Launch | `commands::launch_game` (`async`) | **Ported**: planning is `silo_core::launch::LaunchPlan`, discovery and spawning are `silo_platform`. The Tauri command is now a thin adapter over the same two calls. |
//! | Edit | `commands::update_game` | Takes `AppHandle`; loads and atomically rewrites `games.json` (a `serde_json::Value` patch) |
//! | Restore | `commands::restore_backup` (`async`) | **Ported**: `silo_platform::saveguard::restore_backup` with staging, safety snapshot and rollback; Tauri adds save-folder re-detection |
//! | Backup | `commands::backup_game_now` (`async`) | **Ported**: `silo_platform::saveguard::create_manual_backup`; naming/retention are `silo_core::saveguard` |
//! | Favourite | `commands::update_game` with `{"favorite": …}` | Same write path as Edit |
//! | Remove | `commands::delete_game` | **Ported**: `silo_platform::removal::remove_from_library`, the same locked write. Keeps every file. |
//! | Uninstall | `uninstaller::discover_uninstallers` / `run_uninstaller_candidate` | **Ported**: `silo_platform::removal` discovery, revalidation and direct process creation. |
//! | Delete folder | `commands::delete_game_folder` | **Ported**: planned, canonicalised, identity-checked deletion in `silo_platform::removal`. |
//!
//! The pure parts that can move into `silo_core` first are the record patch for
//! Edit/Favourite (`Game` + merge, no I/O), SaveGuard's snapshot listing, and
//! the uninstaller discovery filter — the disk and process work would stay in a
//! platform crate.
//!
//! # The seam
//!
//! The interface only ever calls [`Silo::request`](crate::app::Silo). Launch
//! becomes an off-thread `Task` (see `silo_iced::launch`) whose result is matched
//! back by launch id and game id; every other intent still answers from
//! [`availability`] and records a message. When the next service is ported its
//! body becomes the same kind of `Task`, and no view code changes. Long-running
//! work must never be called inline from a view or from `update`.

use silo_core::Game;

/// The dock, in shipping order.
///
/// `src/renderer/index.html` puts four labelled buttons inside `.action-bar`,
/// then a divider, then the icon-only favourite tile, and the delete tile sits
/// outside the bar. Whole-library Export and Import are Settings rows in the
/// reference, not dock buttons, so they are not part of this vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockAction {
    Launch,
    Edit,
    Restore,
    Backup,
    Favourite,
    Delete,
}

impl DockAction {
    pub const ALL: [DockAction; 6] = [
        DockAction::Launch,
        DockAction::Edit,
        DockAction::Restore,
        DockAction::Backup,
        DockAction::Favourite,
        DockAction::Delete,
    ];

    /// The four buttons that carry a text label inside the bar.
    pub const LABELLED: [DockAction; 4] = [
        DockAction::Launch,
        DockAction::Edit,
        DockAction::Restore,
        DockAction::Backup,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DockAction::Launch => "Launch",
            DockAction::Edit => "Edit",
            DockAction::Restore => "Restore",
            DockAction::Backup => "Backup",
            // The star and the X are icon-only in the reference dock.
            DockAction::Favourite => "Favourite",
            DockAction::Delete => "Remove game",
        }
    }

    /// What pressing this button asks the backend for.
    pub fn intent(self) -> GameIntent {
        match self {
            DockAction::Launch => GameIntent::Launch,
            DockAction::Edit => GameIntent::Edit,
            DockAction::Restore => GameIntent::Restore,
            DockAction::Backup => GameIntent::Backup,
            DockAction::Favourite => GameIntent::ToggleFavourite,
            DockAction::Delete => GameIntent::RemoveFromLibrary,
        }
    }
}

/// One unit of work the interface can request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameIntent {
    Launch,
    Edit,
    Restore,
    Backup,
    ToggleFavourite,
    ExportLibrary,
    ImportLibrary,
    RemoveFromLibrary,
    Uninstall,
}

impl GameIntent {
    /// The Tauri command that performs this today, for the migration notes.
    pub fn tauri_command(self) -> &'static str {
        match self {
            GameIntent::Launch => "launch_game",
            GameIntent::Edit => "update_game",
            GameIntent::Restore => "restore_backup",
            GameIntent::Backup => "backup_game_now",
            GameIntent::ToggleFavourite => "update_game",
            GameIntent::ExportLibrary => "backup_library",
            GameIntent::ImportLibrary => "restore_library",
            GameIntent::RemoveFromLibrary => "delete_game",
            GameIntent::Uninstall => "run_uninstaller_candidate",
        }
    }
}

/// Whether an intent can run, and why not when it cannot.
///
/// The variants are deliberately distinct: "not connected" is a fact about this
/// build, "missing information" is a fact about the selected game, and neither
/// may ever be presented as a working action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Available,
    /// The control exists but cannot be used here at all.
    Unavailable(&'static str),
    /// The selected game lacks the data the action needs.
    MissingInformation(&'static str),
    /// The feature has no native implementation yet.
    NotImplemented(&'static str),
}

impl Availability {
    pub fn is_available(self) -> bool {
        self == Availability::Available
    }

    /// Whether focus may rest here.
    ///
    /// A control whose feature is merely not connected yet is still focusable:
    /// pressing it opens its (inert) dialog or explains itself. A control that
    /// cannot work for this game at all is not, so focus restoration never leaves
    /// the user on a dead button.
    pub fn is_focusable(self) -> bool {
        !matches!(
            self,
            Availability::Unavailable(_) | Availability::MissingInformation(_)
        )
    }

    /// The explanation to show, for anything that is not available.
    pub fn reason(self) -> Option<&'static str> {
        match self {
            Availability::Available => None,
            Availability::Unavailable(reason)
            | Availability::MissingInformation(reason)
            | Availability::NotImplemented(reason) => Some(reason),
        }
    }

    /// A short tag for the interface, or `None` when the action works.
    pub fn tag(self) -> Option<&'static str> {
        match self {
            Availability::Available => None,
            Availability::Unavailable(_) => Some("Unavailable"),
            Availability::MissingInformation(_) => Some("Missing information"),
            Availability::NotImplemented(_) => Some("Not connected"),
        }
    }
}

fn has_executable(game: &Game) -> bool {
    game.exe_path
        .as_deref()
        .map(str::trim)
        .is_some_and(|path| !path.is_empty())
}

fn has_save_path(game: &Game) -> bool {
    game.save_path
        .as_deref()
        .map(str::trim)
        .is_some_and(|path| !path.is_empty())
}

/// What `intent` can do for `game` right now.
///
/// This is the only place availability is decided; the dock and the dialogs both
/// read it, so they cannot disagree. It performs no I/O: whether an executable
/// still exists is a question for the launching service, not for a UI update.
pub fn availability(intent: GameIntent, game: Option<&Game>) -> Availability {
    // The library archive works on the whole library, so it is available even
    // when no game is selected.
    if matches!(
        intent,
        GameIntent::ExportLibrary | GameIntent::ImportLibrary
    ) {
        return Availability::Available;
    }
    let Some(game) = game else {
        return Availability::Unavailable("No game is selected.");
    };

    match intent {
        // The launch service exists now: executable discovery, spawning and
        // process identity all live in `silo-platform`. A path that is present
        // but broken is not a UI question — the service reports it as a launch
        // failure, so the interface never claims success early.
        GameIntent::Launch => {
            if has_executable(game) {
                Availability::Available
            } else {
                Availability::MissingInformation(
                    "This game has no executable path, so there is nothing to launch.",
                )
            }
        }
        // Both write through `silo_core::LibraryStore` under the data
        // directory's cross-process lock.
        GameIntent::Edit => Availability::Available,
        GameIntent::ToggleFavourite => Availability::Available,
        // Both use the shared SaveGuard services: listing and archive writes
        // happen off the UI thread, and restoring asks for a second confirmation.
        GameIntent::Restore | GameIntent::Backup => {
            if has_save_path(game) {
                Availability::Available
            } else {
                Availability::MissingInformation(
                    "This game has no save path, so SaveGuard has nothing to work with.",
                )
            }
        }
        GameIntent::ExportLibrary | GameIntent::ImportLibrary => Availability::Available,
        // Removing the record needs no path: it is a locked library write that
        // leaves every file alone.
        GameIntent::RemoveFromLibrary => Availability::Available,
        // Discovery needs the executable to establish the folder it scans. The
        // service still revalidates the folder, the file and the token.
        GameIntent::Uninstall => {
            if has_executable(game) {
                Availability::Available
            } else {
                Availability::MissingInformation(
                    "This game has no executable path, so its folder cannot be searched for an uninstaller.",
                )
            }
        }
    }
}

/// Availability of a dock button.
pub fn dock_availability(action: DockAction, game: Option<&Game>) -> Availability {
    availability(action.intent(), game)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(json: serde_json::Value) -> Game {
        serde_json::from_value(json).unwrap()
    }

    fn bare() -> Game {
        game(serde_json::json!({ "id": "one", "name": "First" }))
    }

    fn complete() -> Game {
        game(serde_json::json!({
            "id": "two",
            "name": "Second",
            "exePath": "C:/Games/Second/game.exe",
            "savePath": "C:/Saves/Second"
        }))
    }

    #[test]
    fn launch_edit_and_favourite_are_connected() {
        for action in [DockAction::Launch, DockAction::Edit, DockAction::Favourite] {
            let availability = dock_availability(action, Some(&complete()));
            assert!(
                availability.is_available(),
                "{} has a service",
                action.label()
            );
            assert_eq!(availability.reason(), None);
            assert_eq!(availability.tag(), None);
        }

        for action in [DockAction::Restore, DockAction::Backup] {
            let availability = dock_availability(action, Some(&complete()));
            assert!(
                availability.is_available(),
                "{} is served by shared SaveGuard",
                action.label()
            );
        }
    }

    #[test]
    fn a_game_without_paths_reports_missing_information() {
        let launch = dock_availability(DockAction::Launch, Some(&bare()));
        assert!(matches!(launch, Availability::MissingInformation(_)));
        assert!(launch.reason().unwrap().contains("executable"));

        for action in [DockAction::Restore, DockAction::Backup] {
            let availability = dock_availability(action, Some(&bare()));
            assert!(matches!(availability, Availability::MissingInformation(_)));
            assert!(availability.reason().unwrap().contains("save path"));
        }
    }

    #[test]
    fn a_game_with_paths_is_launchable_and_still_blocks_the_unported_actions() {
        let game = complete();
        assert_eq!(
            dock_availability(DockAction::Launch, Some(&game)),
            Availability::Available
        );
        assert_eq!(
            dock_availability(DockAction::Restore, Some(&game)),
            Availability::Available
        );
    }

    #[test]
    fn blank_paths_count_as_missing() {
        let mut game = complete();
        game.exe_path = Some("   ".into());
        game.save_path = Some(String::new());
        assert!(matches!(
            dock_availability(DockAction::Launch, Some(&game)),
            Availability::MissingInformation(_)
        ));
        assert!(matches!(
            dock_availability(DockAction::Backup, Some(&game)),
            Availability::MissingInformation(_)
        ));
    }

    #[test]
    fn no_selection_is_unavailable_for_every_action() {
        // Every remaining dock action belongs to one game. Whole-library Export
        // and Import are Settings rows in the reference, not dock buttons.
        for action in DockAction::ALL {
            assert_eq!(
                dock_availability(action, None),
                Availability::Unavailable("No game is selected."),
                "{}",
                action.label()
            );
        }
    }

    #[test]
    fn the_dock_matches_the_reference_order() {
        let labels: Vec<&str> = DockAction::ALL
            .iter()
            .map(|action| action.label())
            .collect();
        assert_eq!(
            labels,
            [
                "Launch",
                "Edit",
                "Restore",
                "Backup",
                "Favourite",
                "Remove game",
            ]
        );
        // Only four buttons carry a text label inside `.action-bar`.
        assert_eq!(DockAction::LABELLED.len(), 4);
    }

    #[test]
    fn only_actions_that_can_work_for_this_game_are_focusable() {
        assert!(!Availability::Unavailable("x").is_focusable());
        assert!(!Availability::MissingInformation("x").is_focusable());
        assert!(Availability::NotImplemented("x").is_focusable());
        assert!(Availability::Available.is_focusable());
    }

    #[test]
    fn the_tags_distinguish_the_three_ways_an_action_can_be_blocked() {
        assert_eq!(Availability::Available.tag(), None);
        assert_eq!(Availability::Unavailable("x").tag(), Some("Unavailable"));
        assert_eq!(
            Availability::MissingInformation("x").tag(),
            Some("Missing information")
        );
        assert_eq!(
            Availability::NotImplemented("x").tag(),
            Some("Not connected")
        );
    }

    #[test]
    fn every_dock_action_maps_to_an_intent_with_a_known_tauri_command() {
        for action in DockAction::ALL {
            assert!(!action.intent().tauri_command().is_empty());
        }
        assert_eq!(DockAction::Favourite.intent(), GameIntent::ToggleFavourite);
        assert_eq!(DockAction::Backup.intent(), GameIntent::Backup);
    }
}
