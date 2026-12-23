//! Tauri-facing facade over [`silo_core::session`].
//!
//! The journal format, the idempotent finalization and the recovery rules moved
//! into `silo_core` so the native frontend writes exactly the same files. This
//! module keeps the names the existing Gaming Mode code uses and supplies the
//! one thing the core cannot know: which directory the application is using.

use std::path::{Path, PathBuf};

use silo_platform::storage::DirectoryBackend;

pub use silo_core::session::{
    AggregateTargets, CommitStage, DurationKind, Finalization, GamingSessionJournal, HistoryRow, RecoveryAction,
    RecoveryObservation,
};

fn backend(directory: &Path) -> DirectoryBackend {
    DirectoryBackend::new(directory)
}

pub fn journal_path(directory: &Path) -> PathBuf {
    directory.join(silo_core::session::JOURNAL_FILE)
}

pub fn write_journal(directory: &Path, journal: &GamingSessionJournal) -> Result<(), String> {
    silo_core::session::write_journal(&backend(directory), journal).map_err(String::from)
}

pub fn load_journal(directory: &Path) -> Result<Option<GamingSessionJournal>, String> {
    silo_core::session::load_journal(&backend(directory)).map_err(String::from)
}

pub fn recovery_action(journal: &GamingSessionJournal, observation: RecoveryObservation) -> RecoveryAction {
    silo_core::session::recovery_action(journal, observation)
}

pub fn finalize(directory: &Path, journal: &mut GamingSessionJournal, row: HistoryRow) -> Result<(), String> {
    silo_core::session::finalize(&backend(directory), journal, row).map_err(String::from)
}
