//! The Iced application state and its message loop.
//!
//! The native frontend reads the real library through `silo_core` and writes
//! only through the shared locked services. Loading happens on an executor
//! thread; artwork is decoded on an
//! executor thread and cached under a bounded budget. The UI thread only ever
//! assembles views from what is already in memory.
//!
//! Invariants worth keeping:
//!
//! * the selected game is one `focus: Option<usize>` and every displayed value is
//!   derived from it, so switching games cannot leave the previous game's stats
//!   or artwork on screen;
//! * route, library layer, dock focus and the modal stack all live in one
//!   [`Navigation`] value, and `Navigation::focus()` is the only answer to "what
//!   has focus?";
//! * `Back` is one operation with one priority order, so Escape and controller B
//!   cannot drift apart;
//! * while a dialog is open it owns every navigation action;
//! * a dock button that has no service behind it says so instead of pretending to
//!   succeed.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use iced::futures::SinkExt;
use iced::keyboard;
use iced::widget::image::Handle;
use iced::{Subscription, Task};
use silo_core::removal::RemovalAction;
use silo_core::session::{self, GamingSessionJournal, RecoveryAction};
use silo_core::{DataBackend, Game, GamePatch, LibraryLoad, LibraryRepository, Recovery};
use silo_platform::process::{ProcessIdentity, ProcessStatus};
use silo_platform::session::{Session, SessionLedger, SessionObservation};
use silo_platform::window::{self as platform_window, Surface, WindowAction};

use crate::action::{LibraryMode, UiAction, action_for_key};
use crate::app_paths;
use crate::artpicker::{self, ArtPicker, GifPolicy, Role};
use crate::artwork::{self, ArtworkCache, DecodedArtwork, Fingerprint};
use crate::controller::{self, ControllerOutput};
use crate::format;
use crate::game_actions::{self, Availability, GameIntent};
use crate::launch;
use crate::navigation::{
    FocusOrigin, FocusTarget, Modal, ModalChoice, ModalState, Navigation, Route,
};
use crate::persistence::{self, BackupOverview, RecoveryOutcome};
use crate::removal;
use crate::settings::{self as settings_screen, Row, SettingsMessage, SettingsState};
use crate::stats::{ChartKind, StatsMessage, StatsState, StatsView};

use crate::topnav::{LibrarySort, TopNav};
use crate::wallpaper::Wallpaper;
use silo_core::saveguard::BackupSnapshot;
use silo_core::settings::CloseBehaviour;

pub use crate::game_actions::DockAction;

/// How many upcoming games have their wallpaper decoded ahead of time. One is
/// enough to make the next press feel instant without preloading a library.
pub const PRELOAD_AHEAD: usize = 1;

/// How often a live session's durable checkpoint is refreshed. A crash can lose
/// at most this much of the lower bound used by recovery.
pub const CHECKPOINT_SECONDS: u64 = 15;

/// Which artwork slot a decode belongs to; the two have different size limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtworkRole {
    Wallpaper,
    Logo,
    /// A logo drawn in the library rail, which shows every game at once.
    Rail,
}

impl ArtworkRole {
    pub fn max_dimension(self) -> u32 {
        match self {
            ArtworkRole::Wallpaper => artwork::WALLPAPER_MAX_DIMENSION,
            ArtworkRole::Logo | ArtworkRole::Rail => artwork::LOGO_MAX_DIMENSION,
        }
    }
}

/// What the library currently looks like to the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryStatus {
    Loading,
    Loaded,
    /// The file exists and holds no games.
    Empty,
    /// There is no library file at all: a fresh installation.
    Missing,
    Failed(String),
}

/// A library load, flattened so a message can carry it without lifetimes.
#[derive(Debug, Clone, Default)]
pub struct LoadedLibrary {
    pub games: Vec<Game>,
    pub warning: Option<String>,
    pub problem: Option<String>,
    pub missing: bool,
}

impl From<LibraryLoad> for LoadedLibrary {
    fn from(load: LibraryLoad) -> Self {
        let (problem, missing) = match &load.recovery {
            Recovery::Failed(error) => (Some(error.to_string()), false),
            Recovery::Missing => (None, true),
            Recovery::Clean | Recovery::FromBackup => (None, false),
        };
        let warning = load.warning();
        Self {
            games: load.games,
            warning,
            problem,
            missing,
        }
    }
}

/// One editable field of the Edit dialog. The values live in [`EditDraft`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditField {
    Name,
    Executable,
    SaveFolder,
    Tags,
    Backups,
}

/// The stored launch preference, presented as three choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchTargetChoice {
    Auto,
    Launcher,
    Game,
}

impl LaunchTargetChoice {
    pub const ALL: [LaunchTargetChoice; 3] = [
        LaunchTargetChoice::Auto,
        LaunchTargetChoice::Launcher,
        LaunchTargetChoice::Game,
    ];

    pub fn from_stored(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("launcher") => LaunchTargetChoice::Launcher,
            Some("game") => LaunchTargetChoice::Game,
            _ => LaunchTargetChoice::Auto,
        }
    }

    pub fn stored(self) -> &'static str {
        match self {
            LaunchTargetChoice::Auto => "auto",
            LaunchTargetChoice::Launcher => "launcher",
            LaunchTargetChoice::Game => "game",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LaunchTargetChoice::Auto => "Auto",
            LaunchTargetChoice::Launcher => "Launcher",
            LaunchTargetChoice::Game => "Game",
        }
    }
}

/// The values the Edit dialog shows and saves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditDraft {
    pub game_id: String,
    pub name: String,
    pub exe_path: String,
    pub save_path: String,
    pub tags: String,
    pub backup_count: String,
    pub launch_target: LaunchTargetChoice,
    /// Artwork chosen with the picker, waiting for the record to exist. The file
    /// is filed beside the other artwork under the conventional name when the
    /// game is saved, exactly as the Tauri adapter files a pick.
    pub logo_pick: Option<std::path::PathBuf>,
    pub wallpaper_pick: Option<std::path::PathBuf>,
    /// True between the save request and its result: the dialog refuses a second
    /// save and nothing is reported as stored until the result arrives.
    pub saving: bool,
}

/// The open SaveGuard dialog's data. It is tied to the game selected when the
/// dialog opened; the modal stack prevents that selection from changing while
/// it is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupState {
    pub game_id: String,
    pub game_name: String,
    pub save_path: PathBuf,
    pub snapshots: Vec<BackupSnapshot>,
    pub selected: usize,
    pub existing_files: usize,
    pub loading: bool,
    pub busy: bool,
    /// The reason this game cannot be backed up or restored right now.
    pub problem: Option<String>,
}

impl BackupState {
    pub fn selected_snapshot(&self) -> Option<&BackupSnapshot> {
        self.snapshots.get(self.selected)
    }
}

/// The two whole-library transfer dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferMode {
    Export,
    Import,
}

/// The Import or Export dialog. `path` is the destination for an export and the
/// archive to inspect for an import; both are typed because the native frontend
/// has no platform file picker yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferState {
    pub mode: TransferMode,
    pub path: String,
    pub busy: bool,
    pub loading: bool,
    pub export: Option<persistence::ExportPreviewView>,
    pub import: Option<persistence::ImportPreviewView>,
    pub replace_existing: bool,
    pub import_settings: bool,
    pub progress: Option<String>,
    pub problem: Option<String>,
    pub result: Option<String>,
}

impl TransferState {
    fn new(mode: TransferMode) -> Self {
        Self {
            mode,
            path: String::new(),
            busy: false,
            loading: false,
            export: None,
            import: None,
            replace_existing: false,
            import_settings: false,
            progress: None,
            problem: None,
            result: None,
        }
    }
}

/// What a finished transfer reports. The imported library is carried back so the
/// interface does not need a second blocking read on the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferOutcome {
    Exported(persistence::ExportSummary),
    Imported(persistence::ImportSummary),
}

/// The reviewed deletion plan, flattened for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovalPlanView {
    pub target: PathBuf,
    pub files: u64,
    pub bytes: u64,
    /// Links inside the target. They are removed as links and never followed.
    pub links: Vec<String>,
}

/// One uninstaller offered by the service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallerView {
    pub candidate_id: String,
    pub file_name: String,
    pub relative_path: String,
}

/// What an uninstaller process did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallReportView {
    pub file_name: String,
    pub exit_code: Option<i32>,
    /// Re-read from the filesystem after the process exited.
    pub installation_present: bool,
}

/// What a permanent deletion did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteReportView {
    pub target: PathBuf,
    pub files: u64,
    pub bytes: u64,
    pub links: u64,
    pub failures: Vec<String>,
    pub remaining: bool,
    pub cancelled: bool,
}

/// A finished removal. The library is carried back only when the operation
/// actually changed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemovalOutcome {
    RemovedFromLibrary(Vec<Game>),
    Uninstalled {
        report: UninstallReportView,
    },
    Deleted {
        report: DeleteReportView,
        /// Present only after a complete deletion whose metadata cleanup worked.
        library: Option<Vec<Game>>,
        library_error: Option<String>,
    },
}

/// The removal dialog's data, for whichever operation is being reviewed.
///
/// One value covers the whole removal flow so a result can never be applied to
/// a game or an action other than the one that was reviewed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovalState {
    pub game_id: String,
    pub game_name: String,
    pub action: RemovalAction,
    pub plan: Option<RemovalPlanView>,
    pub validating: bool,
    pub offers: Vec<UninstallerView>,
    pub selected_offer: usize,
    pub discovering: bool,
    pub busy: bool,
    pub progress: Option<String>,
    pub problem: Option<String>,
    pub result: Option<String>,
}

impl RemovalState {
    fn new(game: &Game, action: RemovalAction) -> Self {
        Self {
            game_id: game.id.clone(),
            game_name: game.name.clone(),
            action,
            plan: None,
            validating: false,
            offers: Vec::new(),
            selected_offer: 0,
            discovering: false,
            busy: false,
            progress: None,
            problem: None,
            result: None,
        }
    }

    pub fn selected_offer(&self) -> Option<&UninstallerView> {
        self.offers.get(self.selected_offer)
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Action(UiAction),
    Key(keyboard::Event),
    /// Controller input, already reduced to the shared action vocabulary.
    Controller(ControllerOutput),
    /// `#input-backup-name` changed.
    BackupNameChanged(String),
    /// One row of the scan checklist was clicked.
    ScanToggle(usize),
    /// The FILTER tool opens and closes `#filter-panel`.
    ToggleFilterPanel,
    /// One of the installation segments.
    FilterInstallation(crate::filter::Installation),
    /// One tag chip in the panel.
    FilterTag(String),
    /// `#btn-clear-filters`.
    ClearFilters,
    /// `#search-input` changed.
    SearchChanged(String),
    /// `#btn-migrate-relink`: check every recorded save folder here.
    MigrationRelink,
    /// `#btn-migrate-bring`: plan what can be copied in from SILO's backups.
    MigrationPlan,
    /// The plan is ready; copy the saves in.
    MigrationBring,
    /// The copy finished.
    MigrationApplied(Result<(usize, Vec<crate::migrate::Issue>), String>),
    /// `#osk-overlay` opens for one field.
    OskOpen(crate::osk::OskTarget),
    /// One key of the on-screen keyboard.
    OskKey(usize),
    /// The pad moved one key left or right.
    OskStep(i32),
    /// The pad moved one row up or down.
    OskLine(i32),
    /// The keyboard was dismissed without typing.
    OskClose,
    /// A field group's `Search online`: open the SteamGridDB browser fixed to
    /// that group's slot.
    OpenOnlineArt(Role),
    /// `#online-art-search` changed.
    OnlineArtQuery(String),
    /// `#btn-online-art-go`.
    OnlineArtSearch,
    /// The title search finished.
    OnlineArtSearched(Result<Vec<silo_core::metadata::SgdbGame>, String>),
    /// One match in the search list was chosen.
    OnlineArtPickGame(usize),
    /// Load the next page of the gallery and append it.
    OnlineArtMore,
    /// The gallery and its thumbnails are ready.
    OnlineArtArts(Result<crate::onlineart::Gallery, String>),
    /// One card in the gallery was chosen.
    OnlineArtSelect(usize),
    /// `#btn-online-art-apply`: download the card and fill the form's slot.
    OnlineArtApply,
    /// The download finished; the file the slot should hold.
    OnlineArtApplied(Result<(crate::artpicker::Role, std::path::PathBuf), String>),
    /// A dock button was clicked, which also focuses it.
    Dock(usize),
    /// A dialog button was clicked. The dialog still owns the state change.
    ModalButton(usize),
    /// The native window's id, which minimising and restoring it require.
    Window(Option<iced::window::Id>),
    /// An off-thread launch request created a process.
    LaunchSpawned {
        launch: u64,
        game_id: String,
        identity: ProcessIdentity,
    },
    /// An off-thread launch request did not produce a trackable process.
    LaunchFailed {
        launch: u64,
        game_id: String,
        reason: String,
    },
    /// One periodic observation of the running session.
    PollLaunch,
    /// The library loaded after startup recovery ran.
    /// The primary monitor, read at boot.
    DisplayDetected(Option<silo_platform::display::Display>),
    Booted {
        load: LoadedLibrary,
        recovery: RecoveryOutcome,
    },
    /// The journal for a session was written (or could not be).
    SessionJournalWritten {
        launch: u64,
        written: bool,
    },
    /// A live session's durable checkpoint finished.
    CheckpointDone,
    /// The storage layer confirmed a finished session.
    SessionPersisted {
        launch: u64,
        game_name: String,
        minutes: u32,
        game: Option<Game>,
    },
    /// The storage layer refused a finished session. Its journal is retained.
    SessionPersistFailed {
        launch: u64,
        game_name: String,
        minutes: u32,
        reason: String,
    },
    /// A text field in the Edit dialog changed.
    EditField(EditField, String),
    /// The launch-target row of the Edit dialog.
    EditLaunchTarget(LaunchTargetChoice),
    /// Save the Edit dialog through the shared library store.
    EditCommit,
    /// The store confirmed an edit; the dialog closes and the library updates.
    EditSaved {
        game: Game,
    },
    /// The store refused an edit; the dialog stays open with the reason.
    EditFailed {
        reason: String,
    },
    /// The store confirmed a Favourite change.
    FavoriteSaved {
        game: Game,
    },
    /// The store refused a Favourite change.
    FavoriteFailed {
        reason: String,
    },
    /// The SaveGuard archives and live save folder were inspected.
    BackupsLoaded {
        game_id: String,
        result: Result<BackupOverview, String>,
    },
    /// The SaveGuard list moved to another archive.
    BackupSelected(usize),
    /// Create a backup through the shared SaveGuard service.
    BackupCreate,
    /// The archive was written, or the write failed.
    BackupCreated {
        result: Result<BackupSnapshot, String>,
    },
    /// Ask for the second confirmation before replacing the live save folder.
    BackupRestoreRequest,
    /// The user confirmed; restore through the shared SaveGuard service.
    BackupRestoreConfirmed,
    /// The restore finished or failed.
    BackupRestored {
        backup_name: String,
        result: Result<usize, String>,
    },
    /// The path field of the Import/Export dialog changed.
    TransferPath(String),
    /// Replace games that already exist, after the user reviewed the conflicts.
    TransferReplaceExisting(bool),
    /// Import `settings.json` from the archive (off by default).
    TransferImportSettings(bool),
    /// Read and validate the archive, without extracting it.
    TransferInspect,
    /// Inspection finished.
    TransferInspected(Result<persistence::ImportPreviewView, String>),
    /// The export preview finished.
    TransferPreviewed(Result<persistence::ExportPreviewView, String>),
    /// Write the archive, or import the inspected one.
    TransferCommit,
    /// One off-thread progress update.
    TransferProgress {
        label: String,
        done: usize,
        total: usize,
    },
    /// A transfer completed or failed.
    TransferFinished(Result<TransferOutcome, String>),
    /// Advanced → Library snapshots was opened and the list has been read.
    SnapshotsListed(Vec<silo_platform::library_snapshots::LibrarySnapshot>),
    /// One snapshot in the restore dialog was clicked.
    SnapshotSelected(usize),
    /// The restore finished (the library it held) or failed.
    SnapshotRestored(Result<usize, String>),
    /// Advanced → Check for Updates finished.
    UpdateChecked(Result<Option<silo_platform::update::UpdateInfo>, String>),
    /// An About row asked the shell to open something.
    ShellOpened(Result<(), String>),
    /// A Settings → Store import finished.
    StoreImported(crate::storeimport::Outcome),
    /// The Backup Manager's archive list was read.
    BackupManagerLoaded(Vec<silo_platform::backup_manager::BackupSummary>),
    /// Reading every archive finished.
    BackupManagerVerified(silo_platform::backup_manager::VerifyReport),
    /// One archive (or one game's archives) was deleted, or could not be.
    BackupManagerChanged(Result<String, String>),
    /// The manager asked to restore one archive.
    ManagerRestore {
        game_id: String,
        name: String,
    },
    /// The manager asked to delete one archive.
    ManagerDelete {
        game_id: String,
        name: String,
    },
    /// The manager asked to delete every archive one game has.
    ManagerDeleteAll {
        game_id: String,
    },
    /// One step of the first-run setup.
    Onboarding(OnboardingMessage),
    /// The scan that runs shortly after the library appears.
    StartupScan,
    /// The pointer entered or left a statistic.
    StatHover(Option<StatMetric>),
    /// The preview's WEEK/MONTH choice.
    StatRange(u32),
    /// The preview's "FULL STATS" button.
    OpenFullStats,
    /// The prompt was answered.
    PromptAdd,
    PromptIgnore,
    /// Close the prompt; nothing is recorded, so it comes back another time.
    PromptLater,
    /// A dot on the category strip was clicked.
    CategoryPicked(usize),
    /// The rail moved one entry.
    WheelStep(isize),
    /// The focused entry was chosen.
    WheelChoose,
    /// The rail was dismissed without choosing.
    WheelCancel,
    /// One uninstaller row was clicked.
    RemovalOffer(usize),
    /// The deletion plan was built, or refused.
    RemovalPlanned {
        game_id: String,
        result: Result<RemovalPlanView, String>,
    },
    /// The game folder was scanned for uninstallers.
    RemovalUninstallers {
        game_id: String,
        result: Result<Vec<UninstallerView>, String>,
    },
    /// One off-thread deletion progress update.
    RemovalProgress {
        label: String,
        done: u64,
        total: u64,
    },
    /// A removal completed or failed.
    RemovalFinished {
        game_id: String,
        result: Result<RemovalOutcome, String>,
    },
    /// Open the settings screen (header button, F1, controller Start).
    OpenSettings,
    OpenPowerMenu,
    /// One message from the settings screen or its services.
    Settings(SettingsMessage),
    /// Open the statistics page (header button).
    OpenStats,
    /// Open the Add game page (header Import button).
    OpenImport,
    /// A field group's `Change`: open the OS file browser for that group's
    /// slot straight away.
    OpenArtPicker(Role),
    /// The OS browser closed, with a file or with nothing.
    ArtBrowsed(Option<std::path::PathBuf>),
    /// The animated-logo question was answered.
    ArtGifPolicy(GifPolicy),
    /// The artwork picker was dismissed.
    ArtPickerCancel,
    /// Picked artwork was filed beside the library; the reason if it was not.
    ArtworkFiled(Option<String>),
    /// The pointer moved; the top navigation reveals near the top edge.
    PointerMoved(f32),
    /// The pointer entered or left a bar item.
    NavHover(Option<usize>),
    /// The library sort mode changed.
    SortChanged(LibrarySort),
    /// The Add game page's launch-target choice changed.
    AddLaunchTarget(LaunchTargetChoice),
    /// Save the Add game draft as a new library record.
    AddCommit,
    /// Open the OS file browser for the game's `.exe`.
    AddBrowseExe,
    /// The file browser answered.
    ExeBrowsed(Option<std::path::PathBuf>),
    /// Open the OS folder browser for the Add game page's scan.
    AddScanFolder,
    /// The folder browser answered.
    ScanFolderPicked(Option<std::path::PathBuf>),
    /// The scan finished with these name/path pairs.
    ScanDone(Vec<(String, String)>),
    /// The scan could not read the folder.
    ScanFailed(String),
    /// Take the scanned executable at this index for the draft.
    ScanPick(usize),
    /// Search the usual save folders on this PC.
    AddFindPc,
    /// The save search finished.
    FindDone(Vec<(String, String)>),
    /// Empty the save search's list.
    FindClear,
    /// Take the save folder at this index for the draft.
    FindPick(usize),
    /// Leave the Add game page without adding anything.
    AddCancel,
    /// The new record was written.
    AddSaved {
        game: Game,
    },
    /// The new record could not be written.
    AddFailed {
        reason: String,
    },
    /// One message from the statistics page or its reader.
    Stats(StatsMessage),
    /// The titlebar was pressed away from a control: drag the window.
    TitlebarDrag,
    TitlebarMinimise,
    TitlebarMaximise,
    /// The titlebar's ✕, which follows the same close policy as the system's.
    TitlebarClose,
    /// The window manager asked to close the window.
    CloseRequested,
    LibraryLoaded(LoadedLibrary),
    /// The window changed size; the layout is computed from it.
    Resized(iced::Size),
    ArtworkDecoded {
        role: ArtworkRole,
        path: PathBuf,
        decoded: Option<Arc<DecodedArtwork>>,
        error: Option<String>,
    },
    /// The accent sampler finished on a wallpaper (`updateAccentFromGame`).
    AccentSampled {
        wallpaper: PathBuf,
        color: Option<iced::Color>,
    },
    /// A logo stored as a web address finished downloading, or failed.
    RemoteLogoDecoded {
        url: String,
        handle: Option<Handle>,
    },
    /// One rendering frame, used only while a wallpaper is fading in.
    Tick,
    /// `siloBackgroundBreathe`: advance the halo's 24-second loop by one step.
    Breathe,
    /// The window came to the front, or went behind another window.
    WindowFocus(bool),
}

/// Opt-in diagnostics: `SILO_INPUT_TRACE=1` logs received keys, generated
/// actions and the navigation mode around each one.
pub(crate) fn trace_input() -> bool {
    std::env::var_os("SILO_INPUT_TRACE").is_some_and(|value| value != "0")
}

/// The stored `logoPath` when it is a web address. The reference hands such a
/// path straight to `<img src>`, so the shell downloads the same URL.
fn remote_logo_url(game: &Game) -> Option<String> {
    let path = game.logo_path.as_deref()?.trim();
    (path.starts_with("http://") || path.starts_with("https://")).then(|| path.to_string())
}

/// A trimmed optional text field: empty means "no value", never an empty path.
fn clean_optional(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// What the interface can say about the launch that is in flight, or the one
/// that just ended.
///
/// Move `value` toward `target` by at most `step`, snapping on the last one.
/// The reference's CSS transitions all work this way on the frame clock.
fn approach_step(value: f32, target: f32, step: f32) -> f32 {
    if (value - target).abs() <= step {
        target
    } else if value < target {
        value + step
    } else {
        value - step
    }
}

/// `Starting` is deliberately not success: it exists only between the request
/// and the process-creation confirmation. `Playing` can only be reached from a
/// real identity returned by the platform service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchStatus {
    Starting {
        game_name: String,
    },
    Playing {
        game_name: String,
        pid: u32,
    },
    /// The game exited and the session is being committed. Nothing is claimed
    /// to be recorded until the storage layer answers.
    Saving {
        game_name: String,
        minutes: u32,
    },
    Ended {
        game_name: String,
        minutes: u32,
    },
    Uncertain {
        game_name: String,
        message: String,
    },
}

impl LaunchStatus {
    /// The one line the interface shows for this status.
    pub fn line(&self) -> String {
        match self {
            LaunchStatus::Starting { game_name } => format!("{game_name}: launching…"),
            LaunchStatus::Playing { game_name, pid } => {
                format!("{game_name} is running (pid {pid}).")
            }
            LaunchStatus::Saving { game_name, minutes } => format!(
                "{game_name}: session ended, saving {}…",
                format::playtime(*minutes)
            ),
            LaunchStatus::Ended { game_name, minutes } => format!(
                "{game_name}: session ended, {} played.",
                format::playtime(*minutes)
            ),
            LaunchStatus::Uncertain { game_name, message } => {
                format!("{game_name}: session not tracked ({message}).")
            }
        }
    }
}

/// A launch request whose process has not been created yet.
#[derive(Debug, Clone)]
struct PendingLaunch {
    id: u64,
    game_id: String,
    game_name: String,
}

/// A launch request that owns a running session.
#[derive(Debug)]
struct ActiveLaunch {
    id: u64,
    game_id: String,
    game_name: String,
    session: Session,
    /// The journal that makes this session crash-recoverable, when it was written.
    session_id: Option<String>,
    started_at: String,
    /// Elapsed seconds already known from a journal this process reattached to.
    /// They are necessarily a lower bound, so such a session is committed as
    /// uncertain rather than inflating exact playtime.
    prior_seconds: u64,
    reattached: bool,
    /// The last elapsed value written to the journal.
    checkpointed_seconds: u64,
}

/// Which statistic the preview is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatMetric {
    Playtime,
    Sessions,
}

impl StatMetric {
    pub fn label(self) -> &'static str {
        match self {
            StatMetric::Playtime => "PLAYTIME",
            StatMetric::Sessions => "SESSIONS",
        }
    }
}

/// The preview that opens over a statistic: which metric, and how far back.
#[derive(Debug, Clone, Copy)]
pub struct StatPopover {
    pub metric: StatMetric,
    pub days: u32,
}

/// `#migrate-overlay`'s state: the last line, the survey's issues, and the
/// bring-across plan once it has been made.
#[derive(Debug, Clone, Default)]
pub struct MigrationState {
    pub busy: bool,
    pub status: String,
    pub unresolved: Vec<crate::migrate::Issue>,
    pub found: Vec<crate::migrate::Found>,
    pub plan: Option<crate::migrate::BringPlan>,
}

impl MigrationState {
    /// One line per game the Steam scan placed on this machine, drawn as its own
    /// label so a fixed-height row cannot clip the rest. The dialog grows to the
    /// report, so the list is capped to keep it inside a 720px window.
    pub fn found_rows(&self) -> Vec<String> {
        let mut rows: Vec<String> = self
            .found
            .iter()
            .take(4)
            .flat_map(|found| [found.line(), found.detail()])
            .collect();
        if self.found.len() > 4 {
            rows.push(format!("…and {} more.", self.found.len() - 4));
        }
        rows
    }
}

/// The SteamGridDB page where a free personal key is created.
const SGDB_KEY_URL: &str = "https://www.steamgriddb.com/profile/preferences/api";

/// Everything the first-run setup can be asked to do.
#[derive(Debug, Clone)]
pub enum OnboardingMessage {
    /// Forward one step; from Stores this starts the first scan.
    Next,
    /// The quiet way forward: nothing is saved on this step.
    Skip,
    /// Finish or dismiss the setup.
    Close,
    /// Ask the system for a folder to scan.
    AddFolder,
    FolderPicked(Option<std::path::PathBuf>),
    RemoveFolder(usize),
    KeyChanged(String),
    SaveKey,
    /// Open the page where the free SteamGridDB key is created.
    OpenKeyPage,
    Import(silo_platform::stores::Store),
}

/// The category rail while it is on screen: where it has travelled to, and
/// where it is heading. The difference is the animation.
#[derive(Debug, Clone, Copy)]
pub struct WheelRail {
    pub pos: f32,
    pub target: f32,
}

impl WheelRail {
    pub fn new(index: usize) -> Self {
        Self {
            pos: index as f32,
            target: index as f32,
        }
    }

    pub fn animating(&self) -> bool {
        (self.target - self.pos).abs() > 0.004
    }

    /// One frame of the reference's 480ms easing, advanced per frame.
    pub fn advance(&mut self) {
        let distance = (self.target - self.pos).abs();
        // 480ms at 60Hz is ~29 frames; the step closes ~12% each frame and the
        // travel helper snaps the last few thousandths exactly onto the target.
        let step = if distance > 2.0 { 0.18 } else { 0.24 };
        self.pos = crate::categories::travel(self.pos, self.target, step);
    }

    /// The entry the rail will settle on.
    pub fn index(&self) -> usize {
        self.target.round().max(0.0) as usize
    }
}

/// Advanced → Backup Manager: the whole library's archives, newest first.
#[derive(Debug, Clone, Default)]
pub struct BackupManagerState {
    pub backups: Vec<silo_platform::backup_manager::BackupSummary>,
    pub loaded: bool,
    pub verifying: bool,
    pub status: Option<String>,
}

impl BackupManagerState {
    /// The archives grouped by game, in the order the newest archive put them.
    pub fn groups(
        &self,
    ) -> Vec<(
        &str,
        &str,
        Vec<&silo_platform::backup_manager::BackupSummary>,
    )> {
        let mut groups: Vec<(
            &str,
            &str,
            Vec<&silo_platform::backup_manager::BackupSummary>,
        )> = Vec::new();
        for backup in &self.backups {
            match groups.iter_mut().find(|(id, _, _)| *id == backup.game_id) {
                Some((_, _, list)) => list.push(backup),
                None => groups.push((&backup.game_id, &backup.game_name, vec![backup])),
            }
        }
        groups
    }
}

pub struct Silo {
    repository: LibraryRepository,
    /// Every library and session write goes through this backend, off the UI
    /// thread. It is the same port the Tauri application uses.
    backend: Arc<dyn DataBackend>,
    status: LibraryStatus,
    games: Vec<Game>,
    focus: Option<usize>,
    nav: Navigation,
    notice: String,
    warning: Option<String>,
    artwork: ArtworkCache,
    logo: Option<Handle>,
    /// Every rail logo, keyed by the path it was decoded from. The rail shows
    /// each game's own artwork, not just the selection's.
    rail_logos: std::collections::HashMap<std::path::PathBuf, Handle>,
    /// Logos stored as web addresses, decoded and keyed by the URL. The
    /// reference hands those straight to `<img src>`; the shell fetches them.
    remote_logos: std::collections::HashMap<String, Handle>,
    /// URLs being fetched, or that failed once, so a refresh neither repeats a
    /// request in flight nor retries a dead link on every frame.
    remote_pending: std::collections::HashSet<String>,
    remote_failed: std::collections::HashSet<String>,
    /// The two wallpaper layers and the fade between them. Each record's own
    /// artwork goes here, so a selection change crossfades instead of blanking.
    wallpaper: Wallpaper,
    wallpaper_path: Option<PathBuf>,
    /// `library.js` dynamic accent: the focused game's wallpaper colour,
    /// cross-fading over the reference's 400ms.
    accent: crate::accent::Accent,
    /// Wallpaper path -> sampled accent; `None` is grayscale art. The
    /// reference's `accentCache`.
    accent_cache: std::collections::HashMap<PathBuf, Option<iced::Color>>,
    /// Wallpapers with a sample in flight.
    accent_pending: std::collections::HashSet<PathBuf>,
    /// The wallpaper the accent follows; a sample for any other path is stale.
    accent_path: Option<PathBuf>,
    logo_path: Option<PathBuf>,
    viewport: iced::Size,
    /// The active controller's name, or `None` when only the keyboard is usable.
    controller: Option<String>,
    /// Progress of a hold-to-delete gesture in `0.0..=1.0`.
    hold: Option<f32>,
    /// The ring's drawn progress. It follows the hold up immediately and
    /// rewinds over 200ms when the hold is released, as the reference's
    /// hover animation does.
    hold_ring: f32,
    /// B's tap/hold gesture: release before three seconds backs out; completion launches.
    launch_hold: Option<f32>,
    /// A modal/page handles B immediately, so its later release must not back out again.
    suppress_launch_release: bool,
    /// When the keyboard's Delete hold started. Frames advance it, so the hold
    /// survives at any refresh rate without a timer runtime.
    keyboard_hold: Option<std::time::Instant>,
    /// The native window, once Iced has told us its id.
    window: Option<iced::window::Id>,
    /// The launch request that has not produced a process yet.
    pending: Option<PendingLaunch>,
    /// The session currently owned by SILO, if any.
    active: Option<ActiveLaunch>,
    /// The authoritative session records. Duplicate exit observations are
    /// refused here rather than in the view or by trusting the UI.
    sessions: SessionLedger,
    /// Monotonic launch ids, so a stale result can be recognised.
    launch_counter: u64,
    launch_status: Option<LaunchStatus>,
    /// Advanced → Backup Manager: every archive in the library, while open.
    manager: Option<BackupManagerState>,
    /// The first-run setup, while it is on screen.
    onboarding: Option<crate::onboarding::OnboardingState>,
    /// The "new game found" prompt, while it is asking.
    prompt: Option<crate::prompt::PromptState>,
    /// The statistic preview, while the pointer is over a statistic.
    popover: Option<StatPopover>,
    /// `#input-backup-name`: the optional name for the backup about to be made.
    backup_name: String,
    /// A scan started from Settings opens its checklist when it lands; the boot
    /// scan keeps the one-at-a-time prompt instead.
    scan_modal: bool,
    /// `#filter-panel` and `#search-input`.
    filter: crate::filter::LibraryFilter,
    filter_open: bool,
    /// `#migrate-overlay`: the survey, the bring-across plan and the last line.
    migration: Option<MigrationState>,
    /// `#osk-overlay`: the pad's keyboard, and the field it types into.
    osk: Option<crate::osk::Session>,
    /// `#online-art-overlay`: the SteamGridDB art browser.
    online_art: Option<crate::onlineart::Picker>,
    /// The overlay opened with a name of two or more characters before the
    /// settings read landed: its search runs once the stored key is in.
    online_auto_pending: bool,
    /// `dockfill.js`: the dock's one travelling accent layer.
    dock_fill: crate::dockfill::Fill,
    /// The primary monitor, for the art gallery's fit labels and sort order.
    display: Option<silo_platform::display::Display>,
    /// `moveNavFocus`: which bar item the right shoulder has reached.
    nav_focus: Option<usize>,
    /// `body::before`'s opacity: 1 when no artwork covers the window, 0 when a
    /// wallpaper does. The change crosses over 400ms rather than cutting.
    halo: f32,
    /// `siloBackgroundBreathe`'s phase in seconds, 0 to 48.
    breathe_phase: f32,
    /// Whether the window is in front. `background.js` pauses the breathe for a
    /// window that is hidden or behind another one.
    window_focused: bool,
    /// The filter the library is showing.
    category: crate::categories::Category,
    /// The category rail, while it is on screen.
    wheel: Option<WheelRail>,
    /// The Edit dialog's values while it is open.
    edit: Option<EditDraft>,
    /// The Add game page's values while it is open. It is the same draft shape
    /// as Edit, with no id yet.
    add: Option<EditDraft>,
    /// The Add game page's folder-scan results, as name and executable path.
    scan: Vec<(String, String)>,
    /// The Add game page's "Find on this PC" results.
    finds: Vec<(String, String)>,
    /// The auto-hiding top navigation: whether it is up and when it last was
    /// asked for.
    topnav: TopNav,
    /// The bar's reveal progress, 0 hidden to 1 shown.
    nav_fade: f32,
    /// The bar row's slide progress, 0 at -10px to 1 in place. The reference
    /// fades the row over 240ms and slides it over 260ms, so the two run on
    /// their own clocks.
    nav_slide: f32,
    /// The bar item under the pointer, if any.
    nav_hover: Option<usize>,
    /// The page-change clock, 0 at the start of the reference's 220ms entrance
    /// to 1 when it is over. The screen it belongs to is [`Self::motion_key`].
    motion: f32,
    motion_key: (Route, LibraryMode, bool),
    /// The hero entrance clock: `heroLogoIn` runs 560ms, with the statistics
    /// following over 460ms at 60ms intervals. Reset when the screen or the
    /// selected game changes.
    hero: f32,
    hero_key: (Route, LibraryMode, bool, Option<usize>),
    /// The rail's travelling focus, in list positions. `rail_pos` drives scale
    /// and the sideways offset over 560ms; `rail_fade_pos` drives opacity and
    /// brightness over 260ms, as `RAIL.MS` and `RAIL.FADE_MS` do.
    rail_pos: f32,
    rail_fade_pos: f32,
    rail_start: f32,
    rail_target: f32,
    rail_started: std::time::Instant,
    /// The library order chosen in the navigation's sort control.
    sort: LibrarySort,
    /// The SaveGuard dialog's data while it is open.
    backup: Option<BackupState>,
    /// The Import/Export dialog while it is open.
    transfer: Option<TransferState>,
    /// The removal dialog while it is open.
    removal: Option<RemovalState>,
    /// The settings screen's draft and the values last confirmed by the store.
    settings: SettingsState,
    /// The Add game page's artwork picker (role choice, then the OS browser).
    art_picker: ArtPicker,
    /// The statistics page's history and its view state.
    stats: StatsState,
}

impl Silo {
    /// Boot the real application: resolve the SILO data root and load the
    /// library off the UI thread.
    pub fn boot() -> (Self, Task<Message>) {
        let root = app_paths::data_root();
        let state = Self::at_root(root.clone());
        let backend = Arc::clone(&state.backend);
        let library = Task::perform(
            async move {
                // Recovery runs before the library load: it may commit a finished
                // session and rewrite the totals, and the interface must open on
                // the committed values rather than the pre-recovery ones.
                let recovery = persistence::recover(&*backend);
                let load = LibraryRepository::new(root).load_with_recovery();
                Message::Booted {
                    load: LoadedLibrary::from(load),
                    recovery,
                }
            },
            std::convert::identity,
        );
        // The window id is needed to step the launcher aside for a session and
        // to bring it back afterwards.
        let window = iced::window::latest().map(Message::Window);
        // The close policy must be known before the first close request, so the
        // settings are read at boot as well as on every open of the screen.
        let settings = settings_screen::load(Arc::clone(&state.backend));
        // Discovery is read at boot too: the reference scans shortly after the
        // library appears, and a scan needs the registered folders.
        let discovery = settings_screen::load_discovery(Arc::clone(&state.backend));
        // The statistic preview needs the session history before the statistics
        // page is ever opened, so it is read at boot as well.
        let history = crate::stats::load(Arc::clone(&state.backend));
        // The art gallery labels each wallpaper by how it fits this monitor.
        let display = Task::perform(
            async { silo_platform::display::primary() },
            Message::DisplayDetected,
        );
        (
            state,
            Task::batch([library, window, settings, discovery, history, display]),
        )
    }

