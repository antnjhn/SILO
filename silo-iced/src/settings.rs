//! The native Settings screen's state and off-thread services.
//!
//! The reference page (`src/renderer/index.html`, `#settings-modal`) is one
//! scrolling column in four blocks:
//!
//! * **Backup** — library export / import, and (in Advanced) the snapshots.
//! * **Store** — the Steam, Epic and GOG imports.
//! * **Advanced** — backup manager, snapshots, logs, update check.
//! * **About** — the app mark, version and the two link rows.
//!
//! Only Advanced and About carry a `.set-group-title` heading in the reference;
//! backup and store are the leading `.set-item` rows of the same column. This
//! module keeps the four blocks as the grouping model and lets the view draw a
//! heading only where the reference has one.
//!
//! Values save as they change. The reference does the same for its toggles and
//! close-behaviour radios (`src/renderer/js/settings.js`), and it is the reason
//! there is no Save row here. `values` is what the screen shows, `persisted` is
//! what the store last confirmed, and the close policy reads `persisted`, so a
//! failed write can never change what closing the window does.

use std::sync::Arc;

use iced::Task;
use silo_core::DataBackend;
use silo_core::discovery::{self, DiscoveryCandidate, DiscoveryStore};
use silo_core::settings::{self, CloseBehaviour, Settings};
use silo_platform::library_snapshots::LibrarySnapshot;
use silo_platform::update::UpdateInfo;

use crate::app::Message;

/// The reference page's four blocks, in page order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Backup,
    Store,
    Advanced,
    About,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Backup, Group::Store, Group::Advanced, Group::About];

    /// The heading the reference draws for this block, if it draws one.
    pub fn heading(self) -> Option<&'static str> {
        match self {
            Group::Advanced => Some("Advanced"),
            Group::About => Some("About"),
            Group::Backup | Group::Store => None,
        }
    }
}

/// A focusable row of the page. Rows are in reference document order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    BackupExport,
    BackupImport,
    StoreSteam,
    StoreEpic,
    StoreGog,
    ApiKey,
    RevealKey,
    DiscoveryEnabled,
    /// One registered scan folder; activating unregisters it.
    Folder(usize),
    DiscoveryFolderInput,
    DiscoveryAddFolder,
    DiscoveryScan,
    /// One discovered game; activating toggles whether it will be imported.
    Candidate(usize),
    DiscoveryImport,
    CloseAsk,
    CloseTray,
    CloseExit,
    ShowTitles,
    AlwaysAnimate,
    BackupManager,
    /// : the migration dialog.
    Migration,
    SnapshotRestore,
    OpenLogs,
    CheckUpdates,
    ReleaseNotes,
    Licenses,
}

impl Row {
    pub fn group(self) -> Group {
        match self {
            Row::BackupExport | Row::BackupImport => Group::Backup,
            Row::StoreSteam | Row::StoreEpic | Row::StoreGog => Group::Store,
            Row::ApiKey
            | Row::RevealKey
            | Row::DiscoveryEnabled
            | Row::Folder(_)
            | Row::DiscoveryFolderInput
            | Row::DiscoveryAddFolder
            | Row::DiscoveryScan
            | Row::Candidate(_)
            | Row::DiscoveryImport
            | Row::CloseAsk
            | Row::CloseTray
            | Row::CloseExit
            | Row::ShowTitles
            | Row::AlwaysAnimate
            | Row::BackupManager
            | Row::Migration
            | Row::SnapshotRestore
            | Row::OpenLogs
            | Row::CheckUpdates => Group::Advanced,
            Row::ReleaseNotes | Row::Licenses => Group::About,
        }
    }

