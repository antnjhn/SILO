//! Play sessions: durable history, playtime totals and crash recovery.
//!
//! This is the logic that used to live in `src-tauri/src/gaming_session_*`.
//! It was already free of Tauri and of the process monitor, so it moved here
//! unchanged in behaviour and file format:
//!
//! * `sessions.json` is a list of [`HistoryRow`]s; legacy rows have no
//!   `sessionId` and are exact sessions.
//! * `gaming-session.json` is the single durable journal for the session in
//!   progress. `elapsedSeconds` is a lower bound written at a checkpoint;
//!   `measuredSeconds` is only set by a process that watched the target from
//!   pin to exit. An uncertain duration is never added to exact playtime.
//!
//! The only additions are the write lock around every read-modify-write and a
//! backend-agnostic API, so the Tauri application and the native frontend write
//! the identical format through the identical code.

use chrono::Local;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::game::Game;
use crate::library_write::{load_games, save_games, LibraryStore, GAMES_FILE};
use crate::persistence::{self, DataBackend, PersistenceError, WriteGuard, WRITE_LOCK_WAIT};

/// The in-progress session journal under the data root.
pub const JOURNAL_FILE: &str = "gaming-session.json";
/// The completed-session history under the data root.
pub const HISTORY_FILE: &str = "sessions.json";
const VERSION: u32 = 1;

/// The local RFC 3339 timestamp the application has always written.
pub fn now_rfc3339() -> String {
    Local::now().to_rfc3339()
}

/// Whether a committed duration is an exact measurement or a lower bound.
///
/// `Exact` means this process measured the target's lifetime continuously.
/// `Uncertain` means the duration was reconstructed from durable checkpoints:
/// the app was not running for an unknown part of the session, so the value is
/// a lower bound and must never be presented as exact playtime.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum DurationKind {
    #[default]
    Exact,
    Uncertain,
}

impl DurationKind {
    pub fn is_exact(&self) -> bool {
        matches!(self, DurationKind::Exact)
    }
}

/// The totals a finalization commits, captured once from a single snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AggregateTargets {
    /// Exact playtime total. Uncertain minutes are never added to this.
    pub playtime_minutes: u32,
    #[serde(default)]
    pub uncertain_playtime_minutes: u32,
    pub session_count: u32,
    pub last_played: Option<String>,
}

/// The immutable payload a journal carries once its session has ended.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Finalization {
    pub duration_minutes: u32,
    pub uncertain: bool,
    pub status: String,
    pub targets: AggregateTargets,
}

/// The single durable journal for the session in progress.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GamingSessionJournal {
    pub version: u32,
    pub session_id: String,
    pub game_id: String,
    pub launch_root_pid: u32,
    #[serde(default)]
    pub game_pid: Option<u32>,
    #[serde(default)]
    pub process_created_at: Option<String>,
    #[serde(default)]
    pub executable: Option<String>,
    pub started_at_utc: String,
    pub checkpoint_at_utc: String,
    /// Durable elapsed time at the last checkpoint: always a lower bound.
    #[serde(default)]
    pub elapsed_seconds: Option<u64>,
    /// Continuously measured elapsed time. `None` means the duration is only a
    /// lower bound, so it is not exact playtime.
    #[serde(default)]
    pub measured_seconds: Option<u64>,
    pub status: String,
    #[serde(default)]
    pub finalization: Option<Finalization>,
}

impl GamingSessionJournal {
    pub fn new(game_id: String, launch_root_pid: u32, started_at_utc: String) -> Self {
        Self {
            version: VERSION,
            session_id: Uuid::new_v4().to_string(),
            game_id,
            launch_root_pid,
            game_pid: None,
            process_created_at: None,
            executable: None,
            checkpoint_at_utc: started_at_utc.clone(),
            elapsed_seconds: None,
            measured_seconds: None,
            started_at_utc,
            status: "active".into(),
            finalization: None,
        }
    }

    /// Pin the identity of the process this session belongs to.
    pub fn pin_process(&mut self, pid: u32, creation_filetime: u64, executable: Option<String>) {
        self.game_pid = Some(pid);
        self.process_created_at = Some(creation_filetime.to_string());
        self.executable = executable;
        self.status = "active".into();
    }

    pub fn retain_uncertain(&mut self, checkpoint_at_utc: String) {
        self.checkpoint_at_utc = checkpoint_at_utc;
        self.status = "tracking_uncertain".into();
    }