    /// A state that has not loaded anything yet, rooted at `root`.
    ///
    /// Tests use this with a fixture directory; `boot` uses it with the real
    /// application-data root.
    pub fn at_root(root: PathBuf) -> Self {
        let backend = persistence::backend(root.clone());
        Self::with_backend(root, backend)
    }

    /// A state rooted at `root` that writes through `backend`. Tests use this
    /// with an in-memory backend, so exercising a session never touches a disk.
    pub fn with_backend(root: PathBuf, backend: Arc<dyn DataBackend>) -> Self {
        Self {
            repository: LibraryRepository::new(root),
            backend,
            status: LibraryStatus::Loading,
            games: Vec::new(),
            focus: None,
            nav: Navigation::new(),
            notice: String::new(),
            warning: None,
            artwork: ArtworkCache::with_default_budget(),
            logo: None,
            rail_logos: std::collections::HashMap::new(),
            remote_logos: std::collections::HashMap::new(),
            remote_pending: std::collections::HashSet::new(),
            remote_failed: std::collections::HashSet::new(),
            wallpaper_path: None,
            logo_path: None,
            wallpaper: Wallpaper::new(),
            accent: crate::accent::Accent::new(),
            accent_cache: std::collections::HashMap::new(),
            accent_pending: std::collections::HashSet::new(),
            accent_path: None,
            viewport: iced::Size::new(crate::WINDOW_WIDTH, crate::WINDOW_HEIGHT),
            controller: None,
            hold: None,
            hold_ring: 0.0,
            launch_hold: None,
            suppress_launch_release: false,
            keyboard_hold: None,
            window: None,
            pending: None,
            active: None,
            sessions: SessionLedger::new(),
            launch_counter: 0,
            launch_status: None,
            edit: None,
            manager: None,
            onboarding: None,
            prompt: None,
            popover: None,
            backup_name: String::new(),
            scan_modal: false,
            filter: crate::filter::LibraryFilter::default(),
            filter_open: false,
            migration: None,
            osk: None,
            online_art: None,
            online_auto_pending: false,
            dock_fill: crate::dockfill::Fill::new(),
            display: None,
            nav_focus: None,
            halo: 1.0,
            breathe_phase: 0.0,
            window_focused: true,
            category: crate::categories::Category::AllGames,
            wheel: None,
            add: None,
            scan: Vec::new(),
            finds: Vec::new(),
            topnav: TopNav::new(std::time::Instant::now()),
            nav_fade: 0.0,
            nav_slide: 0.0,
            nav_hover: None,
            motion: 1.0,
            motion_key: (Route::Library, LibraryMode::Browsing, false),
            hero: 1.0,
            hero_key: (Route::Library, LibraryMode::Browsing, false, None),
            rail_pos: 0.0,
            rail_fade_pos: 0.0,
            rail_start: 0.0,
            rail_target: 0.0,
            rail_started: std::time::Instant::now(),
            sort: LibrarySort::Name,
            backup: None,
            transfer: None,
            removal: None,
            settings: SettingsState::new(),
            art_picker: ArtPicker::new(),
            stats: StatsState::new(),
        }
    }

    pub fn root(&self) -> &std::path::Path {
        self.repository.root()
    }

    pub fn status(&self) -> &LibraryStatus {
        &self.status
    }

    pub fn games(&self) -> &[Game] {
        &self.games
    }

    pub fn focus(&self) -> Option<usize> {
        self.focus
    }

    pub fn mode(&self) -> LibraryMode {
        self.nav.mode()
    }

    /// Position of the focused dock button, kept for the view's existing shape.
    pub fn dock_index(&self) -> usize {
        self.nav.dock_index()
    }

    pub fn dock_focused(&self) -> bool {
        self.nav.dock_focused()
    }

    pub fn dock_action(&self) -> DockAction {
        self.nav.dock()
    }

    pub fn route(&self) -> Route {
        self.nav.route()
    }

    /// The topmost dialog, if one is open.
    pub fn modal(&self) -> Option<&ModalState> {
        self.nav.modal()
    }

    /// How many dialogs are stacked; `1` means a single dialog is open.
    pub fn modal_count(&self) -> usize {
        self.nav.modals().len()
    }

    /// The single focus target, whichever layer owns it.
    pub fn focus_target(&self) -> FocusTarget {
        self.nav.focus()
    }

    /// Whether a dock button's action can run, and why not when it cannot.
    pub fn dock_availability(&self, action: DockAction) -> Availability {
        game_actions::dock_availability(action, self.selected())
    }

    /// Why the last dock press did nothing useful, or the recovery warning.
    pub fn notice(&self) -> &str {
        &self.notice
    }

    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    /// Both wallpaper layers and their opacity, back to front.
    pub fn wallpaper_layers(&self) -> [(Option<&Handle>, f32); 2] {
        self.wallpaper.layers()
    }

    /// `--accent`: the focused game's wallpaper colour, the neutral fallback,
    /// or the value between the two while the 400ms cross-fade runs.
    pub fn accent_color(&self) -> iced::Color {
        self.accent.color()
    }

    /// The rail's logo for a game, once it has been decoded.
    pub fn rail_logo(&self, game: &Game) -> Option<&Handle> {
        if let Some(path) = self.repository.artwork(game).logo {
            return self.rail_logos.get(&path);
        }
        let url = remote_logo_url(game)?;
        self.remote_logos.get(&url)
    }

    /// The index of the focused game in the library's stored order.
    pub fn focus_index(&self) -> Option<usize> {
        self.focus
    }

    pub fn logo(&self) -> Option<&Handle> {
        if let Some(handle) = self.logo.as_ref() {
            return Some(handle);
        }
        let game = self.selected()?;
        if self.repository.artwork(game).logo.is_some() {
            return None;
        }
        let url = remote_logo_url(game)?;
        self.remote_logos.get(&url)
    }

    pub fn artwork_cache(&self) -> &ArtworkCache {
        &self.artwork
    }

    /// The content area the layout is drawn into, updated on every resize.
    pub fn viewport(&self) -> iced::Size {
        self.viewport
    }

    /// The active controller's name. Used only to choose which hint line to
    /// show: navigation behaviour is identical with or without one.
    pub fn controller(&self) -> Option<&str> {
        self.controller.as_deref()
    }

    /// Hold-to-delete progress while a controller hold is in flight.
    pub fn hold_progress(&self) -> Option<f32> {
        self.hold
    }

    /// The ring's drawn progress: the hold itself, or the released ring while
    /// it rewinds over 200ms.
    pub fn hold_ring_progress(&self) -> Option<f32> {
        (self.hold.is_some() || self.hold_ring > 0.0).then_some(self.hold_ring)
    }

    /// What to say about the launch that is in flight, or the last one.
    pub fn launch_status(&self) -> Option<&LaunchStatus> {
        self.launch_status.as_ref()
    }

    /// Whether a process SILO started is currently being followed.
    pub fn session_is_active(&self) -> bool {
        self.active.is_some()
    }

    /// The game whose session SILO owns, if any.
    pub fn active_game_id(&self) -> Option<&str> {
        self.active.as_ref().map(|active| active.game_id.as_str())
    }

    /// The authoritative session records for this run of the application.
    pub fn sessions(&self) -> &SessionLedger {
        &self.sessions
    }

    /// The Edit dialog's values, while it is open.
    /// The top navigation's reveal progress, 0 hidden to 1 shown.
    pub fn nav_fade(&self) -> f32 {
        self.nav_fade
    }

    /// The bar row's slide progress, 0 out at -10px to 1 in place.
    pub fn nav_slide(&self) -> f32 {
        self.nav_slide
    }

    /// The bar item the pointer is on.
    pub fn nav_hover(&self) -> Option<usize> {
        self.nav_hover
    }

    /// The page entrance progress, 0 to 1 over 220ms.
    pub fn motion(&self) -> f32 {
        self.motion
    }

    /// The hero entrance progress, 0 to 1 over 560ms.
    pub fn hero(&self) -> f32 {
        self.hero
    }

    /// The rail's travelling focus for scale and sideways offset.
    pub fn rail_pos(&self) -> f32 {
        self.rail_pos
    }

    /// The rail's travelling focus for opacity and brightness (260ms).
    pub fn rail_fade_pos(&self) -> f32 {
        self.rail_fade_pos
    }

    /// The selected library order.
    pub fn sort(&self) -> LibrarySort {
        self.sort
    }

    /// The Add game page's folder-scan results.
    pub fn scan_results(&self) -> &[(String, String)] {
        &self.scan
    }

    /// The Add game page's "Find on this PC" results.
    pub fn find_results(&self) -> &[(String, String)] {
        &self.finds
    }

    pub fn add_draft(&self) -> Option<&EditDraft> {
        self.add.as_ref()
    }

    pub fn edit_draft(&self) -> Option<&EditDraft> {
        self.edit.as_ref()
    }

    /// The SaveGuard dialog's data, while it is open.
    pub fn backup(&self) -> Option<&BackupState> {
        self.backup.as_ref()
    }

    /// The Import/Export dialog's data, while it is open.
    pub fn transfer(&self) -> Option<&TransferState> {
        self.transfer.as_ref()
    }

    /// The removal dialog's data, while it is open.
    pub fn removal(&self) -> Option<&RemovalState> {
        self.removal.as_ref()
    }

    /// The settings screen's state (and the last stored close policy).
    pub fn settings(&self) -> &SettingsState {
        &self.settings
    }

    /// The Backup Manager's loaded state, while the dialog is open.
    pub fn manager(&self) -> Option<&BackupManagerState> {
        self.manager.as_ref()
    }

    /// The first-run setup, while it is on screen.
    pub fn onboarding(&self) -> Option<&crate::onboarding::OnboardingState> {
        self.onboarding.as_ref()
    }

    /// The statistic preview, while the pointer is over a statistic.
    pub fn popover(&self) -> Option<StatPopover> {
        self.popover
    }

    /// The optional backup name typed in `#backup-name-overlay`.
    pub fn backup_name(&self) -> &str {
        &self.backup_name
    }

    /// How strong the navy halo that stands in for artwork is right now.
    pub fn halo(&self) -> f32 {
        self.halo
    }

    /// `siloBackgroundBreathe`: how much the halo's layer is scaled right now.
    pub fn breathe_scale(&self) -> f32 {
        crate::breathe::scale(self.breathe_phase)
    }

    /// The breathe runs while a game owns the window and the window is in
    /// front, as `background.js` pauses it for a hidden or unfocused window.
    fn breathe_running(&self) -> bool {
        self.window_focused && self.mode() == LibraryMode::Details && self.selected().is_some()
    }

    /// The halo belongs only under a window with no artwork on it, so a game
    /// with a wallpaper fades it out; an empty shelf or a failed load fades it in.
    fn halo_target(&self) -> f32 {
        let painted = self
            .wallpaper_layers()
            .iter()
            .any(|(handle, alpha)| handle.is_some() && *alpha > 0.0);
        if painted { 0.0 } else { 1.0 }
    }

    /// The "new game found" prompt, while it is asking about a scan result.
    pub fn prompt(&self) -> Option<&crate::prompt::PromptState> {
        self.prompt.as_ref()
    }

    /// The folders discovery will scan. The setup asks the same question as
    /// Settings and shows the same list.
    pub fn discovery_folders(&self) -> Vec<String> {
        self.settings.discovery.store.folders.clone()
    }

    /// The filter the library is showing.
    pub fn category(&self) -> &crate::categories::Category {
        &self.category
    }

    /// Every category the strip and the rail offer.
    pub fn categories(&self) -> Vec<crate::categories::Category> {
        crate::categories::categories(&self.games)
    }

    /// The rail, while it is on screen.
    pub fn wheel(&self) -> Option<WheelRail> {
        self.wheel
    }

    /// The library's order, filtered by the chosen category and then by the
    /// filter panel and the search field.
    pub fn order(&self) -> Vec<usize> {
        let all_games = self.category == crate::categories::Category::AllGames;
        self.sort
            .order(&self.games)
            .into_iter()
            .filter(|index| self.category.matches(&self.games[*index]))
            .filter(|index| self.filter.matches(&self.games[*index], all_games))
            .collect()
    }

    /// The filter panel's controls, for the view.
    pub fn filter(&self) -> &crate::filter::LibraryFilter {
        &self.filter
    }

    /// Is `#filter-panel` open?
    pub fn filter_open(&self) -> bool {
        self.filter_open
    }

    /// The artwork picker's state, drawn inside the Add game page.
    pub fn art_picker(&self) -> &ArtPicker {
        &self.art_picker
    }

    /// The statistics page's state and its loaded history.
    pub fn stats(&self) -> &StatsState {
        &self.stats
    }

    /// The game under the cursor. Every view reads details through this, so
    /// there is exactly one source of truth for "which game is on screen".
    pub fn selected(&self) -> Option<&Game> {
        self.focus.and_then(|index| self.games.get(index))
    }

    /// The selected game's id, or an empty string when nothing is selected.
    fn selected_id(&self) -> String {
        self.selected()
            .map(|game| game.id.clone())
            .unwrap_or_default()
    }

    /// Escape is the documented way out of every dialog, but a focused
    /// `text_input` captures it (it uses Escape to leave the field), so the
    /// ordinary ignored-event subscription never sees it. This listener keeps
    /// that one captured Escape and routes it through the same `Back` action.
    fn captured_escape() -> Subscription<Message> {
        iced::event::listen_with(|event, status, _window| match (event, status) {
            (
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }),
                iced::event::Status::Captured,
            ) => Some(Message::Action(UiAction::Back)),
            _ => None,
        })
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let keys = keyboard::listen().map(Message::Key);
        let captured_escape = Self::captured_escape();
        let resizes = iced::window::resize_events().map(|(_id, size)| Message::Resized(size));
        let closes = iced::window::close_requests().map(|_| Message::CloseRequested);
        // The bar reveals when the pointer comes near the top edge, so the
        // pointer's height is wanted even when nothing else listens to it.
        let pointer = iced::event::listen().filter_map(|event| match event {
            iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                Some(Message::PointerMoved(position.y))
            }
            _ => None,
        });

        // One controller subscription for the life of the application: it is
        // keyed by its builder function, so UI updates never restart the polling
        // thread.
        let controllers = controller::subscription();

        // `siloBackgroundBreathe`: a timed subscription, not a frame listener,
        // so it ticks on its own clock and only while a game is open in front.
        let breathe = if self.breathe_running() {
            iced::time::every(std::time::Duration::from_secs_f32(crate::breathe::STEP))
                .map(|_| Message::Breathe)
        } else {
            Subscription::none()
        };
        let focus = iced::window::events().filter_map(|(_id, event)| match event {
            iced::window::Event::Focused => Some(Message::WindowFocus(true)),
            iced::window::Event::Unfocused | iced::window::Event::Closed => {
                Some(Message::WindowFocus(false))
            }
            _ => None,
        });

        // Frames are only wanted while something is actually moving: the
        // wallpaper fade, a hold gesture, or the top navigation's reveal.
        let animating = self.wallpaper.is_animating()
            || self.accent.is_animating()
            || self.halo != self.halo_target()
            || self.wheel.map(|wheel| wheel.animating()).unwrap_or(false)
            || self.keyboard_hold.is_some()
            || self.hold_ring > 0.0
            || self.topnav.is_open()
            || self.nav_fade > 0.0
            || self.nav_slide > 0.0
            || self.motion < 1.0
            || self.hero < 1.0
            || self.rail_pos != self.rail_target
            || self.dock_fill.is_animating();

        if animating {
            Subscription::batch([
                keys,
                captured_escape,
                resizes,
                closes,
                controllers,
                pointer,
                focus,
                breathe,
                iced::window::frames().map(|_| Message::Tick),
            ])
        } else {
            Subscription::batch([
                keys,
                captured_escape,
                resizes,
                closes,
                controllers,
                pointer,
                focus,
                breathe,
            ])
        }
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        // The accent layer follows the dock's focus, so it is re-pointed after
        // whatever the message did, wherever the focus moved from.
        let row_before = self.settings.row;
        let task = self.update_inner(message);
        // A new screen starts the 220ms entrance clock again. The key covers a
        // route change, stepping into or out of details, and the category rail.
        let key = (self.nav.route(), self.nav.mode(), self.wheel.is_some());
        if key != self.motion_key {
            self.motion_key = key;
            self.motion = 0.0;
        }
        // The hero retriggers on a new screen or a new game, as
        // `retriggerHeroAnimation` does on every focus change.
        let hero_key = (key.0, key.1, key.2, self.focus);
        if hero_key != self.hero_key {
            self.hero_key = hero_key;
            self.hero = 0.0;
        }
        // A new focused position sends the rail travelling from wherever it is
        // now, so rapid input retargets the move in flight instead of queuing.
        let order = self.order();
        let focus_pos = self
            .focus
            .and_then(|focus| order.iter().position(|index| *index == focus))
            .unwrap_or(0) as f32;
        if focus_pos != self.rail_target {
            self.rail_start = self.rail_pos;
            self.rail_started = std::time::Instant::now();
            self.rail_target = focus_pos;
        }
        self.sync_dock_fill();
        // `js/pagescroll.js`: the page list follows the focused row, so the pad
        // can reach a row that is below the fold and still see it.
        if self.nav.route() == Route::Settings && self.settings.row != row_before {
            return Task::batch([task, crate::scrollto::into_view(self.settings.row)]);
        }
        task
    }

    fn sync_dock_fill(&mut self) {
        // The bar's focus only lives while the bar is up.
        if self.nav_fade <= 0.0 {
            self.nav_focus = None;
            self.nav_hover = None;
        }
        if self.nav.mode() == LibraryMode::Details
            && !self.nav.is_modal_open()
            && self.nav.dock_focused()
        {
            self.dock_fill.layout(crate::view::dock_parts());
            self.dock_fill.retarget(self.nav.dock_index());
        } else {
            self.dock_fill.hide();
        }
    }

    /// `moveNavFocus(1)`: the right shoulder walks the bar's four items. The
    /// first press reveals the bar and takes Home, as the reference's
    /// `revealNavAndFocus` does.
    fn focus_bar(&mut self, delta: i32) -> Task<Message> {
        // The bar belongs to the library. A page route owns the window, so the
        // shoulder and E do nothing there, as in the reference.
        if self.nav.is_modal_open() || self.nav.route() != Route::Library {
            return Task::none();
        }
        let count = 5;
        let next = self
            .nav_focus
            .map(|index| (index as i32 + delta).rem_euclid(count))
            .unwrap_or(0);
        self.nav_focus = Some(next as usize);
        self.topnav.reveal(std::time::Instant::now());
        Task::none()
    }

    /// The bar item the shoulder or Tab focus has reached.
    pub fn nav_focus(&self) -> Option<usize> {
        self.nav_focus
    }

    /// Activate the bar item the shoulder focused, as A does in the reference.
    fn activate_bar_focus(&mut self) -> Option<Task<Message>> {
        let index = self.nav_focus?;
        self.nav_focus = None;
        // Home, statistics, import, settings, power: the bar's five items in order.
        Some(match index.min(4) {
            0 => self.back(),
            1 => self.open_stats(),
            2 => self.open_add_game(),
            3 => self.open_settings(),
            _ => self.open_power_menu(),
        })
    }

    fn open_power_menu(&mut self) -> Task<Message> {
        self.topnav.hide();
        self.nav_focus = None;
        self.nav
            .push_modal(Modal::PowerMenu, FocusOrigin::Dock(self.nav.dock()));
        Task::none()
    }
}

#[cfg(target_os = "windows")]
#[link(name = "PowrProf")]
unsafe extern "system" {
    fn SetSuspendState(hibernate: i32, force_critical: i32, disable_wake_event: i32) -> i32;
}

fn system_sleep() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        // SAFETY: `SetSuspendState` takes three plain integer flags and asks
        // Windows to suspend the system (hibernate = 0 selects Sleep).
        let ok = unsafe { SetSuspendState(0, 0, 0) };
        if ok == 0 {
            return Err(format!(
                "Windows could not enter sleep mode: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("Sleep is only supported on Windows.".to_string())
    }
}

fn system_shutdown() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let status = std::process::Command::new("shutdown")
            .args(["/s", "/t", "0"])
            .status()
            .map_err(|e| format!("Could not start shutdown: {e}"))?;
        if !status.success() {
            return Err(format!("Windows shutdown exited with status {status}"));
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("Shutdown is only supported on Windows.".to_string())
    }
}

impl Silo {
    /// The accent layer's state, for the view.
    /// The primary monitor, once the platform has reported it.
    pub fn display(&self) -> Option<silo_platform::display::Display> {
        self.display
    }

    pub fn dock_fill(&self) -> crate::dockfill::Fill {
        self.dock_fill
    }