    /// The block heading that precedes this row, when it opens a block.
    pub fn heading_before(self) -> Option<&'static str> {
        match self {
            Row::BackupManager => Group::Advanced.heading(),
            Row::ReleaseNotes => Group::About.heading(),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Row::BackupExport => "Export library",
            Row::BackupImport => "Import library",
            Row::StoreSteam => "Import Steam library",
            Row::StoreEpic => "Import Epic Games library",
            Row::StoreGog => "Import GOG library",
            Row::ApiKey => "SteamGridDB API key",
            Row::RevealKey => "Show the key on screen",
            Row::DiscoveryEnabled => "Scan folders at startup",
            Row::Folder(_) => "Registered folder",
            Row::DiscoveryFolderInput => "Folder to scan",
            Row::DiscoveryAddFolder => "Add folder",
            Row::DiscoveryScan => "Scan now",
            Row::Candidate(_) => "Discovered game",
            Row::DiscoveryImport => "Add selected games",
            Row::CloseAsk => "Ask every time",
            Row::CloseTray => "Minimise to system tray",
            Row::CloseExit => "Exit application",
            Row::ShowTitles => "Show game titles",
            Row::AlwaysAnimate => "Always animate",
            Row::BackupManager => "Backup Manager",
            Row::Migration => "Set up games from another PC",
            Row::SnapshotRestore => "Restore library snapshot",
            Row::OpenLogs => "Open Logs Folder",
            Row::CheckUpdates => "Check for Updates",
            Row::ReleaseNotes => "Release notes",
            Row::Licenses => "Open-source licenses",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            // The reference draws Export and Import as two buttons inside one
            // "Library backup" row. This shell has a single focus ring, so each
            // button is its own row and the shared description is repeated.
            Row::BackupExport | Row::BackupImport => "Export your library, or import one.",
            Row::StoreSteam | Row::StoreEpic | Row::StoreGog => {
                "Reads the games Steam, Epic or GOG already have installed. Nothing is \
                 imported until you pick a store."
            }
            Row::ApiKey => "Adds custom logos, heroes and grids to the art picker.",
            Row::RevealKey => "The key is masked unless this is on.",
            Row::DiscoveryEnabled => {
                "SILO looks for installed games in the folders below and always asks before \
                 adding one."
            }
            Row::Folder(_) => "Activate to stop scanning this folder. Its games are left alone.",
            Row::DiscoveryFolderInput => {
                "Type the folder that holds your game installations, then register it. \
                 Sub-folders are searched."
            }
            Row::DiscoveryAddFolder => "A folder that does not exist is refused.",
            Row::DiscoveryScan => {
                "Reads the registered folders only. Nothing is written to your library by a scan."
            }
            Row::Candidate(_) => {
                "Found by the last scan. Activate to include it in the next import."
            }
            Row::DiscoveryImport => {
                "Adds the games you selected through the shared library store. A game already \
                 in the library is never added twice."
            }
            Row::CloseAsk => {
                "Show a confirmation dialog so you can choose to keep SILO running or exit \
                 each time you close the window."
            }
            Row::CloseTray => {
                "Hide SILO in the tray and keep the native backend running; reopen through the \
                 tray icon."
            }
            Row::CloseExit => "Shut SILO down completely when the window is closed.",
            Row::ShowTitles => "Display the game name as text alongside its logo.",
            Row::AlwaysAnimate => {
                "Animate fully even when the system asks for reduced motion. This shell does \
                 not read the system policy yet, so the switch changes nothing here."
            }
            Row::BackupManager => "Every save backup SILO has made, per game.",
            Row::Migration => {
                "A library made on another machine keeps save folders that cannot exist here. \
                 Relink checks them against this PC; Bring across copies saves in from SILO's \
                 own backups. Nothing is moved or deleted."
            }
            Row::SnapshotRestore => {
                "SILO keeps the ten newest hourly copies of your library, so a bad import or \
                 a broken edit can be undone."
            }
            Row::OpenLogs => "Open the folder that holds SILO's log files.",
            Row::CheckUpdates => "Ask GitHub for the newest published release.",
            Row::ReleaseNotes => "Read what changed in each version.",
            Row::Licenses => "The licences of the open-source code SILO uses.",
        }
    }
}

/// The rows that do not depend on loaded data, in document order.
pub const BASE_ROWS: &[Row] = &[
    Row::BackupExport,
    Row::BackupImport,
    Row::StoreSteam,
    Row::StoreEpic,
    Row::StoreGog,
    Row::ApiKey,
    Row::RevealKey,
    Row::DiscoveryEnabled,
    Row::Folder(0),
    Row::DiscoveryFolderInput,
    Row::DiscoveryAddFolder,
    Row::DiscoveryScan,
    Row::Candidate(0),
    Row::DiscoveryImport,
    Row::CloseAsk,
    Row::CloseTray,
    Row::CloseExit,
    Row::ShowTitles,
    Row::AlwaysAnimate,
    Row::BackupManager,
    Row::Migration,
    Row::SnapshotRestore,
    Row::OpenLogs,
    Row::CheckUpdates,
    Row::ReleaseNotes,
    Row::Licenses,
];

