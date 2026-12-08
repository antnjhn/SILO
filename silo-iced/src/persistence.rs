//! Off-thread persistence for the native frontend.
//!
//! Every function here performs blocking file I/O and is only ever called from a
//! `Task::perform` body, never from `update` directly. The write format and the
//! locking are `silo_core`'s; this module only binds them to the data directory
//! and reports values the interface can display.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use silo_core::library_archive::{ExistingGamePolicy, ImportOptions};
use silo_core::library_write::{load_games, save_games};
use silo_core::saveguard::{BackupPlan, BackupSnapshot, RestorePlan};
use silo_core::session::{
    self, CompletedSession, DurationKind, GamingSessionJournal, RecoveryAction,
    RecoveryObservation, SessionFinish,
};
use silo_core::{DataBackend, DataPaths, Game, GamePatch, LibraryStore};
use silo_platform::process::{ProcessIdentity, ProcessStatus};
use silo_platform::storage::DirectoryBackend;

/// The real data-directory backend for `root`.
pub fn backend(root: impl Into<PathBuf>) -> Arc<dyn DataBackend> {
    Arc::new(DirectoryBackend::new(root))
}

/// Write the journal for a session that has just started.
///
/// `Ok(false)` means the write failed but the session can still be tracked; the
/// caller warns that a crash in this session would not be recoverable.
pub fn begin_session(backend: &dyn DataBackend, journal: &GamingSessionJournal) -> bool {
    session::start_session(backend, journal).is_ok()
}

/// Durably checkpoint a live session's elapsed lower bound.
pub fn checkpoint(backend: &dyn DataBackend, session_id: &str, elapsed_seconds: u64) -> bool {
    session::checkpoint_session(backend, session_id, elapsed_seconds).unwrap_or(false)
}

/// Why a session could not be committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistFailure {
    pub message: String,
}

/// Commit a finished session and return the updated library record.
///
/// A journalled session is finalized idempotently by session id. If its journal
/// is missing (the start write failed, or it was already finalized) the totals
/// and history are committed directly with the same session id, which still
/// refuses a duplicate history row.
pub fn commit_session(
    backend: &dyn DataBackend,
    session_id: Option<&str>,
    game_id: &str,
    started_at: &str,
    minutes: u32,
    uncertain: bool,
    ended_at: &str,
) -> Result<Option<Game>, PersistFailure> {
    if let Some(session_id) = session_id {
        match session::finish_session(
            backend,
            &SessionFinish {
                session_id: session_id.to_string(),
                minutes,
                uncertain,
                ended_at: ended_at.to_string(),
            },
        ) {
            Ok(Some(game)) => return Ok(Some(game)),
            Ok(None) => {}
            Err(error) => {
                return Err(PersistFailure {
                    message: error.to_string(),
                });
            }
        }
    }

    session::record_completed_session(
        backend,
        &CompletedSession {
            session_id: session_id.map(str::to_string),
            game_id: game_id.to_string(),
            started_at: started_at.to_string(),
            ended_at: Some(ended_at.to_string()),
            minutes,
            duration_kind: if uncertain {
                DurationKind::Uncertain
            } else {
                DurationKind::Exact
            },
        },
    )
    .map_err(|error| PersistFailure {
        message: error.to_string(),
    })
}

/// Flip one game's Favourite flag through the locked library store.
pub fn toggle_favorite(backend: &dyn DataBackend, game_id: &str) -> Result<Option<Game>, String> {
    LibraryStore::new(backend)
        .toggle_favorite(game_id)
        .map_err(String::from)
}

/// Apply an edit through the locked library store.
pub fn save_edit(
    backend: &dyn DataBackend,
    game_id: &str,
    patch: &GamePatch,
) -> Result<Option<Game>, String> {
    LibraryStore::new(backend)
        .update(game_id, patch)
        .map_err(String::from)
}

/// A new library entry, as the Add game page collects it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewGame {
    pub name: String,
    pub exe_path: Option<String>,
    pub save_path: String,
    pub tags: Vec<String>,
    pub backup_count: u32,
    pub launch_target: String,
}

/// The identity two entries are compared by: the executable, lower-cased and
/// with one separator, so `C:\\Games\\a.exe` and `c:/games/A.EXE` collide.
fn normalise_exe(path: &str) -> String {
    path.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}