    /// Record durable elapsed time for crash recovery. Does not change the status.
    pub fn checkpoint(&mut self, elapsed_seconds: u64, checkpoint_at_utc: String) {
        self.elapsed_seconds = Some(elapsed_seconds);
        self.checkpoint_at_utc = checkpoint_at_utc;
    }

    /// Record an exact, continuously measured duration.
    pub fn measure(&mut self, measured_seconds: u64) {
        self.measured_seconds = Some(measured_seconds);
    }

    pub fn duration_kind(&self) -> DurationKind {
        if self.measured_seconds.is_some() {
            DurationKind::Exact
        } else {
            DurationKind::Uncertain
        }
    }
}

/// One completed session, exactly as `sessions.json` stores it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub game_id: String,
    pub started_at: String,
    pub minutes: u32,
    /// Legacy rows omit it and are therefore exact.
    #[serde(default, skip_serializing_if = "DurationKind::is_exact")]
    pub duration_kind: DurationKind,
}

impl HistoryRow {
    pub fn exact(
        session_id: Option<String>,
        game_id: String,
        started_at: String,
        minutes: u32,
    ) -> Self {
        Self {
            session_id,
            game_id,
            started_at,
            minutes,
            duration_kind: DurationKind::Exact,
        }
    }
}

// ── journal file ────────────────────────────────────────────────────────────

pub fn write_journal(
    backend: &dyn DataBackend,
    journal: &GamingSessionJournal,
) -> Result<(), PersistenceError> {
    if journal.version != VERSION {
        return Err(PersistenceError::malformed(
            JOURNAL_FILE,
            "unsupported journal version",
        ));
    }
    persistence::write_json(backend, JOURNAL_FILE, journal)
}

/// Load the journal. Corrupt or unsupported bytes are retained under a unique
/// `.evidence` sibling rather than silently discarded.
pub fn load_journal(
    backend: &dyn DataBackend,
) -> Result<Option<GamingSessionJournal>, PersistenceError> {
    let Some(bytes) = backend.read(JOURNAL_FILE)? else {
        return Ok(None);
    };
    match serde_json::from_slice::<GamingSessionJournal>(&bytes) {
        Ok(journal) if journal.version == VERSION => Ok(Some(journal)),
        _ => {
            let evidence = format!("gaming-session.{}.evidence", Uuid::new_v4());
            backend.write(&evidence, &bytes).map_err(|error| {
                PersistenceError::io(JOURNAL_FILE, format!("preserve invalid journal: {error}"))
            })?;
            Ok(None)
        }
    }
}

// ── history file ────────────────────────────────────────────────────────────

pub fn read_history(backend: &dyn DataBackend) -> Result<Vec<HistoryRow>, PersistenceError> {
    match backend.read(HISTORY_FILE)? {
        Some(bytes) => persistence::parse_json(HISTORY_FILE, &bytes),
        None => Ok(Vec::new()),
    }
}

pub fn write_history(
    backend: &dyn DataBackend,
    history: &[HistoryRow],
) -> Result<(), PersistenceError> {
    persistence::write_json(backend, HISTORY_FILE, &history)
}

/// Insert or replace one row by session id. A row without an id (the legacy
/// shape) is appended, exactly as before.
pub fn upsert_history(history: &mut Vec<HistoryRow>, row: HistoryRow) {
    if let Some(session_id) = row.session_id.as_deref() {
        if let Some(existing) = history
            .iter_mut()
            .find(|entry| entry.session_id.as_deref() == Some(session_id))
        {
            *existing = row;
            return;
        }
    }
    history.push(row);
}

// ── completed sessions ──────────────────────────────────────────────────────

/// One session that ended normally, ready to commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedSession {
    /// Present for new sessions; makes a retried commit idempotent.
    pub session_id: Option<String>,
    pub game_id: String,
    pub started_at: String,
    /// The moment the session ended, stored as `lastPlayed`.
    pub ended_at: Option<String>,
    pub minutes: u32,
    pub duration_kind: DurationKind,
}