/// The settings screen's state. It exists for the whole application run so the
/// close policy can read the last confirmed write, but the route decides whether
/// the screen is visible.
#[derive(Debug, Clone)]
pub struct SettingsState {
    /// What the screen shows. Every control edits this directly.
    pub values: Settings,
    /// The values the store last confirmed. The close policy reads these, so a
    /// write that failed can never alter what closing the window does.
    pub persisted: Settings,
    /// Focus position within `rows()`.
    pub row: usize,
    pub loading: bool,
    pub status: Option<String>,
    pub error: Option<String>,
    pub reveal_key: bool,
    /// "Always animate". The reference keeps this as a local preference rather
    /// than a settings.json field (`src/renderer/js/library.js`), and this shell
    /// has no reduced-motion query yet, so it is runtime state only.
    pub force_motion: bool,
    /// True once the screen has been opened at least once; the view uses it to
    /// say "loading" honestly instead of showing defaults as if they were read.
    pub loaded: bool,
    /// The Discovery rows' stored decisions and the last scan's candidates.
    pub discovery: DiscoveryState,
    /// Advanced → Library snapshots, newest first.
    pub snapshots: Vec<LibrarySnapshot>,
    /// True once the list has been read, so the dialog can say "no snapshots"
    /// honestly instead of "loading" forever.
    pub snapshots_loaded: bool,
    /// Which snapshot the restore dialog has focused.
    pub snapshot: usize,
    /// A newer release, once the update check found one.
    pub update: Option<UpdateInfo>,
    /// True while the release check is in flight.
    pub checking_updates: bool,
    /// The store whose import is running, if any.
    pub importing_store: Option<silo_platform::stores::Store>,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsState {
    pub fn new() -> Self {
        Self {
            values: Settings::default(),
            persisted: Settings::default(),
            row: 0,
            loading: false,
            status: None,
            error: None,
            reveal_key: false,
            force_motion: false,
            loaded: false,
            discovery: DiscoveryState::default(),
            snapshots: Vec::new(),
            snapshots_loaded: false,
            snapshot: 0,
            update: None,
            checking_updates: false,
            importing_store: None,
        }
    }

    /// Install the snapshot list the Advanced block offers.
    pub fn install_snapshots(&mut self, snapshots: Vec<LibrarySnapshot>) {
        self.snapshots = snapshots;
        self.snapshots_loaded = true;
        self.snapshot = self.snapshot.min(self.snapshots.len().saturating_sub(1));
    }

    pub fn selected_snapshot(&self) -> Option<&LibrarySnapshot> {
        self.snapshots.get(self.snapshot)
    }

    /// Move the restore dialog's focus within the list.
    pub fn step_snapshot(&mut self, delta: isize) {
        if self.snapshots.is_empty() {
            return;
        }
        let last = self.snapshots.len() - 1;
        let next = self.snapshot as isize + delta;
        self.snapshot = next.clamp(0, last as isize) as usize;
    }

    /// Install a read result. Screen and store start identical, so nothing is
    /// "unsaved" the moment the page opens.
    pub fn install(&mut self, settings: Settings) {
        self.values = settings.clone();
        self.persisted = settings;
        self.loading = false;
        self.loaded = true;
        self.error = None;
        self.row = self.row.min(self.rows().len().saturating_sub(1));
    }

    /// Every focusable row of the page, in document order. The scan folders and
    /// the last scan's candidates are spliced in where the reference shows them,
    /// so one Down press walks the page the way the eye reads it.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = BASE_ROWS
            .iter()
            .copied()
            .filter(|row| match row {
                Row::Candidate(_) => !self.discovery.candidates.is_empty(),
                Row::DiscoveryImport => !self.discovery.candidates.is_empty(),
                Row::Folder(_) => !self.discovery.store.folders.is_empty(),
                _ => true,
            })
            .collect();

        // Replace the placeholder rows with one row per item.
        let folders = self.discovery.store.folders.len();
        let folder_at = rows
            .iter()
            .position(|row| *row == Row::Folder(0))
            .unwrap_or(rows.len());
        rows.splice(
            folder_at..folder_at + usize::from(folders > 0),
            (0..folders).map(Row::Folder),
        );

        let candidates = self.discovery.candidates.len();
        let candidate_at = rows
            .iter()
            .position(|row| *row == Row::Candidate(0))
            .unwrap_or(rows.len());
        rows.splice(
            candidate_at..candidate_at + usize::from(candidates > 0),
            (0..candidates).map(Row::Candidate),
        );
        rows
    }

    pub fn focused_row(&self) -> Row {
        let rows = self.rows();
        rows[self.row.min(rows.len().saturating_sub(1))]
    }

    pub fn step_row(&mut self, delta: isize) {
        let len = self.rows().len() as isize;
        if len == 0 {
            return;
        }
        self.row = (self.row as isize + delta).rem_euclid(len) as usize;
    }

    /// Begin editing: clear the last result, and read again if never read.
    pub fn begin(&mut self) {
        self.status = None;
        self.error = None;
        self.loading = !self.loaded;
    }

