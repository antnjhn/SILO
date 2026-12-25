//! SILO's framework-independent core.
//!
//! The domain and its storage: the game library's model and on-disk JSON shape,
//! the data-root resolver, the read-only repository, launch planning, and — since
//! the shared write milestone — the persistence services both frontends use.
//!
//! [`persistence`] defines the write port ([`DataBackend`](persistence::DataBackend))
//! and the JSON helpers. [`library_write`] applies typed patches under the data
//! directory's exclusive lock; [`session`] owns session history, playtime and
//! crash recovery; [`settings`] is the settings model. None of it knows about
//! Tauri, Iced, Windows, a process monitor or a filesystem implementation: the
//! platform layer supplies bytes and the lock, this crate decides what is written.

pub mod discovery;
pub mod error;
pub mod game;
pub mod launch;
pub mod library;
pub mod library_archive;
pub mod library_write;
pub mod metadata;
pub mod paths;
pub mod persistence;
pub mod relink;
pub mod removal;
pub mod repository;
pub mod saveguard;
pub mod scan;
pub mod session;
pub mod settings;
pub mod snapshots;

pub use discovery::{DiscoveryCandidate, DiscoveryStore};
pub use error::LibraryError;
pub use game::Game;
pub use launch::{
    classify_launch, find_target_descendant, is_launcher_like, normalize_key, LaunchClassification,
    LaunchInputs, LaunchPlan, LaunchPlanError, LaunchTarget, ProcessCandidate, TargetExpectation,
};
pub use library::{library_document, parse_library_json, LIBRARY_SCHEMA_VERSION};
pub use library_archive::{
    ArchiveContents, ArchiveLimits, ExistingGamePolicy, ExportPlan, ImportOptions, ImportPlan,
    LibraryArchiveError, LibraryManifest,
};
pub use library_write::{GamePatch, LibraryStore};
pub use paths::{DataPaths, APP_IDENTIFIER, DATA_DIR_ENV};
pub use persistence::{DataBackend, MemoryBackend, PersistenceError, WriteGuard};
pub use removal::{
    DirectoryContents, FileIdentity, InstallationSite, RemovalAction, RemovalError, RemovalPlan,
    SafetyPolicy,
};
pub use repository::{Artwork, LibraryLoad, LibraryRepository, Recovery};
pub use saveguard::{BackupPlan, BackupSnapshot, PruneCandidate, RestorePlan, SaveGuardError};
pub use session::{
    AggregateTargets, CompletedSession, DurationKind, Finalization, GamingSessionJournal,
    HistoryRow, RecoveryAction, RecoveryObservation, SessionFinish,
};
pub use settings::{CloseBehaviour, Settings};
pub use snapshots::{is_snapshot_name, snapshot_due, KEEP as SNAPSHOTS_KEPT};