/// Commit playtime, session count and one history row for a completed session.
///
/// Returns the stored game record, or `None` when the game is no longer in the
/// library (the history row is still written, matching the old behaviour).
/// A repeated commit of the same session id changes nothing.
pub fn record_completed_session(
    backend: &dyn DataBackend,
    completed: &CompletedSession,
) -> Result<Option<Game>, PersistenceError> {
    let _guard = lock(backend)?;

    let mut history = read_history(backend)?;
    if let Some(session_id) = completed.session_id.as_deref() {
        if history
            .iter()
            .any(|row| row.session_id.as_deref() == Some(session_id))
        {
            return Ok(load_games(backend)?
                .into_iter()
                .find(|game| game.id == completed.game_id));
        }
    }

    let mut games = load_games(backend)?;
    let updated = games
        .iter_mut()
        .find(|game| game.id == completed.game_id)
        .map(|game| {
            match completed.duration_kind {
                DurationKind::Exact => {
                    game.playtime_minutes = game.playtime_minutes.saturating_add(completed.minutes);
                }
                DurationKind::Uncertain => {
                    game.uncertain_playtime_minutes = game
                        .uncertain_playtime_minutes
                        .saturating_add(completed.minutes);
                }
            }
            game.session_count = game.session_count.saturating_add(1);
            game.last_played = completed
                .ended_at
                .clone()
                .or_else(|| Some(completed.started_at.clone()));
            game.clone()
        });
    if updated.is_some() {
        save_games(backend, &games)?;
    }

    upsert_history(
        &mut history,
        HistoryRow {
            session_id: completed.session_id.clone(),
            game_id: completed.game_id.clone(),
            started_at: completed.started_at.clone(),
            minutes: completed.minutes,
            duration_kind: completed.duration_kind,
        },
    );
    write_history(backend, &history)?;
    Ok(updated)
}

/// Commit a session that was journalled while it ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionFinish {
    pub session_id: String,
    pub minutes: u32,
    /// True when part of the session was not observed continuously.
    pub uncertain: bool,
    pub ended_at: String,
}

/// Finish a journalled session: write the immutable finalization, then history,
/// then the game totals, then clear the journal.
///
/// The journal's session id makes every stage idempotent, so a crash at any
/// point can be retried without double-counting.
pub fn finish_session(
    backend: &dyn DataBackend,
    finish: &SessionFinish,
) -> Result<Option<Game>, PersistenceError> {
    let _guard = lock(backend)?;
    let Some(mut journal) = load_journal(backend)? else {
        return Ok(None);
    };
    if journal.session_id != finish.session_id {
        return Ok(None);
    }

    if journal.finalization.is_none() {
        let games = load_games(backend)?;
        let Some(game) = games.iter().find(|game| game.id == journal.game_id) else {
            return Err(PersistenceError::malformed(
                GAMES_FILE,
                "the game this session belongs to is not in the library",
            ));
        };
        let exact = if finish.uncertain { 0 } else { finish.minutes };
        let uncertain = if finish.uncertain { finish.minutes } else { 0 };
        journal.finalization = Some(Finalization {
            duration_minutes: finish.minutes,
            uncertain: finish.uncertain,
            status: if finish.uncertain {
                "recovered_uncertain".into()
            } else {
                "completed".into()
            },
            targets: AggregateTargets {
                playtime_minutes: game.playtime_minutes.saturating_add(exact),
                uncertain_playtime_minutes: game
                    .uncertain_playtime_minutes
                    .saturating_add(uncertain),
                session_count: game.session_count.saturating_add(1),
                last_played: Some(finish.ended_at.clone()),
            },
        });
    }

    let row = history_row_for(&journal)?;
    finalize_locked(backend, &mut journal, row, &mut |_| Ok(()))?;

    Ok(load_games(backend)?
        .into_iter()
        .find(|game| game.id == journal.game_id))
}

/// Snapshot the journal so a crashed run can be replayed.
pub fn start_session(
    backend: &dyn DataBackend,
    journal: &GamingSessionJournal,
) -> Result<(), PersistenceError> {
    write_journal(backend, journal)
}

/// Durably record the elapsed lower bound for a live session.
///
/// Returns false when the journal is gone or belongs to another session, so a
/// checkpoint racing a committed session can never recreate the journal.
pub fn checkpoint_session(
    backend: &dyn DataBackend,
    session_id: &str,
    elapsed_seconds: u64,
) -> Result<bool, PersistenceError> {
    let _guard = lock(backend)?;
    let Some(mut journal) = load_journal(backend)? else {
        return Ok(false);
    };
    if journal.session_id != session_id || journal.finalization.is_some() {
        return Ok(false);
    }
    journal.checkpoint(elapsed_seconds, now_rfc3339());
    write_journal(backend, &journal)?;
    Ok(true)
}

// ── recovery ────────────────────────────────────────────────────────────────

/// What the OS says about the journal's pinned process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryObservation {
    Running,
    Exited,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryAction {
    NoJournal,
    KeepRunning,
    PreserveExitedUnresolved,
    PreserveUncertain,
    RetryFinalization,
    /// Definite exit with a durable checkpoint: commit once, conservatively.
    FinalizeInterrupted,
}

