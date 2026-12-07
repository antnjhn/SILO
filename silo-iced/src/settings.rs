//! The native Settings screen's state and off-thread services.
//!
//! The screen edits one draft and saves it through `silo_core::settings`' locked
//! read-modify-write, exactly like the Tauri application. Nothing here writes
//! `settings.json` directly, and only the fields this screen exposes are copied
//! into the stored document, so a concurrent change to a field it does not show
//! survives.
//!
//! Navigation is intentionally simple and input-agnostic: Up/Down move between
//! the rows of the current section, Left/Right change section, Enter activates
//! the focused row, Escape returns to the library through the shared back
//! priority. The section list is also clickable.

use std::sync::Arc;

use iced::Task;
use silo_core::DataBackend;
use silo_core::discovery::{self, DiscoveryCandidate, DiscoveryStore};
use silo_core::settings::{self, CloseBehaviour, Settings};

use crate::app::Message;

/// One page of the settings sidebar. Only sections with real stored fields are
/// listed: the Tauri settings file has no accent colour, backup count, library
/// path or controller tuning, so inventing those pages would be a facade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Library,
    Discovery,
    Window,
    Artwork,
    Updates,
}

impl Section {
    pub const ALL: [Section; 5] = [
        Section::Library,
        Section::Discovery,
        Section::Window,
        Section::Artwork,
        Section::Updates,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Section::Library => "Library",
            Section::Discovery => "Discovery",
            Section::Window => "Window",
            Section::Artwork => "Artwork",
            Section::Updates => "Updates",
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Section::Library => "What the library shows.",
            Section::Discovery => {
                "Folders SILO scans for installed games. Nothing is added without your \
                 selection."
            }
            Section::Window => "What the close button does.",
            Section::Artwork => {
                "Artwork provider credentials. Stored in settings.json and never shown in logs."
            }
            Section::Updates => "How SILO checks for new versions.",
        }
    }

    pub fn index(self) -> usize {
        Section::ALL
            .iter()
            .position(|section| *section == self)
            .unwrap_or(0)
    }
}

/// A focusable row. Rows are derived from the section, never stored, so a value
/// can not get out of step with the row it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    ShowTitles,
    CloseBehaviour,
    ApiKey,
    RevealKey,
    CheckUpdates,
    DiscoveryEnabled,
    DiscoveryFolderInput,
    DiscoveryAddFolder,
    DiscoveryScan,
    DiscoveryImport,
    /// One discovered game; activating toggles whether it will be imported.
    Candidate(usize),
    /// One registered scan folder; activating unregisters it.
    Folder(usize),
}

impl Row {
    pub fn label(self) -> &'static str {
        match self {
            Row::ShowTitles => "Show game titles",
            Row::CloseBehaviour => "Close button",
            Row::ApiKey => "SteamGridDB API key",
            Row::RevealKey => "Show the key on screen",
            Row::CheckUpdates => "Check for updates on launch",
            Row::DiscoveryEnabled => "Scan for new games",
            Row::DiscoveryFolderInput => "Folder to scan",
            Row::DiscoveryAddFolder => "Register this folder",
            Row::DiscoveryScan => "Scan now",
            Row::DiscoveryImport => "Add selected games",
            Row::Candidate(_) => "Discovered game",
            Row::Folder(_) => "Registered folder",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Row::ShowTitles => "Draws the game's name over its artwork when no logo is available.",
            Row::CloseBehaviour => {
                "Ask every time opens a confirmation; minimising keeps SILO running."
            }
            Row::ApiKey => {
                "Used only for SteamGridDB artwork lookups. Leave empty to disable them."
            }
            Row::RevealKey => "The key is masked unless this is on.",
            Row::CheckUpdates => {
                "Only the stored preference; SILO's native updater is not installed yet."
            }
            Row::DiscoveryEnabled => {
                "Scanning is off by default until you register a folder. Disabling keeps every \
                 folder and remembered decision."
            }
            Row::DiscoveryFolderInput => {
                "Type the folder that holds your game installations, then register it. \
                 Sub-folders are searched."
            }
            Row::DiscoveryAddFolder => "A folder that does not exist is refused.",
            Row::DiscoveryScan => {
                "Reads the registered folders only. Nothing is written to your library by a scan."
            }
            Row::DiscoveryImport => {
                "Adds the games you selected through the shared library store. A game already \
                 in the library is never added twice."
            }
            Row::Candidate(_) => {
                "Found by the last scan. Activate to include it in the next import."
            }
            Row::Folder(_) => "Activate to stop scanning this folder. Its games are left alone.",
        }
    }
}