    // ── Save as you change ─────────────────────────────────────────────────

    /// Flip "Show game titles". Returns whether the stored value needs writing.
    pub fn toggle_show_titles(&mut self) -> bool {
        let next = !self.values.show_game_titles;
        self.values.show_game_titles = next;
        next != self.persisted.show_game_titles
    }

    /// Pick one close-behaviour radio. Returns whether it needs writing.
    pub fn set_close_behaviour(&mut self, behaviour: CloseBehaviour) -> bool {
        self.values.close_behaviour = behaviour;
        behaviour != self.persisted.close_behaviour
    }

    /// Toggle "Always animate". Local to this run; nothing is written.
    pub fn toggle_force_motion(&mut self) {
        self.force_motion = !self.force_motion;
    }

    pub fn set_key(&mut self, value: String) {
        self.values.sgdb_api_key = if value.trim().is_empty() {
            None
        } else {
            Some(value)
        };
    }

    /// Commit the typed key. Returns whether it differs from the stored one, so
    /// typing that ends where it started writes nothing. The reference validates
    /// a new key before storing it; this shell stores it and reports the next
    /// artwork fetch failure, because validation needs the network.
    pub fn commit_key(&mut self) -> bool {
        let trimmed = self
            .values
            .sgdb_api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(str::to_string);
        // Typing that ends where it started changes nothing on the page, so it
        // must not write either.
        if trimmed == self.values.sgdb_api_key {
            return false;
        }
        self.values.sgdb_api_key = trimmed;
        self.values.sgdb_api_key != self.persisted.sgdb_api_key
    }

    /// A write was confirmed: the store's answer becomes the baseline.
    pub fn absorb_saved(&mut self, saved: Settings) {
        self.persisted = saved;
        self.error = None;
        self.status = Some("Saved.".to_string());
    }

    /// A write failed: report it and put the screen back to what is on disk, so
    /// the UI never claims a value that was not stored.
    pub fn absorb_failure(&mut self, error: String) {
        self.values = self.persisted.clone();
        self.error = Some(error);
        self.status = None;
    }

    // ── Discovery ──────────────────────────────────────────────────────────

    pub fn install_discovery(&mut self, store: DiscoveryStore) {
        self.discovery.store = store;
        self.discovery.loaded = true;
        self.discovery.scanning = false;
        self.row = self.row.min(self.rows().len().saturating_sub(1));
    }

    pub fn toggle_discovery(&mut self) -> bool {
        let enabled = !self.discovery.store.enabled;
        self.discovery.store.set_enabled(enabled);
        enabled
    }

    /// Register the typed folder. Returns `Ok(false)` when it was already there.
    pub fn add_folder(&mut self) -> Result<bool, String> {
        let path = silo_platform::discovery::validate_folder(&self.discovery.folder_input)?;
        let before = self.discovery.store.folders.len();
        self.discovery
            .store
            .add_folder(path.to_string_lossy().into_owned());
        if self.discovery.store.folders.len() == before {
            return Ok(false);
        }
        self.discovery.folder_input.clear();
        self.discovery.status = Some("Folder registered.".to_string());
        Ok(true)
    }

    pub fn remove_folder(&mut self, index: usize) {
        let Some(path) = self.discovery.store.folders.get(index).cloned() else {
            return;
        };
        self.discovery.store.remove_folder(&path);
        self.discovery.status = Some("Folder removed from discovery.".to_string());
        self.row = self.row.min(self.rows().len().saturating_sub(1));
    }

    pub fn toggle_candidate(&mut self, index: usize) {
        let Some(candidate) = self.discovery.candidates.get(index) else {
            return;
        };
        let key = candidate.key.clone();
        if !self.discovery.selected.remove(&key) {
            self.discovery.selected.insert(key);
        }
    }

    pub fn absorb_scan(&mut self, store: DiscoveryStore, candidates: Vec<DiscoveryCandidate>) {
        self.discovery.store = store;
        self.discovery.selected = candidates
            .iter()
            .map(|candidate| candidate.key.clone())
            .collect();
        self.discovery.status = Some(if candidates.is_empty() {
            "No new games were found.".to_string()
        } else {
            format!(
                "Found {} new {}.",
                candidates.len(),
                if candidates.len() == 1 {
                    "game"
                } else {
                    "games"
                }
            )
        });
        self.discovery.candidates = candidates;
        self.discovery.scanning = false;
        self.discovery.error = None;
        self.row = self.row.min(self.rows().len().saturating_sub(1));
    }

