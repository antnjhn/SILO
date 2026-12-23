//! Reattaching or reconciling the durable gaming-session journal at startup.
//!
//! The decision table and the whole commit live in `silo_core::session`. This
//! module supplies the only Tauri-specific input: what the OS says about the
//! journal's pinned PID and creation time.

use silo_core::session::{self, GamingSessionJournal, RecoveryAction, RecoveryObservation};
use silo_platform::storage::DirectoryBackend;
use std::path::Path;

/// Returns the journal and a retained handle only when the pinned identity is
/// still the same live process. Everything else is left to [`reconcile`].
pub fn take_running_session(
    directory: &Path,
) -> Result<Option<(GamingSessionJournal, crate::process_monitor::TrackedProcess)>, String> {
    let Some(journal) = session::load_journal(&backend(directory)).map_err(String::from)? else {
        return Ok(None);
    };
    if journal.finalization.is_some() {
        return Ok(None);
    }
    let (Some(pid), Some(created)) = (journal.game_pid, journal.process_created_at.as_deref()) else {
        return Ok(None);
    };
    let Ok(created) = created.parse::<u64>() else {
        return Ok(None);
    };
    let (status, tracked) = crate::process_monitor::reopen_persisted(pid, created);
    match (status, tracked) {
        (crate::process_monitor::ProcessStatus::Running, Some(tracked)) => Ok(Some((journal, tracked))),
        _ => Ok(None),
    }
}

/// Observe the pinned process and let the shared rules preserve or finalize.
pub fn reconcile(directory: &Path) -> Result<RecoveryAction, String> {
    let backend = backend(directory);
    let journal = session::load_journal(&backend).map_err(String::from)?;
    let Some(journal) = journal else {
        return Ok(RecoveryAction::NoJournal);
    };

    let observation = observation_for(&journal);
    session::recover(&backend, observation).map_err(String::from)
}

fn observation_for(journal: &GamingSessionJournal) -> RecoveryObservation {
    let (Some(pid), Some(created)) = (journal.game_pid, journal.process_created_at.as_deref()) else {
        return RecoveryObservation::Unknown;
    };
    let Ok(created) = created.parse::<u64>() else {
        return RecoveryObservation::Unknown;
    };
    let (status, tracked) = crate::process_monitor::reopen_persisted(pid, created);
    drop(tracked);
    match status {
        crate::process_monitor::ProcessStatus::Running => RecoveryObservation::Running,
        crate::process_monitor::ProcessStatus::Exited => RecoveryObservation::Exited,
        crate::process_monitor::ProcessStatus::Unknown(_) => RecoveryObservation::Unknown,
    }
}

fn backend(directory: &Path) -> DirectoryBackend {
    DirectoryBackend::new(directory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use silo_core::session::{AggregateTargets, DurationKind, Finalization};
    use silo_core::{library_document, Game};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture(tag: &str) -> std::path::PathBuf {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let directory = std::env::temp_dir().join(format!("silo-recovery-{tag}-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn write_game(directory: &Path) {
        let game: Game = serde_json::from_value(serde_json::json!({
            "id": "g1",
            "name": "Game",
            "playtimeMinutes": 10,
            "sessionCount": 3
        }))
        .unwrap();
        fs::write(
            directory.join("games.json"),
            serde_json::to_vec_pretty(&library_document(&[game])).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn repeated_startup_reconciliation_replays_finalization_once() {
        let directory = fixture("replay");
        write_game(&directory);
        let mut journal = GamingSessionJournal::new("g1".into(), 0, "started".into());
        journal.finalization = Some(Finalization {
            duration_minutes: 3,
            uncertain: false,
            status: "completed".into(),
            targets: AggregateTargets {
                playtime_minutes: 13,
                uncertain_playtime_minutes: 0,
                session_count: 4,
                last_played: Some("finished".into()),
            },
        });
        session::write_journal(&backend(&directory), &journal).unwrap();

        assert_eq!(reconcile(&directory).unwrap(), RecoveryAction::RetryFinalization);
        assert_eq!(reconcile(&directory).unwrap(), RecoveryAction::NoJournal);

        let games = silo_core::library_write::load_games(&backend(&directory)).unwrap();
        let history = session::read_history(&backend(&directory)).unwrap();
        assert_eq!(games[0].playtime_minutes, 13);
        assert_eq!(games[0].session_count, 4);
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].duration_kind, DurationKind::Exact);

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_pinned_but_gone_session_is_committed_only_as_uncertain() {
        let directory = fixture("uncertain");
        write_game(&directory);
        let mut journal = GamingSessionJournal::new("g1".into(), 11, "started".into());
        // Outside the range Windows hands out, so reopening it reports an exit.
        journal.pin_process(u32::MAX - 1, 1, None);
        journal.checkpoint(90, "2026-11-04T10:01:30Z".into());
        session::write_journal(&backend(&directory), &journal).unwrap();

        assert_eq!(reconcile(&directory).unwrap(), RecoveryAction::FinalizeInterrupted);
        assert_eq!(reconcile(&directory).unwrap(), RecoveryAction::NoJournal);

        let games = silo_core::library_write::load_games(&backend(&directory)).unwrap();
        let history = session::read_history(&backend(&directory)).unwrap();
        assert_eq!(games[0].playtime_minutes, 10);
        assert_eq!(games[0].uncertain_playtime_minutes, 2);
        assert_eq!(games[0].session_count, 4);
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].duration_kind, DurationKind::Uncertain);

        fs::remove_dir_all(directory).unwrap();
    }
}
