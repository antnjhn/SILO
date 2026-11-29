//! The launch action's off-thread composition.
//!
//! This is the only place `silo-iced` starts a process. It performs the same two
//! calls the Tauri command layer performs — resolve the executable, then plan —
//! and hands the plan to `silo_platform`, which owns the OS work. Nothing here
//! touches the DOM tree, the renderer or a view.
//!
//! Results travel back as messages carrying the launch id and the game id. The
//! application matches them against the request it recorded, so a result can
//! never silently apply to a different game after the user moved the selection.

use std::path::PathBuf;

use iced::Task;
use silo_core::Game;
use silo_core::launch::LaunchPlan;

use crate::app::Message;

/// Elevation is preserved from the shipping launcher: a game that requires
/// administrator rights asks for UAC consent instead of failing silently.
const ELEVATE: bool = true;

/// Off-thread launch request: discovery, planning and spawning, then exactly one
/// message describing what happened.
pub fn request(launch_id: u64, game: Game) -> Task<Message> {
    Task::perform(
        async move { spawn(launch_id, game) },
        std::convert::identity,
    )
}

fn spawn(launch_id: u64, game: Game) -> Message {
    let game_id = game.id.clone();
    let configured: Option<PathBuf> = game
        .exe_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);

    let resolution = configured
        .as_deref()
        .map(silo_platform::executable::resolve_game_executable)
        .unwrap_or_default();

    let plan =
        match LaunchPlan::for_game(&game, resolution.candidate.as_deref(), resolution.confident) {
            Ok(plan) => plan,
            Err(error) => {
                return Message::LaunchFailed {
                    launch: launch_id,
                    game_id,
                    reason: error.to_string(),
                };
            }
        };

    match silo_platform::launch::launch(&plan, ELEVATE) {
        Ok(identity) => Message::LaunchSpawned {
            launch: launch_id,
            game_id,
            identity,
        },
        Err(error) => Message::LaunchFailed {
            launch: launch_id,
            game_id,
            reason: error.to_string(),
        },
    }
}

/// One observation step, scheduled as its own task.
///
/// Iced's `time::every` is behind its `smol`/`tokio` features, which this build
/// does not enable, so the poll chain is a delayed task instead. The wait happens
/// on the executor, never on the render thread, and the poll itself is a
/// zero-timeout wait on the game's handle — cheap enough to leave scheduled for
/// the whole session.
pub fn poll_again() -> Task<Message> {
    Task::perform(
        async {
            std::thread::sleep(silo_platform::session::POLL_INTERVAL);
        },
        |_| Message::PollLaunch,
    )
}
