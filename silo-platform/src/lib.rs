//! SILO's platform layer: OS integrations that are not domain rules and not UI.
//!
//! It exists so the Tauri application and the native Iced launcher can share the
//! work that belongs to neither of them:
//!
//! * [`executable`] — launcher-aware executable discovery on disk;
//! * [`launch`] — starting exactly one planned executable, with the shipping
//!   elevation fallback;
//! * [`process`] — process identity (PID plus creation time), liveness and exit
//!   codes;
//! * [`session`] — a session's start/end state machine and the ledger that
//!   prevents duplicate records;
//! * [`storage`] — the data-directory backend: atomic file replacement, `.bak`
//!   rotation and the cross-process write lock shared by Tauri and Iced;
//! * [`window`] — the explicit window decision for a game session, without a
//!   toolkit or a Win32 call.
//!
//! Deliberately absent: Tauri, Iced, library records, SaveGuard and any notion of
//! what is on screen. A service that needs application data is given it; it does
//! not fetch it.

pub mod autoart;
pub mod backup_manager;
pub mod discovery;
pub mod display;
pub mod executable;
pub mod launch;
pub mod library_archive;
pub mod library_snapshots;
pub mod metadata;
pub mod process;
pub mod removal;
pub mod saveguard;
pub mod session;
pub mod shell;
pub mod steam;
pub mod storage;
pub mod stores;
pub mod update;
pub mod window;

pub use launch::{launch, spawn_plan, LaunchError};
pub use process::{ProcessIdentity, ProcessStatus, TrackedProcess};
pub use removal::{DeletionReport, UninstallerOffer, UninstallerProcess, UninstallerReport};
pub use session::{Session, SessionLedger, SessionObservation, SessionReport};
pub use storage::{write_atomic, DirectoryBackend};
pub use stores::{fresh_candidates, Store, StoreCandidate};
pub use update::{UpdateInfo, APP_VERSION};