    pub fn selected_candidates(&self) -> Vec<DiscoveryCandidate> {
        self.discovery
            .candidates
            .iter()
            .filter(|candidate| self.discovery.selected.contains(&candidate.key))
            .cloned()
            .collect()
    }

    pub fn absorb_import(&mut self, outcome: DiscoveryOutcome) {
        self.discovery.store = outcome.store;
        let imported: std::collections::BTreeSet<String> = outcome
            .added
            .iter()
            .map(|candidate| candidate.key.clone())
            .collect();
        self.discovery
            .candidates
            .retain(|candidate| !imported.contains(&candidate.key));
        self.discovery.selected.clear();
        self.discovery.importing = false;
        self.discovery.error = None;
        let mut message = if outcome.added.is_empty() {
            "No games were added.".to_string()
        } else {
            format!(
                "Added {} {} to the library.",
                outcome.added.len(),
                if outcome.added.len() == 1 {
                    "game"
                } else {
                    "games"
                }
            )
        };
        for skipped in outcome.skipped {
            message.push(' ');
            message.push_str(&skipped);
        }
        self.discovery.status = Some(message);
        self.row = self.row.min(self.rows().len().saturating_sub(1));
    }
}

/// The Discovery rows' state: the stored decisions, the candidates the last scan
/// produced, and which of them are ticked for import. The candidates are
/// deliberately not persisted: a scan is cheap to repeat and a stale list would
/// survive a library change it no longer matches.
#[derive(Debug, Clone, Default)]
pub struct DiscoveryState {
    pub store: DiscoveryStore,
    pub candidates: Vec<DiscoveryCandidate>,
    pub selected: std::collections::BTreeSet<String>,
    pub folder_input: String,
    pub scanning: bool,
    pub importing: bool,
    pub status: Option<String>,
    pub error: Option<String>,
    pub loaded: bool,
}

/// What a completed import changed, carried back to the interface.
#[derive(Debug, Clone)]
pub struct DiscoveryOutcome {
    pub store: DiscoveryStore,
    pub added: Vec<DiscoveryCandidate>,
    pub skipped: Vec<String>,
}

/// Read the settings off the UI thread.
pub fn load(backend: Arc<dyn DataBackend>) -> Task<Message> {
    Task::perform(
        async move {
            // A missing or unreadable file is defaults, matching every other
            // reader of this file; the error text is never shown for a read
            // failure, because defaults are a valid answer.
            let settings = silo_core::settings::load_settings(&*backend);
            SettingsMessage::Loaded(settings)
        },
        Message::Settings,
    )
}

/// Read the stored discovery decisions off the UI thread.
pub fn load_discovery(backend: Arc<dyn DataBackend>) -> Task<Message> {
    Task::perform(async move { discovery::load(&*backend) }, |store| {
        Message::Settings(SettingsMessage::DiscoveryLoaded(store))
    })
}

/// Persist the decisions file through the shared store.
pub fn save_discovery(backend: Arc<dyn DataBackend>, store: DiscoveryStore) -> Task<Message> {
    Task::perform(
        async move { discovery::save(&*backend, &store).map_err(String::from) },
        |result| Message::Settings(SettingsMessage::DiscoverySaved(result)),
    )
}

/// Scan every registered folder. The rules (identity, duplicate suppression,
/// pending decisions) are the shared ones the Tauri adapter runs. The scan runs
/// off the UI thread and only saves decisions; it never writes the library.
pub fn scan(
    backend: Arc<dyn DataBackend>,
    mut store: DiscoveryStore,
    root: std::path::PathBuf,
) -> Task<Message> {
    Task::perform(
        async move {
            let folders = store.folders.clone();
            let own_exe = std::env::current_exe().ok();
            let mut own_dirs = Vec::new();
            if let Some(parent) = own_exe.as_deref().and_then(std::path::Path::parent) {
                own_dirs.push(parent.to_path_buf());
            }
            own_dirs.push(root);
            if let Ok(local) = std::env::var("LOCALAPPDATA") {
                own_dirs.push(std::path::PathBuf::from(local));
            }
            let scanned =
                silo_platform::discovery::scan_candidates(&folders, own_exe.as_deref(), &own_dirs);
            let library: Vec<String> = silo_core::library_write::load_games(&*backend)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|game| game.exe_path)
                .collect();
            let fresh = discovery::keep_new_candidates(scanned, &library, &store);
            let seen_at = silo_core::session::now_rfc3339();
            discovery::remember_pending(&mut store, &fresh, &seen_at);
            match discovery::save(&*backend, &store) {
                Ok(()) => Ok((store, fresh)),
                Err(error) => Err(error.to_string()),
            }
        },
        |result| Message::Settings(SettingsMessage::DiscoveryScanned(result)),
    )
}