    fn update_inner(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Action(action) => self.apply(action),
            Message::OpenSettings => self.open_settings(),
            Message::OpenPowerMenu => self.open_power_menu(),
            Message::Settings(message) => self.settings_message(message),
            Message::OpenStats => self.open_stats(),
            // The reference's Import button opens the Add game page, not a
            // dialog: adding one game by hand is a page screen like Statistics
            // and Settings.
            Message::OpenImport => self.open_add_game(),
            Message::TitlebarDrag => match self.window {
                Some(id) => iced::window::drag(id),
                None => Task::none(),
            },
            Message::TitlebarMinimise => match self.window {
                Some(id) => iced::window::minimize(id, true),
                None => Task::none(),
            },
            Message::TitlebarMaximise => match self.window {
                Some(id) => iced::window::toggle_maximize(id),
                None => Task::none(),
            },
            Message::TitlebarClose => self.close_requested(),
            Message::StoreImported(outcome) => self.store_imported(outcome),
            Message::BackupManagerLoaded(backups) => {
                let status = self.manager.as_ref().and_then(|state| state.status.clone());
                self.manager = Some(BackupManagerState {
                    backups,
                    loaded: true,
                    verifying: false,
                    status,
                });
                Task::none()
            }
            Message::BackupManagerVerified(report) => {
                if let Some(state) = self.manager.as_mut() {
                    state.verifying = false;
                    state.status = Some(report.status());
                }
                Task::none()
            }
            Message::BackupManagerChanged(result) => match result {
                Ok(status) => {
                    if let Some(state) = self.manager.as_mut() {
                        state.status = Some(status);
                    }
                    self.reload_backups()
                }
                Err(error) => {
                    if let Some(state) = self.manager.as_mut() {
                        state.status = Some(error);
                    }
                    Task::none()
                }
            },
            Message::ManagerDelete { game_id, name } => {
                let root = self.repository.root().join("backups");
                Task::perform(
                    async move {
                        silo_platform::backup_manager::delete_one(&root, &game_id, &name)
                            .map(|()| "Backup deleted.".to_string())
                    },
                    Message::BackupManagerChanged,
                )
            }
            Message::Onboarding(message) => self.onboarding_message(message),
            Message::StartupScan => self.startup_scan(),
            Message::StatHover(metric) => {
                self.popover = metric.map(|metric| {
                    // The reference opens on the week unless the week is empty.
                    let days = if self
                        .stats
                        .has_activity(Some(&self.selected_id()), crate::stats::StatsRange::Week)
                    {
                        7
                    } else {
                        30
                    };
                    StatPopover { metric, days }
                });
                Task::none()
            }
            Message::StatRange(days) => {
                if let Some(popover) = self.popover.as_mut() {
                    popover.days = if days == 30 { 30 } else { 7 };
                }
                Task::none()
            }
            Message::OpenFullStats => {
                self.popover = None;
                if let Some(id) = self.selected().map(|game| game.id.clone()) {
                    self.stats.selected_game = Some(id);
                }
                self.stats.view = crate::stats::StatsView::Games;
                self.nav.go_route(Route::Statistics);
                crate::stats::load(Arc::clone(&self.backend))
            }
            Message::PromptAdd => self.prompt_add(),
            Message::PromptIgnore => self.prompt_ignore(),
            Message::PromptLater => {
                self.prompt = None;
                Task::none()
            }
            Message::CategoryPicked(index) => self.set_category(index),
            Message::WheelStep(delta) => {
                self.step_wheel(delta);
                Task::none()
            }
            Message::WheelChoose => {
                self.set_category(self.wheel.map(|wheel| wheel.index()).unwrap_or(0))
            }
            Message::WheelCancel => {
                self.wheel = None;
                Task::none()
            }
            Message::ManagerDeleteAll { game_id } => {
                let root = self.repository.root().join("backups");
                let name = self
                    .games
                    .iter()
                    .find(|game| game.id == game_id)
                    .map(|game| game.name.clone())
                    .unwrap_or_else(|| game_id.clone());
                Task::perform(
                    async move {
                        silo_platform::backup_manager::delete_game(&root, &game_id)
                            .map(|count| format!("{count} backup(s) for {name} deleted."))
                    },
                    Message::BackupManagerChanged,
                )
            }
            Message::ManagerRestore { game_id, name } => {
                let save_path = self
                    .games
                    .iter()
                    .find(|game| game.id == game_id)
                    .and_then(|game| game.save_path.clone());
                let Some(save_path) = save_path.map(std::path::PathBuf::from) else {
                    if let Some(state) = self.manager.as_mut() {
                        state.status = Some("That game has no save folder to restore into.".into());
                    }
                    return Task::none();
                };
                let root = self.repository.root().to_path_buf();
                Task::perform(
                    async move {
                        use rfd::MessageButtons;
                        let confirmed = rfd::MessageDialog::new()
                            .set_title("Restore Backup")
                            .set_description(
                                "Restore this backup? It will overwrite the current save files.",
                            )
                            .set_buttons(MessageButtons::YesNo)
                            .show()
                            == rfd::MessageDialogResult::Yes;
                        if !confirmed {
                            return Ok("Restore cancelled.".to_string());
                        }
                        match crate::persistence::restore_backup(&root, &game_id, &save_path, &name)
                        {
                            Ok(_) => Ok("Save files have been restored.".to_string()),
                            Err(error) => Err(error),
                        }
                    },
                    Message::BackupManagerChanged,
                )
            }
            Message::SnapshotsListed(snapshots) => {
                self.settings.install_snapshots(snapshots);
                Task::none()
            }
            Message::SnapshotSelected(index) => {
                self.settings.snapshot = index;
                Task::none()
            }
            Message::SnapshotRestored(result) => self.snapshot_restored(result),
            Message::UpdateChecked(result) => self.update_checked(result),
            Message::ShellOpened(result) => {
                match result {
                    Ok(()) => self.settings.error = None,
                    Err(error) => self.settings.error = Some(error),
                }
                Task::none()
            }
            Message::OpenArtPicker(role) => self.open_art_picker(role),
            Message::ArtBrowsed(path) => self.accept_art(path),
            Message::ArtGifPolicy(policy) => self.answer_art_policy(policy),
            Message::ArtPickerCancel => {
                self.art_picker.cancel();
                Task::none()
            }
            Message::ArtworkFiled(problem) => {
                if let Some(problem) = problem {
                    self.notice = problem;
                }
                self.refresh_artwork()
            }
            Message::AddLaunchTarget(choice) => {
                if let Some(draft) = self.add.as_mut() {
                    draft.launch_target = choice;
                }
                Task::none()
            }
            Message::AddBrowseExe => {
                // The dialog blocks until it is answered, so it runs off the UI
                // thread, the same way the artwork browser does.
                Task::perform(async { artpicker::browse_for_exe() }, Message::ExeBrowsed)
            }
            Message::ExeBrowsed(path) => {
                if let Some(path) = path {
                    let text = path.display().to_string();
                    self.edit_field(EditField::Executable, text);
                }
                Task::none()
            }
            Message::AddScanFolder => Task::perform(
                async {
                    rfd::FileDialog::new()
                        .set_title("Choose a game folder")
                        .pick_folder()
                },
                Message::ScanFolderPicked,
            ),
            Message::ScanFolderPicked(path) => {
                let Some(path) = path else {
                    return Task::none();
                };
                let folder = path.display().to_string();
                // The walk reads the disk for up to five levels, so it runs off
                // the UI thread like every other scan.
                Task::perform(
                    async move {
                        match silo_platform::discovery::scan_folder(&folder) {
                            Ok(found) => Message::ScanDone(
                                found
                                    .into_iter()
                                    .map(|game| (game.name, game.exe_path))
                                    .collect(),
                            ),
                            Err(reason) => Message::ScanFailed(reason),
                        }
                    },
                    std::convert::identity,
                )
            }
            Message::ScanDone(results) => {
                self.scan = silo_core::scan::keep(results);
                Task::none()
            }
            Message::ScanFailed(reason) => {
                self.scan.clear();
                self.notice = reason;
                Task::none()
            }
            Message::ScanPick(index) => {
                if let Some((name, path)) = self.scan.get(index).cloned() {
                    if self
                        .add
                        .as_ref()
                        .is_some_and(|draft| draft.name.trim().is_empty())
                    {
                        self.edit_field(EditField::Name, name);
                    }
                    self.edit_field(EditField::Executable, path);
                }
                Task::none()
            }
            Message::AddFindPc => Task::perform(
                async {
                    let profile = std::env::var("USERPROFILE").unwrap_or_default();
                    let roaming = std::env::var("APPDATA").unwrap_or_default();
                    let documents = format!("{profile}/Documents");
                    let roots = silo_core::scan::usual_save_roots(&profile, &documents, &roaming);
                    let found = silo_platform::discovery::save_folders(&roots);
                    Message::FindDone(silo_core::scan::keep_saves(found))
                },
                std::convert::identity,
            ),
            Message::FindDone(found) => {
                self.finds = found;
                Task::none()
            }
            Message::FindClear => {
                self.finds.clear();
                Task::none()
            }
            Message::FindPick(index) => {
                if let Some((_, path)) = self.finds.get(index).cloned() {
                    self.edit_field(EditField::SaveFolder, path);
                }
                Task::none()
            }
            Message::AddCommit => self.commit_add(),
            Message::AddCancel => {
                self.add = None;
                self.nav.go_route(Route::Library);
                self.notice.clear();
                Task::none()
            }
            Message::AddSaved { game } => self.add_saved(game),
            Message::AddFailed { reason } => {
                self.notice = reason;
                Task::none()
            }
            Message::Stats(message) => self.stats_message(message),
            Message::CloseRequested => self.close_requested(),
            Message::Key(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                if trace_input() {
                    eprintln!(
                        "[input] key={key:?} modifiers={modifiers:?} mode={:?}",
                        self.mode()
                    );
                }
                if matches!(key, keyboard::Key::Named(keyboard::key::Named::Delete)) {
                    return self.begin_keyboard_delete_hold();
                }
                // The category rail owns the arrow keys and Enter while it is up,
                // exactly as the reference's overlay does; every other key is
                // ignored rather than falling through to the library.
                if self.wheel.is_some() {
                    use keyboard::key::Named;
                    match key {
                        keyboard::Key::Named(Named::ArrowUp) => {
                            self.step_wheel(-1);
                            return Task::none();
                        }
                        keyboard::Key::Named(Named::ArrowDown) => {
                            self.step_wheel(1);
                            return Task::none();
                        }
                        keyboard::Key::Named(Named::Enter) | keyboard::Key::Named(Named::Space) => {
                            let index = self.wheel.map(|wheel| wheel.index()).unwrap_or(0);
                            return self.set_category(index);
                        }
                        keyboard::Key::Named(Named::Escape) => {
                            self.wheel = None;
                            return Task::none();
                        }
                        _ => return Task::none(),
                    }
                }
                let action = action_for_key(&key, modifiers);
                if trace_input() {
                    eprintln!("[input] action={action:?}");
                }
                let task = match action {
                    Some(action) => self.apply(action),
                    None => Task::none(),
                };
                if trace_input() {
                    eprintln!("[input] mode_after={:?}", self.mode());
                }
                task
            }
            Message::Key(keyboard::Event::KeyReleased { key, .. }) => {
                // Releasing the key before the hold elapses cancels it. A release
                // after the options opened has nothing left to cancel.
                if matches!(key, keyboard::Key::Named(keyboard::key::Named::Delete)) {
                    self.hold = None;
                    self.keyboard_hold = None;
                }
                Task::none()
            }
            Message::Key(_) => Task::none(),
            Message::Controller(output) => self.controller_output(output),
            Message::Dock(index) => {
                // A dialog owns input while it is open: a click that would land
                // on the dock underneath it must not move the library.
                if self.nav.is_modal_open() {
                    return Task::none();
                }
                self.nav.enter_details();
                self.nav
                    .focus_dock(DockAction::ALL[index.min(DockAction::ALL.len() - 1)]);
                self.activate_dock()
            }
            Message::ModalButton(index) => {
                if self.nav.is_modal_open() {
                    self.nav.set_modal_focus(index);
                    return self.activate_modal_choice();
                }
                Task::none()
            }
            Message::Window(id) => {
                self.window = id;
                Task::none()
            }
            Message::LaunchSpawned {
                launch: id,
                game_id,
                identity,
            } => self.launch_spawned(id, game_id, identity),
            Message::LaunchFailed {
                launch: id,
                game_id,
                reason,
            } => self.launch_failed(id, game_id, reason),
            Message::PollLaunch => self.poll_launch(),
            Message::Booted { load, recovery } => {
                let load_task = self.absorb(load);
                // `SILO_PROBE=migration` opens the migration dialog once the
                // library is in, so a capture always sees the same screen. It is
                // read from the environment and does nothing in normal use.
                // `SILO_PROBE=statistics|keyboard|close-dialog` opens one of the
                // states the capture harness cannot reach with a click, so a
                // screenshot always sees the same screen. Like `migration`, it
                // is read from the environment and does nothing in normal use.
                // `SILO_PROBE_START=browse|home|stats|settings|add` opens the
                // app on that page once the library is in, so a capture never
                // depends on a click or a key walk. `SILO_PROBE_NAV=1` reveals
                // the top bar with it.
                // `SILO_PROBE_GAME=<part of a name>` focuses that game before
                // the page opens, so a capture can show another game's
                // wallpaper accent. It does nothing in normal use.
                let mut probe_game = Task::none();
                if let Ok(name) = std::env::var("SILO_PROBE_GAME")
                    && !name.is_empty()
                {
                    let order = self.order();
                    if let Some(index) = order.iter().copied().find(|index| {
                        self.games
                            .get(*index)
                            .is_some_and(|game| game.name.contains(&name))
                    }) {
                        self.focus = Some(index);
                        probe_game = self.refresh_artwork();
                    }
                }
                let start = match std::env::var("SILO_PROBE_START").as_deref() {
                    Ok("stats") => self.open_stats(),
                    // The statistics page's second view, which a click cannot
                    // reach without a pointer.
                    Ok("statsgames") => {
                        self.stats.view = crate::stats::StatsView::Games;
                        self.open_stats()
                    }
                    Ok("settings") => self.open_settings(),
                    Ok("add") => self.open_add_game(),
                    Ok("browse") | Ok("home") => {
                        self.nav.leave_details();
                        self.nav.go_route(Route::Library);
                        Task::none()
                    }
                    _ => Task::none(),
                };
                if std::env::var("SILO_PROBE_NAV").as_deref() == Ok("1") {
                    // Pinned, as the reference fixture's `modal=nav` keeps the
                    // bar revealed: the shell's idle timer would otherwise hide
                    // it before the screenshot is taken.
                    let now = std::time::Instant::now();
                    self.topnav.set_pinned(true, now);
                }
                let probe = match std::env::var("SILO_PROBE").as_deref() {
                    Ok("migration") => self.open_migration(),
                    Ok("statistics") => self.open_stats(),
                    Ok("keyboard") => self.update(Message::OskOpen(crate::osk::OskTarget::ApiKey)),
                    Ok("close-dialog") => self.close_requested(),
                    // The Backup Manager, which normally needs a click on the
                    // Settings row.
                    Ok("backup") => self.open_backup_manager(),
                    // The filters panel, normally opened from the top bar.
                    Ok("filter") => self.update(Message::ToggleFilterPanel),
                    // A typed search, so a capture shows the results state.
                    Ok("search") => self.update(Message::SearchChanged("creed".to_string())),
                    // The details panel with its action dock, which normally
                    // needs a card click or ENTER on the rail.
                    Ok("details") => {
                        self.nav.enter_details();
                        Task::none()
                    }
                    // The category wheel, which a capture cannot open without
                    // a controller or the keyboard's LEFT.
                    Ok("wheel") => self.open_categories(),
                    // The art picker, normally reached from the Add game page.
                    // `SILO_PROBE_ART=logo` takes the Logo group's button; the
                    // default is the Background wallpaper group's.
                    Ok("art") => {
                        let add = self.open_add_game();
                        let role = match std::env::var("SILO_PROBE_ART").as_deref() {
                            Ok("logo") => Role::Logo,
                            _ => Role::Wallpaper,
                        };
                        // `SILO_PROBE_ART_NAME=<title>` fills in the Game name
                        // first, so a capture sees the search the overlay runs
                        // at open (or nothing when it is under two characters).
                        let name = std::env::var("SILO_PROBE_ART_NAME").unwrap_or_default();
                        let typed = if name.is_empty() {
                            Task::none()
                        } else {
                            self.update(Message::EditField(EditField::Name, name))
                        };
                        let art = self.update(Message::OpenOnlineArt(role));
                        Task::batch([add, typed, art])
                    }
                    _ => Task::none(),
                };
                Task::batch([
                    load_task,
                    self.recovered(recovery),
                    probe_game,
                    start,
                    probe,
                ])
            }
            Message::SessionJournalWritten { launch, written } => {
                self.session_journal_written(launch, written)
            }
            Message::CheckpointDone => Task::none(),
            Message::SessionPersisted {
                launch,
                game_name,
                minutes,
                game,
            } => self.session_persisted(launch, game_name, minutes, game),
            Message::SessionPersistFailed {
                launch,
                game_name,
                minutes,
                reason,
            } => self.session_persist_failed(launch, game_name, minutes, reason),
            Message::EditField(field, value) => {
                self.edit_field(field, value);
                Task::none()
            }
            Message::EditLaunchTarget(choice) => {
                if let Some(draft) = self.edit.as_mut().filter(|draft| !draft.saving) {
                    draft.launch_target = choice;
                }
                Task::none()
            }
            Message::EditCommit => self.commit_edit(),
            Message::EditSaved { game } => self.edit_saved(game),
            Message::EditFailed { reason } => {
                if let Some(draft) = self.edit.as_mut() {
                    draft.saving = false;
                }
                self.notice = reason;
                Task::none()
            }
            Message::FavoriteSaved { game } => self.favorite_saved(game),
            Message::FavoriteFailed { reason } => {
                self.notice = reason;
                Task::none()
            }
            Message::BackupsLoaded { game_id, result } => self.backups_loaded(game_id, result),
            Message::BackupSelected(index) => {
                self.select_backup_index(index);
                Task::none()
            }
            Message::BackupCreate => self.open_backup_name(),
            Message::BackupCreated { result } => self.backup_created(result),
            Message::BackupRestoreRequest => {
                self.prepare_restore();
                Task::none()
            }
            Message::BackupRestoreConfirmed => self.restore_backup_confirmed(),
            Message::BackupRestored {
                backup_name,
                result,
            } => self.backup_restored(backup_name, result),
            Message::TransferPath(path) => {
                if let Some(state) = self.transfer.as_mut().filter(|state| !state.busy) {
                    state.path = path;
                    state.problem = None;
                    state.result = None;
                    state.import = None;
                }
                Task::none()
            }
            Message::TransferReplaceExisting(replace) => {
                if let Some(state) = self.transfer.as_mut() {
                    state.replace_existing = replace;
                }
                Task::none()
            }
            Message::TransferImportSettings(import) => {
                if let Some(state) = self.transfer.as_mut() {
                    state.import_settings = import;
                }
                Task::none()
            }
            Message::TransferInspect => self.inspect_transfer(),
            Message::TransferInspected(result) => self.transfer_inspected(result),
            Message::TransferPreviewed(result) => self.transfer_previewed(result),
            Message::TransferCommit => self.commit_transfer(),
            Message::TransferProgress { label, done, total } => {
                if let Some(state) = self.transfer.as_mut() {
                    state.progress = Some(if total > 0 {
                        format!("{label} — {done}/{total}")
                    } else {
                        label
                    });
                }
                Task::none()
            }
            Message::TransferFinished(result) => self.transfer_finished(result),
            Message::RemovalOffer(index) => {
                self.select_offer(index);
                Task::none()
            }
            Message::RemovalPlanned { game_id, result } => self.removal_planned(&game_id, result),
            Message::RemovalUninstallers { game_id, result } => {
                self.removal_uninstallers(&game_id, result)
            }
            Message::RemovalProgress { label, done, total } => {
                if let Some(state) = self.removal.as_mut() {
                    state.progress = Some(if total > 0 {
                        format!("{label}: {done} of {total} file(s)")
                    } else {
                        label
                    });
                }
                Task::none()
            }
            Message::RemovalFinished { game_id, result } => self.removal_finished(&game_id, result),
            Message::LibraryLoaded(loaded) => self.absorb(loaded),
            Message::WindowFocus(focused) => {
                self.window_focused = focused;
                Task::none()
            }
            // One step of `siloBackgroundBreathe`. The subscription only runs
            // while a game is open and the window is in front, so reaching here
            // is itself the proof that the loop is live.
            Message::Breathe => {
                self.breathe_phase = (self.breathe_phase + crate::breathe::STEP)
                    .rem_euclid(crate::breathe::PERIOD * 2.0);
                if std::env::var("SILO_PROBE").as_deref() == Ok("breathe") {
                    let _ = std::fs::write(
                        std::env::temp_dir().join("silo-probe-breathe.txt"),
                        format!(
                            "phase={:.2} scale={:.3}",
                            self.breathe_phase,
                            self.breathe_scale()
                        ),
                    );
                }
                Task::none()
            }
            Message::Resized(size) => {
                if trace_input() {
                    eprintln!("[view] resized to {size:?}");
                }
                if size.width > 0.0 && size.height > 0.0 {
                    self.viewport = size;
                }
                Task::none()
            }
            Message::ArtworkDecoded {
                role,
                path,
                decoded,
                error,
            } => self.receive_artwork(role, path, decoded, error),
            Message::AccentSampled { wallpaper, color } => {
                self.accent_pending.remove(&wallpaper);
                self.accent_cache.insert(wallpaper.clone(), color);
                if self.accent_path.as_ref() == Some(&wallpaper) {
                    self.accent.set(
                        color.unwrap_or(crate::accent::FALLBACK),
                        std::time::Instant::now(),
                    );
                }
                Task::none()
            }
            Message::RemoteLogoDecoded { url, handle } => {
                self.remote_pending.remove(&url);
                match handle {
                    Some(handle) => {
                        self.remote_logos.insert(url, handle);
                    }
                    None => {
                        self.remote_failed.insert(url);
                    }
                }
                Task::none()
            }
            Message::PointerMoved(y) => {
                self.topnav.pointer_moved(y, std::time::Instant::now());
                Task::none()
            }
            Message::NavHover(index) => {
                self.nav_hover = index;
                Task::none()
            }
            Message::SortChanged(mode) => {
                self.sort = mode;
                self.notice.clear();
                Task::none()
            }
            // `#input-backup-name`: only the draft changes; nothing is written
            // until the Backup button is chosen.
            Message::BackupNameChanged(name) => {
                self.backup_name = name;
                Task::none()
            }
            // `#scan-results-list`: a tick only changes the pending selection.
            Message::ScanToggle(index) => {
                self.settings.toggle_candidate(index);
                Task::none()
            }
            Message::ToggleFilterPanel => {
                self.filter_open = !self.filter_open;
                Task::none()
            }
            Message::FilterInstallation(choice) => {
                self.filter.installation = choice;
                self.reconcile_selection();
                Task::none()
            }
            Message::FilterTag(tag) => {
                let key = tag.to_lowercase();
                if !self.filter.tags.remove(&key) {
                    self.filter.tags.insert(key);
                }
                self.reconcile_selection();
                Task::none()
            }
            Message::ClearFilters => {
                self.filter.clear();
                self.reconcile_selection();
                Task::none()
            }
            Message::SearchChanged(text) => {
                self.filter.search = text;
                self.reconcile_selection();
                Task::none()
            }
            Message::OskOpen(target) => {
                self.osk = Some(crate::osk::Session::new(target));
                if target == crate::osk::OskTarget::ApiKey {
                    self.settings.reveal_key = true;
                }
                Task::none()
            }
            Message::OskKey(index) => {
                let key = crate::osk::KEYS[index.min(crate::osk::KEYS.len() - 1)];
                self.osk_key(key)
            }
            Message::OskStep(delta) => self.osk_step(delta),
            Message::OskLine(delta) => self.osk_line(delta),
            Message::OskClose => {
                self.osk = None;
                Task::none()
            }
            Message::OpenOnlineArt(role) => self.open_online_art(role),
            Message::OnlineArtQuery(text) => {
                if let Some(picker) = self.online_art.as_mut() {
                    picker.query = text;
                    picker.notice = None;
                }
                Task::none()
            }
            Message::DisplayDetected(display) => {
                self.display = display;
                Task::none()
            }
            Message::OnlineArtSearch => self.online_search(),
            Message::OnlineArtSearched(Ok(games)) => {
                if let Some(picker) = self.online_art.as_mut() {
                    picker.busy = false;
                    picker.games = games;
                    picker.notice = None;
                    // `runSearch`: an empty answer hides the list and shows
                    // `#online-art-empty` with its two lines.
                    picker.empty = picker.games.is_empty().then(|| {
                        crate::onlineart::Notice::with_hint(
                            "No matching games found.",
                            "Edit your query and search again.",
                        )
                    });
                }
                Task::none()
            }
            Message::OnlineArtSearched(Err(reason)) => {
                if let Some(picker) = self.online_art.as_mut() {
                    picker.busy = false;
                    picker.empty = None;
                    // `runSearch` catch: `showNotice(errorMessage(error), KEY_HINT)`.
                    picker.notice = Some(crate::onlineart::Notice::with_hint(
                        reason,
                        crate::onlineart::KEY_HINT,
                    ));
                }
                Task::none()
            }
            Message::OnlineArtPickGame(index) => self.online_load_arts(index),
            Message::OnlineArtMore => self.online_more(),
            Message::OnlineArtArts(Ok((arts, thumbs, page, more))) => {
                let arts = silo_core::metadata::sort_sgdb_arts_by_fit(
                    arts,
                    self.display.map(|display| display.screen()),
                );
                if let Some(picker) = self.online_art.as_mut() {
                    if page == 0 {
                        picker.show_page(arts, page, more);
                    } else {
                        picker.append_page(arts, page, more);
                    }
                    for (index, bytes) in thumbs.into_iter().enumerate() {
                        if let Some(bytes) = bytes {
                            picker.thumb(index, bytes);
                        }
                    }
                }
                Task::none()
            }
            Message::OnlineArtArts(Err(reason)) => {
                if let Some(picker) = self.online_art.as_mut() {
                    picker.busy = false;
                    picker.notice = Some(crate::onlineart::Notice::with_hint(
                        reason,
                        crate::onlineart::KEY_HINT,
                    ));
                }
                Task::none()
            }
            Message::OnlineArtSelect(index) => {
                if let Some(picker) = self.online_art.as_mut() {
                    picker.selected = index.min(picker.arts.len().saturating_sub(1));
                }
                Task::none()
            }
            Message::OnlineArtApply => self.online_apply(),
            Message::OnlineArtApplied(Ok((role, path))) => {
                if let Some(draft) = self.add.as_mut() {
                    match role {
                        crate::artpicker::Role::Logo => draft.logo_pick = Some(path),
                        crate::artpicker::Role::Wallpaper => draft.wallpaper_pick = Some(path),
                    }
                }
                self.online_art = None;
                self.close_modal();
                Task::none()
            }
            Message::OnlineArtApplied(Err(reason)) => {
                if let Some(picker) = self.online_art.as_mut() {
                    picker.busy = false;
                    picker.notice = Some(crate::onlineart::Notice::line(reason));
                }
                Task::none()
            }
            Message::MigrationRelink => {
                let survey = crate::migrate::survey(self.games());
                if let Some(state) = self.migration.as_mut() {
                    state.busy = false;
                    state.status = survey.summary();
                    state.unresolved = survey.unresolved.clone();
                    state.found = survey.found.clone();
                }
                Task::none()
            }
            Message::MigrationPlan => {
                let plan = crate::migrate::plan_bring(
                    self.games(),
                    &self.repository.root().join("backups"),
                );
                let status = if plan.ready.is_empty() {
                    if plan.missing.is_empty() {
                        "Every game's save folder already works on this machine.".to_string()
                    } else {
                        format!(
                            "No saves could be brought across for {} {}. SILO has no backup of                              {} yet.",
                            plan.missing.len(),
                            if plan.missing.len() == 1 {
                                "game"
                            } else {
                                "games"
                            },
                            if plan.missing.len() == 1 {
                                "it"
                            } else {
                                "them"
                            }
                        )
                    }
                } else {
                    format!(
                        "{} {} can have their saves brought across. Choose Bring across again to                          copy them in.",
                        plan.ready.len(),
                        if plan.ready.len() == 1 {
                            "game"
                        } else {
                            "games"
                        }
                    )
                };
                if let Some(state) = self.migration.as_mut() {
                    state.busy = false;
                    state.status = status;
                    state.unresolved = plan.missing.clone();
                    state.found.clear();
                    state.plan = Some(plan);
                }
                Task::none()
            }
            Message::MigrationBring => self.migration_bring(),
            Message::MigrationApplied(result) => {
                if let Some(state) = self.migration.as_mut() {
                    state.busy = false;
                    match result {
                        Ok((count, missing)) => {
                            state.status = format!(
                                "{count} {} now save to this machine{}.",
                                if count == 1 { "game" } else { "games" },
                                if missing.is_empty() {
                                    String::new()
                                } else {
                                    format!(
                                        ", {} still need setting by hand in Edit",
                                        missing.len()
                                    )
                                }
                            );
                            state.plan = None;
                            state.unresolved = missing;
                        }
                        Err(reason) => {
                            state.status = format!("Bring across failed — {reason}");
                        }
                    }
                }
                self.reconcile_selection();
                Task::none()
            }
            Message::Tick => {
                self.dock_fill.advance(std::time::Instant::now());
                // The top navigation fades over 240ms, slides over 260ms and
                // hides itself when its idle window passes.
                const NAV_FADE_STEP: f32 = 1.0 / 14.4;
                const NAV_SLIDE_STEP: f32 = 1.0 / 15.6;
                let target = if self.topnav.is_open() { 1.0 } else { 0.0 };
                self.nav_fade = approach_step(self.nav_fade, target, NAV_FADE_STEP);
                self.nav_slide = approach_step(self.nav_slide, target, NAV_SLIDE_STEP);
                // `pageIn 220ms cubic-bezier(0.22, 1, 0.36, 1)`.
                self.motion = approach_step(self.motion, 1.0, 1.0 / 13.2);
                // `heroLogoIn` 560ms, the longest entrance in the reference.
                self.hero = approach_step(self.hero, 1.0, 1.0 / 33.6);
                // The rail's carousel: scale and sideways offset over
                // `RAIL.MS` 560ms, the dim over `RAIL.FADE_MS` 260ms.
                if self.rail_pos != self.rail_target {
                    let elapsed = self.rail_started.elapsed().as_secs_f32();
                    let move_t = (elapsed / 0.560).clamp(0.0, 1.0);
                    let fade_t = (elapsed / 0.260).clamp(0.0, 1.0);
                    self.rail_pos = self.rail_start
                        + (self.rail_target - self.rail_start) * crate::rail::ease(move_t);
                    self.rail_fade_pos = self.rail_start
                        + (self.rail_target - self.rail_start) * crate::rail::ease(fade_t);
                    if move_t >= 1.0 {
                        self.rail_pos = self.rail_target;
                        self.rail_fade_pos = self.rail_target;
                    }
                }
                self.topnav.tick(std::time::Instant::now());
                // The category rail travels on the same frame clock, closing
                // the reference's 480ms with a per-frame step.
                if let Some(wheel) = self.wheel.as_mut() {
                    wheel.advance();
                }
                // The wallpaper crossfade runs on the same frame clock, over
                // the reference's 600ms.
                self.wallpaper.tick(1.0 / 60.0);
                // `--accent`'s 400ms ease between wallpapers.
                self.accent.tick(std::time::Instant::now());
                // `body::before`'s 400ms opacity transition: a twenty-fourth of
                // the distance each frame, snapping on the last one.
                self.halo = crate::wallpaper::approach(self.halo, self.halo_target(), 1.0 / 24.0);
                // The ring follows the hold up without lag and rewinds over
                // 200ms when it is released early.
                let hold_target = self.hold.unwrap_or(0.0);
                if hold_target >= self.hold_ring {
                    self.hold_ring = hold_target;
                } else {
                    self.hold_ring = approach_step(self.hold_ring, hold_target, 1.0 / 12.0);
                }
                if let Some(started) = self.keyboard_hold {
                    if self.hold.is_none() {
                        // The gesture was cancelled elsewhere (Back, leaving
                        // details, a modal opening).
                        self.keyboard_hold = None;
                    } else {
                        let hold = crate::controller::DELETE_HOLD;
                        let progress =
                            (started.elapsed().as_secs_f32() / hold.as_secs_f32()).clamp(0.0, 1.0);
                        self.hold = Some(progress);
                        if progress >= 1.0 {
                            self.keyboard_hold = None;
                            self.hold = None;
                            if self.nav.mode() == LibraryMode::Details && !self.nav.is_modal_open()
                            {
                                self.open_removal_options();
                            }
                        }
                    }
                }
                Task::none()
            }
        }
    }

    /// Take a finished library load. Selection resets to the first game, which
    /// is what a freshly opened library shows.
    pub fn absorb(&mut self, loaded: LoadedLibrary) -> Task<Message> {
        // The reference copies `games.json` into `library-backups/` before a
        // write and refreshes that copy at most hourly. Taking the copy here,
        // whenever the library is loaded, means the copy always predates the
        // edits made in this session, which is what makes a restore an undo.
        silo_platform::library_snapshots::rotate(self.repository.root());
        self.games = loaded.games;
        self.warning = loaded.warning;
        self.focus = self.order().first().copied();
        // A fresh library opens on its first game; the rail starts there
        // instead of travelling in from the old position.
        let first = self
            .focus
            .and_then(|focus| self.order().iter().position(|index| *index == focus))
            .unwrap_or(0) as f32;
        self.rail_pos = first;
        self.rail_fade_pos = first;
        self.rail_start = first;
        self.rail_target = first;
        // The empty library is the one case where the navigation cannot hide:
        // it is the only way into the app.
        self.topnav
            .set_pinned(self.games.is_empty(), std::time::Instant::now());
        self.nav.reset();
        self.notice.clear();
        self.hold = None;
        self.removal = None;

        self.status = if let Some(problem) = loaded.problem {
            LibraryStatus::Failed(problem)
        } else if loaded.missing {
            LibraryStatus::Missing
        } else if self.games.is_empty() {
            LibraryStatus::Empty
        } else {
            LibraryStatus::Loaded
        };

        // An empty library is the first run; the setup is raised once, before
        // any other screen can take the keyboard.
        if self.games.is_empty() {
            self.offer_onboarding();
        }

        self.refresh_artwork()
    }

    /// Apply one action. This is the only place library behaviour changes, so a
    /// controller button and a key that produce the same action cannot diverge.
    pub fn apply(&mut self, action: UiAction) -> Task<Message> {
        // The keyboard owns the pad while it is up, wherever it was opened from:
        // left/right walk keys, up/down walk rows, A types, B closes.
        if self.osk.is_some() {
            match action {
                UiAction::NavigateLeft => return self.osk_step(-1),
                UiAction::NavigateRight => return self.osk_step(1),
                UiAction::NavigateUp => return self.osk_line(-1),
                UiAction::NavigateDown => return self.osk_line(1),
                UiAction::Select => return self.osk_press(),
                UiAction::Back => {
                    self.osk = None;
                    return Task::none();
                }
                _ => {}
            }
        }
        // The art browser opens with its search field focused: typing, Enter and
        // the page shortcuts belong to the field, and only Escape leaves it.
        if self.nav.modal().map(ModalState::modal) == Some(Modal::OnlineArt)
            && !matches!(action, UiAction::Back | UiAction::Quit)
        {
            return Task::none();
        }
        match action {
            // A bar item holds the focus until A or Escape: the shoulder moved
            // it, so A must not fall through to the library underneath.
            UiAction::Select | UiAction::Back
                if self.nav_focus.is_some() && !self.nav.is_modal_open() =>
            {
                if action == UiAction::Back {
                    self.nav_focus = None;
                    return Task::none();
                }
                if let Some(task) = self.activate_bar_focus() {
                    return task;
                }
            }
            UiAction::Quit => return iced::exit(),
            // One back operation, one priority order. Escape and controller B
            // both arrive here as `Back` and cannot drift apart.
            UiAction::Back => return self.back(),
            // The settings screen owns navigation while it is the visible route;
            // its rows are the only focusable controls there.
            UiAction::OpenSettings => return self.open_settings(),
            UiAction::OpenCategories => return self.open_categories(),
            UiAction::FocusPreviousNav => {
                if self.topnav.is_open() {
                    return self.focus_bar(-1);
                }
                return self.open_categories();
            }
            UiAction::FocusSearch => {
                // The field lives in the bar, so the bar has to be on screen.
                self.filter_open = false;
                self.topnav.reveal(std::time::Instant::now());
                return iced::widget::operation::focus(iced::widget::Id::new("library-search"));
            }
            UiAction::SaveSettings => return self.persist_settings(),
            _ if self.nav.route() == Route::Settings && !self.nav.is_modal_open() => {
                return self.settings_action(action);
            }
            // The statistics page owns left/right (view) and up/down (game);
            // Back is handled above and returns to the library.
            _ if self.nav.route() == Route::Statistics && !self.nav.is_modal_open() => {
                return self.stats_action(action);
            }
            // While the Edit dialog has text fields, typing and entering belong to
            // those fields. Back still closes the dialog; every other navigation
            // action is ignored so a keystroke cannot also move the dock.
            _ if self.edit.is_some() && self.nav.is_modal_open() => return Task::none(),
            // The hold is the outermost gesture: it can always be cancelled, and
            // completing it opens the removal options rather than deleting.
            UiAction::BeginDeleteHold => {
                if self.nav.mode() == LibraryMode::Details && !self.nav.is_modal_open() {
                    self.hold = Some(0.0);
                }
            }
            UiAction::CancelDeleteHold => {
                self.hold = None;
                self.keyboard_hold = None;
            }
            UiAction::ConfirmDelete => {
                // Only a completed hold reaches the options. A quick press (or a
                // duplicated completion event) must never open a destructive flow.
                let completed = self.hold.is_some();
                self.hold = None;
                if completed {
                    self.open_removal_options();
                }
            }
            // A dialog owns every navigation action while it is open. Nothing
            // underneath it can move, including the game selection.
            _ if self.nav.is_modal_open() => return self.modal_action(action),
            UiAction::NavigateLeft => match self.nav.mode() {
                // Left is the documented way back out of details.
                LibraryMode::Details => {
                    self.nav.leave_details();
                    self.hold = None;
                }
                // Left is the rail's way in, as it is in `nav.js`: the game
                // rail is walked up and down, and left opens the categories.
                LibraryMode::Browsing => return self.open_categories(),
            },
            UiAction::NavigateRight => match self.nav.mode() {
                LibraryMode::Browsing => {
                    if self.selected().is_some() {
                        self.nav.enter_details();
                    }
                }
                LibraryMode::Details => self.nav.step_dock(1),
            },
            UiAction::NavigateUp => match self.nav.mode() {
                LibraryMode::Browsing => {
                    // An upward input brings the navigation down, exactly as
                    // `nav.js` treats a d-pad up.
                    self.topnav.reveal(std::time::Instant::now());
                    return self.change_selection(-1);
                }
                LibraryMode::Details => self.nav.step_dock(-1),
            },
            UiAction::NavigateDown => match self.nav.mode() {
                LibraryMode::Browsing => return self.change_selection(1),
                LibraryMode::Details => self.nav.step_dock(1),
            },
            UiAction::Select => match self.nav.mode() {
                LibraryMode::Browsing => {
                    if self.selected().is_some() {
                        self.nav.enter_details();
                    }
                }
                LibraryMode::Details => return self.activate_dock(),
            },
            UiAction::FocusNextNav => return self.focus_bar(1),
            UiAction::NextGame => return self.change_selection(1),
            UiAction::PreviousGame => return self.change_selection(-1),
        }
        Task::none()
    }

    /// Back, in one priority order.
    ///
    /// 1. an active hold is cancelled;
    /// 2. the topmost dialog closes, and only that one;
    /// 3. details return to browsing;
    /// 4. any other route returns to the library.
    fn back(&mut self) -> Task<Message> {
        if self.hold.take().is_some() {
            return Task::none();
        }
        // `#filter-panel` closes on Escape before anything behind it does.
        if self.filter_open {
            self.filter_open = false;
            return Task::none();
        }
        // Escape is "Not now" for the prompt: nothing is recorded.
        if self.prompt.is_some() {
            self.prompt = None;
            return Task::none();
        }
        // Escape is the setup's skip, never a rejection of anything.
        if self.onboarding.is_some() {
            return self.onboarding_message(OnboardingMessage::Close);
        }
        if self.backup.as_ref().is_some_and(|backup| backup.busy) {
            self.notice = "Wait for the SaveGuard operation to finish.".to_string();
            return Task::none();
        }
        if self.transfer.as_ref().is_some_and(|transfer| transfer.busy) {
            self.notice = "Wait for the library transfer to finish.".to_string();
            return Task::none();
        }
        if self.removal.as_ref().is_some_and(|removal| removal.busy) {
            self.notice = "Wait for the removal to finish.".to_string();
            return Task::none();
        }
        if self.nav.is_modal_open() {
            self.close_modal();
            return Task::none();
        }
        // Settings saves as it changes, so leaving has nothing to discard; a key
        // that was typed but never committed is committed on the way out.
        if self.nav.route() == Route::Settings {
            return self.leave_settings();
        }
        if self.nav.route() == Route::Statistics {
            self.leave_stats();
            return Task::none();
        }
        if self.nav.mode() == LibraryMode::Details {
            self.nav.leave_details();
            return Task::none();
        }
        if self.nav.route() != Route::Library {
            self.nav.go_route(Route::Library);
        }
        Task::none()
    }

    /// Show the statistics page and read `sessions.json` off the UI thread.
    ///
    /// The per-game selection starts on the game the library is showing, which
    /// is what the reference's stat preview hands over when it opens the page.
    fn open_stats(&mut self) -> Task<Message> {
        if self.nav.is_modal_open() {
            return Task::none();
        }
        self.topnav.reveal(std::time::Instant::now());
        self.nav.leave_details();
        self.nav.go_route(Route::Statistics);
        self.hold = None;
        self.keyboard_hold = None;
        self.notice.clear();
        self.stats.loading = true;
        self.stats.error = None;
        // The reference opens the page with no game chosen and lets the Game
        // stats view fall back to the first played game; only the stat preview
        // passes a game id, and it sets the selection itself.
        crate::stats::load(Arc::clone(&self.backend))
    }

    fn leave_stats(&mut self) {
        self.nav.go_route(Route::Library);
        self.notice.clear();
    }

    /// Navigation while the statistics page is the visible route.
    fn stats_action(&mut self, action: UiAction) -> Task<Message> {
        match action {
            // The reference switches views with left/right, so the two inputs
            // agree instead of one of them being pointer-only.
            UiAction::NavigateLeft | UiAction::NavigateRight => {
                self.stats.view = match self.stats.view {
                    StatsView::Overall => StatsView::Games,
                    StatsView::Games => StatsView::Overall,
                };
            }
            UiAction::NavigateUp | UiAction::NavigateDown
                if self.stats.view == StatsView::Games =>
            {
                let ordered = self.stats.ordered_games(&self.games);
                if ordered.is_empty() {
                    return Task::none();
                }
                let current = self
                    .stats
                    .detail_game(&self.games)
                    .map(|game| game.id.clone());
                let index = ordered
                    .iter()
                    .position(|game| Some(&game.id) == current.as_ref())
                    .unwrap_or(0) as isize;
                let delta = if action == UiAction::NavigateUp {
                    -1
                } else {
                    1
                };
                let next = (index + delta).rem_euclid(ordered.len() as isize) as usize;
                self.stats.selected_game = Some(ordered[next].id.clone());
            }
            _ => {}
        }
        Task::none()
    }

    fn stats_message(&mut self, message: StatsMessage) -> Task<Message> {
        // A read can finish after the page was left; installing it is still
        // correct, because the next open shows those rows.
        if let StatsMessage::Loaded(result) = message {
            match result {
                Ok(sessions) => self.stats.install(sessions),
                Err(reason) => self.stats.fail(reason),
            }
            return Task::none();
        }
        if self.nav.route() != Route::Statistics {
            return Task::none();
        }
        match message {
            StatsMessage::Loaded(_) => {}
            StatsMessage::View(view) => self.stats.view = view,
            StatsMessage::Select(id) => self.stats.selected_game = Some(id),
            StatsMessage::Range(kind, range) => match kind {
                ChartKind::Playtime => self.stats.playtime_range = range,
                ChartKind::Sessions => self.stats.sessions_range = range,
            },
        }
        Task::none()
    }

    /// Show the settings screen and re-read the stored values.
    ///
    /// The read happens off the UI thread on every open, so a change written by
    /// the Tauri application while this one was running is visible rather than
    /// being overwritten with a stale draft.
    fn open_settings(&mut self) -> Task<Message> {
        if self.nav.is_modal_open() {
            return Task::none();
        }
        self.topnav.reveal(std::time::Instant::now());
        self.nav.leave_details();
        self.nav.go_route(Route::Settings);
        self.hold = None;
        self.keyboard_hold = None;
        self.notice.clear();
        self.settings.begin();
        self.settings.loading = true;
        Task::batch([
            settings_screen::load(Arc::clone(&self.backend)),
            settings_screen::load_discovery(Arc::clone(&self.backend)),
        ])
    }

    /// Return to the library. There is no draft to discard, because every
    /// control already saved; the key field is the one thing committed here.
    fn leave_settings(&mut self) -> Task<Message> {
        let save = if self.settings.commit_key() {
            self.persist_settings()
        } else {
            Task::none()
        };
        self.settings.loading = false;
        self.nav.go_route(Route::Library);
        self.notice.clear();
        save
    }

    /// Navigation while Settings is the visible route. The reference scrolls one
    /// page, so Left/Right have nothing to switch between.
    fn settings_action(&mut self, action: UiAction) -> Task<Message> {
        match action {
            UiAction::NavigateUp => self.settings.step_row(-1),
            UiAction::NavigateDown => self.settings.step_row(1),
            UiAction::Select => return self.activate_settings_row(self.settings.focused_row()),
            UiAction::SaveSettings => return self.persist_settings(),
            _ => {}
        }
        Task::none()
    }

    fn settings_message(&mut self, message: SettingsMessage) -> Task<Message> {
        // A read can finish after the screen was left; installing it is still
        // correct because the close policy uses the same stored values. Every
        // other result belongs to a screen that is no longer visible.
        // A scan result is the library's own prompt, not a Settings edit: the
        // boot scan finishes while the library is on screen, so it must not be
        // dropped by the route guard below.
        if let SettingsMessage::DiscoveryScanned(result) = message {
            return self.discovery_scanned(result);
        }
        if let SettingsMessage::DiscoverySaved(result) = message {
            match result {
                Ok(()) => {}
                Err(reason) => {
                    self.settings.discovery.error = Some(reason);
                }
            }
            return Task::none();
        }
        // The discovery read lands wherever it arrives: it is a read, not an
        // edit, and the boot scan needs it before any screen is open.
        if let SettingsMessage::DiscoveryLoaded(store) = message {
            self.settings.install_discovery(store);
            return self.startup_scan();
        }
        if let SettingsMessage::Loaded(settings) = message {
            let answered = settings.onboarding_done;
            self.settings.install(settings);
            if answered {
                // The setup was already answered on this machine; a later
                // library read must not raise it again.
                self.onboarding = None;
            } else {
                self.offer_onboarding();
            }
            // The overlay opened before the settings were read: its search runs
            // now, with the stored key, and only once.
            if std::mem::take(&mut self.online_auto_pending) {
                return self.online_search();
            }
            return Task::none();
        }
        // A write result always lands: it is the baseline the close policy
        // reads, even if the page has been left in the meantime.
        if let SettingsMessage::Saved(result) = message {
            match result {
                Ok(settings) => self.settings.absorb_saved(settings),
                Err(reason) => self.settings.absorb_failure(reason),
            }
            return Task::none();
        }
        if self.nav.route() != Route::Settings {
            return Task::none();
        }
        match message {
            SettingsMessage::Loaded(_) | SettingsMessage::Saved(_) => {}
            SettingsMessage::Close => return self.leave_settings(),
            SettingsMessage::Move(delta) => self.settings.step_row(delta),
            SettingsMessage::Activate => {
                return self.activate_settings_row(self.settings.focused_row());
            }
            SettingsMessage::ActivateRow(row) => {
                self.settings.row = row.min(self.settings.rows().len().saturating_sub(1));
                return self.activate_settings_row(self.settings.focused_row());
            }
            SettingsMessage::KeyChanged(value) => self.settings.set_key(value),
            SettingsMessage::KeyCommitted => {
                if self.settings.commit_key() {
                    return self.persist_settings();
                }
            }
            SettingsMessage::Reveal(reveal) => self.settings.reveal_key = reveal,
            SettingsMessage::ToggleShowTitles => {
                if self.settings.toggle_show_titles() {
                    return self.persist_settings();
                }
            }
            SettingsMessage::SetCloseBehaviour(behaviour) => {
                return self.pick_close_behaviour(behaviour);
            }
            SettingsMessage::ToggleForceMotion => self.settings.toggle_force_motion(),
            SettingsMessage::DiscoveryLoaded(_) => {}
            SettingsMessage::DiscoveryFolderChanged(value) => {
                self.settings.discovery.folder_input = value;
            }
            SettingsMessage::DiscoveryAddFolder => return self.add_discovery_folder(),
            SettingsMessage::DiscoveryScan => return self.scan_discovery(),
            SettingsMessage::DiscoveryScanned(_) => {}
            SettingsMessage::DiscoveryToggleCandidate(index) => {
                self.settings.toggle_candidate(index);
            }
            SettingsMessage::DiscoveryRemoveFolder(index) => {
                self.settings.remove_folder(index);
                return self.persist_discovery();
            }
            SettingsMessage::DiscoveryImport => return self.import_discovered(),
            SettingsMessage::DiscoveryImported(result) => match *result {
                Ok(outcome) => {
                    let added = outcome.added.len();
                    self.settings.absorb_import(outcome);
                    if added > 0 {
                        return self.refresh_library_after_import();
                    }
                }
                Err(reason) => {
                    self.settings.discovery.importing = false;
                    self.settings.discovery.error = Some(reason);
                }
            },
            SettingsMessage::DiscoverySaved(Ok(())) => {}
            SettingsMessage::DiscoverySaved(Err(reason)) => {
                self.settings.discovery.error = Some(reason);
            }
        }
        Task::none()
    }

    /// Act on one focused or clicked row. Stored settings write as they change;
    /// the Discovery rows run through the shared services and persist
    /// themselves.
    fn activate_settings_row(&mut self, row: Row) -> Task<Message> {
        match row {
            Row::BackupExport => self.open_transfer(Modal::ExportLibrary),
            Row::BackupImport => self.open_transfer(Modal::ImportLibrary),
            Row::StoreSteam | Row::StoreEpic | Row::StoreGog => self.import_store(row),
            Row::ApiKey => iced::widget::operation::focus(iced::widget::Id::new("settings-key")),
            Row::RevealKey => {
                self.settings.reveal_key = !self.settings.reveal_key;
                Task::none()
            }
            Row::DiscoveryEnabled => {
                self.settings.toggle_discovery();
                self.persist_discovery()
            }
            Row::Folder(index) => {
                self.settings.remove_folder(index);
                self.persist_discovery()
            }
            Row::DiscoveryFolderInput => {
                iced::widget::operation::focus(iced::widget::Id::new("discovery-folder"))
            }
            Row::DiscoveryAddFolder => self.add_discovery_folder(),
            Row::DiscoveryScan => self.scan_discovery(),
            Row::Candidate(index) => {
                self.settings.toggle_candidate(index);
                Task::none()
            }
            Row::DiscoveryImport => self.import_discovered(),
            Row::CloseAsk => self.pick_close_behaviour(CloseBehaviour::AskEveryTime),
            Row::CloseTray => self.pick_close_behaviour(CloseBehaviour::MinimiseToTray),
            Row::CloseExit => self.pick_close_behaviour(CloseBehaviour::ExitApplication),
            Row::ShowTitles => {
                if self.settings.toggle_show_titles() {
                    self.persist_settings()
                } else {
                    Task::none()
                }
            }
            Row::AlwaysAnimate => {
                self.settings.toggle_force_motion();
                Task::none()
            }
            Row::SnapshotRestore => self.open_snapshots(),
            Row::OpenLogs => self.open_logs(),
            Row::CheckUpdates => self.check_updates(),
            Row::ReleaseNotes => self.open_link(silo_platform::update::RELEASES_URL),
            Row::Licenses => self.open_link(silo_platform::update::LICENSES_URL),
            Row::BackupManager => self.open_backup_manager(),
            Row::Migration => self.open_migration(),
        }
    }

    /// `#migrate-overlay`: open the two-step dialog and survey the library.
    ///
    /// The reference runs `showPage('home')` before opening the overlay, so the
    /// dialog always sits over the library and never over Settings.
    fn open_migration(&mut self) -> Task<Message> {
        let leaving = self.leave_settings();
        let survey = crate::migrate::survey(self.games());
        if std::env::var("SILO_PROBE").as_deref() == Ok("migration") {
            let dump = format!(
                "usable={} unresolved={} found={}
{}
{}",
                survey.usable,
                survey.unresolved.len(),
                survey.found.len(),
                survey
                    .found
                    .iter()
                    .map(crate::migrate::Found::line)
                    .collect::<Vec<_>>()
                    .join(
                        "
"
                    ),
                survey
                    .unresolved
                    .iter()
                    .map(|issue| issue.reason.clone())
                    .collect::<Vec<_>>()
                    .join(
                        "
"
                    )
            );
            let _ = std::fs::write(std::env::temp_dir().join("silo-probe-dialog.txt"), dump);
        }
        // One line of summary. The found entries draw in their own block in the
        // dialog; repeating them here doubled the body and pushed that block
        // below the fold.
        let status = survey.summary();
        self.migration = Some(MigrationState {
            busy: false,
            status,
            unresolved: survey.unresolved.clone(),
            found: survey.found.clone(),
            plan: None,
        });
        self.nav
            .push_modal(Modal::Migration, FocusOrigin::Dock(self.nav.dock()));
        leaving
    }

    /// The Bring across step: copy each planned archive into the folder the
    /// game records. The folder is created when it is missing, and a folder
    /// that already holds saves is left alone.
    fn migration_bring(&mut self) -> Task<Message> {
        let Some(state) = self.migration.as_ref() else {
            return Task::none();
        };
        if state.busy {
            return Task::none();
        }
        let Some(plan) = state.plan.clone() else {
            // The first press plans; the second press copies.
            return Task::done(Message::MigrationPlan);
        };
        let root = self.repository.root().to_path_buf();
        if let Some(state) = self.migration.as_mut() {
            state.busy = true;
            state.status = format!("Bringing saves in for {} games…", plan.ready.len());
        }
        Task::perform(
            async move {
                let mut copied = 0usize;
                for item in &plan.ready {
                    if let Err(error) = std::fs::create_dir_all(&item.target) {
                        return Err(format!("{}: {error}", item.target.display()));
                    }
                    let name = item
                        .archive
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    crate::persistence::restore_backup(&root, &item.game_id, &item.target, &name)
                        .map_err(|error| format!("{}: {error}", item.game_name))?;
                    copied += 1;
                }
                Ok((copied, plan.missing))
            },
            Message::MigrationApplied,
        )
    }

    /// The migration dialog's state, while it is open.
    pub fn migration(&self) -> Option<&MigrationState> {
        self.migration.as_ref()
    }

    /// `#online-art-overlay`: open the browser for the form's game name, fixed
    /// to the slot of the field group whose button was pressed.
    fn open_online_art(&mut self, role: Role) -> Task<Message> {
        let Some(draft) = self.add.as_ref() else {
            return Task::none();
        };
        let kind = crate::onlineart::Kind::of_role(role);
        let mut picker = crate::onlineart::Picker::new(kind);
        picker.open(kind, draft.name.trim());
        // `openArtPicker`: after seeding the field it calls `search.focus()`,
        // then runs the search by itself when the name holds two or more
        // characters (JS `.length` counts UTF-16 units).
        let auto_search = picker.query.encode_utf16().count() >= 2;
        self.online_art = Some(picker);
        self.nav
            .push_modal(Modal::OnlineArt, FocusOrigin::Dock(self.nav.dock()));
        let focus = iced::widget::operation::focus(iced::widget::Id::new("online-art-search"));
        // The key lives in settings: when the boot read has not landed yet, the
        // search waits for it instead of reporting a missing key.
        let ready = self.settings.loaded;
        self.online_auto_pending = auto_search && !ready;
        if auto_search && ready {
            return Task::batch([focus, self.online_search()]);
        }
        focus
    }

    /// The key both stages need, or the notice the overlay shows without one.
    fn online_key(&self) -> Result<String, crate::onlineart::Notice> {
        let key = self
            .settings
            .values
            .sgdb_api_key
            .clone()
            .unwrap_or_default();
        if key.trim().is_empty() {
            return Err(crate::onlineart::Notice::no_key());
        }
        Ok(key.trim().to_string())
    }

    /// Stage 1: search SteamGridDB by title.
    fn online_search(&mut self) -> Task<Message> {
        self.online_auto_pending = false;
        // `runSearch`: an empty or blank field does nothing at all.
        let query = match self.online_art.as_ref() {
            Some(picker) => picker.query.trim().to_string(),
            None => return Task::none(),
        };
        if query.is_empty() {
            return Task::none();
        }
        let key = match self.online_key() {
            Ok(key) => key,
            Err(notice) => {
                if let Some(picker) = self.online_art.as_mut() {
                    picker.notice = Some(notice);
                }
                return Task::none();
            }
        };
        let Some(picker) = self.online_art.as_mut() else {
            return Task::none();
        };
        picker.busy = true;
        picker.notice = None;
        picker.empty = None;
        picker.games.clear();
        Task::perform(
            async move {
                let client = silo_platform::metadata::SteamGridDb::new(key)
                    .map_err(|error| error.message())?;
                client.search_games(&query).map_err(|error| error.message())
            },
            Message::OnlineArtSearched,
        )
    }

    /// Stage 2: load one page of the chosen game's art, thumbnails included.
    fn online_load_arts(&mut self, index: usize) -> Task<Message> {
        let key = match self.online_key() {
            Ok(key) => key,
            Err(reason) => {
                if let Some(picker) = self.online_art.as_mut() {
                    picker.notice = Some(reason);
                }
                return Task::none();
            }
        };
        let Some(picker) = self.online_art.as_mut() else {
            return Task::none();
        };
        let Some(game) = picker.games.get(index).cloned() else {
            return Task::none();
        };
        let kind = picker.kind();
        picker.busy = true;
        picker.notice = None;
        picker.gallery_title = game.name.clone();
        picker.monitor = self.display.map(|display| display.summary());
        picker.game = Some(game.clone());
        let game_id = game.id.clone();
        Task::perform(
            async move {
                let client = silo_platform::metadata::SteamGridDb::new(key)
                    .map_err(|error| error.message())?;
                let page = client
                    .art(&game_id, kind.sgdb(), 0, 12)
                    .map_err(|error| error.message())?;
                let mut thumbs = Vec::with_capacity(page.arts.len());
                for art in page.arts.iter() {
                    thumbs.push(client.download(&art.thumb).ok());
                }
                let more = (page.arts.len() as u32) < page.total;
                Ok((page.arts, thumbs, 0, more))
            },
            Message::OnlineArtArts,
        )
    }

    /// Load the next page of the gallery the picker is showing, and append it.
    fn online_more(&mut self) -> Task<Message> {
        let key = match self.online_key() {
            Ok(key) => key,
            Err(reason) => {
                if let Some(picker) = self.online_art.as_mut() {
                    picker.notice = Some(reason);
                }
                return Task::none();
            }
        };
        let Some(picker) = self.online_art.as_mut() else {
            return Task::none();
        };
        if picker.busy || !picker.more {
            return Task::none();
        }
        let Some(game) = picker.game.clone() else {
            return Task::none();
        };
        let kind = picker.kind();
        let page = picker.page + 1;
        picker.busy = true;
        picker.notice = None;
        let game_id = game.id.clone();
        Task::perform(
            async move {
                let client = silo_platform::metadata::SteamGridDb::new(key)
                    .map_err(|error| error.message())?;
                let page = client
                    .art(&game_id, kind.sgdb(), page, 12)
                    .map_err(|error| error.message())?;
                let mut thumbs = Vec::with_capacity(page.arts.len());
                for art in page.arts.iter() {
                    thumbs.push(client.download(&art.thumb).ok());
                }
                // A short page is the last one.
                let more = (page.arts.len() as u32) < page.total;
                Ok((page.arts, thumbs, page.page, more))
            },
            Message::OnlineArtArts,
        )
    }

    /// Apply: download the chosen card into the temporary folder and hand the
    /// path to the form. The existing filing path copies it into the artwork
    /// folder when the game is saved.
    fn online_apply(&mut self) -> Task<Message> {
        let key = match self.online_key() {
            Ok(key) => key,
            Err(reason) => {
                if let Some(picker) = self.online_art.as_mut() {
                    picker.notice = Some(reason);
                }
                return Task::none();
            }
        };
        let Some(picker) = self.online_art.as_mut() else {
            return Task::none();
        };
        let Some(art) = picker.selected_art().cloned() else {
            picker.notice = Some(crate::onlineart::Notice::line("Choose a card first."));
            return Task::none();
        };
        let role = picker.kind().role();
        picker.busy = true;
        Task::perform(
            async move {
                let client = silo_platform::metadata::SteamGridDb::new(key)
                    .map_err(|error| error.message())?;
                let bytes = client.download(&art.url).map_err(|error| error.message())?;
                if bytes.is_empty() {
                    return Err("The image came back empty.".to_string());
                }
                let extension = art
                    .url
                    .rsplit('/')
                    .next()
                    .and_then(|name| name.rsplit_once('.'))
                    .map(|(_, extension)| extension.to_string())
                    .unwrap_or_else(|| "png".to_string());
                let path =
                    std::env::temp_dir().join(format!("silo-online-art-{}.{}", art.id, extension));
                std::fs::write(&path, &bytes).map_err(|error| error.to_string())?;
                Ok((role, path))
            },
            Message::OnlineArtApplied,
        )
    }

    /// The online art browser, while it is open.
    pub fn online_art(&self) -> Option<&crate::onlineart::Picker> {
        self.online_art.as_ref()
    }

    /// `#osk-overlay`, while it is up.
    pub fn osk(&self) -> Option<crate::osk::Session> {
        self.osk
    }

    /// Type one key into the field the keyboard was opened for. `Done` closes
    /// the panel and keeps the field's value; the settings key commits on the way
    /// out of the page, like a typed one does.
    fn osk_key(&mut self, key: &str) -> Task<Message> {
        let Some(session) = self.osk else {
            return Task::none();
        };
        let effect = {
            let Some(value) = self.osk_value_mut(session.target) else {
                self.osk = None;
                return Task::none();
            };
            crate::osk::press(key, value)
        };
        if effect == crate::osk::Effect::Done {
            self.osk = None;
        }
        Task::none()
    }

    /// A on the keyboard's focused key.
    fn osk_press(&mut self) -> Task<Message> {
        let Some(session) = self.osk else {
            return Task::none();
        };
        let key = crate::osk::KEYS[session.index.min(crate::osk::KEYS.len() - 1)];
        self.osk_key(key)
    }

    fn osk_step(&mut self, delta: i32) -> Task<Message> {
        if let Some(session) = self.osk.as_mut() {
            session.step(delta);
        }
        Task::none()
    }

    fn osk_line(&mut self, delta: i32) -> Task<Message> {
        if let Some(session) = self.osk.as_mut() {
            session.line(delta);
        }
        Task::none()
    }

    /// The field the keyboard types into.
    fn osk_value_mut(&mut self, target: crate::osk::OskTarget) -> Option<&mut String> {
        match target {
            crate::osk::OskTarget::ApiKey => Some(
                self.settings
                    .values
                    .sgdb_api_key
                    .get_or_insert_with(String::new),
            ),
            crate::osk::OskTarget::DiscoveryFolder => {
                Some(&mut self.settings.discovery.folder_input)
            }
            crate::osk::OskTarget::BackupName => Some(&mut self.backup_name),
        }
    }

    /// Open the whole-library Backup Manager and read its archive list.
    fn open_backup_manager(&mut self) -> Task<Message> {
        self.manager = Some(BackupManagerState::default());
        self.nav
            .push_modal(Modal::BackupManager, FocusOrigin::Dock(self.nav.dock()));
        self.reload_backups()
    }

    /// Re-read every archive in the library for the open manager.
    fn reload_backups(&mut self) -> Task<Message> {
        let root = self.repository.root().join("backups");
        let games = self.games.clone();
        Task::perform(
            async move { silo_platform::backup_manager::all_backups(&root, &games) },
            Message::BackupManagerLoaded,
        )
    }

    /// Open the category rail over the library, at the current filter.
    fn open_categories(&mut self) -> Task<Message> {
        if self.nav.is_modal_open()
            || self.nav.route() != Route::Library
            || self.games.is_empty()
            || self.mode() != LibraryMode::Browsing
        {
            return Task::none();
        }
        let categories = self.categories();
        let index = categories
            .iter()
            .position(|category| *category == self.category)
            .unwrap_or(0);
        self.wheel = Some(WheelRail::new(index));
        Task::none()
    }

    /// Move the rail one entry; the ends are hard, as the reference's are.
    fn step_wheel(&mut self, delta: isize) {
        let last = self.categories().len().saturating_sub(1);
        if let Some(wheel) = self.wheel.as_mut() {
            let next = (wheel.index() as isize + delta).clamp(0, last as isize);
            wheel.target = next as f32;
        }
    }

    /// Choose one category, then put the library back in view. The selection
    /// follows the filter: if the focused game is not in it, the first that is
    /// takes the focus.
    fn set_category(&mut self, index: usize) -> Task<Message> {
        let categories = self.categories();
        let Some(category) = categories.get(index).cloned() else {
            return Task::none();
        };
        self.wheel = None;
        if category == self.category {
            return Task::none();
        }
        self.category = category;
        let order = self.order();
        if !self.focus.is_some_and(|focus| order.contains(&focus)) {
            self.focus = order.first().copied();
        }
        Task::none()
    }

    /// Keep the focused game inside the list after a filter or search change.
    /// The reference anchors the selection by id and falls back to the first
    /// row, which is what this does.
    fn reconcile_selection(&mut self) {
        let order = self.order();
        if !self.focus.is_some_and(|focus| order.contains(&focus)) {
            self.focus = order.first().copied();
        }
        if order.is_empty() {
            self.nav.leave_details();
        }
    }

    /// Show the first-run setup when the library is empty and the setup has not
    /// been answered yet. The reference shows it once, before anything else.
    fn offer_onboarding(&mut self) -> bool {
        if self.onboarding.is_some()
            || !self.games.is_empty()
            || self.settings.values.onboarding_done
            || self.nav.route() != Route::Library
        {
            return false;
        }
        let mut state = crate::onboarding::OnboardingState::new();
        // `SILO_PROBE_ONBOARD_STEP=2|3|4` opens the setup already on that step,
        // so a capture can show a step the harness cannot reach with a click.
        // It is read from the environment and does nothing in normal use.
        if let Ok(value) = std::env::var("SILO_PROBE_ONBOARD_STEP")
            && let Ok(number) = value.parse::<usize>()
            && (2..=crate::onboarding::STEPS_COUNT).contains(&number)
        {
            state.step = number - 1;
        }
        self.onboarding = Some(state);
        true
    }

    fn onboarding_message(&mut self, message: OnboardingMessage) -> Task<Message> {
        if self.onboarding.is_none() {
            return Task::none();
        }
        match message {
            OnboardingMessage::KeyChanged(value) => {
                if let Some(state) = self.onboarding.as_mut() {
                    state.key = value;
                }
                Task::none()
            }
            OnboardingMessage::OpenKeyPage => Task::perform(
                async move { silo_platform::shell::open_url(SGDB_KEY_URL) },
                Message::ShellOpened,
            ),
            OnboardingMessage::AddFolder => Task::perform(
                async move {
                    rfd::FileDialog::new()
                        .set_title("Where are the installed games?")
                        .pick_folder()
                },
                |folder| Message::Onboarding(OnboardingMessage::FolderPicked(folder)),
            ),
            OnboardingMessage::FolderPicked(folder) => {
                let Some(folder) = folder else {
                    return Task::none();
                };
                let text = folder.to_string_lossy().into_owned();
                match silo_platform::discovery::validate_folder(&text) {
                    Ok(path) => {
                        self.settings
                            .discovery
                            .store
                            .add_folder(path.to_string_lossy().into_owned());
                        if let Some(state) = self.onboarding.as_mut() {
                            state.status = Some("Folder registered.".to_string());
                        }
                        self.persist_discovery()
                    }
                    Err(reason) => {
                        if let Some(state) = self.onboarding.as_mut() {
                            state.status = Some(reason.to_string());
                        }
                        Task::none()
                    }
                }
            }
            OnboardingMessage::RemoveFolder(index) => {
                self.settings.remove_folder(index);
                if let Some(state) = self.onboarding.as_mut() {
                    state.status = Some("Folder removed from discovery.".to_string());
                }
                self.persist_discovery()
            }
            OnboardingMessage::SaveKey => {
                self.settings.set_key(
                    self.onboarding
                        .as_ref()
                        .map(|state| state.key.clone())
                        .unwrap_or_default(),
                );
                let task = if self.settings.commit_key() {
                    self.persist_settings()
                } else {
                    Task::none()
                };
                self.advance_onboarding();
                task
            }
            OnboardingMessage::Import(store) => {
                let row = match store {
                    silo_platform::stores::Store::Steam => Row::StoreSteam,
                    silo_platform::stores::Store::Epic => Row::StoreEpic,
                    silo_platform::stores::Store::Gog => Row::StoreGog,
                };
                self.import_store(row)
            }
            OnboardingMessage::Next | OnboardingMessage::Skip => {
                // Nothing is imported or added on a skipped step; only the
                // scan follows the store step, as the reference's does.
                let next = self.advance_onboarding();
                if next == Some(crate::onboarding::Step::Scan) {
                    return self.scan_discovery();
                }
                Task::none()
            }
            OnboardingMessage::Close => {
                self.onboarding = None;
                self.settings.values.onboarding_done = true;
                self.persist_settings()
            }
        }
    }

    /// Move the setup forward and return the step it landed on.
    fn advance_onboarding(&mut self) -> Option<crate::onboarding::Step> {
        self.onboarding.as_mut().map(|state| state.advance())
    }

    /// A scan finished: the settings page shows the list, and the library asks
    /// about the games one at a time.
    fn discovery_scanned(
        &mut self,
        result: Result<
            (
                silo_core::discovery::DiscoveryStore,
                Vec<silo_core::discovery::DiscoveryCandidate>,
            ),
            String,
        >,
    ) -> Task<Message> {
        match result {
            Ok((store, candidates)) => {
                let found = candidates.len();
                let offered = candidates.clone();
                self.settings.absorb_scan(store, candidates);
                if let Some(state) = self.onboarding.as_mut() {
                    state.found = Some(found);
                    state.busy = false;
                } else if self.scan_modal {
                    // `#scan-results-overlay`: the whole scan as one checklist.
                    self.scan_modal = false;
                    self.open_scan_results();
                } else {
                    self.offer_prompt(offered);
                }
            }
            Err(reason) => {
                self.settings.discovery.scanning = false;
                self.settings.discovery.error = Some(reason);
            }
        }
        Task::none()
    }

    /// Read every archive back and report what would not open.
    fn verify_backups(&mut self) -> Task<Message> {
        if let Some(state) = self.manager.as_mut() {
            state.verifying = true;
            state.status = Some("Reading every archive back…".to_string());
        }
        let root = self.repository.root().join("backups");
        Task::perform(
            async move { silo_platform::backup_manager::verify_all(&root) },
            Message::BackupManagerVerified,
        )
    }

    /// One close-behaviour radio. The value applies and is written at once.
    fn pick_close_behaviour(&mut self, behaviour: CloseBehaviour) -> Task<Message> {
        if self.settings.set_close_behaviour(behaviour) {
            self.persist_settings()
        } else {
            Task::none()
        }
    }

    fn persist_discovery(&mut self) -> Task<Message> {
        self.settings.discovery.error = None;
        settings_screen::save_discovery(
            Arc::clone(&self.backend),
            self.settings.discovery.store.clone(),
        )
    }

    fn add_discovery_folder(&mut self) -> Task<Message> {
        match self.settings.add_folder() {
            Ok(true) => self.persist_discovery(),
            Ok(false) => {
                self.settings.discovery.status = Some("That folder is already registered.".into());
                Task::none()
            }
            Err(reason) => {
                self.settings.discovery.error = Some(reason);
                Task::none()
            }
        }
    }

    /// The reference scans 1.6s after the library paints, so the prompt never
    /// competes with the first frame. The delay is a task, not a timer thread.
    fn startup_scan(&mut self) -> Task<Message> {
        if self.onboarding.is_some()
            || !self.settings.discovery.store.enabled
            || self.settings.discovery.store.folders.is_empty()
        {
            return Task::none();
        }
        self.scan_discovery()
    }

    /// Offer the scan's candidates one at a time, but only while the library is
    /// the visible screen and nothing else owns the keyboard.
    fn offer_prompt(&mut self, candidates: Vec<silo_core::discovery::DiscoveryCandidate>) {
        if candidates.is_empty()
            || self.prompt.is_some()
            || self.onboarding.is_some()
            || self.wheel.is_some()
            || self.nav.route() != Route::Library
            || self.nav.is_modal_open()
        {
            return;
        }
        self.prompt = Some(crate::prompt::PromptState::new(candidates));
    }

    /// Add the candidate the prompt is showing, through the same import Settings
    /// uses, then ask about the next one.
    fn prompt_add(&mut self) -> Task<Message> {
        let Some(candidate) = self
            .prompt
            .as_ref()
            .and_then(|prompt| prompt.current().cloned())
        else {
            self.prompt = None;
            return Task::none();
        };
        self.advance_prompt();
        self.settings.discovery.importing = true;
        settings_screen::import(
            Arc::clone(&self.backend),
            self.settings.discovery.store.clone(),
            vec![candidate],
        )
    }

    /// "Don't Add" is remembered, so the game is never offered again.
    fn prompt_ignore(&mut self) -> Task<Message> {
        let Some(candidate) = self
            .prompt
            .as_ref()
            .and_then(|prompt| prompt.current().cloned())
        else {
            self.prompt = None;
            return Task::none();
        };
        let seen_at = silo_core::session::now_rfc3339();
        if let Err(reason) = self.settings.discovery.store.record(
            &candidate,
            silo_core::discovery::STATE_IGNORED,
            &seen_at,
        ) {
            self.settings.discovery.error = Some(reason);
        }
        self.advance_prompt();
        self.persist_discovery()
    }

    /// Step the prompt on, and close it when the queue is finished.
    fn advance_prompt(&mut self) {
        if let Some(prompt) = self.prompt.as_mut()
            && !prompt.advance()
        {
            self.prompt = None;
        }
    }

    fn scan_discovery(&mut self) -> Task<Message> {
        if self.settings.discovery.scanning {
            return Task::none();
        }
        if !self.settings.discovery.store.enabled {
            self.settings.discovery.error = Some("Scanning is turned off.".into());
            return Task::none();
        }
        if self.settings.discovery.store.folders.is_empty() {
            self.settings.discovery.error = Some("Register at least one folder first.".into());
            return Task::none();
        }
        self.settings.discovery.scanning = true;
        self.scan_modal = true;
        self.settings.discovery.error = None;
        self.settings.discovery.status = None;
        settings_screen::scan(
            Arc::clone(&self.backend),
            self.settings.discovery.store.clone(),
            self.repository.root().to_path_buf(),
        )
    }

    fn import_discovered(&mut self) -> Task<Message> {
        if self.settings.discovery.importing {
            return Task::none();
        }
        let candidates = self.settings.selected_candidates();
        if candidates.is_empty() {
            self.settings.discovery.error = Some("Tick at least one game first.".into());
            return Task::none();
        }
        self.settings.discovery.importing = true;
        self.settings.discovery.error = None;
        settings_screen::import(
            Arc::clone(&self.backend),
            self.settings.discovery.store.clone(),
            candidates,
        )
    }

    /// Read the library again after an import and stay on the settings screen.
    fn refresh_library_after_import(&mut self) -> Task<Message> {
        let loaded = LoadedLibrary::from(self.repository.load_with_recovery());
        let task = self.absorb(loaded);
        self.nav.go_route(Route::Settings);
        self.notice.clear();
        task
    }

    /// Settings → Store: read one store's installed games and add the new ones.
    /// The reference showed "Looking through your X library..." while it ran.
    fn import_store(&mut self, row: Row) -> Task<Message> {
        let Some(store) = crate::storeimport::store_for(row) else {
            return Task::none();
        };
        if self.settings.importing_store.is_some() {
            return Task::none();
        }
        self.settings.importing_store = Some(store);
        self.settings.error = None;
        self.settings.status = Some(format!("Looking through your {} library…", store.label()));
        let backend = Arc::clone(&self.backend);
        let root = self.repository.root().to_path_buf();
        let key = self
            .settings
            .values
            .sgdb_api_key
            .clone()
            .unwrap_or_default();
        Task::perform(
            async move { crate::storeimport::import(store, &*backend, &root, &key) },
            Message::StoreImported,
        )
    }

    /// The import finished: one status line, and the library reloaded so the new
    /// games are on the shelf without a restart.
    fn store_imported(&mut self, outcome: crate::storeimport::Outcome) -> Task<Message> {
        self.settings.importing_store = None;
        self.settings.status = Some(outcome.status());
        if outcome.added == 0 && outcome.failed == 0 {
            return Task::none();
        }
        let loaded = LoadedLibrary::from(self.repository.load_with_recovery());
        self.absorb(loaded)
    }

    /// Advanced → Library snapshots. The list is read off-thread and the dialog
    /// opens straight away, so an empty folder says so instead of doing nothing.
    fn open_snapshots(&mut self) -> Task<Message> {
        self.nav
            .push_modal(Modal::SnapshotRestore, FocusOrigin::Dock(self.nav.dock()));
        let root = self.repository.root().to_path_buf();
        Task::perform(
            async move { silo_platform::library_snapshots::list(&root) },
            Message::SnapshotsListed,
        )
    }

    fn snapshot_restored(&mut self, result: Result<usize, String>) -> Task<Message> {
        match result {
            Ok(count) => {
                self.close_modal();
                self.settings.status = Some(format!(
                    "Library restored: {count} game{}.",
                    if count == 1 { "" } else { "s" }
                ));
                self.refresh_library_after_import()
            }
            Err(error) => {
                self.settings.error = Some(error);
                Task::none()
            }
        }
    }

    /// Advanced → Check for Updates. GitHub is read off-thread; a newer release
    /// opens the reference's prompt rather than downloading anything.
    fn check_updates(&mut self) -> Task<Message> {
        if self.settings.checking_updates {
            return Task::none();
        }
        self.settings.checking_updates = true;
        self.settings.error = None;
        self.settings.status = Some("Checking for updates…".to_string());
        Task::perform(
            async move { silo_platform::update::check(silo_platform::update::APP_VERSION) },
            Message::UpdateChecked,
        )
    }

    fn update_checked(
        &mut self,
        result: Result<Option<silo_platform::update::UpdateInfo>, String>,
    ) -> Task<Message> {
        self.settings.checking_updates = false;
        match result {
            Ok(None) => {
                self.settings.status = Some(format!(
                    "You are on {}.",
                    silo_platform::update::APP_VERSION
                ));
                Task::none()
            }
            Ok(Some(update)) => {
                self.settings.status = None;
                self.settings.update = Some(update);
                self.nav
                    .push_modal(Modal::UpdateAvailable, FocusOrigin::Dock(self.nav.dock()));
                Task::none()
            }
            Err(error) => {
                self.settings.status = None;
                self.settings.error = Some(error);
                Task::none()
            }
        }
    }

    /// Advanced → Open Logs Folder, and the two About links.
    fn open_logs(&mut self) -> Task<Message> {
        let folder = self.repository.root().join("logs");
        Task::perform(
            async move {
                std::fs::create_dir_all(&folder)
                    .map_err(|error| format!("Failed to create logs folder: {error}"))?;
                silo_platform::shell::open_folder(&folder)
            },
            Message::ShellOpened,
        )
    }

    fn open_link(&mut self, url: &'static str) -> Task<Message> {
        Task::perform(
            async move { silo_platform::shell::open_url(url) },
            Message::ShellOpened,
        )
    }

    /// Write the exposed fields through the locked shared service. Called by
    /// every control that changes a stored value.
    fn persist_settings(&mut self) -> Task<Message> {
        if self.nav.route() != Route::Settings || self.settings.loading {
            return Task::none();
        }
        self.settings.error = None;
        self.settings.status = None;
        settings_screen::save(Arc::clone(&self.backend), self.settings.values.clone())
    }

    /// The window manager asked to close SILO. The confirmed policy decides what
    /// happens, so a write that has not landed can never alter it.
    fn close_requested(&mut self) -> Task<Message> {
        if self.nav.is_modal_open() {
            return Task::none();
        }
        match self.settings.persisted.close_behaviour {
            CloseBehaviour::AskEveryTime => {
                self.nav
                    .push_modal(Modal::CloseConfirmation, FocusOrigin::Dock(self.nav.dock()));
                Task::none()
            }
            CloseBehaviour::MinimiseToTray => self.minimise_window(),
            CloseBehaviour::ExitApplication => iced::exit(),
        }
    }

    /// Minimise instead of exiting, keeping sessions and polling alive.
    fn minimise_window(&mut self) -> Task<Message> {
        match self.window {
            Some(id) => {
                self.notice = "SILO is still running; open it from the taskbar.".to_string();
                iced::window::minimize(id, true)
            }
            None => {
                self.notice = "The window is not ready yet.".to_string();
                Task::none()
            }
        }
    }

    /// Close the topmost dialog and put focus back where it came from.
    fn close_modal(&mut self) {
        if let Some(origin) = self.nav.close_modal() {
            // Closing the confirmation returns to the archive list; only closing
            // the list itself (opened from the dock) ends the SaveGuard session.
            if matches!(origin, FocusOrigin::Dock(_)) {
                self.backup = None;
                self.transfer = None;
                self.removal = None;
            }
            self.restore_dock_focus(origin);
        }
        self.edit = None;
        self.notice.clear();
    }

    /// Restore dock focus after the last dialog closes.
    ///
    /// The button that opened the dialog wins, unless it can no longer be used
    /// for the selected game; then focus falls back to the first usable button.
    /// Focus is never left on a control that is gone or unusable.
    fn restore_dock_focus(&mut self, origin: FocusOrigin) {
        let FocusOrigin::Dock(preferred) = origin else {
            return;
        };

        let target = if self.dock_availability(preferred).is_focusable() {
            preferred
        } else {
            DockAction::ALL
                .into_iter()
                .find(|action| self.dock_availability(*action).is_focusable())
                .unwrap_or(DockAction::Launch)
        };
        self.nav.focus_dock(target);
    }

    /// Navigation while a dialog is open: arrows and Tab move its buttons, A or
    /// Enter activates one, and nothing reaches the library.
    fn modal_action(&mut self, action: UiAction) -> Task<Message> {
        // The SaveGuard list uses left/right for the archive and up/down for the
        // buttons, so the list is reachable without a mouse and without adding a
        // second focus model.
        let browsing_archives = matches!(
            self.nav.modal().map(ModalState::modal),
            Some(Modal::Backup | Modal::Restore)
        );
        if self.nav.modal().map(ModalState::modal) == Some(Modal::Uninstall) {
            match action {
                UiAction::NavigateLeft | UiAction::PreviousGame => {
                    self.step_offer(-1);
                    return Task::none();
                }
                UiAction::NavigateRight | UiAction::NextGame => {
                    self.step_offer(1);
                    return Task::none();
                }
                _ => {}
            }
        }
        if self.nav.modal().map(ModalState::modal) == Some(Modal::SnapshotRestore) {
            match action {
                UiAction::NavigateLeft | UiAction::PreviousGame => {
                    self.settings.step_snapshot(-1);
                    return Task::none();
                }
                UiAction::NavigateRight | UiAction::NextGame => {
                    self.settings.step_snapshot(1);
                    return Task::none();
                }
                _ => {}
            }
        }
        if browsing_archives {
            match action {
                UiAction::NavigateLeft | UiAction::PreviousGame => {
                    self.select_backup(-1);
                    return Task::none();
                }
                UiAction::NavigateRight | UiAction::NextGame => {
                    self.select_backup(1);
                    return Task::none();
                }
                _ => {}
            }
        }
        match action {
            UiAction::NavigateUp | UiAction::NavigateLeft | UiAction::PreviousGame => {
                self.nav.step_modal(-1);
                Task::none()
            }
            UiAction::NavigateDown | UiAction::NavigateRight | UiAction::NextGame => {
                self.nav.step_modal(1);
                Task::none()
            }
            UiAction::Select => self.activate_modal_choice(),
            _ => Task::none(),
        }
    }

    fn activate_modal_choice(&mut self) -> Task<Message> {
        let Some(choice) = self.nav.modal_choice() else {
            return Task::none();
        };

        match choice {
            // The art browser keeps its state until it is closed: reopening it
            // then would start from the last gallery.
            ModalChoice::CloseOnlineArt => {
                self.online_art = None;
                self.close_modal();
                Task::none()
            }
            ModalChoice::UseThisLogo => self.update(Message::OnlineArtApply),
            ModalChoice::RestoreSnapshot => {
                let Some(name) = self
                    .settings
                    .selected_snapshot()
                    .map(|item| item.name.clone())
                else {
                    self.settings.status =
                        Some("No snapshots yet, so there is nothing to restore.".to_string());
                    return Task::none();
                };
                let root = self.repository.root().to_path_buf();
                Task::perform(
                    async move { silo_platform::library_snapshots::restore(&root, &name) },
                    Message::SnapshotRestored,
                )
            }
            // The manager stays open while it reads; only Close leaves it.
            ModalChoice::VerifyBackups => self.verify_backups(),
            ModalChoice::CloseManager => {
                self.manager = None;
                self.close_modal();
                Task::none()
            }
            ModalChoice::OpenReleases => {
                let url = self
                    .settings
                    .update
                    .take()
                    .map(|update| update.url)
                    .unwrap_or_else(|| silo_platform::update::RELEASES_URL.to_string());
                self.close_modal();
                Task::perform(
                    async move { silo_platform::shell::open_url(&url) },
                    Message::ShellOpened,
                )
            }
            ModalChoice::Cancel => {
                if self.backup.as_ref().is_some_and(|backup| backup.busy) {
                    self.notice = "Wait for the SaveGuard operation to finish.".to_string();
                    return Task::none();
                }
                if self.transfer.as_ref().is_some_and(|transfer| transfer.busy) {
                    self.notice = "Wait for the library transfer to finish.".to_string();
                    return Task::none();
                }
                if self.removal.as_ref().is_some_and(|removal| removal.busy) {
                    self.notice = "Wait for the removal to finish.".to_string();
                    return Task::none();
                }
                self.close_modal();
                Task::none()
            }
            ModalChoice::SaveChanges => self.commit_edit(),
            ModalChoice::CreateBackup => self.open_backup_name(),
            ModalChoice::ConfirmBackup => self.commit_backup_name(),
            ModalChoice::AddScanned => self.add_scanned(),
            ModalChoice::CloseMigration => {
                self.migration = None;
                self.close_modal();
                Task::none()
            }
            ModalChoice::WriteArchive => self.commit_transfer(),
            ModalChoice::InspectImport => self.inspect_transfer(),
            ModalChoice::ImportLibrary => self.commit_transfer(),
            ModalChoice::RestoreSelected => {
                self.prepare_restore();
                Task::none()
            }
            ModalChoice::RestoreNow => self.restore_backup_confirmed(),
            // Every destructive option leads to its own second step. None of
            // these arms touches a file or a process.
            ModalChoice::RemoveFromLibrary => {
                if self.nav.modal().map(ModalState::modal) == Some(Modal::RemoveConfirmation) {
                    self.remove_from_library_now()
                } else {
                    self.begin_remove_confirmation()
                }
            }
            ModalChoice::Uninstall => self.open_uninstallers(),
            ModalChoice::DeleteInstallation => self.begin_delete_confirmation(),
            ModalChoice::RunSelectedUninstaller => self.review_uninstaller(),
            ModalChoice::RunUninstaller => self.run_uninstaller_now(),
            ModalChoice::DeletePermanently => self.delete_now(),
            ModalChoice::MinimiseToTray => {
                self.close_modal();
                self.minimise_window()
            }
            ModalChoice::ExitApplication | ModalChoice::PowerQuit => iced::exit(),
            ModalChoice::PowerSleep => {
                self.close_modal();
                if let Err(err) = system_sleep() {
                    self.notice = err;
                }
                Task::none()
            }
            ModalChoice::PowerShutdown => {
                self.close_modal();
                if let Err(err) = system_shutdown() {
                    self.notice = err;
                }
                Task::none()
            }
        }
    }

    /// The single seam between the interface and SILO's services.
    ///
    /// Launching is the one ported service: it becomes a task that does the
    /// discovery, planning and spawning off the UI thread, and reports back
    /// through a message. Every other intent still answers from the availability
    /// table. Nothing here reads a path, spawns a process or blocks.
    pub fn request(&mut self, intent: GameIntent) -> Task<Message> {
        match intent {
            GameIntent::Launch => self.launch_selected(),
            GameIntent::ToggleFavourite => self.toggle_favorite(),
            GameIntent::Edit => {
                self.open_edit();
                Task::none()
            }
            other => {
                let availability = game_actions::availability(other, self.selected());
                self.notice = availability
                    .reason()
                    .unwrap_or("That action is not connected yet.")
                    .to_string();
                Task::none()
            }
        }
    }

    /// Ask SILO to launch the selected game.
    ///
    /// The request is recorded before any OS work starts, so a second press
    /// cannot start a second process; the result is matched back by launch id and
    /// game id rather than "whatever is selected now".
    fn launch_selected(&mut self) -> Task<Message> {
        if self.pending.is_some() || self.active.is_some() {
            self.notice = "A game is already running under SILO.".to_string();
            return Task::none();
        }
        let Some(game) = self.selected().cloned() else {
            self.notice = "No game is selected.".to_string();
            return Task::none();
        };
        let availability = game_actions::availability(GameIntent::Launch, Some(&game));
        if !availability.is_available() {
            self.notice = availability
                .reason()
                .unwrap_or("That game cannot be launched.")
                .to_string();
            return Task::none();
        }

        self.launch_counter += 1;
        let id = self.launch_counter;
        let game_name = game.name.clone();
        self.pending = Some(PendingLaunch {
            id,
            game_id: game.id.clone(),
            game_name: game_name.clone(),
        });
        self.launch_status = Some(LaunchStatus::Starting { game_name });
        self.notice.clear();
        launch::request(id, game)
    }

    fn launch_spawned(
        &mut self,
        launch_id: u64,
        game_id: String,
        identity: ProcessIdentity,
    ) -> Task<Message> {
        let matches = self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.id == launch_id && pending.game_id == game_id);
        if !matches {
            // A stale or duplicated result must not touch the current session.
            return Task::none();
        }
        let pending = self.pending.take().expect("checked above");
        if !self.sessions.begin(&identity) {
            self.launch_status = None;
            self.notice = format!(
                "{}: SILO already has a session for this process.",
                pending.game_name
            );
            return Task::none();
        }

        let pid = identity.pid;
        // The journal is a pure value (uuid + timestamp); writing it is the
        // off-thread task below. It carries the pinned identity, so a session
        // interrupted by SILO closing can be recovered conservatively.
        let started_at = session::now_rfc3339();
        let mut journal =
            GamingSessionJournal::new(pending.game_id.clone(), identity.pid, started_at.clone());
        journal.pin_process(
            identity.pid,
            identity.creation_filetime,
            identity.executable.clone(),
        );
        let session_id = journal.session_id.clone();
        let launch_id = pending.id;

        self.launch_status = Some(LaunchStatus::Playing {
            game_name: pending.game_name.clone(),
            pid,
        });
        self.active = Some(ActiveLaunch {
            id: pending.id,
            game_id: pending.game_id,
            game_name: pending.game_name,
            session: Session::begin(identity),
            session_id: Some(session_id),
            started_at,
            prior_seconds: 0,
            reattached: false,
            checkpointed_seconds: 0,
        });
        self.notice.clear();
        // The launcher steps aside but stays alive and restorable. It is never
        // hidden or destroyed, so a game exit always leaves a usable SILO.
        let window =
            self.apply_window_action(platform_window::enter_session(Surface::Native, false));
        let backend = Arc::clone(&self.backend);
        let journal_task = Task::perform(
            async move {
                let written = persistence::begin_session(&*backend, &journal);
                Message::SessionJournalWritten {
                    launch: launch_id,
                    written,
                }
            },
            std::convert::identity,
        );
        // Start the observation chain: each poll reschedules itself while the
        // session is active, and stops as soon as the session ends.
        Task::batch([window, launch::poll_again(), journal_task])
    }

    fn launch_failed(&mut self, launch_id: u64, game_id: String, reason: String) -> Task<Message> {
        let matches = self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.id == launch_id && pending.game_id == game_id);
        if !matches {
            return Task::none();
        }
        let pending = self.pending.take().expect("checked above");
        self.launch_status = None;
        self.notice = format!("{}: {reason}", pending.game_name);
        self.apply_window_action(platform_window::exit_session())
    }

    /// One periodic observation. Only a definite exit produces playtime; an
    /// unobservable process is reported as untracked, never as a session end.
    fn poll_launch(&mut self) -> Task<Message> {
        let Some((id, elapsed, due, session_id)) = self.active.as_ref().map(|active| {
            let elapsed = active.session.elapsed_secs();
            let due = active.session_id.is_some()
                && elapsed.saturating_sub(active.checkpointed_seconds) >= CHECKPOINT_SECONDS;
            (active.id, elapsed, due, active.session_id.clone())
        }) else {
            return Task::none();
        };

        let checkpoint = if due {
            if let Some(active) = self.active.as_mut() {
                active.checkpointed_seconds = elapsed;
            }
            match session_id {
                Some(session_id) => {
                    let backend = Arc::clone(&self.backend);
                    Task::perform(
                        async move {
                            let _ = persistence::checkpoint(&*backend, &session_id, elapsed);
                            Message::CheckpointDone
                        },
                        std::convert::identity,
                    )
                }
                None => Task::none(),
            }
        } else {
            Task::none()
        };

        let Some(status) = self.active.as_ref().map(|active| active.session.poll()) else {
            return checkpoint;
        };
        let task = self.observe_session(id, status);
        if self.active.is_some() {
            Task::batch([task, checkpoint, launch::poll_again()])
        } else {
            Task::batch([task, checkpoint])
        }
    }

    /// Apply one observation to the session machine.
    ///
    /// Public so tests can drive the exact transitions the poller drives with
    /// synthetic statuses, without starting a process.
    pub fn observe_session(&mut self, launch_id: u64, status: ProcessStatus) -> Task<Message> {
        let Some(active) = self.active.as_ref() else {
            return Task::none();
        };
        if active.id != launch_id {
            return Task::none();
        }

        match active.session.observe(status) {
            SessionObservation::Running => Task::none(),
            SessionObservation::Ended(report) => {
                let active = self.active.take().expect("checked above");
                let counted = self.sessions.end(report.clone()).is_some();
                // A reattached session missed the part before this run, so its
                // combined duration is a lower bound and never exact playtime.
                let minutes = if active.reattached {
                    (active.prior_seconds + report.elapsed_secs)
                        .div_ceil(60)
                        .min(u32::MAX as u64) as u32
                } else {
                    report.playtime_minutes()
                };
                if !counted {
                    return Task::none();
                }
                self.launch_status = Some(LaunchStatus::Saving {
                    game_name: active.game_name.clone(),
                    minutes,
                });
                self.notice = format!("{} ended. Saving the session…", active.game_name);
                let window = self.apply_window_action(platform_window::exit_session());

                let backend = Arc::clone(&self.backend);
                let session_id = active.session_id.clone();
                let game_id = active.game_id.clone();
                let started_at = active.started_at.clone();
                let game_name = active.game_name.clone();
                let uncertain = active.reattached;
                let launch_id = active.id;
                let ended_at = session::now_rfc3339();
                let persist = Task::perform(
                    async move {
                        match persistence::commit_session(
                            &*backend,
                            session_id.as_deref(),
                            &game_id,
                            &started_at,
                            minutes,
                            uncertain,
                            &ended_at,
                        ) {
                            Ok(game) => Message::SessionPersisted {
                                launch: launch_id,
                                game_name,
                                minutes,
                                game,
                            },
                            Err(error) => Message::SessionPersistFailed {
                                launch: launch_id,
                                game_name,
                                minutes,
                                reason: error.message,
                            },
                        }
                    },
                    std::convert::identity,
                );
                Task::batch([window, persist])
            }
            SessionObservation::Uncertain(reason) => {
                let active = self.active.take().expect("checked above");
                self.sessions.abandon();
                self.launch_status = Some(LaunchStatus::Uncertain {
                    game_name: active.game_name.clone(),
                    message: format!("{reason:?}"),
                });
                self.notice = format!(
                    "SILO could not confirm that {} is still running, so this session was not recorded.",
                    active.game_name
                );
                self.apply_window_action(platform_window::exit_session())
            }
        }
    }

    /// Take the result of startup recovery.
    ///
    /// A journal whose game is still running is adopted again; the rest is
    /// committed or preserved by the shared rules before the library loaded, so
    /// only the explanation is left to show here.
    pub fn recovered(&mut self, outcome: RecoveryOutcome) -> Task<Message> {
        match outcome {
            RecoveryOutcome::Nothing => Task::none(),
            RecoveryOutcome::Failed(reason) => {
                self.warning = Some(format!(
                    "A previous session could not be recovered: {reason}"
                ));
                Task::none()
            }
            RecoveryOutcome::Preserved { action } => {
                self.notice = match action {
                    RecoveryAction::FinalizeInterrupted | RecoveryAction::RetryFinalization => {
                        "A session interrupted when SILO closed was recovered. Its minutes were saved as uncertain playtime."
                            .to_string()
                    }
                    RecoveryAction::PreserveExitedUnresolved
                    | RecoveryAction::PreserveUncertain => {
                        "A previous session could not be verified, so no playtime was added. Its record was preserved."
                            .to_string()
                    }
                    RecoveryAction::KeepRunning | RecoveryAction::NoJournal => String::new(),
                };
                Task::none()
            }
            RecoveryOutcome::Reattached {
                session_id,
                game_id,
                identity,
                started_at,
                elapsed_seconds,
            } => {
                if self.active.is_some() || self.pending.is_some() {
                    return Task::none();
                }
                if !self.sessions.begin(&identity) {
                    return Task::none();
                }
                let game_name = self
                    .games
                    .iter()
                    .find(|game| game.id == game_id)
                    .map(|game| game.name.clone())
                    .unwrap_or_else(|| "That game".to_string());
                self.launch_counter += 1;
                let id = self.launch_counter;
                self.launch_status = Some(LaunchStatus::Playing {
                    game_name: game_name.clone(),
                    pid: identity.pid,
                });
                self.active = Some(ActiveLaunch {
                    id,
                    game_id,
                    game_name: game_name.clone(),
                    session: Session::begin(identity),
                    session_id: Some(session_id),
                    started_at,
                    prior_seconds: elapsed_seconds,
                    reattached: true,
                    checkpointed_seconds: elapsed_seconds,
                });
                self.notice = format!("{game_name} is still running; the session was reattached.");
                launch::poll_again()
            }
        }
    }

    fn session_journal_written(&mut self, launch: u64, written: bool) -> Task<Message> {
        if written {
            return Task::none();
        }
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.id == launch)
        {
            self.notice = "This session could not be made crash-recoverable. Playtime will still be saved when the game exits."
                .to_string();
        }
        Task::none()
    }

    /// The storage layer confirmed the session. Only now may the interface say
    /// it was recorded, and only now does the library show the new totals.
    fn session_persisted(
        &mut self,
        launch: u64,
        game_name: String,
        minutes: u32,
        game: Option<Game>,
    ) -> Task<Message> {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.id == launch)
        {
            return Task::none();
        }
        if let Some(game) = game
            && let Some(slot) = self.games.iter_mut().find(|stored| stored.id == game.id)
        {
            *slot = game;
        }
        self.launch_status = Some(LaunchStatus::Ended {
            game_name: game_name.clone(),
            minutes,
        });
        self.notice = format!(
            "{game_name} ended. {} recorded for this session.",
            format::playtime(minutes)
        );
        Task::none()
    }

    fn session_persist_failed(
        &mut self,
        launch: u64,
        game_name: String,
        minutes: u32,
        reason: String,
    ) -> Task<Message> {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.id == launch)
        {
            return Task::none();
        }
        self.launch_status = Some(LaunchStatus::Uncertain {
            game_name: game_name.clone(),
            message: reason.clone(),
        });
        self.notice = format!(
            "{game_name} ended ({}) but the session could not be saved: {reason} The journal was kept, so it can be recovered next time SILO starts.",
            format::playtime(minutes)
        );
        Task::none()
    }

    /// Fill the Edit dialog from the selected game. Nothing is copied from a
    /// previous game: switching selection and opening Edit always starts from the
    /// stored record.
    fn open_edit(&mut self) {
        let Some(game) = self.selected() else {
            self.edit = None;
            return;
        };
        self.edit = Some(EditDraft {
            game_id: game.id.clone(),
            name: game.name.clone(),
            exe_path: game.exe_path.clone().unwrap_or_default(),
            save_path: game.save_path.clone().unwrap_or_default(),
            tags: game.tags.join(", "),
            backup_count: game.backup_count.unwrap_or(5).to_string(),
            launch_target: LaunchTargetChoice::from_stored(game.launch_target.as_deref()),
            logo_pick: None,
            wallpaper_pick: None,
            saving: false,
        });
    }

    /// Open the Add game page with an empty draft. It is a page screen, so the
    /// library is replaced rather than dimmed behind a dialog.
    fn open_add_game(&mut self) -> Task<Message> {
        if self.nav.is_modal_open() {
            return Task::none();
        }
        self.add = Some(EditDraft {
            game_id: String::new(),
            name: String::new(),
            exe_path: String::new(),
            save_path: String::new(),
            tags: String::new(),
            backup_count: "5".to_string(),
            launch_target: LaunchTargetChoice::Auto,
            logo_pick: None,
            wallpaper_pick: None,
            saving: false,
        });
        self.topnav.reveal(std::time::Instant::now());
        self.nav.go_route(Route::AddGame);
        self.hold = None;
        self.keyboard_hold = None;
        self.notice.clear();
        iced::widget::operation::focus(iced::widget::Id::new("add-name"))
    }

    /// Write the Add game draft as a new record through the shared library
    /// store. Validation happens here, not in the view.
    fn commit_add(&mut self) -> Task<Message> {
        let Some(draft) = self.add.clone() else {
            return Task::none();
        };
        if draft.saving {
            return Task::none();
        }
        if draft.name.trim().is_empty() {
            self.notice = "A game needs a name.".to_string();
            return Task::none();
        }
        let backup_count = match draft.backup_count.trim().parse::<u32>() {
            Ok(count) if (1..=50).contains(&count) => count,
            _ => {
                self.notice = "Backups must be a number between 1 and 50.".to_string();
                return Task::none();
            }
        };
        if let Some(draft) = self.add.as_mut() {
            draft.saving = true;
        }
        self.notice = "Adding…".to_string();

        let backend = Arc::clone(&self.backend);
        Task::perform(
            async move {
                let tags: Vec<String> = draft
                    .tags
                    .split(',')
                    .map(str::trim)
                    .filter(|tag| !tag.is_empty())
                    .map(str::to_string)
                    .collect();
                let new = persistence::NewGame {
                    name: draft.name.trim().to_string(),
                    exe_path: clean_optional(&draft.exe_path),
                    save_path: draft.save_path.clone(),
                    tags,
                    backup_count,
                    launch_target: draft.launch_target.stored().to_string(),
                };
                match persistence::add_game(&*backend, new) {
                    Ok(game) => Message::AddSaved { game },
                    Err(reason) => Message::AddFailed { reason },
                }
            },
            std::convert::identity,
        )
    }

    fn add_saved(&mut self, game: Game) -> Task<Message> {
        let name = game.name.clone();
        // The picks were made before the record existed; the record's id is what
        // the conventional artwork name is built from, so they are filed now.
        let picks = self
            .add
            .take()
            .map(|draft| (draft.logo_pick, draft.wallpaper_pick))
            .unwrap_or_default();
        self.games.push(game.clone());
        self.focus = self.games.iter().position(|stored| stored.id == game.id);
        self.nav.go_route(Route::Library);
        self.notice = format!("{name} added.");
        let filing = self.file_picked_artwork(&game.id, picks);
        Task::batch([filing, self.refresh_artwork()])
    }

    /// Start the artwork picker for the pressed button's slot: the platform's
    /// own file browser opens straight away, as the reference's `pickLogo` and
    /// `pickWallpaper` do. The dialog blocks until it is answered, so it runs
    /// off the UI thread.
    fn open_art_picker(&mut self, role: Role) -> Task<Message> {
        if self.nav.route() != Route::AddGame {
            return Task::none();
        }
        self.art_picker.open(role);
        Task::perform(
            async move { artpicker::browse_for(role) },
            Message::ArtBrowsed,
        )
    }

    fn accept_art(&mut self, path: Option<std::path::PathBuf>) -> Task<Message> {
        self.art_picker.accept(path);
        self.apply_chosen_art()
    }

    fn answer_art_policy(&mut self, policy: GifPolicy) -> Task<Message> {
        self.art_picker.answer_gif(policy);
        self.apply_chosen_art()
    }

    /// Hold the accepted file on the draft. On the Add page the record does not
    /// exist yet, so nothing is written until the game is saved.
    fn apply_chosen_art(&mut self) -> Task<Message> {
        let Some((role, path)) = self.art_picker.take_chosen() else {
            return Task::none();
        };
        let Some(draft) = self.add.as_mut() else {
            return Task::none();
        };
        match role {
            Role::Logo => draft.logo_pick = Some(path),
            Role::Wallpaper => draft.wallpaper_pick = Some(path),
        }
        Task::none()
    }

    /// Copy the picks into the artwork folder under the conventional names the
    /// repository probes for, exactly as the Tauri adapter files them.
    fn file_picked_artwork(
        &self,
        game_id: &str,
        picks: (Option<std::path::PathBuf>, Option<std::path::PathBuf>),
    ) -> Task<Message> {
        if picks.0.is_none() && picks.1.is_none() {
            return Task::none();
        }
        let dir = self.repository.artwork_dir();
        let game_id = game_id.to_string();
        Task::perform(
            async move {
                let mut problem = None;
                for (role, source) in [(Role::Logo, picks.0), (Role::Wallpaper, picks.1)] {
                    let Some(source) = source else { continue };
                    let target = dir.join(artpicker::artwork_file_name(role, &game_id, &source));
                    let copied = std::fs::create_dir_all(&dir)
                        .and_then(|()| std::fs::copy(&source, &target).map(|_| ()));
                    if let Err(error) = copied {
                        problem = Some(format!("{} could not be saved: {error}", role.label()));
                    }
                }
                problem
            },
            Message::ArtworkFiled,
        )
    }

    fn edit_field(&mut self, field: EditField, value: String) {
        // The Add game page reuses these fields; whichever draft belongs to the
        // visible screen is the one the typed value goes to.
        let target = if self.nav.route() == Route::AddGame {
            self.add.as_mut()
        } else {
            self.edit.as_mut()
        };
        let Some(draft) = target else {
            return;
        };
        if draft.saving {
            return;
        }
        match field {
            EditField::Name => draft.name = value,
            EditField::Executable => draft.exe_path = value,
            EditField::SaveFolder => draft.save_path = value,
            EditField::Tags => draft.tags = value,
            EditField::Backups => draft.backup_count = value,
        }
    }

    /// Validate the draft, then save it off the UI thread through the shared
    /// library store. The dialog stays open and reports the reason on failure.
    pub fn commit_edit(&mut self) -> Task<Message> {
        let Some(draft) = self.edit.clone() else {
            return Task::none();
        };
        if draft.saving {
            return Task::none();
        }
        if draft.name.trim().is_empty() {
            self.notice = "A game needs a name.".to_string();
            return Task::none();
        }
        let backup_count = match draft.backup_count.trim().parse::<u32>() {
            Ok(count) if (1..=50).contains(&count) => count,
            _ => {
                self.notice = "Backups must be a number between 1 and 50.".to_string();
                return Task::none();
            }
        };
        if let Some(draft) = self.edit.as_mut() {
            draft.saving = true;
        }
        self.notice = "Saving…".to_string();

        let backend = Arc::clone(&self.backend);
        Task::perform(
            async move {
                let save_path = match persistence::normalize_save_folder(&draft.save_path) {
                    Ok(path) => path,
                    Err(error) => return Message::EditFailed { reason: error },
                };
                let tags: Vec<String> = draft
                    .tags
                    .split(',')
                    .map(str::trim)
                    .filter(|tag| !tag.is_empty())
                    .map(str::to_string)
                    .collect();
                let patch = GamePatch {
                    name: Some(draft.name.trim().to_string()),
                    exe_path: Some(clean_optional(&draft.exe_path)),
                    save_path: Some(save_path),
                    tags: Some(tags),
                    backup_count: Some(backup_count),
                    launch_target: Some(Some(draft.launch_target.stored().to_string())),
                    ..GamePatch::default()
                };
                match persistence::save_edit(&*backend, &draft.game_id, &patch) {
                    Ok(Some(game)) => Message::EditSaved { game },
                    Ok(None) => Message::EditFailed {
                        reason: "This game is no longer in the library.".to_string(),
                    },
                    Err(error) => Message::EditFailed { reason: error },
                }
            },
            std::convert::identity,
        )
    }

    fn edit_saved(&mut self, game: Game) -> Task<Message> {
        let name = game.name.clone();
        if let Some(slot) = self.games.iter_mut().find(|stored| stored.id == game.id) {
            *slot = game;
        }
        if let Some(origin) = self.nav.close_modal() {
            self.restore_dock_focus(origin);
        }
        self.edit = None;
        self.notice = format!("{name} saved.");
        Task::none()
    }

    /// Flip Favourite through the shared store. The visible star only changes
    /// once the write is confirmed.
    fn toggle_favorite(&mut self) -> Task<Message> {
        let Some(game) = self.selected().cloned() else {
            self.notice = "No game is selected.".to_string();
            return Task::none();
        };
        self.notice = "Saving favourite…".to_string();
        let backend = Arc::clone(&self.backend);
        let game_id = game.id.clone();
        Task::perform(
            async move {
                match persistence::toggle_favorite(&*backend, &game_id) {
                    Ok(Some(game)) => Message::FavoriteSaved { game },
                    Ok(None) => Message::FavoriteFailed {
                        reason: "This game is no longer in the library.".to_string(),
                    },
                    Err(error) => Message::FavoriteFailed { reason: error },
                }
            },
            std::convert::identity,
        )
    }

    fn favorite_saved(&mut self, game: Game) -> Task<Message> {
        let favorite = game.favorite;
        let name = game.name.clone();
        if let Some(slot) = self.games.iter_mut().find(|stored| stored.id == game.id) {
            *slot = game;
        }
        self.notice = if favorite {
            format!("{name} added to favourites.")
        } else {
            format!("{name} removed from favourites.")
        };
        Task::none()
    }

    /// Apply the shared window decision. Iced can minimise and restore; there is
    /// no renderer surface to release, so that action is never used here.
    fn apply_window_action(&self, action: WindowAction) -> Task<Message> {
        let Some(window) = self.window else {
            return Task::none();
        };
        match action {
            WindowAction::Minimize => iced::window::minimize(window, true),
            WindowAction::Restore => iced::window::minimize(window, false),
            WindowAction::KeepVisible | WindowAction::Hide | WindowAction::ReleaseSurface => {
                Task::none()
            }
        }
    }

    /// Open the SaveGuard dialog for the selected game and load its archives.
    fn open_saveguard(&mut self) -> Task<Message> {
        let Some(game) = self.selected().cloned() else {
            return Task::none();
        };
        let save_path = game
            .save_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        let problem = save_path.is_none().then(|| {
            "This game has no save path. Edit the game before using SaveGuard.".to_string()
        });
        let loading = problem.is_none();
        self.transfer = None;
        self.backup = Some(BackupState {
            game_id: game.id,
            game_name: game.name,
            save_path: save_path.unwrap_or_default(),
            snapshots: Vec::new(),
            selected: 0,
            existing_files: 0,
            loading,
            busy: false,
            problem,
        });
        self.notice.clear();
        if loading {
            self.load_backups()
        } else {
            Task::none()
        }
    }

    /// Read the archive list and the live save folder off the UI thread.
    fn load_backups(&mut self) -> Task<Message> {
        let Some(state) = self.backup.as_ref() else {
            return Task::none();
        };
        let game_id = state.game_id.clone();
        let save_path = state.save_path.clone();
        let root = self.repository.root().to_path_buf();
        let task_game = game_id.clone();
        Task::perform(
            async move { persistence::backup_overview(&root, &task_game, &save_path) },
            move |result| Message::BackupsLoaded {
                game_id: game_id.clone(),
                result,
            },
        )
    }

    fn backups_loaded(
        &mut self,
        game_id: String,
        result: Result<BackupOverview, String>,
    ) -> Task<Message> {
        let Some(state) = self.backup.as_mut() else {
            return Task::none();
        };
        if state.game_id != game_id {
            // A stale load for a dialog that is no longer open.
            return Task::none();
        }
        state.loading = false;
        match result {
            Ok(overview) => {
                let BackupOverview {
                    snapshots,
                    existing_files,
                    save_folder_present,
                } = overview;
                state.snapshots = snapshots;
                state.existing_files = existing_files;
                if !save_folder_present {
                    state.problem = Some(
                        "The save folder recorded for this game is missing. Edit the game to point at the right folder."
                            .to_string(),
                    );
                }
                if state.selected >= state.snapshots.len() {
                    state.selected = state.snapshots.len().saturating_sub(1);
                }
            }
            Err(reason) => state.problem = Some(reason),
        }
        Task::none()
    }

    fn select_backup(&mut self, delta: isize) {
        let Some(state) = self.backup.as_mut() else {
            return;
        };
        if state.snapshots.is_empty() {
            return;
        }
        let len = state.snapshots.len() as isize;
        state.selected = (state.selected as isize + delta).rem_euclid(len) as usize;
    }

    fn select_backup_index(&mut self, index: usize) {
        let Some(state) = self.backup.as_mut() else {
            return;
        };
        if index < state.snapshots.len() {
            state.selected = index;
        }
    }

    /// Show the scan's checklist. The rows are ticked already, as they are in
    /// the reference, so Add selected works without another click.
    fn open_scan_results(&mut self) {
        if self.settings.discovery.candidates.is_empty() || self.nav.is_modal_open() {
            return;
        }
        self.nav
            .push_modal(Modal::ScanResults, FocusOrigin::ModalButton(0));
        self.notice.clear();
    }

    /// Add every ticked row through the shared import, then close the checklist.
    fn add_scanned(&mut self) -> Task<Message> {
        if self.settings.selected_candidates().is_empty() {
            self.notice = "Tick at least one game first.".to_string();
            return Task::none();
        }
        self.nav.close_modal();
        self.import_discovered()
    }

    /// `#backup-name-overlay`: ask for the optional name before anything is
    /// written. The Backup dialog stays underneath, so the new archive appears
    /// in its list when the write finishes.
    fn open_backup_name(&mut self) -> Task<Message> {
        let Some(state) = self.backup.as_ref() else {
            return Task::none();
        };
        if state.busy {
            return Task::none();
        }
        if let Some(problem) = state.problem.clone() {
            self.notice = problem;
            return Task::none();
        }
        if state.save_path.as_os_str().is_empty() {
            self.notice = "This game has no save path.".to_string();
            return Task::none();
        }
        self.backup_name.clear();
        let focus = self.nav.modal().map(ModalState::focus).unwrap_or(0);
        self.nav
            .push_modal(Modal::BackupName, FocusOrigin::ModalButton(focus));
        iced::widget::operation::focus(iced::widget::Id::new("backup-name"))
    }

    /// Write the backup with the typed name, or with the timestamp when the
    /// field is blank.
    fn commit_backup_name(&mut self) -> Task<Message> {
        let Some(state) = self.backup.as_ref() else {
            return Task::none();
        };
        if state.busy {
            return Task::none();
        }
        if let Some(problem) = state.problem.clone() {
            self.notice = problem;
            return Task::none();
        }
        let limit = self.selected().and_then(|game| game.backup_count);
        let root = self.repository.root().to_path_buf();
        let game_id = state.game_id.clone();
        let save_path = state.save_path.clone();
        let typed = self.backup_name.trim();
        let custom = if typed.is_empty() {
            None
        } else {
            Some(typed.to_string())
        };
        self.nav.close_modal();
        if let Some(state) = self.backup.as_mut() {
            state.busy = true;
        }
        self.notice = "Creating a backup…".to_string();
        Task::perform(
            async move { persistence::create_backup(&root, &game_id, &save_path, limit, custom) },
            |result| Message::BackupCreated { result },
        )
    }

    fn backup_created(&mut self, result: Result<BackupSnapshot, String>) -> Task<Message> {
        if self.backup.is_none() {
            return Task::none();
        }
        match result {
            Ok(snapshot) => {
                if let Some(state) = self.backup.as_mut() {
                    state.busy = false;
                }
                self.notice = format!(
                    "Backup created: {} ({}).",
                    snapshot.timestamp,
                    format::bytes(snapshot.size_bytes)
                );
                self.load_backups()
            }
            Err(reason) => {
                if let Some(state) = self.backup.as_mut() {
                    state.busy = false;
                }
                self.notice = reason;
                Task::none()
            }
        }
    }

    /// Ask for the second confirmation. Nothing is written here; the restore
    /// service validates the archive into a staging folder only after that.
    fn prepare_restore(&mut self) {
        let Some(state) = self.backup.as_ref() else {
            return;
        };
        if state.busy {
            return;
        }
        if let Some(problem) = state.problem.clone() {
            self.notice = problem;
            return;
        }
        if state.selected_snapshot().is_none() {
            self.notice = "There are no backups to restore yet. Create one first.".to_string();
            return;
        }
        let focus = self.nav.modal().map(ModalState::focus).unwrap_or(0);
        self.nav
            .push_modal(Modal::RestoreConfirmation, FocusOrigin::ModalButton(focus));
        self.notice.clear();
    }

    fn restore_backup_confirmed(&mut self) -> Task<Message> {
        let Some(state) = self.backup.as_ref() else {
            return Task::none();
        };
        if state.busy {
            return Task::none();
        }
        if matches!(
            self.nav.modal().map(ModalState::modal),
            Some(Modal::Backup | Modal::Restore)
        ) {
            // A restore can only start from the confirmation step.
            return Task::none();
        }
        let Some(snapshot) = state.selected_snapshot() else {
            return Task::none();
        };
        let backup_name = snapshot.name.clone();
        let root = self.repository.root().to_path_buf();
        let game_id = state.game_id.clone();
        let save_path = state.save_path.clone();
        if let Some(state) = self.backup.as_mut() {
            state.busy = true;
        }
        self.notice = format!("Restoring {backup_name}…");
        Task::perform(
            async move {
                let result = persistence::restore_backup(&root, &game_id, &save_path, &backup_name);
                Message::BackupRestored {
                    backup_name,
                    result,
                }
            },
            std::convert::identity,
        )
    }

    fn backup_restored(
        &mut self,
        backup_name: String,
        result: Result<usize, String>,
    ) -> Task<Message> {
        let Some(state) = self.backup.as_mut() else {
            return Task::none();
        };
        if !state.busy {
            return Task::none();
        }
        state.busy = false;
        match result {
            Ok(files) => {
                // Both the confirmation and the archive list close; the notice
                // survives on the details screen.
                while self.nav.is_modal_open() {
                    self.close_modal();
                }
                self.notice = format!(
                    "Restored {files} files from {backup_name}. The previous save files were snapshotted first."
                );
                Task::none()
            }
            Err(reason) => {
                self.notice = reason;
                Task::none()
            }
        }
    }

    // --- whole-library Import / Export -------------------------------------

    /// Open the Export or Import dialog. Export immediately reads what would be
    /// included; Import waits for the user to type an archive path and inspect it.
    fn open_transfer(&mut self, modal: Modal) -> Task<Message> {
        let mode = if modal == Modal::ExportLibrary {
            TransferMode::Export
        } else {
            TransferMode::Import
        };
        let mut state = TransferState::new(mode);
        let mut task = Task::none();
        if mode == TransferMode::Export {
            let folder = dirs::document_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_else(std::env::temp_dir);
            let name = format!(
                "silo-library-{}.zip",
                chrono::Local::now().format("%Y%m%d-%H%M%S")
            );
            state.path = folder.join(name).to_string_lossy().into_owned();
            state.loading = true;
            task = self.load_export_preview();
        }
        self.backup = None;
        self.transfer = Some(state);
        self.notice.clear();
        task
    }

    fn load_export_preview(&mut self) -> Task<Message> {
        let root = self.repository.root().to_path_buf();
        Task::perform(
            async move { persistence::export_preview(&root) },
            Message::TransferPreviewed,
        )
    }

    fn transfer_previewed(
        &mut self,
        result: Result<persistence::ExportPreviewView, String>,
    ) -> Task<Message> {
        let Some(state) = self.transfer.as_mut() else {
            return Task::none();
        };
        state.loading = false;
        match result {
            Ok(preview) => state.export = Some(preview),
            Err(reason) => state.problem = Some(reason),
        }
        Task::none()
    }

    fn inspect_transfer(&mut self) -> Task<Message> {
        let Some(state) = self.transfer.as_ref() else {
            return Task::none();
        };
        if state.busy || state.loading {
            return Task::none();
        }
        let path = state.path.trim();
        if path.is_empty() {
            self.notice = "Choose the library ZIP to inspect first.".to_string();
            return Task::none();
        }
        let archive = PathBuf::from(path);
        let root = self.repository.root().to_path_buf();
        if let Some(state) = self.transfer.as_mut() {
            state.loading = true;
            state.problem = None;
            state.result = None;
            state.import = None;
        }
        self.notice = "Inspecting the archive…".to_string();
        Task::perform(
            async move { persistence::inspect_import(&root, &archive) },
            Message::TransferInspected,
        )
    }

    fn transfer_inspected(
        &mut self,
        result: Result<persistence::ImportPreviewView, String>,
    ) -> Task<Message> {
        let Some(state) = self.transfer.as_mut() else {
            return Task::none();
        };
        state.loading = false;
        match result {
            Ok(preview) => {
                self.notice = format!(
                    "Archive validated: {} game(s), {} backup(s).",
                    preview.games.len(),
                    preview.backups
                );
                state.import = Some(preview);
            }
            Err(reason) => {
                self.notice = reason.clone();
                state.problem = Some(reason);
            }
        }
        Task::none()
    }

    fn commit_transfer(&mut self) -> Task<Message> {
        let Some(state) = self.transfer.as_ref() else {
            return Task::none();
        };
        if state.busy || state.loading {
            return Task::none();
        }
        let path = state.path.trim();
        if path.is_empty() {
            self.notice = match state.mode {
                TransferMode::Export => "Choose where to write the archive.".to_string(),
                TransferMode::Import => "Choose the library ZIP to import.".to_string(),
            };
            return Task::none();
        }
        if state.mode == TransferMode::Import && state.import.is_none() {
            self.notice = "Inspect the archive before importing it.".to_string();
            return Task::none();
        }
        let mode = state.mode;
        let replace_existing = state.replace_existing;
        let import_settings = state.import_settings;
        let root = self.repository.root().to_path_buf();
        let archive = PathBuf::from(path);
        if let Some(state) = self.transfer.as_mut() {
            state.busy = true;
            state.problem = None;
            state.result = None;
            state.progress = Some(match mode {
                TransferMode::Export => "Preparing archive".to_string(),
                TransferMode::Import => "Validating archive".to_string(),
            });
        }
        self.notice = match mode {
            TransferMode::Export => "Writing the library archive…".to_string(),
            TransferMode::Import => "Importing the library…".to_string(),
        };

        Task::stream(iced::stream::channel::<Message>(
            64,
            move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
                let result = match mode {
                    TransferMode::Export => {
                        persistence::export_library(&root, &archive, |progress| {
                            let _ = output.try_send(Message::TransferProgress {
                                label: progress.label.to_string(),
                                done: progress.done,
                                total: progress.total,
                            });
                        })
                        .map(TransferOutcome::Exported)
                    }
                    TransferMode::Import => persistence::import_library(
                        &root,
                        &archive,
                        replace_existing,
                        import_settings,
                        |progress| {
                            let _ = output.try_send(Message::TransferProgress {
                                label: progress.label.to_string(),
                                done: progress.done,
                                total: progress.total,
                            });
                        },
                    )
                    .map(TransferOutcome::Imported),
                };
                let _ = output.send(Message::TransferFinished(result)).await;
            },
        ))
    }

    fn transfer_finished(&mut self, result: Result<TransferOutcome, String>) -> Task<Message> {
        if self.transfer.is_none() {
            return Task::none();
        }
        if let Some(state) = self.transfer.as_mut() {
            state.busy = false;
            state.progress = None;
        }
        match result {
            Ok(TransferOutcome::Exported(summary)) => {
                let message = format!(
                    "Exported {} game(s) and {} backup(s) to {} ({}).",
                    summary.games,
                    summary.backups,
                    summary.path.display(),
                    format::bytes(summary.bytes)
                );
                if let Some(state) = self.transfer.as_mut() {
                    state.result = Some(message.clone());
                }
                self.notice = message;
                Task::none()
            }
            Ok(TransferOutcome::Imported(summary)) => {
                let message = format!(
                    "Imported {} new game(s), replaced {}, skipped {}; {} backup(s) and {} artwork file(s).{}",
                    summary.new_games,
                    summary.replaced_games,
                    summary.skipped_games,
                    summary.backups,
                    summary.wallpapers,
                    if summary.settings_imported {
                        " Settings were imported without the API key."
                    } else {
                        ""
                    }
                );
                self.games = summary.games;
                self.focus = if self.games.is_empty() {
                    None
                } else {
                    Some(self.focus.unwrap_or(0).min(self.games.len() - 1))
                };
                self.status = if self.games.is_empty() {
                    LibraryStatus::Empty
                } else {
                    LibraryStatus::Loaded
                };
                if let Some(state) = self.transfer.as_mut() {
                    state.result = Some(message.clone());
                }
                self.notice = message;
                self.refresh_artwork()
            }
            Err(reason) => {
                if let Some(state) = self.transfer.as_mut() {
                    state.problem = Some(reason.clone());
                }
                self.notice = reason;
                Task::none()
            }
        }
    }

    /// The keyboard's hold-to-remove: the same 900 ms and the same action as
    /// controller X, so both inputs reach one gesture. The future only measures
    /// time; releasing the key clears `hold`, and the completion is ignored.
    fn begin_keyboard_delete_hold(&mut self) -> Task<Message> {
        if self.hold.is_some()
            || self.nav.mode() != LibraryMode::Details
            || self.nav.is_modal_open()
        {
            return Task::none();
        }
        self.hold = Some(0.0);
        self.keyboard_hold = Some(std::time::Instant::now());
        Task::none()
    }

    /// A completed hold opens the removal options. Nothing is deleted here.
    fn open_removal_options(&mut self) {
        let Some(game) = self.selected().cloned() else {
            self.notice = "No game is selected.".to_string();
            return;
        };
        self.removal = Some(RemovalState::new(&game, RemovalAction::RemoveFromLibrary));
        let origin = FocusOrigin::Dock(self.nav.dock());
        self.nav.push_modal(Modal::DeleteOptions, origin);
        self.notice.clear();
    }

    // --- removal -----------------------------------------------------------

    /// Remove from SILO: the confirmation, then the locked store write. No
    /// filesystem target exists for this action at all.
    fn begin_remove_confirmation(&mut self) -> Task<Message> {
        let Some(state) = self.removal.as_mut() else {
            return Task::none();
        };
        state.action = RemovalAction::RemoveFromLibrary;
        state.problem = None;
        state.result = None;
        let focus = self.nav.modal().map(ModalState::focus).unwrap_or(0);
        self.nav
            .push_modal(Modal::RemoveConfirmation, FocusOrigin::ModalButton(focus));
        self.notice.clear();
        Task::none()
    }

    /// Permanent deletion: show the exact target and validate it before offering
    /// the confirmation's action.
    fn begin_delete_confirmation(&mut self) -> Task<Message> {
        let Some(game) = self.selected().cloned() else {
            return Task::none();
        };
        if self.active_game_id() == Some(game.id.as_str()) {
            self.notice =
                "That game is running under SILO. Close it before deleting it.".to_string();
            return Task::none();
        }
        let Some(state) = self.removal.as_mut() else {
            return Task::none();
        };
        state.action = RemovalAction::DeleteInstallationDirectory;
        state.validating = true;
        state.plan = None;
        state.problem = None;
        state.result = None;
        let focus = self.nav.modal().map(ModalState::focus).unwrap_or(0);
        self.nav
            .push_modal(Modal::DeleteConfirmation, FocusOrigin::ModalButton(focus));
        self.notice.clear();
        removal::plan_deletion(self.repository.root(), &game.id, &self.games)
    }

    /// Find the uninstallers shipped with this game. Discovery reads the folder
    /// off the UI thread; nothing is started.
    fn open_uninstallers(&mut self) -> Task<Message> {
        let Some(game) = self.selected().cloned() else {
            return Task::none();
        };
        if game
            .exe_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .is_none()
        {
            self.notice =
                "This game has no executable path, so its folder cannot be searched.".to_string();
            return Task::none();
        }
        let Some(state) = self.removal.as_mut() else {
            return Task::none();
        };
        state.action = RemovalAction::RunUninstaller;
        state.offers.clear();
        state.selected_offer = 0;
        state.discovering = true;
        state.problem = None;
        state.result = None;
        state.plan = None;
        let focus = self.nav.modal().map(ModalState::focus).unwrap_or(0);
        self.nav
            .push_modal(Modal::Uninstall, FocusOrigin::ModalButton(focus));
        self.notice.clear();
        removal::discover_uninstallers(self.repository.root(), &game.id, &self.games)
    }

    /// Move the highlighted uninstaller, wrapping.
    fn step_offer(&mut self, delta: isize) {
        let Some(state) = self.removal.as_mut() else {
            return;
        };
        if state.offers.is_empty() {
            return;
        }
        let len = state.offers.len() as isize;
        state.selected_offer = ((state.selected_offer as isize + delta).rem_euclid(len)) as usize;
    }

    fn select_offer(&mut self, index: usize) {
        let Some(state) = self.removal.as_mut() else {
            return;
        };
        if state.offers.is_empty() {
            return;
        }
        state.selected_offer = index.min(state.offers.len() - 1);
    }

    /// A reviewed uninstaller still needs its own confirmation before it runs.
    fn review_uninstaller(&mut self) -> Task<Message> {
        let Some(state) = self.removal.as_ref() else {
            return Task::none();
        };
        if state.discovering {
            self.notice = "SILO is still searching the game folder.".to_string();
            return Task::none();
        }
        if state.selected_offer().is_none() {
            self.notice = state
                .problem
                .clone()
                .unwrap_or_else(|| "No uninstaller is available to run.".to_string());
            return Task::none();
        }
        let focus = self.nav.modal().map(ModalState::focus).unwrap_or(0);
        self.nav.push_modal(
            Modal::UninstallConfirmation,
            FocusOrigin::ModalButton(focus),
        );
        if let Some(state) = self.removal.as_mut() {
            state.problem = None;
        }
        self.notice.clear();
        Task::none()
    }

    fn remove_from_library_now(&mut self) -> Task<Message> {
        let Some(state) = self.removal.as_ref() else {
            return Task::none();
        };
        if state.busy {
            return Task::none();
        }
        let game_id = state.game_id.clone();
        if let Some(state) = self.removal.as_mut() {
            state.busy = true;
            state.progress = Some("Updating the library…".to_string());
            state.problem = None;
        }
        self.notice = "Removing the library entry…".to_string();
        removal::remove_from_library(Arc::clone(&self.backend), &game_id)
    }

    fn run_uninstaller_now(&mut self) -> Task<Message> {
        let Some(state) = self.removal.as_ref() else {
            return Task::none();
        };
        if state.busy {
            return Task::none();
        }
        let Some(offer) = state.selected_offer().cloned() else {
            self.notice = "No uninstaller is available to run.".to_string();
            return Task::none();
        };
        let game_id = state.game_id.clone();
        if let Some(state) = self.removal.as_mut() {
            state.busy = true;
            state.progress = Some(format!("Running {}…", offer.file_name));
            state.problem = None;
            state.result = None;
        }
        self.notice = format!(
            "Started {}. SILO is waiting for it to exit…",
            offer.file_name
        );
        removal::run_uninstaller(
            self.repository.root(),
            &game_id,
            &self.games,
            &offer.candidate_id,
        )
    }

    fn delete_now(&mut self) -> Task<Message> {
        let Some(state) = self.removal.as_ref() else {
            return Task::none();
        };
        if state.busy {
            return Task::none();
        }
        if state.validating {
            self.notice = "SILO is still validating the installation folder.".to_string();
            return Task::none();
        }
        if state.plan.is_none() {
            self.notice = state.problem.clone().unwrap_or_else(|| {
                "The folder could not be validated, so nothing was deleted.".to_string()
            });
            return Task::none();
        }
        let game_id = state.game_id.clone();
        let game_name = state.game_name.clone();
        if let Some(state) = self.removal.as_mut() {
            state.busy = true;
            state.progress = Some("Validating the target again…".to_string());
            state.problem = None;
            state.result = None;
        }
        self.notice = "Deleting the installation folder…".to_string();
        removal::delete_installation(
            Arc::clone(&self.backend),
            self.repository.root().to_path_buf(),
            &game_id,
            &game_name,
            &self.games,
            Arc::new(AtomicBool::new(false)),
        )
    }

    fn removal_planned(
        &mut self,
        game_id: &str,
        result: Result<RemovalPlanView, String>,
    ) -> Task<Message> {
        let Some(state) = self.removal.as_mut() else {
            return Task::none();
        };
        if state.game_id != game_id {
            return Task::none();
        }
        state.validating = false;
        match result {
            Ok(plan) => state.plan = Some(plan),
            Err(reason) => {
                state.problem = Some(reason.clone());
                self.notice = reason;
            }
        }
        Task::none()
    }

    fn removal_uninstallers(
        &mut self,
        game_id: &str,
        result: Result<Vec<UninstallerView>, String>,
    ) -> Task<Message> {
        let Some(state) = self.removal.as_mut() else {
            return Task::none();
        };
        if state.game_id != game_id {
            return Task::none();
        }
        state.discovering = false;
        match result {
            Ok(offers) if offers.is_empty() => {
                let message =
                    "No uninstaller was found directly inside this game's folder.".to_string();
                state.problem = Some(message.clone());
                self.notice = message;
            }
            Ok(offers) => {
                state.selected_offer = 0;
                state.offers = offers;
                self.notice.clear();
            }
            Err(reason) => {
                state.problem = Some(reason.clone());
                self.notice = reason;
            }
        }
        Task::none()
    }

    fn removal_finished(
        &mut self,
        game_id: &str,
        result: Result<RemovalOutcome, String>,
    ) -> Task<Message> {
        let Some(state) = self.removal.as_ref() else {
            return Task::none();
        };
        if state.game_id != game_id {
            return Task::none();
        }
        let game_name = state.game_name.clone();
        if let Some(state) = self.removal.as_mut() {
            state.busy = false;
            state.progress = None;
        }

        match result {
            Err(reason) => {
                if let Some(state) = self.removal.as_mut() {
                    state.problem = Some(reason.clone());
                }
                self.notice = reason;
                Task::none()
            }
            Ok(RemovalOutcome::RemovedFromLibrary(games)) => {
                let message = format!(
                    "{game_name} was removed from SILO. Its installed files, artwork and SaveGuard backups were left untouched."
                );
                self.absorb_removal(games, message)
            }
            Ok(RemovalOutcome::Uninstalled { report }) => {
                while self.nav.is_modal_open() {
                    self.close_modal();
                }
                self.removal = None;
                let exit = match report.exit_code {
                    Some(code) => format!("exit code {code}"),
                    None => "an unknown exit status".to_string(),
                };
                let tail = if report.installation_present {
                    "The installation is still present, so the library entry was kept."
                } else {
                    "The executable is gone; Remove from SILO now clears the library entry."
                };
                self.notice = format!("{} finished with {exit}. {tail}", report.file_name);
                Task::none()
            }
            Ok(RemovalOutcome::Deleted {
                report,
                library,
                library_error,
            }) => self.deletion_finished(report, library, library_error),
        }
    }

    fn deletion_finished(
        &mut self,
        report: DeleteReportView,
        library: Option<Vec<Game>>,
        library_error: Option<String>,
    ) -> Task<Message> {
        if report.cancelled {
            let message = format!(
                "Deletion stopped. {} file(s) were removed; the folder is still at {}.",
                report.files,
                report.target.display()
            );
            if let Some(state) = self.removal.as_mut() {
                state.problem = Some(message.clone());
            }
            self.notice = message;
            return Task::none();
        }
        if report.remaining || !report.failures.is_empty() {
            let first = report
                .failures
                .first()
                .cloned()
                .unwrap_or_else(|| "the folder is still present".to_string());
            let message = format!(
                "The folder was not fully deleted: {} file(s) removed, {} remain. {first}",
                report.files,
                if report.remaining {
                    "some items"
                } else {
                    "nothing"
                }
            );
            if let Some(state) = self.removal.as_mut() {
                state.problem = Some(message.clone());
                state.result = Some(message.clone());
            }
            self.notice = message;
            return Task::none();
        }

        let message = format!(
            "Deleted {} file(s) ({}) from {}.",
            report.files,
            format::bytes(report.bytes),
            report.target.display()
        );
        if let Some(games) = library {
            return self
                .absorb_removal(games, format!("{} The library entry was removed.", message));
        }
        while self.nav.is_modal_open() {
            self.close_modal();
        }
        self.removal = None;
        self.notice = match library_error {
            Some(error) => format!(
                "{message} The folder is gone, but the library entry could not be removed: {error}. Use Remove from SILO to finish."
            ),
            None => message,
        };
        Task::none()
    }

    /// Apply a library that a removal changed, close the dialog stack and return
    /// to browsing: the game the details belonged to is gone.
    fn absorb_removal(&mut self, games: Vec<Game>, message: String) -> Task<Message> {
        while self.nav.is_modal_open() {
            self.close_modal();
        }
        self.nav.leave_details();
        self.games = games;
        self.focus = if self.games.is_empty() {
            None
        } else {
            Some(self.focus.unwrap_or(0).min(self.games.len() - 1))
        };
        self.status = if self.games.is_empty() {
            LibraryStatus::Empty
        } else {
            LibraryStatus::Loaded
        };
        self.removal = None;
        self.notice = message;
        self.topnav
            .set_pinned(self.games.is_empty(), std::time::Instant::now());
        self.refresh_artwork()
    }

    /// Apply one controller output. Actions go through [`Silo::apply`], exactly
    /// like a key press, so the two input methods cannot diverge.
    fn controller_output(&mut self, output: ControllerOutput) -> Task<Message> {
        match output {
            ControllerOutput::Action(UiAction::Back) if self.suppress_launch_release => {
                self.suppress_launch_release = false;
                Task::none()
            }
            ControllerOutput::Action(action) => self.apply(action),
            ControllerOutput::Active(name) => {
                if name.is_none() {
                    self.hold = None;
                }
                self.controller = name;
                Task::none()
            }
            ControllerOutput::DeleteHoldStarted => self.apply(UiAction::BeginDeleteHold),
            ControllerOutput::DeleteHoldProgress(progress) => {
                if self.hold.is_some() {
                    self.hold = Some(progress);
                }
                Task::none()
            }
            ControllerOutput::DeleteHoldCompleted => self.apply(UiAction::ConfirmDelete),
            ControllerOutput::DeleteHoldCancelled => self.apply(UiAction::CancelDeleteHold),
            ControllerOutput::LaunchHoldStarted => {
                if self.nav.is_modal_open() || self.nav.route() != Route::Library {
                    self.suppress_launch_release = true;
                    self.apply(UiAction::Back)
                } else {
                    self.launch_hold = Some(0.0);
                    Task::none()
                }
            }
            ControllerOutput::LaunchHoldProgress(progress) => {
                if self.launch_hold.is_some() {
                    self.launch_hold = Some(progress);
                }
                Task::none()
            }
            ControllerOutput::LaunchHoldCompleted => {
                if self.launch_hold.take().is_some() {
                    self.launch_selected()
                } else {
                    Task::none()
                }
            }
            ControllerOutput::LaunchHoldCancelled => {
                if self.launch_hold.take().is_some() {
                    self.apply(UiAction::Back)
                } else {
                    Task::none()
                }
            }
        }
    }

    /// Move the selection with wrapping, then refresh what is displayed.
    ///
    /// Details are derived from the focus, so a game switch cannot leave the
    /// previous game's statistics behind; the artwork refresh is what replaces
    /// the previous game's picture.
    fn change_selection(&mut self, delta: isize) -> Task<Message> {
        if self.games.is_empty() {
            self.focus = None;
            return Task::none();
        }
        // Stepping follows the order the user chose in the sort control, not
        // the file's stored order.
        let order = self.order();
        let len = order.len() as isize;
        let current = self
            .focus
            .and_then(|focus| order.iter().position(|index| *index == focus))
            .unwrap_or(0) as isize;
        let next = order[(current + delta).rem_euclid(len) as usize];
        if self.focus == Some(next) {
            return Task::none();
        }
        self.focus = Some(next);
        self.notice.clear();
        self.refresh_artwork()
    }

    /// Activate the focused dock button: open its dialog, or run or explain the
    /// action behind it.
    fn activate_dock(&mut self) -> Task<Message> {
        let action = self.nav.dock();
        match Modal::from_dock(action) {
            Some(modal) => {
                self.nav.push_modal(modal, FocusOrigin::Dock(action));
                self.notice.clear();
                if modal == Modal::Edit {
                    self.open_edit();
                    // The name is the first thing to change; focusing it means a
                    // keyboard user can type immediately instead of tabbing
                    // through the controls behind the dialog.
                    return iced::widget::operation::focus(iced::widget::Id::new("edit-name"));
                }
                if matches!(modal, Modal::Backup | Modal::Restore) {
                    return self.open_saveguard();
                }
                if matches!(modal, Modal::ExportLibrary | Modal::ImportLibrary) {
                    let task = self.open_transfer(modal);
                    return Task::batch([
                        task,
                        iced::widget::operation::focus(iced::widget::Id::new("transfer-path")),
                    ]);
                }
                Task::none()
            }
            None => self.request(action.intent()),
        }
    }

    /// Resolve the visible game's artwork, queue whatever is missing, and preload
    /// a little ahead. Returns the decode tasks.
    pub fn refresh_artwork(&mut self) -> Task<Message> {
        let artwork = match self.selected() {
            Some(game) => self.repository.artwork(game),
            None => silo_core::Artwork::default(),
        };

        if artwork.wallpaper.is_none() {
            // The record has no artwork: fade the background out to the backdrop,
            // the way the reference clears both layers.
            self.wallpaper.clear();
        }
        if artwork.logo.is_none() {
            self.logo = None;
        }
        self.wallpaper_path = artwork.wallpaper.clone();
        self.logo_path = artwork.logo.clone();

        let mut tasks = Vec::new();
        // `updateAccentFromGame`: the accent follows the focused game's
        // wallpaper. No wallpaper settles on the fallback; a wallpaper already
        // sampled is applied at once, and a new one is sampled on a task.
        self.accent_path = artwork.wallpaper.clone();
        match artwork.wallpaper.as_deref() {
            None => self
                .accent
                .set(crate::accent::FALLBACK, std::time::Instant::now()),
            Some(path) => {
                if let Some(sampled) = self.accent_cache.get(path) {
                    self.accent.set(
                        sampled.unwrap_or(crate::accent::FALLBACK),
                        std::time::Instant::now(),
                    );
                } else if self.accent_pending.insert(path.to_path_buf()) {
                    let path = path.to_path_buf();
                    tasks.push(Task::perform(
                        async move {
                            let color = crate::accent::from_wallpaper(&path);
                            Message::AccentSampled {
                                wallpaper: path,
                                color,
                            }
                        },
                        std::convert::identity,
                    ));
                }
            }
        }
        // `applyInstallWallpaperFilter`: the reference dims the wallpaper of a
        // game it knows is not installed.
        let dull = self
            .selected()
            .is_some_and(|game| game.is_installed == Some(false));

        if let Some(path) = artwork.wallpaper.as_deref() {
            if let Some(handle) = self.artwork.lookup(path) {
                self.wallpaper.show(handle);
            } else if !self.artwork.is_pending(path) {
                tasks.push(self.queue_decode(ArtworkRole::Wallpaper, path, dull));
            }
            // Still decoding: the previous image stays on screen, so moving the
            // selection never shows an empty background.
        }

        if let Some(path) = artwork.logo.as_deref() {
            if let Some(handle) = self.artwork.lookup(path) {
                self.logo = Some(handle);
            } else if !self.artwork.is_pending(path) {
                tasks.push(self.queue_decode(ArtworkRole::Logo, path, false));
            }
        }

        // The rail draws every game's logo, so the whole library is resolved
        // here, not just the selection.
        let rail_paths: Vec<std::path::PathBuf> = self
            .games
            .iter()
            .filter_map(|game| self.repository.artwork(game).logo)
            .collect();
        for path in rail_paths {
            if self.rail_logos.contains_key(&path) {
                continue;
            }
            if let Some(handle) = self.artwork.lookup(&path) {
                self.rail_logos.insert(path, handle);
            } else if !self.artwork.is_pending(&path) {
                tasks.push(self.queue_decode(ArtworkRole::Rail, &path, false));
            }
        }

        // A record can store its logo as an `https` address instead of a file.
        // The reference gives that address to `<img src>`; the shell downloads
        // and decodes it once per URL, for the hero and every rail slot alike.
        let remote_urls: Vec<String> = self
            .games
            .iter()
            .filter(|game| self.repository.artwork(game).logo.is_none())
            .filter_map(remote_logo_url)
            .collect();
        for url in remote_urls {
            if self.remote_logos.contains_key(&url)
                || self.remote_pending.contains(&url)
                || self.remote_failed.contains(&url)
            {
                continue;
            }
            self.remote_pending.insert(url.clone());
            let request = url.clone();
            tasks.push(Task::perform(
                async move {
                    let decoded = silo_platform::metadata::fetch_artwork(&request)
                        .map_err(|error| error.to_string())
                        .and_then(|bytes| {
                            artwork::decode_bytes(&bytes, artwork::LOGO_MAX_DIMENSION)
                        });
                    Message::RemoteLogoDecoded {
                        url: request,
                        handle: decoded.ok().map(|image| {
                            Handle::from_rgba(image.width, image.height, image.pixels)
                        }),
                    }
                },
                |message| message,
            ));
        }

        tasks.extend(self.preload_next_wallpaper());
        Task::batch(tasks)
    }

    /// `dull` applies the reference's not-installed wallpaper filter to the
    /// decoded pixels; only a wallpaper is ever dulled.
    fn queue_decode(
        &mut self,
        role: ArtworkRole,
        path: &std::path::Path,
        dull: bool,
    ) -> Task<Message> {
        self.artwork.mark_pending(path);
        let path = path.to_path_buf();
        let max_dimension = role.max_dimension();
        Task::perform(
            async move {
                match artwork::decode(&path, max_dimension) {
                    Ok(mut decoded) => {
                        if role == ArtworkRole::Wallpaper && dull {
                            artwork::dull_wallpaper(&mut decoded);
                        }
                        if trace_input() {
                            let mean = decoded
                                .pixels
                                .as_chunks::<4>()
                                .0
                                .iter()
                                .map(|p| u32::from(p[0]))
                                .sum::<u32>()
                                / (decoded.width.max(1) * decoded.height.max(1));
                            eprintln!(
                                "[artwork] role={role:?} {}x{} mean_red={mean}",
                                decoded.width, decoded.height
                            );
                        }
                        Message::ArtworkDecoded {
                            role,
                            path,
                            decoded: Some(Arc::new(decoded)),
                            error: None,
                        }
                    }
                    Err(error) => Message::ArtworkDecoded {
                        role,
                        path,
                        decoded: None,
                        error: Some(error),
                    },
                }
            },
            std::convert::identity,
        )
    }

    fn preload_next_wallpaper(&mut self) -> Vec<Task<Message>> {
        let Some(focus) = self.focus else {
            return Vec::new();
        };
        if self.games.len() < 2 {
            return Vec::new();
        }

        let targets: Vec<(PathBuf, bool)> = (1..=PRELOAD_AHEAD)
            .filter_map(|offset| {
                let index = (focus + offset) % self.games.len();
                let game = &self.games[index];
                self.repository
                    .artwork(game)
                    .wallpaper
                    .map(|path| (path, game.is_installed == Some(false)))
            })
            .collect();

        let mut tasks = Vec::new();
        for (path, dull) in targets {
            if self.artwork.is_pending(&path) || self.artwork.lookup(&path).is_some() {
                continue;
            }
            tasks.push(self.queue_decode(ArtworkRole::Wallpaper, &path, dull));
        }
        tasks
    }

    /// Take a finished decode.
    ///
    /// The runtime calls this when a decode task completes; tests call it
    /// directly, because a decode task only resolves inside a running executor.
    pub fn receive_artwork(
        &mut self,
        role: ArtworkRole,
        path: PathBuf,
        decoded: Option<Arc<DecodedArtwork>>,
        error: Option<String>,
    ) -> Task<Message> {
        self.artwork.clear_pending(&path);

        let visible = match role {
            ArtworkRole::Wallpaper => self.wallpaper_path.as_deref() == Some(path.as_path()),
            ArtworkRole::Logo => self.logo_path.as_deref() == Some(path.as_path()),
            // A rail logo is on screen as soon as it decodes.
            ArtworkRole::Rail => true,
        };

        match (decoded, Fingerprint::of(&path)) {
            (Some(decoded), Some(fingerprint)) => {
                let handle = self.artwork.insert(&path, fingerprint, &decoded);
                if visible {
                    match role {
                        ArtworkRole::Wallpaper => {
                            if let Some(handle) = handle.clone() {
                                self.wallpaper.show(handle);
                            }
                        }
                        ArtworkRole::Logo => self.logo = handle.clone(),
                        ArtworkRole::Rail => {}
                    }
                }
                // Whatever slot asked for it, a logo that just decoded is the
                // rail's copy too: the selection's own decode often lands first
                // and the rail would otherwise stay empty until the next
                // refresh.
                if let Some(handle) = handle {
                    self.rail_logos.insert(path.clone(), handle);
                }
                // Artwork for a game that is not on screen stays in the cache:
                // that is the preload, not a leak, and it is bounded.
            }
            _ => {
                if visible {
                    match role {
                        // An image that could not be read leaves the background
                        // as it is: the reference's preload simply never fires.
                        ArtworkRole::Wallpaper => {}
                        ArtworkRole::Logo => self.logo = None,
                        ArtworkRole::Rail => {}
                    }
                    self.notice = error.unwrap_or_else(|| "That artwork could not be read.".into());
                }
            }
        }

        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: &str, name: &str) -> Game {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": name,
            "playtimeMinutes": 90,
            "sessionCount": 3,
        }))
        .unwrap()
    }

    fn state_with(games: Vec<Game>) -> Silo {
        // A real backend would write into the repository during a session test;
        // the in-memory backend keeps every fixture isolated while exercising
        // the same `silo_core` code paths.
        let backend: Arc<dyn DataBackend> = Arc::new(seeded_backend(&games));
        let mut silo = Silo::with_backend(PathBuf::from("fixture"), backend);
        let task = silo.absorb(LoadedLibrary {
            games,
            warning: None,
            problem: None,
            missing: false,
        });
        std::mem::drop(task);
        silo
    }

    fn seeded_backend(games: &[Game]) -> silo_core::MemoryBackend {
        let backend = silo_core::MemoryBackend::new();
        backend.put(
            "games.json",
            serde_json::to_vec_pretty(&silo_core::library_document(games)).unwrap(),
        );
        backend
    }

    fn library() -> Silo {
        state_with(vec![
            game("one", "First"),
            game("two", "Second"),
            game("three", "Third"),
        ])
    }

    fn step(silo: &mut Silo, action: UiAction) {
        let task = silo.apply(action);
        std::mem::drop(task);
    }

    fn settings_silo() -> Silo {
        let backend: Arc<dyn DataBackend> = Arc::new(seeded_backend(&[game("one", "First")]));
        let mut silo = Silo::with_backend(PathBuf::from("fixture"), backend);
        let task = silo.absorb(LoadedLibrary {
            games: vec![game("one", "First")],
            warning: None,
            problem: None,
            missing: false,
        });
        std::mem::drop(task);
        silo
    }

    #[test]
    fn settings_opens_from_the_library_and_escape_returns_to_it() {
        let mut silo = settings_silo();
        step(&mut silo, UiAction::NavigateRight);
        assert_eq!(silo.mode(), LibraryMode::Details);

        step(&mut silo, UiAction::OpenSettings);
        assert_eq!(silo.route(), Route::Settings);
        assert_eq!(silo.mode(), LibraryMode::Browsing);
        assert_eq!(
            silo.selected().map(|game| game.id.as_str()),
            Some("one"),
            "opening settings must not change the selected game"
        );

        step(&mut silo, UiAction::Back);
        assert_eq!(silo.route(), Route::Library);
        assert_eq!(silo.status(), &LibraryStatus::Loaded);
    }

    fn settings_row_index(silo: &Silo, row: crate::settings::Row) -> usize {
        silo.settings()
            .rows()
            .iter()
            .position(|candidate| *candidate == row)
            .unwrap_or_else(|| panic!("{row:?} is not on the page"))
    }

    #[test]
    fn settings_navigation_walks_the_reference_page() {
        let mut silo = settings_silo();
        step(&mut silo, UiAction::OpenSettings);
        silo.settings.install(silo_core::Settings::default());

        assert_eq!(
            silo.settings().focused_row(),
            crate::settings::Row::BackupExport,
            "the page starts at Library backup"
        );
        step(&mut silo, UiAction::NavigateDown);
        assert_eq!(
            silo.settings().focused_row(),
            crate::settings::Row::BackupImport
        );

        // One page, one scroll: Left and Right have nothing to switch between.
        step(&mut silo, UiAction::NavigateLeft);
        assert_eq!(
            silo.settings().focused_row(),
            crate::settings::Row::BackupImport
        );
        assert_eq!(silo.mode(), LibraryMode::Browsing);
    }

    #[test]
    fn a_close_choice_applies_at_once_and_the_policy_follows_the_confirmed_write() {
        let mut silo = settings_silo();
        step(&mut silo, UiAction::OpenSettings);
        silo.settings.install(silo_core::Settings::default());

        silo.settings.row = settings_row_index(&silo, crate::settings::Row::CloseTray);
        step(&mut silo, UiAction::Select);

        assert_eq!(
            silo.settings().values.close_behaviour,
            CloseBehaviour::MinimiseToTray,
            "no Save press is needed"
        );
        assert_eq!(
            silo.settings().persisted.close_behaviour,
            CloseBehaviour::AskEveryTime,
            "the close policy reads the last confirmed write"
        );

        let stored = silo_core::Settings {
            close_behaviour: CloseBehaviour::MinimiseToTray,
            ..Default::default()
        };
        let task = silo.update(Message::Settings(SettingsMessage::Saved(Ok(stored))));
        std::mem::drop(task);
        assert_eq!(
            silo.settings().persisted.close_behaviour,
            CloseBehaviour::MinimiseToTray
        );
        assert_eq!(silo.settings().status.as_deref(), Some("Saved."));

        // Closing now minimises instead of asking.
        step(&mut silo, UiAction::Back);
        silo.window = Some(iced::window::Id::unique());
        let task = silo.update(Message::CloseRequested);
        std::mem::drop(task);
        assert!(silo.modal().is_none(), "no confirmation is shown");
        assert!(silo.notice().contains("still running"));
    }

    #[test]
    fn leaving_settings_keeps_what_was_already_saved() {
        let mut silo = settings_silo();
        step(&mut silo, UiAction::OpenSettings);
        silo.settings.install(silo_core::Settings::default());

        silo.settings.row = settings_row_index(&silo, crate::settings::Row::ShowTitles);
        step(&mut silo, UiAction::Select);
        assert!(silo.settings().values.show_game_titles);

        step(&mut silo, UiAction::Back);
        assert_eq!(silo.route(), Route::Library);
        assert!(
            silo.settings().values.show_game_titles,
            "a saved change is not discarded on the way out"
        );
    }

    #[test]
    fn a_failed_write_reports_the_reason_and_puts_the_page_back() {
        let mut silo = settings_silo();
        step(&mut silo, UiAction::OpenSettings);
        silo.settings.install(silo_core::Settings::default());

        silo.settings.row = settings_row_index(&silo, crate::settings::Row::ShowTitles);
        step(&mut silo, UiAction::Select);
        assert!(silo.settings().values.show_game_titles);

        let task = silo.update(Message::Settings(SettingsMessage::Saved(Err(
            "the disk is full".to_string(),
        ))));
        std::mem::drop(task);

        assert_eq!(silo.settings().error.as_deref(), Some("the disk is full"));
        assert!(
            !silo.settings().values.show_game_titles,
            "the page no longer claims a value that was not stored"
        );
        assert_eq!(
            silo.settings().persisted.close_behaviour,
            CloseBehaviour::AskEveryTime
        );
    }

    #[test]
    fn discovery_refuses_to_scan_until_a_folder_is_registered() {
        let mut silo = settings_silo();
        step(&mut silo, UiAction::OpenSettings);
        silo.settings.install(silo_core::Settings::default());
        silo.settings
            .install_discovery(silo_core::discovery::DiscoveryStore::default());

        // Scan, with no folder registered, reports why instead of doing nothing.
        silo.settings.row = settings_row_index(&silo, crate::settings::Row::DiscoveryScan);
        step(&mut silo, UiAction::Select);
        assert_eq!(
            silo.settings().discovery.error.as_deref(),
            Some("Register at least one folder first.")
        );
        assert!(!silo.settings().discovery.scanning);
        assert_eq!(silo.route(), Route::Settings, "the screen stays open");
    }

    #[test]
    fn asking_on_close_opens_a_confirmation_instead_of_exiting() {
        let mut silo = settings_silo();
        step(&mut silo, UiAction::OpenSettings);
        silo.settings.install(silo_core::Settings::default());
        step(&mut silo, UiAction::Back);

        let task = silo.update(Message::CloseRequested);
        std::mem::drop(task);

        assert_eq!(
            silo.modal().map(ModalState::modal),
            Some(Modal::CloseConfirmation)
        );
        assert_eq!(
            silo.modal().map(ModalState::choice),
            Some(ModalChoice::MinimiseToTray)
        );

        step(&mut silo, UiAction::Back);
        assert!(silo.modal().is_none(), "Cancel returns to the library");
        assert_eq!(silo.route(), Route::Library);
    }

    #[test]
    fn minimising_on_close_keeps_the_application_and_says_so() {
        let mut silo = settings_silo();
        let stored = silo_core::Settings {
            close_behaviour: CloseBehaviour::MinimiseToTray,
            ..Default::default()
        };
        silo.settings.install(stored);
        silo.window = Some(iced::window::Id::unique());

        let task = silo.update(Message::CloseRequested);
        std::mem::drop(task);

        assert!(silo.modal().is_none());
        assert!(silo.notice().contains("still running"));
    }

    #[test]
    fn boots_in_loading_and_reports_when_nothing_is_there() {
        let silo = Silo::at_root(PathBuf::from("fixture"));
        assert_eq!(silo.status(), &LibraryStatus::Loading);
        assert!(silo.selected().is_none());
    }

    #[test]
    fn a_loaded_library_selects_the_first_game() {
        let silo = library();
        assert_eq!(silo.status(), &LibraryStatus::Loaded);
        assert_eq!(silo.games().len(), 3);
        assert_eq!(silo.selected().map(|game| game.id.as_str()), Some("one"));
        assert_eq!(silo.mode(), LibraryMode::Browsing);
    }

    #[test]
    fn an_empty_library_is_its_own_state_and_navigation_is_harmless() {
        let mut silo = state_with(Vec::new());
        assert_eq!(silo.status(), &LibraryStatus::Empty);

        step(&mut silo, UiAction::NavigateRight);
        step(&mut silo, UiAction::Select);
        step(&mut silo, UiAction::NavigateDown);

        assert_eq!(silo.mode(), LibraryMode::Browsing);
        assert_eq!(silo.focus(), None);
    }

    #[test]
    fn right_opens_details_and_left_or_escape_returns() {
        let mut silo = library();
        step(&mut silo, UiAction::NavigateRight);
        assert_eq!(silo.mode(), LibraryMode::Details);

        step(&mut silo, UiAction::NavigateLeft);
        assert_eq!(silo.mode(), LibraryMode::Browsing);

        step(&mut silo, UiAction::NavigateRight);
        step(&mut silo, UiAction::Back);
        assert_eq!(silo.mode(), LibraryMode::Browsing);
    }

    #[test]
    fn the_dock_wraps_and_keeps_the_selected_game() {
        let mut silo = library();
        step(&mut silo, UiAction::NavigateRight);
        assert_eq!(silo.dock_action(), DockAction::Launch);

        step(&mut silo, UiAction::NavigateDown);
        assert_eq!(silo.dock_action(), DockAction::Edit);
        assert_eq!(silo.selected().map(|game| game.id.as_str()), Some("one"));

        for _ in 0..DockAction::ALL.len() {
            step(&mut silo, UiAction::NavigateDown);
        }
        assert_eq!(silo.dock_action(), DockAction::Edit, "the dock wraps");

        step(&mut silo, UiAction::NavigateUp);
        assert_eq!(silo.dock_action(), DockAction::Launch);
    }

    #[test]
    fn the_game_rail_wraps_and_is_separate_from_details() {
        let mut silo = library();
        step(&mut silo, UiAction::NavigateUp);
        assert_eq!(silo.selected().map(|game| game.id.as_str()), Some("three"));

        step(&mut silo, UiAction::NextGame);
        assert_eq!(silo.selected().map(|game| game.id.as_str()), Some("one"));

        step(&mut silo, UiAction::PreviousGame);
        assert_eq!(silo.selected().map(|game| game.id.as_str()), Some("three"));
    }

    #[test]
    fn switching_games_while_in_details_keeps_the_layer_and_changes_the_game() {
        let mut silo = library();
        step(&mut silo, UiAction::NavigateRight);
        step(&mut silo, UiAction::NextGame);

        assert_eq!(silo.mode(), LibraryMode::Details);
        assert_eq!(silo.selected().map(|game| game.id.as_str()), Some("two"));
        assert_eq!(
            silo.selected().unwrap().playtime_minutes,
            90,
            "the displayed game's own values are read through the selection"
        );
    }

    #[test]
    fn favourite_starts_a_write_and_claims_nothing_until_it_is_confirmed() {
        let mut silo = library();
        details(&mut silo);
        focus_dock(&mut silo, DockAction::Favourite);
        step(&mut silo, UiAction::Select);

        assert!(silo.dock_availability(DockAction::Favourite).is_available());
        assert!(silo.notice().contains("Saving"), "{}", silo.notice());
        assert!(
            !silo.selected().unwrap().favorite,
            "the star does not move before the store answers"
        );
        assert_eq!(silo.modal_count(), 0, "Favourite has no dialog to open");
    }

    // --- launching ---------------------------------------------------------

    fn launchable() -> Silo {
        let mut first = game("one", "First");
        first.exe_path = Some("C:/Games/First/game.exe".into());
        let mut second = game("two", "Second");
        second.exe_path = Some("C:/Games/Second/game.exe".into());
        state_with(vec![first, second])
    }

    fn identity(pid: u32) -> ProcessIdentity {
        ProcessIdentity {
            pid,
            creation_filetime: 1_000 + pid as u64,
            executable: None,
        }
    }

    fn open_launch(silo: &mut Silo) {
        details(silo);
        focus_dock(silo, DockAction::Launch);
        step(silo, UiAction::Select);
    }

    fn spawned(silo: &mut Silo, launch: u64, game_id: &str, pid: u32) {
        std::mem::drop(silo.update(Message::LaunchSpawned {
            launch,
            game_id: game_id.to_string(),
            identity: identity(pid),
        }));
    }

    #[test]
    fn the_launch_button_asks_the_service_without_claiming_success() {
        let mut silo = launchable();
        details(&mut silo);
        assert!(silo.dock_availability(DockAction::Launch).is_available());

        step(&mut silo, UiAction::Select);

        assert_eq!(
            silo.launch_status(),
            Some(&LaunchStatus::Starting {
                game_name: "First".into()
            })
        );
        assert!(!silo.session_is_active(), "no process exists yet");
        assert_eq!(silo.sessions().records().len(), 0);
        assert!(silo.notice().is_empty());
        assert_eq!(silo.modal_count(), 0, "launching opens no dialog");
    }

    #[test]
    fn playing_is_only_reached_from_a_real_process_identity() {
        let mut silo = launchable();
        open_launch(&mut silo);

        spawned(&mut silo, 1, "one", 4242);

        assert_eq!(
            silo.launch_status(),
            Some(&LaunchStatus::Playing {
                game_name: "First".into(),
                pid: 4242
            })
        );
        assert_eq!(silo.active_game_id(), Some("one"));
        assert_eq!(
            silo.sessions().active().map(|active| active.pid),
            Some(4242)
        );
        assert_eq!(silo.sessions().records().len(), 0, "still running");
    }

    #[test]
    fn a_failed_launch_reports_the_reason_and_records_nothing() {
        let mut silo = launchable();
        open_launch(&mut silo);

        std::mem::drop(silo.update(Message::LaunchFailed {
            launch: 1,
            game_id: "one".into(),
            reason: "The game executable was not found: C:/Games/First/game.exe".into(),
        }));

        assert!(silo.notice().contains("First:"), "{}", silo.notice());
        assert!(silo.notice().contains("was not found"));
        assert_eq!(silo.launch_status(), None);
        assert!(!silo.session_is_active());
        assert_eq!(silo.sessions().records().len(), 0);
        assert_eq!(
            silo.selected().map(|game| game.id.as_str()),
            Some("one"),
            "a failed launch leaves the library exactly where it was"
        );
    }

    #[test]
    fn a_second_launch_is_refused_while_one_is_in_flight_or_running() {
        let mut silo = launchable();
        open_launch(&mut silo);

        step(&mut silo, UiAction::Select);
        assert!(silo.notice().contains("already"), "{}", silo.notice());

        spawned(&mut silo, 1, "one", 77);
        step(&mut silo, UiAction::Select);
        assert!(silo.notice().contains("already"), "{}", silo.notice());
        assert_eq!(silo.active_game_id(), Some("one"));
    }

    #[test]
    fn switching_games_during_a_launch_never_applies_the_result_to_the_wrong_game() {
        let mut silo = launchable();
        open_launch(&mut silo); // pending for "one"

        step(&mut silo, UiAction::NextGame);
        assert_eq!(silo.selected().map(|game| game.id.as_str()), Some("two"));

        spawned(&mut silo, 1, "one", 9);
        assert_eq!(
            silo.selected().map(|game| game.id.as_str()),
            Some("two"),
            "the selection is the user's, not the launch result's"
        );
        assert_eq!(silo.active_game_id(), Some("one"));
        assert_eq!(
            silo.launch_status(),
            Some(&LaunchStatus::Playing {
                game_name: "First".into(),
                pid: 9
            })
        );

        // A stale result for a different launch id changes nothing.
        spawned(&mut silo, 99, "two", 10);
        assert_eq!(silo.active_game_id(), Some("one"));
        assert_eq!(
            silo.launch_status(),
            Some(&LaunchStatus::Playing {
                game_name: "First".into(),
                pid: 9
            })
        );
    }

    #[test]
    fn a_session_ends_once_even_when_the_exit_is_observed_twice() {
        let mut silo = launchable();
        open_launch(&mut silo);
        spawned(&mut silo, 1, "one", 12);

        std::mem::drop(silo.observe_session(1, ProcessStatus::Running));
        assert!(silo.session_is_active());
        assert_eq!(silo.sessions().records().len(), 0);

        std::mem::drop(silo.observe_session(1, ProcessStatus::Exited));
        assert_eq!(silo.sessions().records().len(), 1);
        assert!(!silo.session_is_active());
        assert!(
            matches!(silo.launch_status(), Some(LaunchStatus::Saving { .. })),
            "the end is not reported as recorded before storage confirms it"
        );
        assert!(silo.notice().contains("Saving"), "{}", silo.notice());

        // A duplicated exit observation is not a second session.
        std::mem::drop(silo.observe_session(1, ProcessStatus::Exited));
        assert_eq!(silo.sessions().records().len(), 1);

        // The storage layer confirms: only now does the library show the total.
        let mut updated = silo.selected().unwrap().clone();
        updated.playtime_minutes += 1;
        std::mem::drop(silo.update(Message::SessionPersisted {
            launch: 1,
            game_name: "First".into(),
            minutes: 1,
            game: Some(updated),
        }));
        assert!(matches!(
            silo.launch_status(),
            Some(LaunchStatus::Ended { minutes: 1, .. })
        ));
        assert!(silo.notice().contains("recorded"), "{}", silo.notice());
        assert_eq!(silo.selected().unwrap().playtime_minutes, 91);
    }

    #[test]
    fn a_failed_session_write_is_reported_without_changing_playtime() {
        let mut silo = launchable();
        open_launch(&mut silo);
        spawned(&mut silo, 1, "one", 14);
        std::mem::drop(silo.observe_session(1, ProcessStatus::Exited));

        std::mem::drop(silo.update(Message::SessionPersistFailed {
            launch: 1,
            game_name: "First".into(),
            minutes: 1,
            reason: "the disk is not writable".into(),
        }));

        assert!(matches!(
            silo.launch_status(),
            Some(LaunchStatus::Uncertain { .. })
        ));
        assert!(
            silo.notice().contains("could not be saved"),
            "{}",
            silo.notice()
        );
        assert_eq!(silo.selected().unwrap().playtime_minutes, 90);
    }

    #[test]
    fn favourite_confirmation_updates_the_selected_game() {
        let mut silo = library();
        let mut updated = silo.selected().unwrap().clone();
        updated.favorite = true;

        std::mem::drop(silo.update(Message::FavoriteSaved { game: updated }));

        assert!(silo.selected().unwrap().favorite);
        assert!(silo.notice().contains("added to favourites"));
    }

    // --- editing -----------------------------------------------------------

    fn open_edit(silo: &mut Silo) {
        details(silo);
        focus_dock(silo, DockAction::Edit);
        step(silo, UiAction::Select);
    }

    #[test]
    fn the_import_button_opens_the_add_game_page() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::OpenImport));
        assert_eq!(silo.route(), Route::AddGame);
        let draft = silo.add_draft().expect("an add draft");
        assert!(draft.name.is_empty(), "the page starts empty");
        assert_eq!(draft.backup_count, "5");
        assert_eq!(draft.launch_target, LaunchTargetChoice::Auto);
    }

    #[test]
    fn add_game_needs_a_name_and_leaves_the_page_open() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::OpenImport));
        std::mem::drop(silo.update(Message::AddCommit));
        assert_eq!(silo.route(), Route::AddGame);
        assert_eq!(silo.notice(), "A game needs a name.");
    }

    #[test]
    fn cancelling_the_add_page_returns_to_the_library() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::OpenImport));
        std::mem::drop(silo.update(Message::AddCancel));
        assert_eq!(silo.route(), Route::Library);
        assert!(silo.add_draft().is_none());
    }

    #[test]
    fn browsing_for_an_executable_fills_the_path_field() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::OpenImport));
        std::mem::drop(silo.update(Message::ExeBrowsed(Some("C:/Games/First/game.exe".into()))));
        assert_eq!(
            silo.add_draft().expect("the draft is open").exe_path,
            "C:/Games/First/game.exe"
        );

        // A cancelled dialog leaves the field alone.
        std::mem::drop(silo.update(Message::ExeBrowsed(None)));
        assert_eq!(
            silo.add_draft().expect("the draft is open").exe_path,
            "C:/Games/First/game.exe"
        );
    }

    #[test]
    fn a_folder_scan_keeps_one_row_per_executable_and_picking_fills_the_draft() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::OpenImport));
        std::mem::drop(silo.update(Message::ScanDone(vec![
            ("Hades".into(), "C:/Games/Hades/Hades.exe".into()),
            ("Hades (copy)".into(), "C:/Games/Hades/Hades.exe".into()),
        ])));
        assert_eq!(silo.scan_results().len(), 1, "one row per executable path");

        std::mem::drop(silo.update(Message::ScanPick(0)));
        let draft = silo.add_draft().expect("the draft is open");
        assert_eq!(draft.exe_path, "C:/Games/Hades/Hades.exe");
        assert_eq!(draft.name, "Hades", "an empty name takes the scan's name");
    }

    #[test]
    fn a_save_search_can_be_picked_cleared_and_filled_into_the_draft() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::OpenImport));
        std::mem::drop(silo.update(Message::FindDone(vec![(
            "Hades".into(),
            "C:/Saved Games/Hades".into(),
        )])));
        assert_eq!(silo.find_results().len(), 1);

        std::mem::drop(silo.update(Message::FindPick(0)));
        assert_eq!(
            silo.add_draft().expect("the draft is open").save_path,
            "C:/Saved Games/Hades"
        );

        std::mem::drop(silo.update(Message::FindClear));
        assert!(silo.find_results().is_empty(), "Clear empties the list");
    }

    #[test]
    fn edit_opens_a_draft_from_the_stored_record() {
        let mut game = game("one", "First");
        game.exe_path = Some("C:/Games/First/game.exe".into());
        game.tags = vec!["coop".into(), "indie".into()];
        game.launch_target = Some("launcher".into());
        let mut silo = state_with(vec![game]);

        open_edit(&mut silo);

        let draft = silo.edit_draft().expect("the dialog has a draft");
        assert_eq!(draft.name, "First");
        assert_eq!(draft.exe_path, "C:/Games/First/game.exe");
        assert_eq!(draft.tags, "coop, indie");
        assert_eq!(draft.launch_target, LaunchTargetChoice::Launcher);
        assert!(!draft.saving);
        assert_eq!(silo.modal_count(), 1);
    }

    #[test]
    fn edit_rejects_an_empty_name_and_a_bad_backup_count_before_writing() {
        let mut silo = library();
        open_edit(&mut silo);

        std::mem::drop(silo.update(Message::EditField(EditField::Name, "   ".into())));
        std::mem::drop(silo.commit_edit());
        assert!(silo.notice().contains("name"), "{}", silo.notice());

        std::mem::drop(silo.update(Message::EditField(EditField::Name, "Renamed".into())));
        std::mem::drop(silo.update(Message::EditField(EditField::Backups, "0".into())));
        std::mem::drop(silo.commit_edit());
        assert!(silo.notice().contains("1 and 50"), "{}", silo.notice());
        assert!(
            silo.edit_draft().is_some(),
            "the dialog stays open on a validation error"
        );
    }

    #[test]
    fn a_confirmed_edit_updates_the_library_and_closes_the_dialog() {
        let mut silo = library();
        open_edit(&mut silo);

        let mut updated = silo.selected().unwrap().clone();
        updated.name = "Renamed".into();
        updated.tags = vec!["coop".into()];
        std::mem::drop(silo.update(Message::EditSaved { game: updated }));

        assert_eq!(silo.selected().unwrap().name, "Renamed");
        assert_eq!(silo.selected().unwrap().tags, vec!["coop"]);
        assert_eq!(silo.modal_count(), 0);
        assert!(silo.edit_draft().is_none());
        assert!(silo.notice().contains("saved"), "{}", silo.notice());
    }

    #[test]
    fn edit_fields_are_ignored_while_a_save_is_in_flight() {
        let mut silo = library();
        open_edit(&mut silo);
        std::mem::drop(silo.commit_edit());
        assert!(silo.edit_draft().unwrap().saving);

        std::mem::drop(silo.update(Message::EditField(EditField::Name, "Typed".into())));
        assert_eq!(silo.edit_draft().unwrap().name, "First");

        std::mem::drop(silo.update(Message::EditFailed {
            reason: "disk busy".into(),
        }));
        assert!(!silo.edit_draft().unwrap().saving);
        assert_eq!(silo.notice(), "disk busy");
    }

    #[test]
    fn switching_games_rebuilds_the_draft_for_the_new_game() {
        let mut silo = library();
        open_edit(&mut silo);
        std::mem::drop(silo.update(Message::EditField(EditField::Name, "Draft".into())));
        std::mem::drop(silo.apply(UiAction::Back));

        std::mem::drop(silo.update(Message::Action(UiAction::NextGame)));
        open_edit(&mut silo);

        let draft = silo.edit_draft().unwrap();
        assert_eq!(draft.game_id, "two");
        assert_eq!(draft.name, "Second");
    }

    #[test]
    fn an_unobservable_process_is_never_recorded_as_playtime() {
        let mut silo = launchable();
        open_launch(&mut silo);
        spawned(&mut silo, 1, "one", 13);

        std::mem::drop(silo.observe_session(
            1,
            ProcessStatus::Unknown(silo_platform::process::UnknownReason::AccessOrQueryFailure),
        ));

        assert!(silo.sessions().records().is_empty());
        assert!(!silo.session_is_active());
        assert!(matches!(
            silo.launch_status(),
            Some(LaunchStatus::Uncertain { .. })
        ));
        assert!(!silo.notice().is_empty());
    }

    #[test]
    fn a_game_without_an_executable_is_never_sent_to_the_launcher() {
        let mut silo = library();
        details(&mut silo);
        step(&mut silo, UiAction::Select);

        assert!(
            silo.notice().contains("no executable path"),
            "{}",
            silo.notice()
        );
        assert_eq!(silo.launch_status(), None);
        assert!(!silo.session_is_active());
    }

    #[test]
    fn controller_and_keyboard_start_the_same_launch_request() {
        let mut by_key = launchable();
        open_launch(&mut by_key);

        let mut by_pad = launchable();
        let mut model = connected_model(&mut by_pad);
        pad_tap(&mut model, &mut by_pad, gilrs::Button::DPadRight, 0.1);
        pad_tap(&mut model, &mut by_pad, gilrs::Button::South, 0.2);

        assert_eq!(by_key.launch_status(), by_pad.launch_status());
        assert_eq!(
            by_pad.launch_status(),
            Some(&LaunchStatus::Starting {
                game_name: "First".into()
            })
        );
        assert_eq!(by_key.selected().unwrap().id, by_pad.selected().unwrap().id);
    }

    #[test]
    fn a_failed_artwork_decode_leaves_the_background_as_it_was() {
        let mut silo = library();
        silo.wallpaper_path = Some(PathBuf::from("fixture/wallpapers/one.jpg"));
        silo.wallpaper.show(Handle::from_rgba(1, 1, vec![0u8; 4]));
        silo.wallpaper.tick(1.0);

        let task = silo.receive_artwork(
            ArtworkRole::Wallpaper,
            PathBuf::from("fixture/wallpapers/one.jpg"),
            None,
            Some("broken".into()),
        );
        std::mem::drop(task);

        // The reference's preload simply never fires on a broken file: the
        // picture on screen stays, and the notice explains what happened.
        assert!(silo.wallpaper.current().is_some());
        assert_eq!(silo.notice(), "broken");
        assert_eq!(
            silo.wallpaper.layers()[0]
                .1
                .max(silo.wallpaper.layers()[1].1),
            1.0
        );
    }

    #[test]
    fn a_game_without_artwork_fades_the_previous_picture_out() {
        let mut silo = library();
        silo.wallpaper.show(Handle::from_rgba(1, 1, vec![0u8; 4]));
        silo.wallpaper.tick(1.0);

        let task = silo.refresh_artwork();
        std::mem::drop(task);

        // The picture is still there as the fade starts, so a record with no art
        // never blanks the background in one frame.
        assert!(silo.wallpaper.current().is_some());
        silo.wallpaper.tick(1.0);
        assert!(silo.wallpaper.current().is_none());
    }

    // --- controller input -------------------------------------------------

    use iced::keyboard::{Key, Modifiers, key};

    use crate::controller::{ControllerModel, PadEvent, PadId};

    fn pad() -> PadId {
        0
    }

    /// A model with one connected controller, plus the state to feed.
    fn connected_model(silo: &mut Silo) -> ControllerModel {
        let mut model = ControllerModel::default();
        controller(
            silo,
            model.handle(
                PadEvent::Connected {
                    pad: pad(),
                    name: "Test Pad".to_string(),
                },
                0.0,
            ),
        );
        model
    }

    fn controller(silo: &mut Silo, outputs: Vec<ControllerOutput>) {
        for output in outputs {
            std::mem::drop(silo.update(Message::Controller(output)));
        }
    }

    fn pad_press(model: &mut ControllerModel, silo: &mut Silo, button: gilrs::Button, now: f64) {
        controller(
            silo,
            model.handle(PadEvent::ButtonPressed { pad: pad(), button }, now),
        );
    }

    /// Press and release, the way a real pad reports a tap. Holding a d-pad
    /// button down is a different gesture (repeat) and is tested separately.
    fn pad_tap(model: &mut ControllerModel, silo: &mut Silo, button: gilrs::Button, now: f64) {
        pad_press(model, silo, button, now);
        controller(
            silo,
            model.handle(PadEvent::ButtonReleased { pad: pad(), button }, now + 0.01),
        );
    }

    fn key_action(named: key::Named) -> UiAction {
        action_for_key(&Key::Named(named), Modifiers::default()).expect("bound key")
    }

    #[test]
    fn keyboard_and_controller_produce_the_same_state_transitions() {
        let mut by_key = library();
        // The pad's right shoulder walks the bar now, so the pair that has a
        // keyboard twin is Enter, ArrowDown, Escape against A, D-pad down, B.
        for named in [key::Named::Enter, key::Named::ArrowDown, key::Named::Escape] {
            step(&mut by_key, key_action(named));
        }

        let mut by_pad = library();
        let mut model = connected_model(&mut by_pad);
        pad_press(&mut model, &mut by_pad, gilrs::Button::South, 0.1);
        pad_press(&mut model, &mut by_pad, gilrs::Button::DPadDown, 0.2);
        pad_tap(&mut model, &mut by_pad, gilrs::Button::East, 0.4);

        assert_eq!(by_key.mode(), by_pad.mode());
        assert_eq!(by_key.focus(), by_pad.focus());
        assert_eq!(by_key.dock_index(), by_pad.dock_index());
        assert_eq!(by_key.mode(), LibraryMode::Browsing);
        // The game is unchanged here: walking the library with the pad is the
        // d-pad's job, and the right shoulder now walks the bar instead.
    }

    #[test]
    fn the_dock_is_reachable_and_wraps_with_the_controller() {
        let mut silo = library();
        let mut model = connected_model(&mut silo);

        pad_tap(&mut model, &mut silo, gilrs::Button::DPadRight, 0.1);
        assert_eq!(silo.mode(), LibraryMode::Details);
        assert_eq!(silo.dock_action(), DockAction::Launch);

        pad_tap(&mut model, &mut silo, gilrs::Button::DPadDown, 0.2);
        assert_eq!(silo.dock_action(), DockAction::Edit);

        pad_tap(&mut model, &mut silo, gilrs::Button::DPadUp, 0.3);
        pad_tap(&mut model, &mut silo, gilrs::Button::DPadUp, 0.4);
        assert_eq!(
            silo.dock_action(),
            DockAction::Delete,
            "up wraps to the delete tile, the last control"
        );

        // Walk back to Favourite and activate it through the same action path.
        for time in [0.45, 0.5, 0.55, 0.6, 0.65] {
            pad_tap(&mut model, &mut silo, gilrs::Button::DPadDown, time);
        }
        assert_eq!(silo.dock_action(), DockAction::Favourite);

        pad_tap(&mut model, &mut silo, gilrs::Button::South, 0.7);
        assert!(
            silo.notice().contains("Saving"),
            "Favourite writes through the store: {}",
            silo.notice()
        );
    }

    #[test]
    fn a_controller_hold_reports_progress_then_opens_the_removal_options() {
        let mut silo = library();
        let mut model = connected_model(&mut silo);
        pad_press(&mut model, &mut silo, gilrs::Button::DPadRight, 0.1);

        pad_press(&mut model, &mut silo, gilrs::Button::West, 0.2);
        assert_eq!(silo.hold_progress(), Some(0.0));

        controller(&mut silo, model.tick(1.0));
        let progress = silo.hold_progress().expect("progress is displayed");
        assert!(progress > 0.5 && progress < 1.0, "{progress}");

        // Past 900 ms the hold completes and asks what to do; nothing is deleted.
        controller(&mut silo, model.tick(1.2));
        assert_eq!(silo.hold_progress(), None);
        assert_eq!(modal_kind(&silo), Some(Modal::DeleteOptions));
        assert_eq!(silo.modal_count(), 1);
        assert!(silo.notice().is_empty());
    }

    #[test]
    fn a_hold_in_browsing_does_not_start() {
        let mut silo = library();
        let mut model = connected_model(&mut silo);

        pad_press(&mut model, &mut silo, gilrs::Button::West, 0.1);
        assert_eq!(silo.hold_progress(), None, "delete belongs to details");
        assert_eq!(silo.mode(), LibraryMode::Browsing);
    }

    #[test]
    fn leaving_details_clears_an_unfinished_hold() {
        let mut silo = library();
        let mut model = connected_model(&mut silo);
        pad_press(&mut model, &mut silo, gilrs::Button::DPadRight, 0.1);
        pad_press(&mut model, &mut silo, gilrs::Button::West, 0.2);
        assert_eq!(silo.hold_progress(), Some(0.0));

        // Left backs out of details, which must also abandon the hold: the
        // gesture belongs to the layer that offered it.
        pad_tap(&mut model, &mut silo, gilrs::Button::DPadLeft, 0.3);
        assert_eq!(silo.mode(), LibraryMode::Browsing);
        assert_eq!(silo.hold_progress(), None);
    }

    #[test]
    fn controller_connect_and_disconnect_change_only_the_hints() {
        let mut silo = library();
        let mut model = connected_model(&mut silo);

        assert_eq!(silo.controller(), Some("Test Pad"));
        assert_eq!(silo.selected().map(|game| game.id.as_str()), Some("one"));

        controller(
            &mut silo,
            model.handle(PadEvent::Disconnected { pad: pad() }, 0.5),
        );
        assert_eq!(silo.controller(), None);
        assert_eq!(
            silo.selected().map(|game| game.id.as_str()),
            Some("one"),
            "a disconnect must not disturb the selection"
        );

        // Keyboard navigation still works with no controller attached.
        step(&mut silo, UiAction::NavigateRight);
        assert_eq!(silo.mode(), LibraryMode::Details);
    }

    #[test]
    fn a_deleted_controller_hold_is_cancelled_not_completed() {
        let mut silo = library();
        let mut model = connected_model(&mut silo);
        pad_press(&mut model, &mut silo, gilrs::Button::DPadRight, 0.1);
        pad_press(&mut model, &mut silo, gilrs::Button::West, 0.2);

        controller(
            &mut silo,
            model.handle(PadEvent::Disconnected { pad: pad() }, 0.3),
        );
        controller(&mut silo, model.tick(2.0));

        assert_eq!(silo.hold_progress(), None);
        assert!(
            silo.notice().is_empty(),
            "a cancelled hold must not report a completion: {}",
            silo.notice()
        );
    }

    // --- navigation, dialogs and focus ------------------------------------

    use crate::navigation::{FocusTarget, Modal};

    fn details(silo: &mut Silo) {
        step(silo, UiAction::NavigateRight);
    }

    fn focus_dock(silo: &mut Silo, action: DockAction) {
        for _ in 0..DockAction::ALL.len() {
            if silo.dock_action() == action {
                return;
            }
            step(silo, UiAction::NavigateDown);
        }
    }

    fn open_from_dock(silo: &mut Silo, action: DockAction) {
        details(silo);
        focus_dock(silo, action);
        step(silo, UiAction::Select);
    }

    fn modal_kind(silo: &Silo) -> Option<Modal> {
        silo.modal().map(|state| state.modal())
    }

    fn with_save_path() -> Silo {
        let mut first = game("one", "First");
        first.save_path = Some("C:/Saves/First".into());
        state_with(vec![first, game("two", "Second")])
    }

    #[test]
    fn a_dock_action_opens_its_dialog_and_records_the_button_that_opened_it() {
        let mut silo = library();
        open_from_dock(&mut silo, DockAction::Backup);

        assert_eq!(modal_kind(&silo), Some(Modal::Backup));
        assert_eq!(silo.modal_count(), 1);
        assert_eq!(
            silo.focus_target(),
            FocusTarget::Modal {
                depth: 0,
                button: 0
            }
        );
        assert_eq!(silo.mode(), LibraryMode::Details, "the layer stays put");
        assert!(silo.notice().is_empty());
    }

    #[test]
    fn escape_closes_one_dialog_and_restores_the_dock_focus() {
        let mut silo = with_save_path();
        open_from_dock(&mut silo, DockAction::Backup);
        step(&mut silo, UiAction::Back);

        assert_eq!(silo.modal_count(), 0);
        assert_eq!(silo.mode(), LibraryMode::Details);
        assert_eq!(
            silo.dock_action(),
            DockAction::Backup,
            "focus returns to the button that opened the dialog"
        );
        assert_eq!(silo.focus_target(), FocusTarget::Dock(DockAction::Backup));
    }

    #[test]
    fn back_walks_out_one_level_at_a_time() {
        let mut silo = library();
        open_from_dock(&mut silo, DockAction::Edit);

        step(&mut silo, UiAction::Back);
        assert_eq!(modal_kind(&silo), None);
        assert_eq!(silo.mode(), LibraryMode::Details, "still in details");

        step(&mut silo, UiAction::Back);
        assert_eq!(silo.mode(), LibraryMode::Browsing);

        step(&mut silo, UiAction::Back);
        assert_eq!(
            silo.mode(),
            LibraryMode::Browsing,
            "the outermost level is stable, not a wrap"
        );
        assert_eq!(silo.selected().unwrap().id, "one");
    }

    #[test]
    fn nested_dialogs_close_one_level_at_a_time() {
        let mut silo = library();
        details(&mut silo);

        step(&mut silo, UiAction::BeginDeleteHold);
        step(&mut silo, UiAction::ConfirmDelete);
        assert_eq!(modal_kind(&silo), Some(Modal::DeleteOptions));

        // The first option is "Remove from SILO", which opens a nested
        // confirmation instead of acting.
        step(&mut silo, UiAction::Select);
        assert_eq!(silo.modal_count(), 2);
        assert_eq!(modal_kind(&silo), Some(Modal::RemoveConfirmation));

        step(&mut silo, UiAction::Back);
        assert_eq!(silo.modal_count(), 1, "only the confirmation closed");
        assert_eq!(modal_kind(&silo), Some(Modal::DeleteOptions));
        assert_eq!(
            silo.modal().unwrap().focus(),
            0,
            "focus returns to the option that opened it"
        );

        step(&mut silo, UiAction::Back);
        assert_eq!(silo.modal_count(), 0);
        assert_eq!(silo.mode(), LibraryMode::Details);
    }

    #[test]
    fn a_quick_delete_press_does_not_open_the_removal_flow() {
        let mut silo = library();
        details(&mut silo);

        step(&mut silo, UiAction::ConfirmDelete);

        assert_eq!(silo.modal_count(), 0, "a tap is not a completed hold");
        assert_eq!(silo.games().len(), 3);
    }

    #[test]
    fn the_delete_key_hold_opens_the_options_only_after_the_full_delay() {
        let mut silo = library();
        details(&mut silo);

        std::mem::drop(silo.begin_keyboard_delete_hold());
        assert!(silo.hold_progress().is_some(), "the hold is running");
        std::mem::drop(silo.update(Message::Tick));
        assert_eq!(silo.modal_count(), 0, "no early dialog");

        // Pretend the frame clock has moved past the threshold.
        silo.keyboard_hold = Some(std::time::Instant::now() - crate::controller::DELETE_HOLD * 2);
        std::mem::drop(silo.update(Message::Tick));

        assert_eq!(modal_kind(&silo), Some(Modal::DeleteOptions));
        assert_eq!(silo.hold_progress(), None);
    }

    #[test]
    fn releasing_the_delete_key_before_the_delay_cancels_the_hold() {
        let mut silo = library();
        details(&mut silo);
        std::mem::drop(silo.begin_keyboard_delete_hold());

        std::mem::drop(silo.apply(UiAction::CancelDeleteHold));
        assert_eq!(silo.hold_progress(), None);
        silo.keyboard_hold = Some(std::time::Instant::now() - crate::controller::DELETE_HOLD * 2);
        std::mem::drop(silo.update(Message::Tick));

        assert_eq!(silo.modal_count(), 0, "a released hold never opens options");
    }

    #[test]
    fn a_hold_cannot_start_while_a_dialog_is_open() {
        let mut silo = library();
        open_from_dock(&mut silo, DockAction::Edit);
        std::mem::drop(silo.begin_keyboard_delete_hold());
        assert_eq!(silo.hold_progress(), None);
        assert_eq!(modal_kind(&silo), Some(Modal::Edit));
    }

    #[test]
    fn the_removal_options_name_three_separate_operations() {
        use crate::navigation::ModalChoice;

        let labels: Vec<&str> = Modal::DeleteOptions
            .choices()
            .iter()
            .map(|choice| choice.label())
            .collect();
        assert!(labels.contains(&"Remove from SILO"));
        assert!(labels.contains(&"Run the uninstaller"));
        assert!(labels.contains(&"Delete game folder"));
        assert!(labels.contains(&"Cancel"));
        assert!(ModalChoice::RemoveFromLibrary.is_destructive());
        assert!(ModalChoice::DeleteInstallation.is_destructive());
    }

    /// An isolated fixture whose games live *outside* SILO's data folder, as
    /// they do on a real machine. Returns (data root, base, install, games).
    fn removal_fixture(label: &str) -> (PathBuf, PathBuf, PathBuf, Vec<Game>) {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "silo-iced-removal-{label}-{}-{unique}",
            std::process::id()
        ));
        let data = base.join("app-data");
        let install = base.join("Games").join("First");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(install.join("data")).unwrap();
        std::fs::write(install.join("game.exe"), b"MZ").unwrap();
        std::fs::write(install.join("data").join("pak.bin"), b"pak").unwrap();

        let mut first = game("one", "First");
        first.exe_path = Some(install.join("game.exe").to_string_lossy().into_owned());
        let games = vec![first, game("two", "Second")];
        std::fs::write(
            data.join("games.json"),
            serde_json::to_vec_pretty(&silo_core::library_document(&games)).unwrap(),
        )
        .unwrap();
        std::fs::create_dir_all(data.join("backups").join("one")).unwrap();
        std::fs::write(
            data.join("backups").join("one").join("manual_1.zip"),
            b"zip",
        )
        .unwrap();

        (data, base, install, games)
    }

    fn loaded_at(root: &std::path::Path, games: Vec<Game>) -> Silo {
        let mut silo = Silo::at_root(root.to_path_buf());
        std::mem::drop(silo.absorb(LoadedLibrary {
            games,
            warning: None,
            problem: None,
            missing: false,
        }));
        silo
    }

    #[test]
    fn removing_from_silo_keeps_the_installation_the_backups_and_the_artwork() {
        let (data, base, install, games) = removal_fixture("remove");
        let mut silo = loaded_at(&data, games);
        details(&mut silo);
        step(&mut silo, UiAction::BeginDeleteHold);
        step(&mut silo, UiAction::ConfirmDelete);
        step(&mut silo, UiAction::Select); // options -> RemoveConfirmation
        assert_eq!(modal_kind(&silo), Some(Modal::RemoveConfirmation));
        assert_eq!(silo.games().len(), 2, "confirming alone changes nothing");

        // The confirmation starts the task; in a unit test the service is run
        // synchronously and its result delivered as the task would deliver it.
        let backend = silo_platform::storage::DirectoryBackend::new(data.clone());
        let remaining =
            silo_platform::removal::remove_from_library(&backend, "one").expect("removal");
        std::mem::drop(silo.update(Message::RemovalFinished {
            game_id: "one".into(),
            result: Ok(RemovalOutcome::RemovedFromLibrary(
                remaining.expect("the record existed"),
            )),
        }));

        assert_eq!(silo.games().len(), 1);
        assert_eq!(silo.games()[0].id, "two");
        assert_eq!(silo.modal_count(), 0);
        assert_eq!(silo.mode(), LibraryMode::Browsing);
        assert!(
            silo.notice().contains("left untouched"),
            "{}",
            silo.notice()
        );
        assert!(install.join("game.exe").exists(), "installation preserved");
        assert!(install.join("data").join("pak.bin").exists());
        assert!(
            data.join("backups/one/manual_1.zip").exists(),
            "backups preserved"
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn permanent_deletion_removes_the_record_only_after_the_files_are_gone() {
        let (data, base, install, games) = removal_fixture("delete");
        let mut silo = loaded_at(&data, games.clone());
        details(&mut silo);
        step(&mut silo, UiAction::BeginDeleteHold);
        step(&mut silo, UiAction::ConfirmDelete);
        step(&mut silo, UiAction::NavigateDown);
        step(&mut silo, UiAction::NavigateDown); // Delete game folder
        step(&mut silo, UiAction::Select);
        assert_eq!(modal_kind(&silo), Some(Modal::DeleteConfirmation));

        let policy = silo_platform::removal::safety_policy(&data);
        let plan =
            silo_platform::removal::plan_delete_installation(&games, "one", &policy).expect("plan");
        let cancel = AtomicBool::new(false);
        let report =
            silo_platform::removal::delete_installation(&plan, &games, &policy, &cancel, |_, _| {})
                .expect("delete");
        assert!(report.is_complete());
        let remaining = silo_platform::removal::remove_from_library(
            &silo_platform::storage::DirectoryBackend::new(data.clone()),
            "one",
        )
        .expect("library")
        .expect("record existed");

        std::mem::drop(silo.update(Message::RemovalFinished {
            game_id: "one".into(),
            result: Ok(RemovalOutcome::Deleted {
                report: DeleteReportView {
                    target: report.target,
                    files: report.removed_files,
                    bytes: report.bytes,
                    links: report.links_removed,
                    failures: report.failures,
                    remaining: report.remaining,
                    cancelled: report.cancelled,
                },
                library: Some(remaining),
                library_error: None,
            }),
        }));

        assert!(!install.exists(), "the folder is deleted");
        assert_eq!(silo.games().len(), 1);
        assert_eq!(silo.modal_count(), 0);
        assert!(
            silo.notice().contains("Deleted 2 file(s)"),
            "{}",
            silo.notice()
        );
        assert!(
            data.join("backups/one/manual_1.zip").exists(),
            "backups preserved"
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_partial_deletion_keeps_the_entry_and_reports_the_failure() {
        let mut silo = library();
        details(&mut silo);
        step(&mut silo, UiAction::BeginDeleteHold);
        step(&mut silo, UiAction::ConfirmDelete);
        step(&mut silo, UiAction::NavigateDown);
        step(&mut silo, UiAction::NavigateDown);
        step(&mut silo, UiAction::Select);

        std::mem::drop(silo.update(Message::RemovalFinished {
            game_id: "one".into(),
            result: Ok(RemovalOutcome::Deleted {
                report: DeleteReportView {
                    target: PathBuf::from("C:/Games/First"),
                    files: 1,
                    bytes: 3,
                    links: 0,
                    failures: vec![
                        "Could not remove C:/Games/First/locked.dll: access denied".into(),
                    ],
                    remaining: true,
                    cancelled: false,
                },
                library: None,
                library_error: None,
            }),
        }));

        assert_eq!(
            silo.games().len(),
            3,
            "nothing is forgotten after a failure"
        );
        assert!(
            silo.notice().contains("not fully deleted"),
            "{}",
            silo.notice()
        );
        assert!(silo.notice().contains("access denied"));
        assert_eq!(silo.modal_count(), 2, "the dialog stays open for review");
    }

    #[test]
    fn a_removal_result_for_another_game_is_ignored() {
        let mut silo = library();
        details(&mut silo);
        step(&mut silo, UiAction::BeginDeleteHold);
        step(&mut silo, UiAction::ConfirmDelete);
        let before = silo.games().to_vec();

        std::mem::drop(silo.update(Message::RemovalFinished {
            game_id: "two".into(),
            result: Ok(RemovalOutcome::RemovedFromLibrary(Vec::new())),
        }));

        assert_eq!(silo.games().to_vec(), before);
        assert_eq!(modal_kind(&silo), Some(Modal::DeleteOptions));
    }

    #[test]
    fn cancelling_the_confirmation_keeps_the_game_and_closes_only_it() {
        let mut silo = library();
        details(&mut silo);
        step(&mut silo, UiAction::BeginDeleteHold);
        step(&mut silo, UiAction::ConfirmDelete);
        step(&mut silo, UiAction::Select);
        step(&mut silo, UiAction::NavigateDown); // Cancel
        step(&mut silo, UiAction::Select);

        assert_eq!(silo.modal_count(), 1);
        assert_eq!(modal_kind(&silo), Some(Modal::DeleteOptions));
        assert_eq!(silo.games().len(), 3);
    }

    #[test]
    fn focus_falls_back_when_the_opening_button_cannot_be_used() {
        // No save path: Restore is "missing information" for this game.
        let mut silo = library();
        open_from_dock(&mut silo, DockAction::Restore);
        assert_eq!(modal_kind(&silo), Some(Modal::Restore));

        step(&mut silo, UiAction::Back);
        assert_ne!(
            silo.dock_action(),
            DockAction::Restore,
            "a button that cannot work for this game is never restored as the focus"
        );
        assert!(
            silo.dock_availability(silo.dock_action()).is_focusable(),
            "the fallback is usable"
        );
    }

    #[test]
    fn focus_stays_on_the_opening_button_when_it_is_still_usable() {
        let mut silo = with_save_path();
        open_from_dock(&mut silo, DockAction::Restore);
        step(&mut silo, UiAction::Back);
        assert_eq!(silo.dock_action(), DockAction::Restore);
    }

    #[test]
    fn a_dialog_contains_navigation_and_tab() {
        let mut silo = library();
        open_from_dock(&mut silo, DockAction::Backup);

        step(&mut silo, UiAction::NavigateDown);
        assert_eq!(silo.modal().unwrap().focus(), 1);
        assert_eq!(
            silo.selected().unwrap().id,
            "one",
            "the game rail did not move"
        );

        step(&mut silo, UiAction::NavigateDown);
        assert_eq!(silo.modal().unwrap().focus(), 2);
        step(&mut silo, UiAction::NavigateDown);
        assert_eq!(
            silo.modal().unwrap().focus(),
            0,
            "the buttons wrap inside the dialog"
        );
        assert_eq!(silo.selected().unwrap().id, "one");
        assert_eq!(silo.mode(), LibraryMode::Details);
    }

    #[test]
    fn tab_switches_games_only_when_no_dialog_is_open() {
        let mut silo = library();
        details(&mut silo);

        step(&mut silo, UiAction::NextGame);
        assert_eq!(silo.selected().unwrap().id, "two");
        assert_eq!(silo.mode(), LibraryMode::Details);
    }

    #[test]
    fn a_dialog_blocks_clicks_on_the_dock_underneath() {
        let mut silo = library();
        open_from_dock(&mut silo, DockAction::Edit);

        std::mem::drop(silo.update(Message::Dock(4)));
        assert_eq!(modal_kind(&silo), Some(Modal::Edit));
        assert_eq!(silo.dock_action(), DockAction::Edit);
    }

    #[test]
    fn a_hold_is_cancelled_before_any_dialog_or_layer_closes() {
        let mut silo = library();
        details(&mut silo);
        step(&mut silo, UiAction::BeginDeleteHold);
        assert_eq!(silo.hold_progress(), Some(0.0));

        step(&mut silo, UiAction::Back);
        assert_eq!(silo.hold_progress(), None);
        assert_eq!(silo.modal_count(), 0);
        assert_eq!(
            silo.mode(),
            LibraryMode::Details,
            "the hold swallowed only itself"
        );
    }

    #[test]
    fn keyboard_and_controller_agree_inside_a_dialog() {
        // Right, Down x3 (Backup), Enter, Escape.
        let mut by_key = with_save_path();
        for action in [
            UiAction::NavigateRight,
            UiAction::NavigateDown,
            UiAction::NavigateDown,
            UiAction::NavigateDown,
            UiAction::Select,
            UiAction::Back,
        ] {
            step(&mut by_key, action);
        }

        let mut by_pad = with_save_path();
        let mut model = connected_model(&mut by_pad);
        pad_tap(&mut model, &mut by_pad, gilrs::Button::DPadRight, 0.1);
        pad_tap(&mut model, &mut by_pad, gilrs::Button::DPadDown, 0.2);
        pad_tap(&mut model, &mut by_pad, gilrs::Button::DPadDown, 0.3);
        pad_tap(&mut model, &mut by_pad, gilrs::Button::DPadDown, 0.4);
        pad_tap(&mut model, &mut by_pad, gilrs::Button::South, 0.5);
        pad_tap(&mut model, &mut by_pad, gilrs::Button::East, 0.6);

        assert_eq!(by_key.dock_action(), by_pad.dock_action());
        assert_eq!(by_key.modal_count(), by_pad.modal_count());
        assert_eq!(by_key.mode(), by_pad.mode());
        assert_eq!(by_key.dock_action(), DockAction::Backup);
    }

    #[test]
    fn an_unavailable_action_explains_itself_instead_of_acting() {
        // No executable path: Launch reports missing information.
        let mut silo = library();
        details(&mut silo);
        step(&mut silo, UiAction::Select);

        assert!(!silo.dock_availability(DockAction::Launch).is_available());
        assert!(
            silo.notice().contains("no executable path"),
            "{}",
            silo.notice()
        );
        assert_eq!(silo.modal_count(), 0);
        assert_eq!(silo.mode(), LibraryMode::Details);
    }

    #[test]
    fn the_dialog_choice_reports_its_service_state() {
        let mut silo = library();
        open_from_dock(&mut silo, DockAction::Backup);
        step(&mut silo, UiAction::Select); // "Create backup"

        assert!(silo.notice().contains("SaveGuard"), "{}", silo.notice());
        assert_eq!(
            modal_kind(&silo),
            Some(Modal::Backup),
            "the dialog stays open to explain"
        );
    }

    fn saveguard_fixture(label: &str) -> (PathBuf, PathBuf) {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "silo-iced-app-saveguard-{label}-{}-{unique}",
            std::process::id()
        ));
        let saves = root.join("live-saves");
        std::fs::create_dir_all(saves.join("nested")).unwrap();
        std::fs::write(saves.join("profile.sav"), "original").unwrap();
        std::fs::write(saves.join("nested/options.ini"), "options").unwrap();
        (root, saves)
    }

    fn saveguard_state(root: PathBuf, saves: &std::path::Path) -> Silo {
        let mut silo = Silo::at_root(root);
        let mut game = game("one", "First");
        game.save_path = Some(saves.to_string_lossy().into_owned());
        game.backup_count = Some(5);
        std::mem::drop(silo.absorb(LoadedLibrary {
            games: vec![game],
            ..LoadedLibrary::default()
        }));
        silo
    }

    fn open_saveguard_dialog(silo: &mut Silo, action: DockAction, root: &std::path::Path) {
        open_from_dock(silo, action);
        let save_path = silo.selected().unwrap().save_path.clone().unwrap();
        let overview =
            crate::persistence::backup_overview(root, "one", std::path::Path::new(&save_path))
                .unwrap();
        std::mem::drop(silo.update(Message::BackupsLoaded {
            game_id: "one".into(),
            result: Ok(overview),
        }));
    }

    #[test]
    fn the_right_shoulder_walks_the_bar_and_a_activates_its_item() {
        let mut silo = state_with(vec![game("one", "First")]);
        std::mem::drop(silo.apply(UiAction::FocusNextNav));
        assert_eq!(silo.nav_focus(), Some(0), "the first press takes Home");
        std::mem::drop(silo.apply(UiAction::FocusNextNav));
        assert_eq!(silo.nav_focus(), Some(1));
        std::mem::drop(silo.apply(UiAction::FocusNextNav));
        std::mem::drop(silo.apply(UiAction::FocusNextNav));
        assert_eq!(silo.nav_focus(), Some(3));
        std::mem::drop(silo.apply(UiAction::FocusNextNav));
        assert_eq!(silo.nav_focus(), Some(4));
        std::mem::drop(silo.apply(UiAction::FocusNextNav));
        assert_eq!(silo.nav_focus(), Some(0), "it wraps at the end of the bar");
        // Back to Statistics and press A: the item under the ring opens.
        std::mem::drop(silo.apply(UiAction::FocusNextNav));
        std::mem::drop(silo.apply(UiAction::Select));
        assert_eq!(silo.route(), Route::Statistics);
        assert_eq!(silo.nav_focus(), None, "the ring clears once it is used");
    }

    #[test]
    fn the_online_art_browser_opens_for_the_form_and_refuses_without_a_key() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::OpenImport));
        std::mem::drop(silo.update(Message::EditField(
            EditField::Name,
            "Hollow Knight".to_string(),
        )));
        std::mem::drop(silo.update(Message::OpenOnlineArt(Role::Wallpaper)));
        assert_eq!(
            silo.nav.modal().map(|state| state.modal()),
            Some(crate::navigation::Modal::OnlineArt),
            "the Find art button opens the browser over the form"
        );
        let picker = silo.online_art().expect("the overlay is open");
        assert!(
            picker.notice.is_none(),
            "the search waits for the settings read"
        );
        // The boot read lands: the stored settings hold no key, so the search
        // stops at the notice and never starts a request.
        std::mem::drop(silo.update(Message::Settings(SettingsMessage::Loaded(
            silo_core::settings::Settings::default(),
        ))));
        let picker = silo.online_art().expect("the overlay is open");
        assert!(
            !picker.busy,
            "the key check stops the search before any request"
        );
        let notice = picker.notice.as_ref().expect("no key is reported");
        assert!(notice.line.contains("SteamGridDB"), "{}", notice.line);
        assert_eq!(notice.hint.as_deref(), Some(crate::onlineart::KEY_HINT));
        assert!(
            picker.empty.is_none(),
            "a missing key is a notice, not an empty list"
        );
    }

    #[test]
    fn opening_the_browser_searches_only_from_two_characters() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::OpenImport));
        std::mem::drop(silo.update(Message::EditField(EditField::Name, "H".to_string())));
        std::mem::drop(silo.update(Message::OpenOnlineArt(Role::Logo)));
        let picker = silo.online_art().expect("the overlay is open");
        assert_eq!(picker.query, "H");
        assert!(picker.notice.is_none(), "one character does not search");
        assert!(!picker.busy);
        assert!(!silo.online_auto_pending, "one character queues nothing");
        std::mem::drop(silo.update(Message::Settings(SettingsMessage::Loaded(
            silo_core::settings::Settings::default(),
        ))));
        let picker = silo.online_art().expect("the overlay is open");
        assert!(
            picker.notice.is_none(),
            "one character still does not search once settings land"
        );

        std::mem::drop(silo.update(Message::ModalButton(0)));
        std::mem::drop(silo.update(Message::EditField(EditField::Name, "  Hi  ".to_string())));
        std::mem::drop(silo.update(Message::OpenOnlineArt(Role::Logo)));
        let picker = silo.online_art().expect("the overlay is open");
        assert_eq!(picker.query, "Hi", "the field holds the trimmed name");
        assert!(
            picker.notice.is_some(),
            "two characters run the search at open"
        );
        assert!(!silo.online_auto_pending, "the search runs once");
    }

    #[test]
    fn a_loaded_key_starts_the_search_at_open() {
        let mut silo = library();
        let settings = silo_core::settings::Settings {
            sgdb_api_key: Some("test-key".to_string()),
            ..Default::default()
        };
        std::mem::drop(silo.update(Message::Settings(SettingsMessage::Loaded(settings))));
        std::mem::drop(silo.update(Message::OpenImport));
        std::mem::drop(silo.update(Message::EditField(EditField::Name, "Celeste".to_string())));
        std::mem::drop(silo.update(Message::OpenOnlineArt(Role::Logo)));
        let picker = silo.online_art().expect("the overlay is open");
        assert!(picker.busy, "the search starts by itself at open");
        assert!(picker.notice.is_none());
        assert!(picker.empty.is_none());
        assert!(!silo.online_auto_pending);
    }

    #[test]
    fn a_search_with_no_games_fills_the_empty_block() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::OpenImport));
        std::mem::drop(silo.update(Message::EditField(EditField::Name, "Zzz".to_string())));
        std::mem::drop(silo.update(Message::OpenOnlineArt(Role::Logo)));
        std::mem::drop(silo.update(Message::OnlineArtSearched(Ok(Vec::new()))));
        let picker = silo.online_art().expect("the overlay is open");
        let empty = picker.empty.as_ref().expect("the empty block is shown");
        assert_eq!(empty.line, "No matching games found.");
        assert_eq!(
            empty.hint.as_deref(),
            Some("Edit your query and search again.")
        );
        assert!(picker.notice.is_none());
        assert!(!picker.busy);
        assert!(picker.games.is_empty());
    }

    #[test]
    fn each_search_online_button_opens_the_overlay_on_its_own_slot() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::OpenImport));
        std::mem::drop(silo.update(Message::OpenOnlineArt(Role::Logo)));
        let picker = silo.online_art().expect("the overlay is open");
        assert_eq!(
            picker.kind(),
            crate::onlineart::Kind::Logo,
            "the Logo group opens logos, never heroes"
        );
        assert_eq!(picker.kind().sgdb(), "logos");

        std::mem::drop(silo.update(Message::ModalButton(0)));
        std::mem::drop(silo.update(Message::OpenOnlineArt(Role::Wallpaper)));
        let picker = silo.online_art().expect("the overlay is open");
        assert_eq!(
            picker.kind(),
            crate::onlineart::Kind::Wallpaper,
            "the Background wallpaper group opens heroes"
        );
        assert_eq!(picker.kind().sgdb(), "heroes");
    }

    #[test]
    fn the_art_browser_keeps_keys_for_its_search_field() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::OpenImport));
        std::mem::drop(silo.update(Message::OpenOnlineArt(Role::Logo)));
        // "/" and "c" are page shortcuts and Enter presses the focused modal
        // button; with the search field focused all three reach the field.
        std::mem::drop(silo.apply(UiAction::FocusSearch));
        std::mem::drop(silo.apply(UiAction::OpenCategories));
        std::mem::drop(silo.apply(UiAction::Select));
        assert!(silo.wheel.is_none(), "C does not open the category rail");
        assert_eq!(
            silo.nav.modal().map(|state| state.modal()),
            Some(Modal::OnlineArt),
            "Enter does not press a footer button behind the field"
        );
        // Escape still closes the overlay.
        std::mem::drop(silo.apply(UiAction::Back));
        assert!(silo.nav.modal().is_none());
    }

    #[test]
    fn each_change_button_opens_the_browser_for_its_own_slot_with_no_question() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::OpenImport));
        let _ = silo.update(Message::OpenArtPicker(Role::Logo));
        assert_eq!(
            silo.art_picker().step,
            crate::artpicker::Step::Browsing,
            "no role dialog comes before the OS browser"
        );
        assert_eq!(silo.art_picker().role, Some(Role::Logo));

        std::mem::drop(silo.update(Message::ArtPickerCancel));
        let _ = silo.update(Message::OpenArtPicker(Role::Wallpaper));
        assert_eq!(silo.art_picker().step, crate::artpicker::Step::Browsing);
        assert_eq!(silo.art_picker().role, Some(Role::Wallpaper));
    }

    #[test]
    fn the_on_screen_keyboard_types_into_the_field_it_was_opened_for() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::OskOpen(crate::osk::OskTarget::ApiKey)));
        assert!(silo.osk().is_some());
        // Keys are walked by index: 10 is the first key of the second row.
        std::mem::drop(silo.update(Message::OskKey(10)));
        assert_eq!(silo.settings.values.sgdb_api_key.as_deref(), Some("k"));
        std::mem::drop(silo.update(Message::OskKey(43))); // Space
        std::mem::drop(silo.update(Message::OskKey(42))); // Delete
        assert_eq!(silo.settings.values.sgdb_api_key.as_deref(), Some("k"));
        std::mem::drop(silo.update(Message::OskKey(44))); // Done
        assert!(silo.osk().is_none(), "Done closes the panel");
        assert_eq!(silo.settings.values.sgdb_api_key.as_deref(), Some("k"));
    }

    #[test]
    fn the_migration_dialog_surveys_first_and_writes_nothing() {
        let mut silo = library();
        std::mem::drop(silo.open_migration());
        assert_eq!(
            silo.nav.modal().map(|state| state.modal()),
            Some(crate::navigation::Modal::Migration)
        );
        let state = silo.migration().expect("the dialog has state");
        assert!(
            state
                .status
                .starts_with("No game has a save folder recorded"),
            "the fixture records no save folders: {}",
            state.status
        );
        assert!(state.unresolved.is_empty());
        assert!(
            state.plan.is_none(),
            "nothing is planned until it is asked for"
        );
    }

    #[test]
    fn a_save_folder_from_another_pc_is_named_and_not_applied() {
        let mut distant = game("one", "Distant");
        distant.save_path = Some("/old-pc/Documents/Saves".to_string());
        let mut silo = state_with(vec![distant]);
        std::mem::drop(silo.open_migration());
        let state = silo.migration().expect("the dialog has state");
        assert_eq!(state.unresolved.len(), 1);
        assert_eq!(state.unresolved[0].game_name, "Distant");
        assert!(state.status.starts_with("Nothing to relink: 0 folders are"));
        assert_eq!(
            silo.games()[0].save_path.as_deref(),
            Some("/old-pc/Documents/Saves"),
            "the survey does not rewrite the library"
        );
    }

    #[test]
    fn the_search_and_the_tag_filter_narrow_the_library_and_move_the_focus() {
        let mut silo = state_with(vec![
            tagged_backend("one", "First", &["Action"], false),
            tagged_backend("two", "Second", &["Puzzle"], false),
        ]);
        std::mem::drop(silo.update(Message::SearchChanged("sec".to_string())));
        assert_eq!(silo.order().len(), 1, "only the matching name survives");
        assert_eq!(silo.selected().map(|game| game.id.as_str()), Some("two"));

        std::mem::drop(silo.update(Message::SearchChanged(String::new())));
        assert_eq!(silo.order().len(), 2);
        std::mem::drop(silo.update(Message::FilterTag("Action".to_string())));
        assert_eq!(silo.order().len(), 1, "one tag chip filters by itself");
        assert_eq!(silo.filter().active(), 1, "the badge counts it");
        std::mem::drop(silo.update(Message::ClearFilters));
        assert_eq!(silo.order().len(), 2);
        assert_eq!(silo.filter().active(), 0);
    }

    #[test]
    fn escape_closes_the_filter_panel_before_anything_else() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::ToggleFilterPanel));
        assert!(silo.filter_open());
        step(&mut silo, UiAction::Back);
        assert!(!silo.filter_open());
        assert_eq!(silo.nav.mode(), crate::action::LibraryMode::Browsing);
    }

    #[test]
    fn the_scan_checklist_opens_ticked_and_a_click_takes_one_out() {
        let mut silo = settings_silo();
        let candidate = |name: &str, exe: &str| silo_core::discovery::DiscoveryCandidate {
            key: name.to_lowercase(),
            name: name.to_string(),
            exe_path: exe.to_string(),
            install_dir: String::new(),
            folder: String::new(),
        };
        silo.settings.absorb_scan(
            silo_core::discovery::DiscoveryStore::default(),
            vec![
                candidate("Tunic", "/games/Tunic/tunic.exe"),
                candidate("Braid", "/games/Braid/braid.exe"),
            ],
        );
        silo.open_scan_results();
        assert_eq!(
            silo.nav.modal().map(|state| state.modal()),
            Some(crate::navigation::Modal::ScanResults)
        );
        assert_eq!(silo.settings.selected_candidates().len(), 2, "all ticked");
        std::mem::drop(silo.update(Message::ScanToggle(0)));
        assert_eq!(
            silo.settings.selected_candidates().len(),
            1,
            "a click takes that row out of the import"
        );
    }

    #[test]
    fn creating_a_backup_asks_for_an_optional_name_first() {
        let (root, saves) = saveguard_fixture("ask-name");
        let mut silo = saveguard_state(root.clone(), &saves);
        open_saveguard_dialog(&mut silo, DockAction::Backup, &root);
        // The first choice of the Backup dialog is Create backup.
        std::mem::drop(silo.update(Message::ModalButton(0)));
        assert_eq!(
            silo.nav.modal().map(|state| state.modal()),
            Some(crate::navigation::Modal::BackupName),
            "the name is asked for before anything is written"
        );
        assert_eq!(silo.backup_name(), "");
        std::mem::drop(silo.update(Message::BackupNameChanged("Before Boss Fight".to_string())));
        assert_eq!(silo.backup_name(), "Before Boss Fight");
        assert!(
            silo.backup().is_some_and(|backup| !backup.busy),
            "typing a name writes nothing"
        );
    }

    #[test]
    fn saveguard_lists_real_archives_and_wraps_its_selection() {
        let (root, saves) = saveguard_fixture("list");
        crate::persistence::create_backup(&root, "one", &saves, Some(5), None).unwrap();
        crate::persistence::create_backup(&root, "one", &saves, Some(5), None).unwrap();

        let mut silo = saveguard_state(root.clone(), &saves);
        open_saveguard_dialog(&mut silo, DockAction::Backup, &root);

        let backup = silo.backup().expect("dialog data");
        assert_eq!(backup.snapshots.len(), 2);
        assert_eq!(backup.selected, 0);
        assert_eq!(backup.existing_files, 2);

        step(&mut silo, UiAction::NavigateLeft);
        assert_eq!(silo.backup().unwrap().selected, 1);
        step(&mut silo, UiAction::NavigateRight);
        assert_eq!(silo.backup().unwrap().selected, 0);
        // Left/right chooses an archive, so the buttons did not move.
        assert_eq!(silo.modal().unwrap().focus(), 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn restoring_requires_confirmation_and_replaces_the_save_folder() {
        let (root, saves) = saveguard_fixture("restore");
        let created =
            crate::persistence::create_backup(&root, "one", &saves, Some(5), None).unwrap();

        let mut silo = saveguard_state(root.clone(), &saves);
        open_saveguard_dialog(&mut silo, DockAction::Restore, &root);

        // "Restore selected" is the first button in the Restore dialog.
        std::mem::drop(silo.update(Message::ModalButton(0)));
        assert_eq!(modal_kind(&silo), Some(Modal::RestoreConfirmation));
        assert_eq!(silo.modal_count(), 2);

        std::fs::write(saves.join("profile.sav"), "changed").unwrap();
        // "Restore now" is the first button in the confirmation dialog.
        std::mem::drop(silo.update(Message::ModalButton(0)));
        assert!(silo.backup().unwrap().busy, "the restore is in flight");

        // Perform the same shared restore the task would, then deliver its result.
        let files =
            crate::persistence::restore_backup(&root, "one", &saves, &created.name).unwrap();
        std::mem::drop(silo.update(Message::BackupRestored {
            backup_name: created.name.clone(),
            result: Ok(files),
        }));

        assert_eq!(silo.modal_count(), 0, "both dialog levels closed");
        assert!(
            silo.notice().contains("Restored 2 files"),
            "{}",
            silo.notice()
        );
        assert_eq!(
            std::fs::read_to_string(saves.join("profile.sav")).unwrap(),
            "original"
        );
        // The pre-restore contents were kept as a safety snapshot.
        assert_eq!(
            crate::persistence::list_backups(&root, "one")
                .unwrap()
                .len(),
            2
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_save_folder_blocks_saveguard_instead_of_writing() {
        let (root, _saves) = saveguard_fixture("missing");
        let missing = root.join("not-here");
        let mut silo = saveguard_state(root.clone(), &missing);
        open_from_dock(&mut silo, DockAction::Backup);
        let overview = crate::persistence::backup_overview(&root, "one", &missing).unwrap();
        std::mem::drop(silo.update(Message::BackupsLoaded {
            game_id: "one".into(),
            result: Ok(overview),
        }));

        assert_eq!(
            silo.backup().unwrap().problem.as_deref(),
            Some(
                "The save folder recorded for this game is missing. Edit the game to point at the right folder."
            )
        );
        std::mem::drop(silo.update(Message::ModalButton(0)));
        assert!(silo.notice().contains("missing"), "{}", silo.notice());
        assert!(!silo.backup().unwrap().busy);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cancel_is_the_last_choice_and_closes_the_dialog() {
        let mut silo = library();
        open_from_dock(&mut silo, DockAction::Backup);
        let buttons = silo.modal().unwrap().modal().choices().len();
        for _ in 1..buttons {
            step(&mut silo, UiAction::NavigateDown);
        }
        assert_eq!(silo.modal().unwrap().choice(), ModalChoice::Cancel);

        step(&mut silo, UiAction::Select);
        assert_eq!(silo.modal_count(), 0);
        assert_eq!(silo.mode(), LibraryMode::Details);
    }

    #[test]
    fn an_update_check_with_nothing_newer_names_this_build() {
        let mut silo = settings_silo();
        std::mem::drop(silo.update(Message::UpdateChecked(Ok(None))));
        assert_eq!(
            silo.settings().status.as_deref(),
            Some("You are on 0.5.6."),
            "the reference reports the running version"
        );
        assert_eq!(silo.modal_count(), 0, "nothing to say, so no dialog");
    }

    #[test]
    fn a_newer_release_opens_the_prompt_and_offers_the_releases_page() {
        let mut silo = settings_silo();
        let update = silo_platform::update::UpdateInfo {
            latest: "9.9.9".to_string(),
            url: "https://github.com/antnjhn/SILO/releases".to_string(),
        };
        std::mem::drop(silo.update(Message::UpdateChecked(Ok(Some(update)))));
        assert_eq!(modal_kind(&silo), Some(Modal::UpdateAvailable));
        assert_eq!(silo.settings().update.as_ref().unwrap().latest, "9.9.9");
        assert!(!silo.settings().checking_updates);

        // Cancelling closes the prompt and opens nothing.
        step(&mut silo, UiAction::NavigateDown);
        step(&mut silo, UiAction::Select);
        assert_eq!(silo.modal_count(), 0);
    }

    #[test]
    fn a_snapshot_restore_reports_how_many_games_came_back() {
        let mut silo = settings_silo();
        silo.nav
            .push_modal(Modal::SnapshotRestore, FocusOrigin::Dock(silo.nav.dock()));
        std::mem::drop(silo.update(Message::SnapshotsListed(vec![
            silo_platform::library_snapshots::LibrarySnapshot {
                name: "library-20260101-120000.json".to_string(),
                saved_at: "2026-01-01 12:00".to_string(),
                games: 3,
            },
        ])));
        assert!(silo.settings().snapshots_loaded);
        assert_eq!(silo.settings().snapshots.len(), 1);

        std::mem::drop(silo.update(Message::SnapshotRestored(Ok(2))));
        assert_eq!(
            silo.settings().status.as_deref(),
            Some("Library restored: 2 games.")
        );
        assert_eq!(silo.modal_count(), 0, "the dialog closes on success");
    }

    #[test]
    fn a_refused_shell_call_is_reported_on_the_page() {
        let mut silo = settings_silo();
        std::mem::drop(silo.update(Message::ShellOpened(Err(
            "Only web links can be opened.".to_string(),
        ))));
        assert_eq!(
            silo.settings().error.as_deref(),
            Some("Only web links can be opened.")
        );

        std::mem::drop(silo.update(Message::ShellOpened(Ok(()))));
        assert!(silo.settings().error.is_none(), "a success clears it");
    }

    fn candidate(name: &str) -> silo_core::discovery::DiscoveryCandidate {
        silo_core::discovery::DiscoveryCandidate {
            key: name.to_lowercase(),
            name: name.to_string(),
            exe_path: format!("C:\\Games\\{name}\\{name}.exe"),
            install_dir: format!("C:\\Games\\{name}"),
            folder: "C:\\Games".to_string(),
        }
    }

    #[test]
    fn the_halo_crosses_over_four_hundred_ms() {
        let mut silo = library();
        // No wallpaper in the fixture, so the navy halo is what is showing.
        assert_eq!(silo.halo_target(), 1.0);
        silo.halo = 0.0;
        std::mem::drop(silo.update(Message::Tick));
        assert!(
            silo.halo() > 0.0,
            "the first frame moves towards the target"
        );
        assert!(silo.halo() < 1.0, "and does not arrive in one frame");
    }

    #[test]
    fn hovering_a_statistic_opens_its_preview() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::StatHover(Some(StatMetric::Playtime))));
        assert_eq!(
            silo.popover().map(|popover| popover.metric),
            Some(StatMetric::Playtime)
        );
        assert!(
            matches!(silo.popover().map(|popover| popover.days), Some(7 | 30)),
            "the range is a week, or a month when the week is empty"
        );

        std::mem::drop(silo.update(Message::StatHover(None)));
        assert!(silo.popover().is_none(), "leaving the block closes it");
    }

    #[test]
    fn the_preview_switches_between_a_week_and_a_month() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::StatHover(Some(StatMetric::Sessions))));
        std::mem::drop(silo.update(Message::StatRange(30)));
        assert_eq!(silo.popover().map(|popover| popover.days), Some(30));
        std::mem::drop(silo.update(Message::StatRange(7)));
        assert_eq!(silo.popover().map(|popover| popover.days), Some(7));
        // A nonsense value falls back to the week rather than to 0 days.
        std::mem::drop(silo.update(Message::StatRange(99)));
        assert_eq!(silo.popover().map(|popover| popover.days), Some(7));
    }

    #[test]
    fn full_stats_opens_the_page_at_the_selected_game() {
        let mut silo = library();
        std::mem::drop(silo.update(Message::StatHover(Some(StatMetric::Playtime))));
        std::mem::drop(silo.update(Message::OpenFullStats));
        assert!(silo.popover().is_none());
        assert_eq!(silo.route(), Route::Statistics);
        assert_eq!(
            silo.stats.selected_game.as_deref(),
            silo.selected().map(|game| game.id.as_str())
        );
    }

    #[test]
    fn a_scan_result_is_offered_only_while_the_library_is_free() {
        let mut silo = library();
        silo.offer_prompt(vec![candidate("Hades")]);
        assert!(silo.prompt().is_some());

        let mut busy = library();
        step(&mut busy, UiAction::NavigateRight);
        busy.nav
            .push_modal(Modal::Edit, FocusOrigin::Dock(busy.nav.dock()));
        busy.offer_prompt(vec![candidate("Hades")]);
        assert!(busy.prompt().is_none(), "a dialog owns the screen");

        let mut empty = state_with(Vec::new());
        empty.offer_prompt(vec![candidate("Hades")]);
        assert!(empty.prompt().is_none(), "the setup is asking first");
    }

    #[test]
    fn dont_add_is_remembered_and_not_now_is_not() {
        let mut silo = library();
        silo.offer_prompt(vec![candidate("Hades"), candidate("Celeste")]);
        std::mem::drop(silo.update(Message::PromptIgnore));
        assert_eq!(
            silo.settings
                .discovery
                .store
                .decisions
                .get("hades")
                .map(|decision| decision.state.as_str()),
            Some("ignored")
        );
        assert_eq!(
            silo.prompt()
                .and_then(|prompt| prompt.current().map(|c| c.name.as_str())),
            Some("Celeste"),
            "the next candidate is asked about"
        );

        std::mem::drop(silo.update(Message::PromptLater));
        assert!(silo.prompt().is_none());
        assert!(
            !silo
                .settings
                .discovery
                .store
                .decisions
                .contains_key("celeste"),
            "Not Now records nothing, so it is offered another time"
        );
    }

    #[test]
    fn the_last_answer_closes_the_prompt() {
        let mut silo = library();
        silo.offer_prompt(vec![candidate("Hades")]);
        std::mem::drop(silo.update(Message::PromptIgnore));
        assert!(silo.prompt().is_none());
    }

    #[test]
    fn escape_dismisses_the_prompt_before_anything_else() {
        let mut silo = library();
        silo.offer_prompt(vec![candidate("Hades")]);
        step(&mut silo, UiAction::Back);
        assert!(silo.prompt().is_none());
        assert_eq!(silo.route(), Route::Library, "the library is untouched");
        assert!(silo.selected().is_some());
    }

    #[test]
    fn the_startup_scan_waits_for_the_setup_and_for_folders() {
        let mut plain = library();
        let task = plain.update(Message::StartupScan);
        std::mem::drop(task);
        assert!(
            !plain.settings.discovery.scanning,
            "no folders means no scan"
        );

        let mut empty = state_with(Vec::new());
        empty
            .settings
            .discovery
            .store
            .add_folder("C:\\Games".to_string());
        std::mem::drop(empty.update(Message::StartupScan));
        assert!(
            !empty.settings.discovery.scanning,
            "the setup owns the first screen"
        );
    }

    #[test]
    fn an_empty_library_offers_the_first_run_setup_once() {
        let silo = state_with(Vec::new());
        assert!(silo.onboarding().is_some(), "the empty library asks");
        assert_eq!(
            silo.onboarding().map(|setup| setup.current()),
            Some(crate::onboarding::Step::Folders)
        );

        // A library with games never asks.
        let mut full = state_with(vec![game("one", "First")]);
        assert!(full.onboarding().is_none());

        // And an answered setup is not raised again.
        full.settings.values.onboarding_done = true;
        let task = full.absorb(LoadedLibrary {
            games: Vec::new(),
            warning: None,
            problem: None,
            missing: false,
        });
        std::mem::drop(task);
        assert!(full.onboarding().is_none());
    }

    #[test]
    fn the_setup_walks_its_four_steps_and_the_scan_comes_last() {
        use crate::onboarding::Step;
        let mut silo = state_with(Vec::new());
        std::mem::drop(silo.update(Message::Onboarding(OnboardingMessage::Next)));
        assert_eq!(
            silo.onboarding().map(|setup| setup.current()),
            Some(Step::Artwork)
        );
        std::mem::drop(silo.update(Message::Onboarding(OnboardingMessage::Next)));
        assert_eq!(
            silo.onboarding().map(|setup| setup.current()),
            Some(Step::Stores)
        );
        std::mem::drop(silo.update(Message::Onboarding(OnboardingMessage::Next)));
        assert_eq!(
            silo.onboarding().map(|setup| setup.current()),
            Some(Step::Scan)
        );
    }

    #[test]
    fn the_scan_count_lands_in_the_setup() {
        let mut silo = state_with(Vec::new());
        silo.onboarding.as_mut().unwrap().found = Some(2);
        assert_eq!(
            silo.onboarding()
                .and_then(|setup| setup.scan_line())
                .as_deref(),
            Some("Found 2 new games.")
        );
    }

    #[test]
    fn closing_the_setup_marks_it_answered() {
        let mut silo = state_with(Vec::new());
        assert!(!silo.settings.values.onboarding_done);
        std::mem::drop(silo.update(Message::Onboarding(OnboardingMessage::Close)));
        assert!(silo.onboarding().is_none());
        assert!(
            silo.settings.values.onboarding_done,
            "the answer is remembered in settings.json"
        );
    }

    #[test]
    fn escape_skips_the_setup_without_touching_the_library() {
        let mut silo = state_with(Vec::new());
        step(&mut silo, UiAction::Back);
        assert!(silo.onboarding().is_none());
        assert!(silo.settings.values.onboarding_done);
        assert_eq!(silo.route(), Route::Library);
    }

    #[test]
    fn the_setup_shows_the_same_folders_as_settings() {
        let mut silo = state_with(Vec::new());
        silo.settings
            .discovery
            .store
            .add_folder("C:\\Games".to_string());
        assert_eq!(silo.discovery_folders(), vec!["C:\\Games".to_string()]);
    }

    fn tagged_backend(id: &str, name: &str, tags: &[&str], favorite: bool) -> Game {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": name,
            "tags": tags,
            "favorite": favorite,
        }))
        .unwrap()
    }

    #[test]
    fn left_from_the_library_opens_the_category_rail() {
        let mut silo = library();
        let before = silo.selected_id();
        step(&mut silo, UiAction::NavigateLeft);
        assert!(silo.wheel().is_some(), "left is the rail's way in");
        assert_eq!(
            silo.selected_id(),
            before,
            "opening the rail does not move the game selection"
        );
    }

    #[test]
    fn c_opens_the_category_rail_and_it_starts_on_the_current_filter() {
        let mut silo = library();
        step(&mut silo, UiAction::OpenCategories);
        let wheel = silo.wheel().expect("the rail is up");
        assert_eq!(wheel.index(), 0);
        assert!(!wheel.animating());
    }

    #[test]
    fn the_rail_moves_one_entry_at_a_time_and_stops_at_the_ends() {
        let mut silo = library();
        step(&mut silo, UiAction::OpenCategories);
        std::mem::drop(silo.update(Message::WheelStep(2)));
        assert_eq!(silo.wheel().map(|wheel| wheel.index()), Some(2));
        std::mem::drop(silo.update(Message::WheelStep(-9)));
        assert_eq!(silo.wheel().map(|wheel| wheel.index()), Some(0));
        std::mem::drop(silo.update(Message::WheelStep(9)));
        assert_eq!(
            silo.wheel().map(|wheel| wheel.index()),
            Some(silo.categories().len() - 1),
            "the last entry, never wrapped"
        );
    }

    #[test]
    fn choosing_a_tag_filters_the_library_and_moves_the_focus() {
        let games = vec![
            tagged_backend("one", "First", &["Action"], false),
            tagged_backend("two", "Second", &["Puzzle"], false),
        ];
        let mut silo = state_with(games);
        let categories = silo.categories();
        let tag = categories
            .iter()
            .position(|category| *category == crate::categories::Category::Tag("Puzzle".into()))
            .expect("Puzzle is offered");
        silo.focus = Some(0);
        std::mem::drop(silo.update(Message::CategoryPicked(tag)));
        assert_eq!(
            silo.category(),
            &crate::categories::Category::Tag("Puzzle".into())
        );
        assert!(silo.wheel().is_none(), "choosing closes the rail");
        assert_eq!(
            silo.order(),
            vec![1],
            "only the game in the category is left"
        );
        assert_eq!(silo.selected().map(|game| game.id.as_str()), Some("two"));
    }

    #[test]
    fn a_category_with_no_games_shows_an_empty_library() {
        let mut silo = library();
        let categories = silo.categories();
        // Tags are absent, so only the three fixed entries exist; Favorites has
        // nothing in it because no fixture game is a favourite.
        let favorites = categories
            .iter()
            .position(|category| *category == crate::categories::Category::Favorites)
            .expect("Favorites is always offered");
        std::mem::drop(silo.update(Message::CategoryPicked(favorites)));
        assert!(silo.order().is_empty());
        assert!(silo.selected().is_none(), "nothing can stay selected");
    }

    #[test]
    fn escape_closes_the_rail_without_changing_the_library() {
        let mut silo = library();
        step(&mut silo, UiAction::OpenCategories);
        std::mem::drop(silo.update(Message::WheelCancel));
        assert!(silo.wheel().is_none());
        assert_eq!(silo.category(), &crate::categories::Category::AllGames);
        assert_eq!(silo.order().len(), 3);
    }

    #[test]
    fn the_rail_is_not_opened_over_a_dialog_or_from_the_details_page() {
        let mut silo = library();
        step(&mut silo, UiAction::NavigateRight);
        assert_eq!(silo.mode(), LibraryMode::Details);
        step(&mut silo, UiAction::OpenCategories);
        assert!(silo.wheel().is_none(), "details is not the browsing layer");

        step(&mut silo, UiAction::Back);
        step(&mut silo, UiAction::OpenSettings);
        step(&mut silo, UiAction::OpenCategories);
        assert!(silo.wheel().is_none(), "settings is not the library");
    }

    #[test]
    fn the_backup_manager_row_opens_the_whole_library_dialog() {
        use crate::settings::Row;
        let mut silo = settings_silo();
        std::mem::drop(silo.update(Message::OpenSettings));
        let index = silo
            .settings()
            .rows()
            .iter()
            .position(|row| *row == Row::BackupManager)
            .expect("the Backup Manager row is on the page");
        std::mem::drop(silo.update(Message::Settings(
            crate::settings::SettingsMessage::ActivateRow(index),
        )));
        assert!(silo.nav.is_modal_open());
        assert_eq!(
            silo.nav.modal().map(|state| state.modal()),
            Some(crate::navigation::Modal::BackupManager)
        );
        assert!(silo.manager().is_some(), "its list is being read");
        assert_eq!(
            silo.nav.modal().map(|state| state.choice()),
            Some(crate::navigation::ModalChoice::VerifyBackups),
            "the first choice is Verify backups"
        );
    }

    #[test]
    fn the_backup_manager_groups_archives_by_game_newest_first() {
        use silo_platform::backup_manager::BackupSummary;
        let summary = |game_id: &str, name: &str, timestamp: &str| BackupSummary {
            game_id: game_id.into(),
            game_name: if game_id == "one" { "Hades" } else { "Celeste" }.into(),
            name: name.into(),
            timestamp: timestamp.into(),
            size_bytes: 2048,
            is_auto: true,
            custom_name: None,
        };
        let state = BackupManagerState {
            backups: vec![
                summary("one", "auto_20260102_120000.zip", "2026-01-02 12:00:00"),
                summary("two", "auto_20260103_120000.zip", "2026-01-03 12:00:00"),
                summary("one", "auto_20260101_120000.zip", "2026-01-01 12:00:00"),
            ],
            loaded: true,
            ..BackupManagerState::default()
        };
        let groups = state.groups();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].0, "one");
        assert_eq!(groups[0].1, "Hades");
        assert_eq!(groups[0].2.len(), 2);
        assert_eq!(groups[1].0, "two");
    }

    #[test]
    fn a_failed_delete_leaves_its_reason_in_the_manager() {
        let mut silo = settings_silo();
        silo.manager = Some(BackupManagerState {
            loaded: true,
            ..BackupManagerState::default()
        });
        std::mem::drop(silo.update(Message::BackupManagerChanged(Err(
            "That backup is no longer there.".to_string(),
        ))));
        assert_eq!(
            silo.manager().and_then(|state| state.status.as_deref()),
            Some("That backup is no longer there.")
        );
    }

    #[test]
    fn a_store_row_starts_an_import_and_says_which_library_it_is_reading() {
        use crate::settings::Row;
        let mut silo = settings_silo();
        std::mem::drop(silo.update(Message::OpenSettings));
        let index = silo
            .settings()
            .rows()
            .iter()
            .position(|row| *row == Row::StoreSteam)
            .expect("the Steam row is on the page");
        std::mem::drop(silo.update(Message::Settings(
            crate::settings::SettingsMessage::ActivateRow(index),
        )));
        assert_eq!(
            silo.settings().status.as_deref(),
            Some("Looking through your Steam library…")
        );
        assert_eq!(
            silo.settings().importing_store,
            Some(silo_platform::stores::Store::Steam)
        );
    }

    #[test]
    fn a_second_store_press_while_one_is_importing_is_ignored() {
        use crate::settings::Row;
        let mut silo = settings_silo();
        std::mem::drop(silo.update(Message::OpenSettings));
        silo.settings.importing_store = Some(silo_platform::stores::Store::Gog);
        let index = silo
            .settings()
            .rows()
            .iter()
            .position(|row| *row == Row::StoreEpic)
            .expect("the Epic row is on the page");
        std::mem::drop(silo.update(Message::Settings(
            crate::settings::SettingsMessage::ActivateRow(index),
        )));
        assert_eq!(
            silo.settings().importing_store,
            Some(silo_platform::stores::Store::Gog),
            "the running import is not replaced"
        );
    }

    #[test]
    fn a_store_import_reports_its_result_and_stops_running() {
        use crate::settings::Row;
        let mut silo = settings_silo();
        std::mem::drop(silo.update(Message::OpenSettings));
        silo.settings.importing_store = Some(silo_platform::stores::Store::Gog);
        let outcome = crate::storeimport::Outcome {
            store: silo_platform::stores::Store::Gog,
            found: 2,
            added: 0,
            already: 2,
            failed: 0,
        };
        std::mem::drop(silo.update(Message::StoreImported(outcome)));
        assert_eq!(
            silo.settings().status.as_deref(),
            Some("Every game in your GOG library is already here.")
        );
        assert!(silo.settings().importing_store.is_none());
        let _ = Row::StoreSteam;
    }

    #[test]
    fn the_snapshot_list_clamps_its_selection() {
        let mut silo = settings_silo();
        let snapshot = |index: usize| silo_platform::library_snapshots::LibrarySnapshot {
            name: format!("library-2026010{index}-120000.json"),
            saved_at: format!("2026-01-0{index} 12:00"),
            games: 1,
        };
        std::mem::drop(silo.update(Message::SnapshotsListed(vec![snapshot(1), snapshot(2)])));
        silo.settings.step_snapshot(-1);
        assert_eq!(silo.settings.snapshot, 0, "never before the first");
        silo.settings.step_snapshot(5);
        assert_eq!(silo.settings.snapshot, 1, "never past the last");
        assert_eq!(
            silo.settings.selected_snapshot().map(|item| item.games),
            Some(1)
        );
    }
}