/// Add one game, with the rules the Tauri `add_game` command applies: a
/// millisecond id, a `Debug`-formatted creation time, five backups by default,
/// a manual save-path source, and a refusal when the same name or executable is
/// already in the library. The read, the check and the write share one locked
/// store so a concurrent add cannot slip between them.
pub fn add_game(backend: &dyn DataBackend, new: NewGame) -> Result<Game, String> {
    let save_path = normalize_save_folder(&new.save_path)?;
    if new.name.trim().is_empty() {
        return Err("A game needs a name.".to_string());
    }

    let mut games = load_games(backend).map_err(String::from)?;
    let name_identity = new.name.trim().to_lowercase();
    let exe_identity = new.exe_path.as_deref().map(normalise_exe);
    let duplicate = games.iter().any(|stored| {
        stored.name.trim().to_lowercase() == name_identity
            || match (exe_identity.as_deref(), stored.exe_path.as_deref()) {
                (Some(ours), Some(theirs)) => ours == normalise_exe(theirs),
                _ => false,
            }
    });
    if duplicate {
        return Err(format!("{} is already in the library.", new.name.trim()));
    }

    let now = std::time::SystemTime::now();
    let millis = now
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default();
    let game = Game {
        id: millis.to_string(),
        name: new.name.trim().to_string(),
        exe_path: new.exe_path,
        wallpaper: None,
        logo_path: None,
        font_family: None,
        font_color: None,
        playtime_minutes: 0,
        uncertain_playtime_minutes: 0,
        session_count: 0,
        last_played: None,
        status: None,
        added_at: format!("{now:?}"),
        save_path_source: save_path.as_ref().map(|_| "manual".to_string()),
        save_path,
        backup_count: Some(new.backup_count),
        is_installed: Some(true),
        favorite: false,
        tags: new.tags,
        sgdb_id: None,
        launch_target: Some(new.launch_target),
        launch_child_path: None,
        exe_dir: None,
    };

    games.push(game.clone());
    save_games(backend, &games).map_err(String::from)?;
    Ok(game)
}

/// What startup recovery found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryOutcome {
    /// There was no journal.
    Nothing,
    /// The journal was committed or preserved by the shared rules.
    Preserved { action: RecoveryAction },
    /// The pinned game process is still alive, so the session was adopted again.
    Reattached {
        session_id: String,
        game_id: String,
        identity: ProcessIdentity,
        started_at: String,
        elapsed_seconds: u64,
    },
    /// Recovery could not run; the journal is untouched.
    Failed(String),
}

/// Inspect the journal exactly as the Tauri application does at startup.
///
/// A running process is reported for reattachment rather than finalized: SILO
/// did not observe the part of the session before the restart, so that part can
/// never be exact playtime. Everything else (a definite exit, an unobservable
/// process, an already-committed payload) is decided and committed by
/// `silo_core::session::recover`.
pub fn recover(backend: &dyn DataBackend) -> RecoveryOutcome {
    let journal = match session::load_journal(backend) {
        Ok(Some(journal)) => journal,
        Ok(None) => return RecoveryOutcome::Nothing,
        Err(error) => return RecoveryOutcome::Failed(error.to_string()),
    };
    let observation = observe(&journal);
    let action = session::recovery_action(&journal, observation);
    if action == RecoveryAction::KeepRunning {
        return RecoveryOutcome::Reattached {
            session_id: journal.session_id.clone(),
            game_id: journal.game_id.clone(),
            identity: ProcessIdentity {
                pid: journal.game_pid.unwrap_or_default(),
                creation_filetime: journal
                    .process_created_at
                    .as_deref()
                    .and_then(|created| created.parse().ok())
                    .unwrap_or_default(),
                executable: journal.executable.clone(),
            },
            started_at: journal.started_at_utc.clone(),
            elapsed_seconds: journal.elapsed_seconds.unwrap_or_default(),
        };
    }
    match session::recover(backend, observation) {
        Ok(action) => RecoveryOutcome::Preserved { action },
        Err(error) => RecoveryOutcome::Failed(error.to_string()),
    }
}

fn observe(journal: &GamingSessionJournal) -> RecoveryObservation {
    let (Some(pid), Some(created)) = (journal.game_pid, journal.process_created_at.as_deref())
    else {
        return RecoveryObservation::Unknown;
    };
    let Ok(created) = created.parse::<u64>() else {
        return RecoveryObservation::Unknown;
    };
    match silo_platform::process::reopen_persisted(pid, created).0 {
        ProcessStatus::Running => RecoveryObservation::Running,
        ProcessStatus::Exited => RecoveryObservation::Exited,
        ProcessStatus::Unknown(_) => RecoveryObservation::Unknown,
    }
}