/// Decide recovery only from an identity-validated observation.
pub fn recovery_action(
    journal: &GamingSessionJournal,
    observation: RecoveryObservation,
) -> RecoveryAction {
    if journal.finalization.is_some() {
        return RecoveryAction::RetryFinalization;
    }
    if journal.game_pid.is_none() || journal.process_created_at.is_none() {
        return RecoveryAction::PreserveUncertain;
    }
    match observation {
        RecoveryObservation::Running => RecoveryAction::KeepRunning,
        RecoveryObservation::Exited if journal.elapsed_seconds.is_some() => {
            RecoveryAction::FinalizeInterrupted
        }
        RecoveryObservation::Exited => RecoveryAction::PreserveExitedUnresolved,
        RecoveryObservation::Unknown => RecoveryAction::PreserveUncertain,
    }
}

/// Apply startup recovery for the journal, given what the caller observed about
/// the pinned process. This is the whole rule set the Tauri application used.
pub fn recover(
    backend: &dyn DataBackend,
    observation: RecoveryObservation,
) -> Result<RecoveryAction, PersistenceError> {
    let _guard = lock(backend)?;
    let Some(mut journal) = load_journal(backend)? else {
        return Ok(RecoveryAction::NoJournal);
    };
    let action = recovery_action(&journal, observation);
    match action {
        RecoveryAction::NoJournal | RecoveryAction::KeepRunning => {}
        RecoveryAction::PreserveExitedUnresolved => {
            journal.status = "interrupted_exit_unresolved".into();
            write_journal(backend, &journal)?;
        }
        RecoveryAction::PreserveUncertain => {
            journal.retain_uncertain(now_rfc3339());
            write_journal(backend, &journal)?;
        }
        RecoveryAction::FinalizeInterrupted => {
            // A definite exit plus a durable checkpoint: commit once, marked
            // uncertain. The checkpoint is a lower bound, so it never enters the
            // exact playtime total. No exit timestamp is invented.
            let elapsed = journal.elapsed_seconds.ok_or_else(|| {
                PersistenceError::malformed(JOURNAL_FILE, "missing elapsed checkpoint")
            })?;
            let minutes = elapsed.div_ceil(60).min(u32::MAX as u64) as u32;
            let games = load_games(backend)?;
            let game = games
                .iter()
                .find(|game| game.id == journal.game_id)
                .ok_or_else(|| {
                    PersistenceError::malformed(GAMES_FILE, "game not found in games.json")
                })?;
            journal.finalization = Some(Finalization {
                duration_minutes: minutes,
                uncertain: true,
                status: "recovered_uncertain".into(),
                targets: AggregateTargets {
                    playtime_minutes: game.playtime_minutes,
                    uncertain_playtime_minutes: game
                        .uncertain_playtime_minutes
                        .saturating_add(minutes),
                    session_count: game.session_count.saturating_add(1),
                    last_played: Some(journal.checkpoint_at_utc.clone()),
                },
            });
            let row = history_row_for(&journal)?;
            finalize_locked(backend, &mut journal, row, &mut |_| Ok(()))?;
        }
        RecoveryAction::RetryFinalization => {
            let row = history_row_for(&journal)?;
            finalize_locked(backend, &mut journal, row, &mut |_| Ok(()))?;
        }
    }
    Ok(action)
}

// ── commit ──────────────────────────────────────────────────────────────────

/// The point each durable stage of a finalization is reached, in order. Exposed
/// so a test can simulate a crash after any one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitStage {
    Journal,
    History,
    Games,
    Cleared,
}

/// Finalize one journal under the write lock.
pub fn finalize(
    backend: &dyn DataBackend,
    journal: &mut GamingSessionJournal,
    row: HistoryRow,
) -> Result<(), PersistenceError> {
    let _guard = lock(backend)?;
    finalize_locked(backend, journal, row, &mut |_| Ok(()))
}

/// [`finalize`] with a hook after each durable stage, for crash tests.
pub fn finalize_with_boundary(
    backend: &dyn DataBackend,
    journal: &mut GamingSessionJournal,
    row: HistoryRow,
    boundary: &mut dyn FnMut(CommitStage) -> Result<(), PersistenceError>,
) -> Result<(), PersistenceError> {
    let _guard = lock(backend)?;
    finalize_locked(backend, journal, row, boundary)
}