/// Add the ticked candidates to the library through the shared, locked import.
pub fn import(
    backend: Arc<dyn DataBackend>,
    mut store: DiscoveryStore,
    candidates: Vec<DiscoveryCandidate>,
) -> Task<Message> {
    Task::perform(
        async move {
            let seen_at = silo_core::session::now_rfc3339();
            match discovery::import_candidates(&*backend, &mut store, &candidates, &seen_at) {
                Ok(outcome) => {
                    if let Err(error) = discovery::save(&*backend, &store) {
                        return Err(error.to_string());
                    }
                    Ok(DiscoveryOutcome {
                        store,
                        added: outcome
                            .added
                            .iter()
                            .filter_map(|game| {
                                candidates
                                    .iter()
                                    .find(|candidate| candidate.name == game.name)
                                    .cloned()
                            })
                            .collect(),
                        skipped: outcome.skipped,
                    })
                }
                Err(error) => Err(error.to_string()),
            }
        },
        |result| Message::Settings(SettingsMessage::DiscoveryImported(Box::new(result))),
    )
}

/// Save the exposed fields through the locked shared service.
pub fn save(backend: Arc<dyn DataBackend>, values: Settings) -> Task<Message> {
    Task::perform(
        async move {
            let result = settings::update_settings(&*backend, |stored| {
                // Only the fields this screen owns are written. Anything else in
                // a newer settings file (or written by the other application) is
                // left exactly as the locked read found it.
                stored.sgdb_api_key = values.sgdb_api_key.clone();
                stored.show_game_titles = values.show_game_titles;
                stored.close_behaviour = values.close_behaviour;
                Ok(())
            })
            .map_err(String::from);
            SettingsMessage::Saved(result)
        },
        Message::Settings,
    )
}

/// One message from the settings screen or its services.
#[derive(Debug, Clone)]
pub enum SettingsMessage {
    /// Up/down inside the page.
    Move(isize),
    Activate,
    /// A row was clicked: focus it and activate it in one gesture.
    ActivateRow(usize),
    KeyChanged(String),
    /// Enter in the key field, or focus leaving it.
    KeyCommitted,
    Reveal(bool),
    /// Toggle "Show game titles"; saved as it changes.
    ToggleShowTitles,
    /// One close-behaviour radio; saved as it changes.
    SetCloseBehaviour(CloseBehaviour),
    ToggleForceMotion,
    /// The initial read finished.
    Loaded(Settings),
    /// The write finished.
    Saved(Result<Settings, String>),
    /// Leave the screen.
    Close,
    /// The stored discovery decisions were read.
    DiscoveryLoaded(DiscoveryStore),
    /// The typed scan folder changed.
    DiscoveryFolderChanged(String),
    /// Register the typed folder and persist the store.
    DiscoveryAddFolder,
    /// Scan the registered folders off the UI thread.
    DiscoveryScan,
    /// A scan finished: the saved decisions and its new candidates.
    DiscoveryScanned(Result<(DiscoveryStore, Vec<DiscoveryCandidate>), String>),
    /// Tick or untick one discovered game.
    DiscoveryToggleCandidate(usize),
    /// Unregister one folder and persist the store.
    DiscoveryRemoveFolder(usize),
    /// Import the ticked candidates through the shared library store.
    DiscoveryImport,
    DiscoveryImported(Box<Result<DiscoveryOutcome, String>>),
    /// A discovery-store write finished.
    DiscoverySaved(Result<(), String>),
}

#[cfg(test)]
mod tests {
    use super::*;
    use silo_core::persistence::{MemoryBackend, PersistenceError};

    #[test]
    fn the_page_is_the_references_four_blocks_in_order() {
        assert_eq!(
            Group::ALL.map(Group::heading),
            [None, None, Some("Advanced"), Some("About")],
            "only Advanced and About carry a heading in the reference"
        );

        let rows = SettingsState::new().rows();
        let headings: Vec<&str> = rows.iter().filter_map(|row| row.heading_before()).collect();
        assert_eq!(headings, vec!["Advanced", "About"]);

        // Document order: backup, store, key, scan, close, toggles, advanced, about.
        assert_eq!(rows[0], Row::BackupExport);
        assert_eq!(rows[2], Row::StoreSteam);
        assert_eq!(rows[5], Row::ApiKey);
        assert_eq!(rows[8], Row::DiscoveryFolderInput);
        assert_eq!(rows[11], Row::CloseAsk);
        assert_eq!(rows[12], Row::CloseTray);
        assert_eq!(rows[13], Row::CloseExit);
        assert_eq!(rows[14], Row::ShowTitles);
        assert_eq!(rows[15], Row::AlwaysAnimate);
        assert_eq!(rows[16], Row::BackupManager);
        assert_eq!(
            rows[17],
            Row::Migration,
            "the migration dialog sits in Advanced"
        );
        assert_eq!(rows[20], Row::CheckUpdates);
        assert_eq!(rows[21], Row::ReleaseNotes);
        assert_eq!(*rows.last().unwrap(), Row::Licenses);
    }