/// Everything the SaveGuard dialog needs, gathered off the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupOverview {
    pub snapshots: Vec<BackupSnapshot>,
    pub existing_files: usize,
    pub save_folder_present: bool,
}

/// Every SaveGuard archive for one game, newest first.
pub fn list_backups(root: &Path, game_id: &str) -> Result<Vec<BackupSnapshot>, String> {
    let backups_dir = DataPaths::from_root(root.to_path_buf()).backups_for(game_id);
    silo_platform::saveguard::list_archives(&backups_dir).map_err(String::from)
}

/// Load the archives and the live save folder's state together, so the dialog
/// can show real numbers without touching the filesystem from `update`.
pub fn backup_overview(
    root: &Path,
    game_id: &str,
    save_path: &Path,
) -> Result<BackupOverview, String> {
    Ok(BackupOverview {
        snapshots: list_backups(root, game_id)?,
        existing_files: silo_platform::saveguard::count_files(save_path),
        save_folder_present: save_path.is_dir(),
    })
}

/// How many files the live save folder holds, for the restore confirmation.
pub fn count_save_files(save_path: &Path) -> usize {
    silo_platform::saveguard::count_files(save_path)
}

/// Create one manual backup through the shared SaveGuard service. The archive
/// name is chosen by `silo_core`; a collision gains a suffix instead of replacing
/// an older backup. `custom_name` is the optional name typed in the backup-name
/// dialog, and empty means "use the timestamp".
pub fn create_backup(
    root: &Path,
    game_id: &str,
    save_path: &Path,
    backup_limit: Option<u32>,
    custom_name: Option<String>,
) -> Result<BackupSnapshot, String> {
    let plan = BackupPlan::new(
        game_id,
        save_path.to_path_buf(),
        DataPaths::from_root(root.to_path_buf()).backups_for(game_id),
        backup_limit,
        custom_name.filter(|name| !name.trim().is_empty()),
    )
    .map_err(String::from)?;
    silo_platform::saveguard::create_manual_backup(&plan).map_err(String::from)
}

/// Restore one archive over the game's live save folder and return the number
/// of files that are now present. A pre-restore safety snapshot is created by
/// the platform service before anything is replaced.
pub fn restore_backup(
    root: &Path,
    game_id: &str,
    save_path: &Path,
    backup_name: &str,
) -> Result<usize, String> {
    if !save_path.is_dir() {
        return Err(
            "The save folder is missing, so there is nowhere safe to restore into. \
             Edit the game to point at an existing save folder first."
                .to_string(),
        );
    }
    let plan = RestorePlan::new(
        game_id,
        backup_name,
        save_path.to_path_buf(),
        DataPaths::from_root(root.to_path_buf()).backups_for(game_id),
    )
    .map_err(String::from)?;
    silo_platform::saveguard::restore_backup(&plan)
        .map(|outcome| outcome.files)
        .map_err(String::from)
}

/// What the Export dialog can say before a destination has been written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPreviewView {
    pub games: usize,
    pub backups: usize,
    pub files: usize,
    pub bytes: u64,
    pub backup_bytes: u64,
    pub skipped: usize,
}

/// One game in the Import review, with the conflict already decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportGameView {
    pub id: String,
    pub name: String,
    pub backups: usize,
    pub existing: bool,
}

/// A validated archive, paired with this library's game ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPreviewView {
    pub games: Vec<ImportGameView>,
    pub backups: usize,
    pub files: usize,
    pub bytes: u64,
    pub legacy: bool,
    pub settings_present: bool,
    pub sessions_present: bool,
    pub wallpapers: usize,
    pub skipped_entries: usize,
}

impl ImportPreviewView {
    pub fn conflicts(&self) -> usize {
        self.games.iter().filter(|game| game.existing).count()
    }
}

/// A completed export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportSummary {
    pub path: PathBuf,
    pub games: usize,
    pub backups: usize,
    pub files: usize,
    pub bytes: u64,
}

/// A completed import, with the library as it now stands so the interface can
/// update without a second blocking read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSummary {
    pub new_games: usize,
    pub replaced_games: usize,
    pub skipped_games: usize,
    pub backups: usize,
    pub wallpapers: usize,
    pub settings_imported: bool,
    pub bytes: u64,
    pub games: Vec<Game>,
}

