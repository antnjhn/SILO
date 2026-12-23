//! Off-thread removal work for the native frontend.
//!
//! Every function here is called from `Task` bodies only: planning, discovery,
//! deletion and uninstaller processes all touch the filesystem or the process
//! table. The view never calls into this module.
//!
//! The boundaries are `silo_platform::removal`'s: this module only carries the
//! current library snapshot into a task and shapes the result for a message.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use iced::futures::SinkExt;
use silo_core::{DataBackend, Game};
use silo_platform::removal as service;

use crate::app::{
    DeleteReportView, Message, RemovalOutcome, RemovalPlanView, UninstallReportView,
    UninstallerView,
};

fn plan_view(plan: silo_core::RemovalPlan) -> RemovalPlanView {
    let contents = plan.contents.unwrap_or_default();
    RemovalPlanView {
        target: plan.target.unwrap_or_default(),
        files: contents.files,
        bytes: contents.bytes,
        links: plan.conflicts,
    }
}

/// Build the deletion plan the confirmation dialog displays.
pub fn plan_deletion(root: &Path, game_id: &str, games: &[Game]) -> iced::Task<Message> {
    let root = root.to_path_buf();
    let games = games.to_vec();
    let id = game_id.to_string();
    let result_id = id.clone();
    iced::Task::perform(
        async move {
            let policy = service::safety_policy(&root);
            service::plan_delete_installation(&games, &id, &policy)
                .map(plan_view)
                .map_err(String::from)
        },
        move |result| Message::RemovalPlanned {
            game_id: result_id,
            result,
        },
    )
}

/// Scan the game folder for uninstallers.
pub fn discover_uninstallers(root: &Path, game_id: &str, games: &[Game]) -> iced::Task<Message> {
    let root = root.to_path_buf();
    let games = games.to_vec();
    let id = game_id.to_string();
    let result_id = id.clone();
    iced::Task::perform(
        async move {
            let _policy = service::safety_policy(&root);
            service::discover_uninstallers(&id, &games)
                .map(|offers| {
                    offers
                        .into_iter()
                        .map(|offer| UninstallerView {
                            candidate_id: offer.candidate_id,
                            file_name: offer.file_name,
                            relative_path: offer.relative_path,
                        })
                        .collect::<Vec<_>>()
                })
                .map_err(String::from)
        },
        move |result| Message::RemovalUninstallers {
            game_id: result_id,
            result,
        },
    )
}

/// Forget one record. The returned library is the post-write document, so the
/// interface never guesses what the store did.
pub fn remove_from_library(backend: Arc<dyn DataBackend>, game_id: &str) -> iced::Task<Message> {
    let id = game_id.to_string();
    let result_id = id.clone();
    iced::Task::perform(
        async move {
            match service::remove_from_library(&*backend, &id).map_err(String::from)? {
                Some(games) => Ok(RemovalOutcome::RemovedFromLibrary(games)),
                // Already absent: report the library as it actually is.
                None => silo_core::library_write::load_games(&*backend)
                    .map(RemovalOutcome::RemovedFromLibrary)
                    .map_err(|error| error.to_string()),
            }
        },
        move |result| Message::RemovalFinished {
            game_id: result_id,
            result,
        },
    )
}

/// Permanently delete the installation folder, then (only after a complete
/// deletion) remove the library record. A metadata failure is reported as a
/// partial result instead of being hidden.
pub fn delete_installation(
    backend: Arc<dyn DataBackend>,
    root: PathBuf,
    game_id: &str,
    game_name: &str,
    games: &[Game],
    cancel: Arc<AtomicBool>,
) -> iced::Task<Message> {
    let games = games.to_vec();
    let id = game_id.to_string();
    let name = game_name.to_string();
    let result_id = id.clone();
    iced::Task::stream(iced::stream::channel::<Message>(
        64,
        move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            let policy = service::safety_policy(&root);
            let result = service::plan_delete_installation(&games, &id, &policy)
                .and_then(|plan| {
                    let report = service::delete_installation(
                        &plan,
                        &games,
                        &policy,
                        &cancel,
                        |done, total| {
                            let _ = output.try_send(Message::RemovalProgress {
                                label: "Removing files".to_string(),
                                done,
                                total,
                            });
                        },
                    )?;
                    let (library, library_error) = if report.is_complete() {
                        match service::remove_from_library(&*backend, &id) {
                            Ok(library) => (library, None),
                            Err(error) => (None, Some(error.to_string())),
                        }
                    } else {
                        (None, None)
                    };
                    Ok(RemovalOutcome::Deleted {
                        report: DeleteReportView {
                            target: report.target,
                            files: report.removed_files,
                            bytes: report.bytes,
                            links: report.links_removed,
                            failures: report.failures,
                            remaining: report.remaining,
                            cancelled: report.cancelled,
                        },
                        library,
                        library_error,
                    })
                })
                .map_err(String::from);
            if cancel.load(Ordering::Relaxed) && result.is_ok() {
                let _ = output
                    .send(Message::RemovalProgress {
                        label: format!("{name}: cancelled"),
                        done: 0,
                        total: 0,
                    })
                    .await;
            }
            let _ = output
                .send(Message::RemovalFinished {
                    game_id: result_id,
                    result,
                })
                .await;
        },
    ))
}

/// Start the reviewed uninstaller and wait for it off the UI thread.
pub fn run_uninstaller(
    root: &Path,
    game_id: &str,
    games: &[Game],
    candidate_id: &str,
) -> iced::Task<Message> {
    let root = root.to_path_buf();
    let games = games.to_vec();
    let id = game_id.to_string();
    let candidate = candidate_id.to_string();
    let result_id = id.clone();
    iced::Task::perform(
        async move {
            let policy = service::safety_policy(&root);
            service::launch_uninstaller(&id, &games, &policy, &candidate)
                .and_then(|process| {
                    let file_name = process.file_name.clone();
                    let report = process.wait()?;
                    let installation_present = service::installation_present(&games, &id);
                    Ok(RemovalOutcome::Uninstalled {
                        report: UninstallReportView {
                            file_name,
                            exit_code: report.exit_code,
                            installation_present,
                        },
                    })
                })
                .map_err(String::from)
        },
        move |result| Message::RemovalFinished {
            game_id: result_id,
            result,
        },
    )
}