/// The rows of one section that do not depend on loaded data, in focus order.
pub fn base_rows(section: Section) -> &'static [Row] {
    match section {
        Section::Library => &[Row::ShowTitles],
        Section::Discovery => &[
            Row::DiscoveryEnabled,
            Row::DiscoveryFolderInput,
            Row::DiscoveryAddFolder,
            Row::DiscoveryScan,
            Row::DiscoveryImport,
        ],
        Section::Window => &[Row::CloseBehaviour],
        Section::Artwork => &[Row::ApiKey, Row::RevealKey],
        Section::Updates => &[Row::CheckUpdates],
    }
}

/// The settings screen's state. It exists for the whole application run so the
/// close policy can read the last save, but `open` decides whether the screen is
/// the visible route.
#[derive(Debug, Clone)]
pub struct SettingsState {
    /// The values the screen is editing.
    pub draft: Settings,
    /// The values last confirmed by the store. The close policy reads these, so
    /// an unsaved draft can never alter what closing the window does.
    pub stored: Settings,
    pub section: Section,
    pub row: usize,
    /// True while the initial read is in flight.
    pub loading: bool,
    pub saving: bool,
    pub status: Option<String>,
    pub error: Option<String>,
    pub reveal_key: bool,
    /// True once the screen has been opened at least once; the view uses it to
    /// say "loading" honestly instead of showing defaults as if they were read.
    pub loaded: bool,
    /// The Discovery section's stored decisions and the last scan's candidates.
    pub discovery: DiscoveryState,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsState {
    pub fn new() -> Self {
        Self {
            draft: Settings::default(),
            stored: Settings::default(),
            section: Section::Library,
            row: 0,
            loading: false,
            saving: false,
            status: None,
            error: None,
            reveal_key: false,
            loaded: false,
            discovery: DiscoveryState::default(),
        }
    }

    /// Install a read result. The draft and the stored copy start identical.
    pub fn install(&mut self, settings: Settings) {
        self.draft = settings.clone();
        self.stored = settings;
        self.loading = false;
        self.loaded = true;
        self.saving = false;
        self.error = None;
        self.row = self.row.min(self.current_rows().len().saturating_sub(1));
    }

    /// Every focusable row of the current section. Discovery appends one row per
    /// candidate and per registered folder, so a scan result is navigable with
    /// exactly the same keys as a stored setting.
    pub fn current_rows(&self) -> Vec<Row> {
        self.rows_for(self.section)
    }

    /// Every row of one section, including the discovery lists for the section
    /// that owns them. The screen shows all sections in one scroll, so it needs
    /// each section's rows, not just the focused section's.
    pub fn rows_for(&self, section: Section) -> Vec<Row> {
        let mut rows = base_rows(section).to_vec();
        if section == Section::Discovery {
            rows.extend((0..self.discovery.candidates.len()).map(Row::Candidate));
            rows.extend((0..self.discovery.store.folders.len()).map(Row::Folder));
        }
        rows
    }

    pub fn focused_row(&self) -> Row {
        let rows = self.current_rows();
        rows[self.row.min(rows.len() - 1)]
    }

    pub fn dirty(&self) -> bool {
        self.draft.sgdb_api_key != self.stored.sgdb_api_key
            || self.draft.show_game_titles != self.stored.show_game_titles
            || self.draft.check_updates_on_launch != self.stored.check_updates_on_launch
            || self.draft.close_behaviour != self.stored.close_behaviour
    }

    /// Begin editing: keep the stored values as the baseline for "dirty".
    pub fn begin(&mut self) {
        self.status = None;
        self.error = None;
        self.loading = self.loaded;
        if !self.loaded {
            self.loading = true;
        }
    }

    pub fn step_section(&mut self, delta: isize) {
        let index = self.section.index() as isize + delta;
        let len = Section::ALL.len() as isize;
        let index = index.rem_euclid(len) as usize;
        self.section = Section::ALL[index];
        self.row = 0;
    }

    /// Select a section directly (a sidebar click).
    pub fn choose(&mut self, index: usize) {
        self.section = Section::ALL[index.min(Section::ALL.len() - 1)];
        self.row = 0;
    }

    pub fn step_row(&mut self, delta: isize) {
        let len = self.current_rows().len() as isize;
        if len == 0 {
            return;
        }
        self.row = (self.row as isize + delta).rem_euclid(len) as usize;
    }

    /// Activate the focused row. Toggles change the draft; the key row reports
    /// that its field should take focus.
    pub fn activate(&mut self) -> Option<Row> {
        match self.focused_row() {
            Row::ShowTitles => {
                self.draft.show_game_titles = !self.draft.show_game_titles;
                None
            }
            Row::CheckUpdates => {
                self.draft.check_updates_on_launch = !self.draft.check_updates_on_launch;
                None
            }
            Row::CloseBehaviour => {
                self.draft.close_behaviour = match self.draft.close_behaviour {
                    CloseBehaviour::AskEveryTime => CloseBehaviour::MinimiseToTray,
                    CloseBehaviour::MinimiseToTray => CloseBehaviour::ExitApplication,
                    CloseBehaviour::ExitApplication => CloseBehaviour::AskEveryTime,
                };
                None
            }
            Row::RevealKey => {
                self.reveal_key = !self.reveal_key;
                None
            }
            // The discovery rows and the API key row act through their own
            // handler in the application state, which needs the backend.
            other => Some(other),
        }
    }

    // ── Discovery ──────────────────────────────────────────────────────────

    pub fn install_discovery(&mut self, store: DiscoveryStore) {
        self.discovery.store = store;
        self.discovery.loaded = true;
        self.discovery.scanning = false;
        self.row = self.row.min(self.current_rows().len().saturating_sub(1));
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
        self.row = self.row.min(self.current_rows().len().saturating_sub(1));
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
        self.row = self.row.min(self.current_rows().len().saturating_sub(1));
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
        self.row = self.row.min(self.current_rows().len().saturating_sub(1));
    }

    pub fn set_key(&mut self, value: String) {
        self.draft.sgdb_api_key = if value.trim().is_empty() {
            None
        } else {
            Some(value)
        };
    }

    /// Leave the screen without saving: the draft returns to the stored values.
    pub fn cancel(&mut self) {
        self.draft = self.stored.clone();
        self.status = None;
        self.error = None;
    }
}

/// The Discovery section's state: the stored decisions, the candidates the last
/// scan produced, and which of them are ticked for import. The candidates are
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
pub fn save(backend: Arc<dyn DataBackend>, draft: Settings) -> Task<Message> {
    Task::perform(
        async move {
            let result = settings::update_settings(&*backend, |stored| {
                // Only the fields this screen owns are written. Anything else in
                // a newer settings file (or written by the other application) is
                // left exactly as the locked read found it.
                stored.sgdb_api_key = draft.sgdb_api_key.clone();
                stored.show_game_titles = draft.show_game_titles;
                stored.check_updates_on_launch = draft.check_updates_on_launch;
                stored.close_behaviour = draft.close_behaviour;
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
    /// Left/right in the section list.
    Section(isize),
    /// A section was clicked in the sidebar.
    Choose(usize),
    /// Up/down inside the current section.
    Move(isize),
    Activate,
    /// A row was clicked and should take focus before acting.
    Focus(usize),
    /// A row was clicked: focus it and activate it in one gesture.
    ActivateRow(usize),
    /// A row in another section was clicked: switch to that section, focus the
    /// row, and activate it in one gesture.
    ActivateIn(Section, usize),
    KeyChanged(String),
    Reveal(bool),
    Save,
    /// The initial read finished.
    Loaded(Settings),
    /// The save finished.
    Saved(Result<Settings, String>),
    /// Leave the screen, discarding unsaved changes.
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
    fn sections_only_list_real_settings() {
        let labels: Vec<&str> = Section::ALL.iter().map(|section| section.label()).collect();
        assert_eq!(
            labels,
            vec!["Library", "Discovery", "Window", "Artwork", "Updates"]
        );
        for section in Section::ALL {
            assert!(!base_rows(section).is_empty(), "{section:?} has no rows");
        }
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
    fn discovery_rows_follow_the_scan_and_selection() {
        let mut state = SettingsState::new();
        state.install(Settings::default());
        state.section = Section::Discovery;
        state.absorb_scan(
            DiscoveryStore::default(),
            vec![candidate("a|game.exe", "A", "C:/Games")],
        );
        assert_eq!(state.current_rows().len(), 6, "five actions and one game");
        assert_eq!(
            state.selected_candidates().len(),
            1,
            "new games start ticked"
        );
        state.row = 5;
        assert_eq!(state.focused_row(), Row::Candidate(0));
        state.toggle_candidate(0);
        assert!(state.selected_candidates().is_empty());

        state.discovery.store.add_folder("C:/Games");
        assert_eq!(state.current_rows().len(), 7);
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
    fn navigation_wraps_rows_and_sections() {
        let mut state = SettingsState::new();
        assert_eq!(state.section, Section::Library);
        state.step_section(-1);
        assert_eq!(state.section, Section::Updates);
        state.step_section(1);
        assert_eq!(state.section, Section::Library);
        assert_eq!(state.focused_row(), Row::ShowTitles);
    }

    #[test]
    fn activating_a_toggle_marks_the_draft_dirty_and_cancel_reverts() {
        let mut state = SettingsState::new();
        state.install(Settings::default());
        assert!(!state.dirty());

        state.activate();
        assert!(state.draft.show_game_titles);
        assert!(state.dirty());
        state.cancel();
        assert!(!state.draft.show_game_titles);
        assert!(!state.dirty());
    }

    #[test]
    fn the_key_row_asks_for_text_focus_instead_of_toggling() {
        let mut state = SettingsState::new();
        state.section = Section::Artwork;
        state.row = 0;
        assert_eq!(state.activate(), Some(Row::ApiKey));
        state.set_key("  key  ".into());
        assert_eq!(state.draft.sgdb_api_key.as_deref(), Some("  key  "));
    }

    #[test]
    fn install_keeps_an_unsaved_draft_from_affecting_the_close_policy() {
        let mut state = SettingsState::new();
        state.install(Settings::default());
        state.draft.close_behaviour = CloseBehaviour::ExitApplication;
        assert_eq!(state.stored.close_behaviour, CloseBehaviour::AskEveryTime);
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
    fn a_save_failure_is_reported_and_the_stored_values_stay() {
        // The service is what fails; the state must not pretend it succeeded.
        let backend = FailingBackend;
        let result = settings::update_settings(&backend, |stored| {
            stored.show_game_titles = true;
            Ok(())
        });
        assert!(result.is_err());
        let mut state = SettingsState::new();
        state.install(Settings::default());
        state.draft.show_game_titles = true;
        // No install on failure: the stored baseline is unchanged.
        assert!(!state.stored.show_game_titles);
    }

    #[test]
    fn a_save_round_trip_updates_the_stored_copy() {
        let backend = MemoryBackend::new();
        let draft = Settings {
            show_game_titles: true,
            sgdb_api_key: Some("abc".into()),
            ..Default::default()
        };
        let saved = settings::update_settings(&backend, |stored| {
            stored.sgdb_api_key = draft.sgdb_api_key.clone();
            stored.show_game_titles = draft.show_game_titles;
            Ok(())
        })
        .unwrap();
        let mut state = SettingsState::new();
        state.install(saved);
        assert!(!state.dirty());
        assert!(state.stored.show_game_titles);
        assert_eq!(state.stored.sgdb_api_key.as_deref(), Some("abc"));
    }
}