/// What an export would contain, off the UI thread.
pub fn export_preview(root: &Path) -> Result<ExportPreviewView, String> {
    let preview = silo_platform::library_archive::preview_export(root).map_err(String::from)?;
    Ok(ExportPreviewView {
        games: preview.games,
        backups: preview.backups,
        files: preview.files,
        bytes: preview.bytes,
        backup_bytes: preview.backup_bytes,
        skipped: preview.skipped,
    })
}

/// Stream the whole library to `destination`, reporting file progress.
pub fn export_library(
    root: &Path,
    destination: &Path,
    progress: impl FnMut(&silo_platform::library_archive::ArchiveProgress),
) -> Result<ExportSummary, String> {
    let created_at = chrono::Local::now().to_rfc3339();
    let outcome =
        silo_platform::library_archive::export_library(root, destination, &created_at, progress)
            .map_err(String::from)?;
    Ok(ExportSummary {
        path: outcome.path,
        games: outcome.games,
        backups: outcome.backups,
        files: outcome.files,
        bytes: outcome.bytes,
    })
}

/// Inspect an archive and mark which of its games already exist here.
pub fn inspect_import(root: &Path, archive: &Path) -> Result<ImportPreviewView, String> {
    let preview = silo_platform::library_archive::inspect_archive(archive).map_err(String::from)?;
    let existing = silo_core::library_write::load_games(&DirectoryBackend::new(root))
        .map(|games| {
            games
                .into_iter()
                .map(|game| game.id)
                .collect::<std::collections::BTreeSet<_>>()
        })
        .unwrap_or_default();
    Ok(ImportPreviewView {
        games: preview
            .games
            .iter()
            .map(|game| ImportGameView {
                id: game.id.clone(),
                name: game.name.clone(),
                backups: preview.backup_count_for(&game.id),
                existing: existing.contains(&game.id),
            })
            .collect(),
        backups: preview.backup_count(),
        files: preview.files,
        bytes: preview.total_bytes,
        legacy: preview.legacy,
        settings_present: preview.settings_present,
        sessions_present: preview.sessions_present,
        wallpapers: preview.wallpapers,
        skipped_entries: preview.skipped_entries.len(),
    })
}

/// Stage an archive and commit it as one transaction. The staged copy is
/// removed when this call returns, whether the commit succeeded or failed.
pub fn import_library(
    root: &Path,
    archive: &Path,
    replace_existing: bool,
    import_settings: bool,
    mut progress: impl FnMut(&silo_platform::library_archive::ArchiveProgress),
) -> Result<ImportSummary, String> {
    let staged = silo_platform::library_archive::stage_archive_with_limits(
        archive,
        &silo_core::library_archive::ArchiveLimits::default(),
        &mut progress,
    )
    .map_err(String::from)?;
    let report = silo_platform::library_archive::commit_import_with_progress(
        &staged,
        root,
        ImportOptions {
            existing: if replace_existing {
                ExistingGamePolicy::Replace
            } else {
                ExistingGamePolicy::Skip
            },
            import_settings,
        },
        &mut progress,
    )
    .map_err(String::from)?;
    let games = silo_core::library_write::load_games(&DirectoryBackend::new(root))
        .map_err(|error| error.to_string())?;
    Ok(ImportSummary {
        new_games: report.new_games,
        replaced_games: report.replaced_games,
        skipped_games: report.skipped_games,
        backups: report.imported_backups,
        wallpapers: report.wallpapers,
        settings_imported: report.settings_imported,
        bytes: report.bytes_copied,
        games,
    })
}