fn finalize_locked(
    backend: &dyn DataBackend,
    journal: &mut GamingSessionJournal,
    row: HistoryRow,
    boundary: &mut dyn FnMut(CommitStage) -> Result<(), PersistenceError>,
) -> Result<(), PersistenceError> {
    if row.session_id.as_deref() != Some(journal.session_id.as_str()) {
        return Err(PersistenceError::malformed(
            HISTORY_FILE,
            "history row session ID does not match journal",
        ));
    }
    let Some(finalization) = journal.finalization.clone() else {
        return Err(PersistenceError::malformed(
            JOURNAL_FILE,
            "finalization payload must be persisted before commit",
        ));
    };
    journal.status = finalization.status.clone();
    write_journal(backend, journal)?;
    boundary(CommitStage::Journal)?;

    let mut history = read_history(backend)?;
    upsert_history(&mut history, row);
    write_history(backend, &history)?;
    boundary(CommitStage::History)?;

    let mut games = load_games(backend)?;
    let game = games
        .iter_mut()
        .find(|game| game.id == journal.game_id)
        .ok_or_else(|| PersistenceError::malformed(GAMES_FILE, "game not found in games.json"))?;
    game.playtime_minutes = finalization.targets.playtime_minutes;
    game.uncertain_playtime_minutes = finalization.targets.uncertain_playtime_minutes;
    game.session_count = finalization.targets.session_count;
    game.last_played
        .clone_from(&finalization.targets.last_played);
    save_games(backend, &games)?;
    boundary(CommitStage::Games)?;

    // Clearing only follows both durable writes. Failure leaves replay evidence.
    backend.remove(JOURNAL_FILE)?;
    boundary(CommitStage::Cleared)?;
    Ok(())
}

fn history_row_for(journal: &GamingSessionJournal) -> Result<HistoryRow, PersistenceError> {
    let finalization = journal
        .finalization
        .as_ref()
        .ok_or_else(|| PersistenceError::malformed(JOURNAL_FILE, "missing finalization payload"))?;
    Ok(HistoryRow {
        session_id: Some(journal.session_id.clone()),
        game_id: journal.game_id.clone(),
        started_at: journal.started_at_utc.clone(),
        minutes: finalization.duration_minutes,
        duration_kind: if finalization.uncertain {
            DurationKind::Uncertain
        } else {
            DurationKind::Exact
        },
    })
}

fn lock(backend: &dyn DataBackend) -> Result<Box<dyn WriteGuard + '_>, PersistenceError> {
    backend.lock(WRITE_LOCK_WAIT)
}

