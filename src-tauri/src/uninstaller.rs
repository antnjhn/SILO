//! Thin Tauri adapter over the shared uninstaller service.
//!
//! Discovery, candidate tokens, revalidation and process creation live in
//! `silo_platform::removal`, so the native Iced frontend runs exactly the same
//! code. This module keeps the IPC contract the renderer already uses:
//! `discover_uninstallers(game_id)` returns opaque single-use candidate ids with
//! display names, and `run_uninstaller_candidate(game_id, candidate_id)` starts
//! the reviewed executable with no arguments.
//!
//! Starting the process is reported as soon as Windows creates it, matching the
//! desktop application's historical behaviour. It is not an uninstall: the
//! renderer re-checks the library afterwards.

use crate::commands::get_games;
use serde::Serialize;
use tauri::AppHandle;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallerCandidate {
    candidate_id: String,
    file_name: String,
    relative_path: String,
}

#[tauri::command]
pub fn discover_uninstallers(app: AppHandle, game_id: String) -> Result<Vec<UninstallerCandidate>, String> {
    let games = get_games(app);
    let offers = silo_platform::removal::discover_uninstallers(&game_id, &games).map_err(String::from)?;
    Ok(offers
        .into_iter()
        .map(|offer| UninstallerCandidate {
            relative_path: offer.file_name.clone(),
            candidate_id: offer.candidate_id,
            file_name: offer.file_name,
        })
        .collect())
}

#[tauri::command]
pub fn run_uninstaller_candidate(app: AppHandle, game_id: String, candidate_id: String) -> Result<(), String> {
    let games = get_games(app.clone());
    let policy = silo_platform::removal::safety_policy(crate::data_paths::app_data_dir(&app).as_path());
    let process =
        silo_platform::removal::launch_uninstaller(&game_id, &games, &policy, &candidate_id).map_err(String::from)?;
    // The uninstaller is the vendor's process: SILO does not wait for it here
    // (the renderer refreshes the installation state instead) and dropping the
    // child handle does not stop it.
    log::info!(
        "Started uninstaller {} (pid {}) for game {}",
        process.file_name,
        process.pid,
        process.game_id
    );
    Ok(())
}