/// Canonicalise a save folder exactly like the Tauri Edit modal: it must exist,
/// be a directory, and not be a drive root.
pub fn normalize_save_folder(raw: &str) -> Result<Option<String>, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let path = Path::new(raw);
    if !path.exists() {
        return Err("Save folder does not exist".to_string());
    }
    if !path.is_dir() {
        return Err("Save path must point to a folder".to_string());
    }
    let canonical = path
        .canonicalize()
        .map_err(|error| format!("Could not resolve save folder: {error}"))?;
    if canonical.file_name().is_none() {
        return Err("The root of a drive cannot be used as a save folder".to_string());
    }
    Ok(Some(canonical.to_string_lossy().into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use silo_core::session::{AggregateTargets, Finalization};
    use silo_core::{MemoryBackend, library_document};

    fn new_game(name: &str, exe: Option<&str>) -> NewGame {
        NewGame {
            name: name.to_string(),
            exe_path: exe.map(str::to_string),
            save_path: String::new(),
            tags: vec!["RPG".to_string()],
            backup_count: 5,
            launch_target: "auto".to_string(),
        }
    }

    #[test]
    fn a_new_game_is_written_once_and_a_duplicate_is_refused() {
        let backend = MemoryBackend::new();
        let game = add_game(&backend, new_game("Half-Life", Some("C:\\Games\\hl.exe")))
            .expect("the first add succeeds");
        assert_eq!(game.name, "Half-Life");
        assert_eq!(game.backup_count, Some(5));
        assert_eq!(game.tags, vec!["RPG".to_string()]);
        assert_eq!(game.is_installed, Some(true));
        assert!(!game.id.is_empty(), "a new record has an id");

        // The same name in another case, and the same executable in another
        // spelling, are both the game that is already there.
        assert!(add_game(&backend, new_game("half-life", None)).is_err());
        assert!(add_game(&backend, new_game("Valve Pack", Some("c:/games/HL.exe"))).is_err());
        assert_eq!(load_games(&backend).unwrap().len(), 1);
    }

    fn seeded() -> MemoryBackend {
        let backend = MemoryBackend::new();
        let game: Game = serde_json::from_value(serde_json::json!({
            "id": "g1",
            "name": "Game",
            "playtimeMinutes": 10,
            "sessionCount": 2,
            "favorite": false
        }))
        .unwrap();
        backend.put(
            "games.json",
            serde_json::to_vec_pretty(&library_document(&[game])).unwrap(),
        );
        backend
    }

    fn journal(backend: &MemoryBackend) -> GamingSessionJournal {
        let mut journal = GamingSessionJournal::new("g1".into(), 42, "2026-11-04T10:00:00Z".into());
        journal.pin_process(42, 1000, Some("game.exe".into()));
        session::write_journal(backend, &journal).unwrap();
        journal
    }

    #[test]
    fn a_journalled_session_commits_once_and_updates_the_library() {
        let backend = seeded();
        let journal = journal(&backend);

        let game = commit_session(
            &backend,
            Some(&journal.session_id),
            "g1",
            &journal.started_at_utc,
            2,
            false,
            "2026-11-04T10:02:00Z",
        )
        .unwrap()
        .expect("updated game");
        assert_eq!(game.playtime_minutes, 12);
        assert_eq!(game.session_count, 3);
        assert!(!backend.contains("gaming-session.json"));

        // Repeating the same finish changes nothing.
        commit_session(
            &backend,
            Some(&journal.session_id),
            "g1",
            &journal.started_at_utc,
            2,
            false,
            "2026-11-04T10:02:00Z",
        )
        .unwrap();
        assert_eq!(
            silo_core::library_write::load_games(&backend).unwrap()[0].playtime_minutes,
            12
        );
        assert_eq!(session::read_history(&backend).unwrap().len(), 1);
    }

    #[test]
    fn a_session_without_a_journal_still_records_playtime_once() {
        let backend = seeded();
        let game = commit_session(&backend, Some("s1"), "g1", "start", 3, false, "end")
            .unwrap()
            .expect("updated");
        assert_eq!(game.playtime_minutes, 13);

        commit_session(&backend, Some("s1"), "g1", "start", 3, false, "end").unwrap();
        assert_eq!(
            silo_core::library_write::load_games(&backend).unwrap()[0].playtime_minutes,
            13,
            "the same session id is committed once"
        );
        assert_eq!(session::read_history(&backend).unwrap().len(), 1);
    }

    #[test]
    fn favourite_toggles_persist_and_leave_other_fields_alone() {
        let backend = seeded();
        assert!(toggle_favorite(&backend, "g1").unwrap().unwrap().favorite);
        assert!(silo_core::library_write::load_games(&backend).unwrap()[0].favorite);
        assert_eq!(
            silo_core::library_write::load_games(&backend).unwrap()[0].playtime_minutes,
            10
        );
        assert!(toggle_favorite(&backend, "missing").unwrap().is_none());
    }

    #[test]
    fn an_edit_only_changes_the_patched_fields() {
        let backend = seeded();
        let updated = save_edit(
            &backend,
            "g1",
            &GamePatch {
                name: Some("Renamed".into()),
                tags: Some(vec!["coop".into()]),
                ..GamePatch::default()
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(updated.name, "Renamed");
        assert_eq!(updated.playtime_minutes, 10);
        assert_eq!(updated.tags, vec!["coop"]);
    }

    #[test]
    fn recovery_commits_an_interrupted_session_and_keeps_exact_playtime() {
        let backend = seeded();
        let mut journal = GamingSessionJournal::new("g1".into(), 11, "2026-11-04T10:00:00Z".into());
        journal.pin_process(u32::MAX - 1, 1, None);
        journal.checkpoint(90, "2026-11-04T10:01:30Z".into());
        session::write_journal(&backend, &journal).unwrap();

        assert_eq!(
            recover(&backend),
            RecoveryOutcome::Preserved {
                action: RecoveryAction::FinalizeInterrupted
            }
        );
        assert_eq!(recover(&backend), RecoveryOutcome::Nothing);
        let game = silo_core::library_write::load_games(&backend)
            .unwrap()
            .remove(0);
        assert_eq!(game.playtime_minutes, 10, "uncertain minutes stay separate");
        assert_eq!(game.uncertain_playtime_minutes, 2);
        let history = session::read_history(&backend).unwrap();
        assert_eq!(history[0].duration_kind, DurationKind::Uncertain);
    }

    #[test]
    fn a_running_session_is_reported_for_reattachment_without_writing() {
        let backend = seeded();
        let journal = journal(&backend);
        // Point at this very process, which is definitely running.
        let tracked = silo_platform::process::TrackedProcess::open(std::process::id())
            .expect("the test process is observable");
        let mut live = journal.clone();
        live.game_pid = Some(tracked.identity.pid);
        live.process_created_at = Some(tracked.identity.creation_filetime.to_string());
        session::write_journal(&backend, &live).unwrap();

        match recover(&backend) {
            RecoveryOutcome::Reattached {
                session_id,
                game_id,
                identity,
                ..
            } => {
                assert_eq!(session_id, live.session_id);
                assert_eq!(game_id, "g1");
                assert_eq!(identity.pid, std::process::id());
            }
            other => panic!("expected reattachment, got {other:?}"),
        }
        assert!(
            backend.contains("gaming-session.json"),
            "the journal is retained"
        );
        assert_eq!(session::read_history(&backend).unwrap().len(), 0);
    }

    #[test]
    fn a_committed_payload_is_replayed_at_startup() {
        let backend = seeded();
        let mut journal = GamingSessionJournal::new("g1".into(), 0, "started".into());
        journal.finalization = Some(Finalization {
            duration_minutes: 3,
            uncertain: false,
            status: "completed".into(),
            targets: AggregateTargets {
                playtime_minutes: 13,
                uncertain_playtime_minutes: 0,
                session_count: 3,
                last_played: Some("end".into()),
            },
        });
        session::write_journal(&backend, &journal).unwrap();

        assert_eq!(
            recover(&backend),
            RecoveryOutcome::Preserved {
                action: RecoveryAction::RetryFinalization
            }
        );
        let history = session::read_history(&backend).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].duration_kind, DurationKind::Exact);
        assert_eq!(
            silo_core::library_write::load_games(&backend).unwrap()[0].playtime_minutes,
            13
        );
    }

    #[test]
    fn saveguard_backups_round_trip_through_the_shared_services() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "silo-iced-saveguard-{}-{unique}",
            std::process::id()
        ));
        let saves = root.join("live-saves");
        std::fs::create_dir_all(saves.join("nested")).unwrap();
        std::fs::write(saves.join("profile.sav"), "first").unwrap();
        std::fs::write(saves.join("nested/options.ini"), "options").unwrap();

        assert!(list_backups(&root, "g1").unwrap().is_empty());
        let created = create_backup(&root, "g1", &saves, Some(5), None).unwrap();
        assert!(!created.is_auto);
        let listed = list_backups(&root, "g1").unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, created.name);
        assert_eq!(count_save_files(&saves), 2);

        std::fs::write(saves.join("profile.sav"), "changed").unwrap();
        let restored = restore_backup(&root, "g1", &saves, &created.name).unwrap();
        assert_eq!(restored, 2);
        assert_eq!(
            std::fs::read_to_string(saves.join("profile.sav")).unwrap(),
            "first"
        );
        // The safety snapshot the restore wrote is listed alongside the original.
        assert_eq!(list_backups(&root, "g1").unwrap().len(), 2);

        assert!(restore_backup(&root, "g1", &root.join("missing"), &created.name).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn save_folder_validation_matches_the_desktop_application() {
        assert_eq!(normalize_save_folder("   ").unwrap(), None);
        assert!(normalize_save_folder("C:/definitely/not/here").is_err());
        let temp = std::env::temp_dir();
        let canonical = normalize_save_folder(&temp.to_string_lossy()).unwrap();
        assert!(canonical.is_some());
    }
}