    fn candidate(key: &str, name: &str, folder: &str) -> DiscoveryCandidate {
        DiscoveryCandidate {
            key: key.to_string(),
            name: name.to_string(),
            exe_path: format!("{folder}/{name}.exe"),
            install_dir: format!("{folder}/{name}"),
            folder: folder.to_string(),
        }
    }

    #[test]
    fn a_toggle_saves_only_when_the_stored_value_changes() {
        let mut state = SettingsState::new();
        state.install(Settings::default());

        assert!(state.toggle_show_titles(), "the value changed");
        assert!(state.values.show_game_titles);
        // A confirmed write makes the next toggle a fresh change again.
        let saved = Settings {
            show_game_titles: true,
            ..Default::default()
        };
        state.absorb_saved(saved);
        assert!(state.toggle_show_titles(), "back to false is a change");
        assert!(!state.values.show_game_titles);
    }

    #[test]
    fn a_control_that_changes_nothing_does_not_write() {
        let mut state = SettingsState::new();
        state.install(Settings::default());
        assert!(!state.set_close_behaviour(CloseBehaviour::AskEveryTime));
        assert!(state.set_close_behaviour(CloseBehaviour::ExitApplication));
        assert_eq!(
            state.values.close_behaviour,
            CloseBehaviour::ExitApplication
        );
        state.absorb_saved(Settings {
            close_behaviour: CloseBehaviour::ExitApplication,
            ..Default::default()
        });
        assert!(
            !state.set_close_behaviour(CloseBehaviour::ExitApplication),
            "pressing the stored choice again writes nothing"
        );
    }

    #[test]
    fn a_failed_write_is_reported_and_the_screen_returns_to_the_stored_values() {
        let backend = FailingBackend;
        let result = settings::update_settings(&backend, |stored| {
            stored.show_game_titles = true;
            Ok(())
        });
        assert!(result.is_err());

        let mut state = SettingsState::new();
        state.install(Settings::default());
        state.values.show_game_titles = true;
        state.absorb_failure("the disk is full".to_string());
        assert!(!state.values.show_game_titles, "the UI no longer lies");
        assert_eq!(state.error.as_deref(), Some("the disk is full"));
        assert_eq!(
            state.persisted.close_behaviour,
            CloseBehaviour::AskEveryTime,
            "the close policy still reads the stored value"
        );
    }

    #[test]
    fn the_close_policy_reads_the_last_confirmed_write() {
        let mut state = SettingsState::new();
        state.install(Settings::default());
        state.set_close_behaviour(CloseBehaviour::MinimiseToTray);
        assert_eq!(
            state.persisted.close_behaviour,
            CloseBehaviour::AskEveryTime,
            "an unconfirmed edit is not the policy"
        );
        state.absorb_saved(Settings {
            close_behaviour: CloseBehaviour::MinimiseToTray,
            ..Default::default()
        });
        assert_eq!(
            state.persisted.close_behaviour,
            CloseBehaviour::MinimiseToTray
        );
    }

    #[test]
    fn committing_the_key_trims_it_and_ignores_an_unchanged_value() {
        let mut state = SettingsState::new();
        state.install(Settings::default());
        state.set_key("  abc  ".into());
        assert!(state.commit_key());
        assert_eq!(state.values.sgdb_api_key.as_deref(), Some("abc"));

        state.set_key("abc".into());
        assert!(!state.commit_key(), "the stored key already matches");

        state.set_key("   ".into());
        assert!(!state.commit_key(), "clearing an empty key writes nothing");
    }