/// Convenience for adapters that only need a library writer.
pub fn library<'a>(backend: &'a dyn DataBackend) -> LibraryStore<'a> {
    LibraryStore::new(backend)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::library_document;
    use crate::persistence::MemoryBackend;

    fn seeded() -> MemoryBackend {
        let backend = MemoryBackend::new();
        let game: Game = serde_json::from_value(serde_json::json!({
            "id": "g1",
            "name": "Example",
            "playtimeMinutes": 10,
            "uncertainPlaytimeMinutes": 0,
            "sessionCount": 2
        }))
        .unwrap();
        backend.put(
            GAMES_FILE,
            serde_json::to_vec_pretty(&library_document(&[game])).unwrap(),
        );
        backend
    }

    fn finalization(minutes: u32, uncertain: bool) -> Finalization {
        Finalization {
            duration_minutes: minutes,
            uncertain,
            status: if uncertain {
                "recovered_uncertain".into()
            } else {
                "completed".into()
            },
            targets: AggregateTargets {
                playtime_minutes: 19,
                uncertain_playtime_minutes: if uncertain { minutes } else { 0 },
                session_count: 3,
                last_played: Some("2026-11-04T10:04:00Z".into()),
            },
        }
    }

    fn journal_with(finalization: Finalization) -> GamingSessionJournal {
        let mut journal = GamingSessionJournal::new("g1".into(), 42, "started".into());
        journal.finalization = Some(finalization);
        journal
    }

    fn row(journal: &GamingSessionJournal, minutes: u32, kind: DurationKind) -> HistoryRow {
        HistoryRow {
            session_id: Some(journal.session_id.clone()),
            game_id: "g1".into(),
            started_at: journal.started_at_utc.clone(),
            minutes,
            duration_kind: kind,
        }
    }

    #[test]
    fn replay_after_each_commit_stage_deduplicates_and_assigns_targets() {
        for fail_at in [
            CommitStage::Journal,
            CommitStage::History,
            CommitStage::Games,
        ] {
            let backend = seeded();
            let mut journal = journal_with(finalization(4, true));
            write_journal(&backend, &journal).unwrap();
            let history_row = row(&journal, 4, DurationKind::Uncertain);

            assert!(finalize_with_boundary(
                &backend,
                &mut journal,
                history_row.clone(),
                &mut |stage| if stage == fail_at {
                    Err(PersistenceError::io("test", "simulated crash"))
                } else {
                    Ok(())
                }
            )
            .is_err());

            let mut recovered = load_journal(&backend).unwrap().expect("journal retained");
            finalize(&backend, &mut recovered, history_row.clone()).unwrap();

            assert_eq!(read_history(&backend).unwrap(), vec![history_row]);
            let game = load_games(&backend).unwrap().remove(0);
            assert_eq!(game.playtime_minutes, 19);
            assert_eq!(game.uncertain_playtime_minutes, 4);
            assert_eq!(game.session_count, 3);
            assert_eq!(game.name, "Example");
            assert!(!backend.contains(JOURNAL_FILE));
        }
    }

    #[test]
    fn crash_after_clearing_keeps_the_committed_files_consistent() {
        let backend = seeded();
        let mut journal = journal_with(finalization(4, false));
        write_journal(&backend, &journal).unwrap();
        let history_row = row(&journal, 4, DurationKind::Exact);

        assert!(finalize_with_boundary(
            &backend,
            &mut journal,
            history_row.clone(),
            &mut |stage| if stage == CommitStage::Cleared {
                Err(PersistenceError::io("test", "simulated crash"))
            } else {
                Ok(())
            }
        )
        .is_err());

        assert!(load_journal(&backend).unwrap().is_none());
        assert_eq!(read_history(&backend).unwrap(), vec![history_row]);
        assert_eq!(load_games(&backend).unwrap()[0].playtime_minutes, 19);
    }

    #[test]
    fn an_uncertain_session_never_inflates_exact_playtime() {
        let backend = seeded();
        let mut journal = journal_with(finalization(4, true));
        write_journal(&backend, &journal).unwrap();
        let history_row = row(&journal, 4, DurationKind::Uncertain);
        finalize(&backend, &mut journal, history_row).unwrap();

        let game = load_games(&backend).unwrap().remove(0);
        assert_eq!(game.playtime_minutes, 19);
        assert_eq!(game.uncertain_playtime_minutes, 4);
        let history = read_history(&backend).unwrap();
        assert_eq!(history[0].duration_kind, DurationKind::Uncertain);
        assert!(String::from_utf8(backend.get(GAMES_FILE).unwrap())
            .unwrap()
            .contains("\"uncertainPlaytimeMinutes\": 4"));
    }

    #[test]
    fn a_completed_session_updates_playtime_history_and_totals() {
        let backend = seeded();
        let completed = CompletedSession {
            session_id: Some("s1".into()),
            game_id: "g1".into(),
            started_at: "2026-11-04T10:00:00Z".into(),
            ended_at: Some("2026-11-04T10:02:00Z".into()),
            minutes: 2,
            duration_kind: DurationKind::Exact,
        };

        let game = record_completed_session(&backend, &completed)
            .unwrap()
            .expect("game exists");
        assert_eq!(game.playtime_minutes, 12);
        assert_eq!(game.session_count, 3);
        assert_eq!(game.last_played.as_deref(), Some("2026-11-04T10:02:00Z"));

        let history = read_history(&backend).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].session_id.as_deref(), Some("s1"));
        assert_eq!(history[0].minutes, 2);

        // A retried commit of the same session id changes nothing.
        record_completed_session(&backend, &completed).unwrap();
        assert_eq!(load_games(&backend).unwrap()[0].playtime_minutes, 12);
        assert_eq!(read_history(&backend).unwrap().len(), 1);
    }

    #[test]
    fn an_uncertain_completed_session_goes_to_the_uncertain_bucket() {
        let backend = seeded();
        record_completed_session(
            &backend,
            &CompletedSession {
                session_id: Some("s2".into()),
                game_id: "g1".into(),
                started_at: "start".into(),
                ended_at: None,
                minutes: 5,
                duration_kind: DurationKind::Uncertain,
            },
        )
        .unwrap();
        let game = load_games(&backend).unwrap().remove(0);
        assert_eq!(game.playtime_minutes, 10);
        assert_eq!(game.uncertain_playtime_minutes, 5);
        assert_eq!(game.session_count, 3);
    }

    #[test]
    fn a_missing_history_is_created_and_legacy_rows_stay_readable() {
        let backend = seeded();
        assert!(read_history(&backend).unwrap().is_empty());

        backend.put(
            HISTORY_FILE,
            r#"[{"gameId":"g1","startedAt":"old","minutes":7}]"#,
        );
        let history = read_history(&backend).unwrap();
        assert_eq!(history[0].session_id, None);
        assert_eq!(history[0].duration_kind, DurationKind::Exact);
    }

    #[test]
    fn a_journalled_session_finishes_once_with_exact_minutes() {
        let backend = seeded();
        let started = now_rfc3339();
        let mut journal = GamingSessionJournal::new("g1".into(), 42, started.clone());
        journal.pin_process(42, 1000, None);
        write_journal(&backend, &journal).unwrap();

        let finish = SessionFinish {
            session_id: journal.session_id.clone(),
            minutes: 3,
            uncertain: false,
            ended_at: "2026-11-04T10:03:00Z".into(),
        };
        let game = finish_session(&backend, &finish).unwrap().expect("updated");
        assert_eq!(game.playtime_minutes, 13);
        assert_eq!(game.session_count, 3);
        assert!(!backend.contains(JOURNAL_FILE));

        // A duplicate finish has no journal left to act on.
        assert!(finish_session(&backend, &finish).unwrap().is_none());
        assert_eq!(read_history(&backend).unwrap().len(), 1);
        assert_eq!(load_games(&backend).unwrap()[0].playtime_minutes, 13);
    }

    #[test]
    fn finishing_a_foreign_session_leaves_the_journal_alone() {
        let backend = seeded();
        let mut journal = GamingSessionJournal::new("g1".into(), 42, "started".into());
        journal.pin_process(42, 1000, None);
        write_journal(&backend, &journal).unwrap();

        assert!(finish_session(
            &backend,
            &SessionFinish {
                session_id: "other".into(),
                minutes: 1,
                uncertain: false,
                ended_at: "end".into(),
            }
        )
        .unwrap()
        .is_none());
        assert!(load_journal(&backend).unwrap().is_some());
        assert!(read_history(&backend).unwrap().is_empty());
    }

    #[test]
    fn checkpoints_only_apply_to_a_live_matching_journal() {
        let backend = seeded();
        let mut journal = GamingSessionJournal::new("g1".into(), 42, "started".into());
        journal.pin_process(42, 1000, None);
        write_journal(&backend, &journal).unwrap();

        assert!(checkpoint_session(&backend, &journal.session_id, 30).unwrap());
        assert_eq!(
            load_journal(&backend).unwrap().unwrap().elapsed_seconds,
            Some(30)
        );
        assert!(!checkpoint_session(&backend, "other", 60).unwrap());
        assert_eq!(
            load_journal(&backend).unwrap().unwrap().elapsed_seconds,
            Some(30)
        );

        backend.remove(JOURNAL_FILE).unwrap();
        assert!(
            !checkpoint_session(&backend, &journal.session_id, 90).unwrap(),
            "a checkpoint cannot recreate a cleared journal"
        );
        assert!(!backend.contains(JOURNAL_FILE));
    }

    #[test]
    fn invalid_journal_bytes_are_preserved_as_evidence() {
        let backend = seeded();
        backend.put(JOURNAL_FILE, "not json");
        assert!(load_journal(&backend).unwrap().is_none());
        assert_eq!(backend.get(JOURNAL_FILE).unwrap(), b"not json");
        assert!(
            backend
                .names()
                .iter()
                .any(|name| { name.starts_with("gaming-session.") && name.ends_with(".evidence") }),
            "invalid bytes are preserved under an evidence name"
        );
    }

    #[test]
    fn recovery_preserves_running_unresolved_and_uncertain_journals() {
        let mut journal = GamingSessionJournal::new("g1".into(), 42, "start".into());
        assert_eq!(
            recovery_action(&journal, RecoveryObservation::Exited),
            RecoveryAction::PreserveUncertain
        );
        journal.pin_process(70, 700, None);
        assert_eq!(
            recovery_action(&journal, RecoveryObservation::Running),
            RecoveryAction::KeepRunning
        );
        assert_eq!(
            recovery_action(&journal, RecoveryObservation::Exited),
            RecoveryAction::PreserveExitedUnresolved
        );
        assert_eq!(
            recovery_action(&journal, RecoveryObservation::Unknown),
            RecoveryAction::PreserveUncertain
        );
        journal.finalization = Some(finalization(2, false));
        assert_eq!(
            recovery_action(&journal, RecoveryObservation::Unknown),
            RecoveryAction::RetryFinalization,
            "already committed targets replay regardless of PID state"
        );
    }

    #[test]
    fn startup_recovery_commits_an_interrupted_session_only_once_and_only_uncertain() {
        let backend = seeded();
        let mut journal = GamingSessionJournal::new("g1".into(), 11, "started".into());
        journal.pin_process(999_999, 1, None);
        journal.checkpoint(90, "2026-11-04T10:01:30Z".into());
        write_journal(&backend, &journal).unwrap();

        assert_eq!(
            recover(&backend, RecoveryObservation::Exited).unwrap(),
            RecoveryAction::FinalizeInterrupted
        );
        assert_eq!(
            recover(&backend, RecoveryObservation::Exited).unwrap(),
            RecoveryAction::NoJournal
        );

        let game = load_games(&backend).unwrap().remove(0);
        assert_eq!(game.playtime_minutes, 10);
        assert_eq!(game.uncertain_playtime_minutes, 2);
        assert_eq!(game.session_count, 3);
        let history = read_history(&backend).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].duration_kind, DurationKind::Uncertain);
    }

    #[test]
    fn an_exited_session_without_a_checkpoint_is_preserved_as_unresolved() {
        let backend = seeded();
        let mut journal = GamingSessionJournal::new("g1".into(), 11, "started".into());
        journal.pin_process(999_999, 1, None);
        write_journal(&backend, &journal).unwrap();

        assert_eq!(
            recover(&backend, RecoveryObservation::Exited).unwrap(),
            RecoveryAction::PreserveExitedUnresolved
        );
        let stored = load_journal(&backend).unwrap().unwrap();
        assert_eq!(stored.status, "interrupted_exit_unresolved");
        assert!(read_history(&backend).unwrap().is_empty());
        assert_eq!(load_games(&backend).unwrap()[0].playtime_minutes, 10);
    }

    #[test]
    fn a_running_session_is_left_untouched_for_reattachment() {
        let backend = seeded();
        let mut journal = GamingSessionJournal::new("g1".into(), 11, "started".into());
        journal.pin_process(1234, 5, Some("game.exe".into()));
        journal.checkpoint(30, "checkpoint".into());
        write_journal(&backend, &journal).unwrap();

        assert_eq!(
            recover(&backend, RecoveryObservation::Running).unwrap(),
            RecoveryAction::KeepRunning
        );
        assert_eq!(load_journal(&backend).unwrap().unwrap(), journal);
    }

    #[test]
    fn a_retryable_finalization_replays_once_and_deduplicates_history() {
        let backend = seeded();
        let journal = journal_with(finalization(3, false));
        write_journal(&backend, &journal).unwrap();

        assert_eq!(
            recover(&backend, RecoveryObservation::Unknown).unwrap(),
            RecoveryAction::RetryFinalization
        );
        assert_eq!(
            recover(&backend, RecoveryObservation::Unknown).unwrap(),
            RecoveryAction::NoJournal
        );
        assert_eq!(read_history(&backend).unwrap().len(), 1);
        assert_eq!(load_games(&backend).unwrap()[0].playtime_minutes, 19);
    }

    #[test]
    fn a_corrupt_history_blocks_a_commit_instead_of_erasing_it() {
        let backend = seeded();
        backend.put(HISTORY_FILE, "{ broken");
        let result = record_completed_session(
            &backend,
            &CompletedSession {
                session_id: None,
                game_id: "g1".into(),
                started_at: "start".into(),
                ended_at: None,
                minutes: 1,
                duration_kind: DurationKind::Exact,
            },
        );
        assert!(result.is_err());
        assert_eq!(backend.get(HISTORY_FILE).unwrap(), b"{ broken");
        assert_eq!(load_games(&backend).unwrap()[0].playtime_minutes, 10);
    }

    #[test]
    fn the_journal_keeps_the_exact_measurement_apart_from_the_checkpoint() {
        let mut journal = GamingSessionJournal::new("g1".into(), 42, "start".into());
        journal.checkpoint(30, "later".into());
        assert_eq!(journal.elapsed_seconds, Some(30));
        assert_eq!(journal.measured_seconds, None);
        assert_eq!(journal.duration_kind(), DurationKind::Uncertain);
        journal.measure(42);
        assert_eq!(journal.duration_kind(), DurationKind::Exact);
    }

    #[test]
    fn legacy_aggregate_targets_load_without_the_uncertain_bucket() {
        let targets: AggregateTargets =
            serde_json::from_str(r#"{"playtimeMinutes":10,"sessionCount":2,"lastPlayed":null}"#)
                .unwrap();
        assert_eq!(targets.playtime_minutes, 10);
        assert_eq!(targets.uncertain_playtime_minutes, 0);
        assert_eq!(targets.session_count, 2);
    }
}