    #[test]
    fn discovery_rows_follow_the_scan_and_selection() {
        let mut state = SettingsState::new();
        state.install(Settings::default());
        assert_eq!(state.rows().len(), 23, "no folders and no candidates");
        state.absorb_scan(
            DiscoveryStore::default(),
            vec![candidate("a|game.exe", "A", "C:/Games")],
        );
        assert_eq!(state.rows().len(), 25, "one game adds two rows");
        assert_eq!(
            state.selected_candidates().len(),
            1,
            "new games start ticked"
        );

        state.row = 11;
        assert_eq!(state.focused_row(), Row::Candidate(0));
        state.toggle_candidate(0);
        assert!(state.selected_candidates().is_empty());

        state.discovery.store.add_folder("C:/Games");
        assert_eq!(state.rows().len(), 26);
        let folder_row = state.rows().iter().position(|row| *row == Row::Folder(0));
        assert_eq!(folder_row, Some(8), "folders sit before the folder field");
        state.remove_folder(0);
        assert!(state.discovery.store.folders.is_empty());
    }

    #[test]
    fn a_missing_scan_folder_is_refused_and_a_real_one_is_registered() {
        let mut state = SettingsState::new();
        state.discovery.folder_input = "C:/definitely-not-a-real-silo-folder".to_string();
        assert!(state.add_folder().is_err());
        assert!(state.discovery.store.folders.is_empty());

        let dir = std::env::temp_dir();
        state.discovery.folder_input = dir.to_string_lossy().into_owned();
        assert!(state.add_folder().unwrap());
        assert_eq!(state.discovery.store.folders.len(), 1);
        assert!(state.discovery.folder_input.is_empty());
        // Registering it a second time changes nothing.
        state.discovery.folder_input = dir.to_string_lossy().into_owned();
        assert!(!state.add_folder().unwrap());
        assert_eq!(state.discovery.store.folders.len(), 1);
    }

    #[test]
    fn an_import_removes_only_the_games_it_added() {
        let mut state = SettingsState::new();
        state.absorb_scan(
            DiscoveryStore::default(),
            vec![
                candidate("a|game.exe", "A", "C:/Games"),
                candidate("b|game.exe", "B", "C:/Games"),
            ],
        );
        let outcome = DiscoveryOutcome {
            store: DiscoveryStore::default(),
            added: vec![state.discovery.candidates[0].clone()],
            skipped: vec!["B is already in your library.".to_string()],
        };
        state.absorb_import(outcome);
        assert_eq!(state.discovery.candidates.len(), 1);
        assert_eq!(state.discovery.candidates[0].name, "B");
        assert!(state.discovery.selected.is_empty());
        assert!(
            state
                .discovery
                .status
                .as_deref()
                .unwrap()
                .contains("already in your library")
        );
    }

    #[test]
    fn navigation_wraps_the_whole_page() {
        let mut state = SettingsState::new();
        assert_eq!(state.focused_row(), Row::BackupExport);
        state.step_row(-1);
        assert_eq!(state.focused_row(), Row::Licenses, "wraps to the end");
        state.step_row(1);
        assert_eq!(state.focused_row(), Row::BackupExport);
    }

    #[test]
    fn force_motion_is_local_to_the_run() {
        let mut state = SettingsState::new();
        let before = state.persisted.clone();
        state.toggle_force_motion();
        assert!(state.force_motion);
        assert!(!state.values.show_game_titles);
        assert_eq!(
            state.persisted.close_behaviour, before.close_behaviour,
            "toggling it writes nothing"
        );
    }

    struct FailingBackend;

    impl DataBackend for FailingBackend {
        fn read(&self, _file: &str) -> Result<Option<Vec<u8>>, PersistenceError> {
            Ok(None)
        }
        fn write(&self, file: &str, _bytes: &[u8]) -> Result<(), PersistenceError> {
            Err(PersistenceError::io(file, "the disk is full"))
        }
        fn remove(&self, _file: &str) -> Result<(), PersistenceError> {
            Ok(())
        }
        fn lock(
            &self,
            _wait: std::time::Duration,
        ) -> Result<Box<dyn silo_core::persistence::WriteGuard + '_>, PersistenceError> {
            Ok(Box::new(()))
        }
    }

    #[test]
    fn a_save_round_trip_updates_the_confirmed_baseline() {
        let backend = MemoryBackend::new();
        let values = Settings {
            show_game_titles: true,
            sgdb_api_key: Some("abc".into()),
            ..Default::default()
        };
        let saved = settings::update_settings(&backend, |stored| {
            stored.sgdb_api_key = values.sgdb_api_key.clone();
            stored.show_game_titles = values.show_game_titles;
            Ok(())
        })
        .unwrap();
        let mut state = SettingsState::new();
        state.install(saved);
        assert!(state.persisted.show_game_titles);
        assert_eq!(state.persisted.sgdb_api_key.as_deref(), Some("abc"));
        assert!(state.toggle_show_titles(), "turning it off is a change");
        assert!(!state.values.show_game_titles);
    }
}
