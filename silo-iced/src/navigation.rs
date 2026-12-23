//! Centralised navigation state: route, layer, focus and the modal stack.
//!
//! Everything the interface can focus lives in exactly one of these places, so
//! "where am I?" has a single answer:
//!
//! ```text
//! Route::Library
//!   LibraryMode::Browsing  -> focus: the game rail
//!   LibraryMode::Details   -> focus: the dock
//! Modal stack (topmost)    -> focus: one button inside that modal
//! ```
//!
//! The modal stack owns focus while it is non-empty: [`Navigation::funded`]
//! navigation cannot reach the library, and closing the top modal restores the
//! focus that opened it. There is no separate controller focus and no second set
//! of navigation rules to keep in sync.

use crate::action::LibraryMode;
use crate::game_actions::DockAction;

/// The top-level destination. `Library`, `Statistics` and `Settings` are full
/// pages: only one is visible at a time, and Back returns from either of the
/// latter to the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Route {
    #[default]
    Library,
    Statistics,
    Settings,
    /// The reference's Add game page: the same shell as Statistics and
    /// Settings, with its own draft.
    AddGame,
}

/// A dialog that sits above whatever is underneath it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modal {
    Edit,
    Restore,
    Backup,
    /// `#backup-name-overlay`: an optional name for the backup about to be
    /// written. Nested inside [`Modal::Backup`].
    BackupName,
    /// `#scan-results-overlay`: the checklist of games a folder scan found.
    ScanResults,
    /// `#migrate-overlay`: set up games from another PC.
    Migration,
    /// `#online-art-overlay`: the SteamGridDB art browser.
    OnlineArt,
    /// The whole-library ZIP export.
    ExportLibrary,
    /// Reviewing and importing a whole-library ZIP.
    ImportLibrary,
    /// Nested inside Backup/Restore: the explicit confirmation before files
    /// in the live save folder are replaced.
    RestoreConfirmation,
    /// Offered after a completed hold-to-delete gesture.
    DeleteOptions,
    /// Nested inside [`Modal::DeleteOptions`]: choose the shipped uninstaller.
    Uninstall,
    /// Nested inside [`Modal::DeleteOptions`]: forget the record, keep the files.
    RemoveConfirmation,
    /// Nested inside [`Modal::Uninstall`]: the second, explicit confirmation
    /// before an external process is started.
    UninstallConfirmation,
    /// Nested inside [`Modal::DeleteOptions`]: the second, explicit confirmation
    /// before the installation folder is deleted.
    DeleteConfirmation,
    /// Shown on a window-close request when the stored policy is "ask every
    /// time". Choosing minimise keeps SILO running; Exit closes it.
    CloseConfirmation,
    /// Power menu opened from the top navigation bar: Sleep, Shut down, or Quit.
    PowerMenu,
    /// Advanced → Library snapshots: pick one of the hourly copies to put back.
    SnapshotRestore,
    /// Advanced → Check for Updates found a newer release.
    UpdateAvailable,
    /// Advanced → Backup Manager: every SaveGuard archive in the library.
    BackupManager,
}

impl Modal {
    pub fn title(self) -> &'static str {
        match self {
            Modal::Edit => "Edit game",
            Modal::Restore => "Restore a backup",
            Modal::Backup => "Back up saves",
            Modal::BackupName => "Name your backup",
            Modal::ScanResults => "Scan results",
            Modal::Migration => "Set up games from another PC",
            Modal::OnlineArt => "Find art",
            Modal::ExportLibrary => "Export library",
            Modal::ImportLibrary => "Import a library",
            Modal::RestoreConfirmation => "Confirm restore",
            Modal::DeleteOptions => "Remove game",
            Modal::Uninstall => "Run the game's uninstaller",
            Modal::RemoveConfirmation => "Remove from SILO",
            Modal::UninstallConfirmation => "Confirm uninstaller",
            Modal::DeleteConfirmation => "Delete game folder",
            Modal::CloseConfirmation => "Close SILO?",
            Modal::PowerMenu => "Power",
            Modal::SnapshotRestore => "Restore library",
            Modal::UpdateAvailable => "Update available",
            Modal::BackupManager => "Backup manager",
        }
    }

    /// The one-line explanation shown under the title. Game-specific values are
    /// added by the view, which is the only place that knows the selection.
    pub fn description(self) -> &'static str {
        match self {
            Modal::Edit => {
                "Change the stored details for this game. Save writes through the shared \
                 library store; nothing is changed on disk until it confirms."
            }
            Modal::Restore => {
                "SaveGuard keeps snapshots of this game's save folder. Choose one and the \
                 files it holds replace the save folder after a second confirmation."
            }
            Modal::Backup => {
                "A backup captures the current save folder as a zip archive. Creating one \
                 writes only inside SILO's backup directory."
            }
            Modal::BackupName => "Optional. Leave blank to use the timestamp.",
            Modal::ScanResults => "Select the games you want to add.",
            // `#online-art-sub`'s logo line. The view picks the slot's line
            // (logo or wallpaper) from the picker that was opened.
            Modal::OnlineArt => "Search a game, then pick its logo.",
            Modal::Migration => {
                "This library was recorded on another machine, so its save folders still point \n                 at paths that do not exist here. Nothing is moved or deleted — each step only \n                 points a game at where its saves live on this PC."
            }
            Modal::ExportLibrary => {
                "Export every game, its SaveGuard backups and artwork as one ZIP. The \
                 archive is verified before it is written to the destination."
            }
            Modal::ImportLibrary => {
                "Inspect a SILO library ZIP before importing it. Nothing in the live \
                 library changes until the archive is validated and you confirm."
            }
            Modal::RestoreConfirmation => {
                "Restoring replaces the live save folder. Its current files are snapshotted \
                 first, and nothing is written until you confirm."
            }
            Modal::DeleteOptions => {
                "Choose what happens to this game. Nothing happens until you pick an option \
                 and confirm that option separately."
            }
            Modal::Uninstall => {
                "SILO found these uninstallers inside the game's own folder. Review the one \
                 that will run; SILO starts it directly and passes no arguments."
            }
            Modal::RemoveConfirmation => {
                "Removes the library entry only. The installed files, artwork and SaveGuard \
                 backups are left exactly as they are."
            }
            Modal::UninstallConfirmation => {
                "SILO starts the reviewed uninstaller and reports its exit code. The \
                 uninstaller, not SILO, decides which files it removes."
            }
            Modal::DeleteConfirmation => {
                "This permanently deletes the installation folder shown below. SILO's \
                 SaveGuard backups are kept, and nothing outside the folder is touched."
            }
            Modal::CloseConfirmation => {
                "Your settings are saved. Minimising keeps SILO and its session tracking \
                 running in the background; exiting closes it completely."
            }
            Modal::PowerMenu => "Choose what you would like to do.",
            Modal::SnapshotRestore => {
                "SILO keeps the ten newest hourly copies of your library, so a bad import \
                 or a broken edit can be undone. The library you have now is saved first."
            }
            Modal::UpdateAvailable => {
                "A newer version of SILO has been published. The download page opens in \
                 your browser; nothing is installed from here."
            }
            Modal::BackupManager => "All save backups across your library.",
        }
    }

    /// The buttons of the dialog, top to bottom. The last one is always the way
    /// out.
    pub fn choices(self) -> &'static [ModalChoice] {
        match self {
            Modal::Edit => &[ModalChoice::SaveChanges, ModalChoice::Cancel],
            Modal::Restore => &[ModalChoice::RestoreSelected, ModalChoice::Cancel],
            Modal::Backup => &[
                ModalChoice::CreateBackup,
                ModalChoice::RestoreSelected,
                ModalChoice::Cancel,
            ],
            Modal::BackupName => &[ModalChoice::ConfirmBackup, ModalChoice::Cancel],
            Modal::ScanResults => &[ModalChoice::AddScanned, ModalChoice::Cancel],
            Modal::Migration => &[ModalChoice::CloseMigration],
            // `#online-art-footer`: Cancel, then Use this logo.
            Modal::OnlineArt => &[ModalChoice::CloseOnlineArt, ModalChoice::UseThisLogo],
            Modal::ExportLibrary => &[ModalChoice::WriteArchive, ModalChoice::Cancel],
            Modal::ImportLibrary => &[
                ModalChoice::InspectImport,
                ModalChoice::ImportLibrary,
                ModalChoice::Cancel,
            ],
            Modal::RestoreConfirmation => &[ModalChoice::RestoreNow, ModalChoice::Cancel],
            Modal::DeleteOptions => &[
                ModalChoice::RemoveFromLibrary,
                ModalChoice::Uninstall,
                ModalChoice::DeleteInstallation,
                ModalChoice::Cancel,
            ],
            Modal::Uninstall => &[ModalChoice::RunSelectedUninstaller, ModalChoice::Cancel],
            Modal::RemoveConfirmation => &[ModalChoice::RemoveFromLibrary, ModalChoice::Cancel],
            Modal::UninstallConfirmation => &[ModalChoice::RunUninstaller, ModalChoice::Cancel],
            Modal::DeleteConfirmation => &[ModalChoice::DeletePermanently, ModalChoice::Cancel],
            Modal::CloseConfirmation => &[
                ModalChoice::MinimiseToTray,
                ModalChoice::ExitApplication,
                ModalChoice::Cancel,
            ],
            Modal::PowerMenu => &[
                ModalChoice::PowerSleep,
                ModalChoice::PowerShutdown,
                ModalChoice::PowerQuit,
                ModalChoice::Cancel,
            ],
            Modal::SnapshotRestore => &[ModalChoice::RestoreSnapshot, ModalChoice::Cancel],
            Modal::UpdateAvailable => &[ModalChoice::OpenReleases, ModalChoice::Cancel],
            Modal::BackupManager => &[ModalChoice::VerifyBackups, ModalChoice::CloseManager],
        }
    }

    /// The dialog a dock button opens, if it opens one.
    pub fn from_dock(action: DockAction) -> Option<Self> {
        match action {
            DockAction::Edit => Some(Modal::Edit),
            DockAction::Restore => Some(Modal::Restore),
            DockAction::Backup => Some(Modal::Backup),
            // The X opens the same removal options the hold gesture does.
            DockAction::Delete => Some(Modal::DeleteOptions),
            DockAction::Launch | DockAction::Favourite => None,
        }
    }
}

/// A button inside a dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalChoice {
    SaveChanges,
    RestoreSelected,
    RestoreNow,
    CreateBackup,
    /// Writes the backup with the name typed in [`Modal::BackupName`].
    ConfirmBackup,
    /// Adds the ticked rows of [`Modal::ScanResults`] to the library.
    AddScanned,
    /// `#btn-migrate-close`.
    CloseMigration,
    /// `#btn-online-art-cancel`.
    CloseOnlineArt,
    /// `#btn-art-apply`: fills the form's artwork slot with the chosen art.
    UseThisLogo,
    WriteArchive,
    InspectImport,
    ImportLibrary,
    RemoveFromLibrary,
    Uninstall,
    DeleteInstallation,
    RunSelectedUninstaller,
    RunUninstaller,
    DeletePermanently,
    MinimiseToTray,
    ExitApplication,
    PowerSleep,
    PowerShutdown,
    PowerQuit,
    RestoreSnapshot,
    OpenReleases,
    VerifyBackups,
    CloseManager,
    Cancel,
}

impl ModalChoice {
    pub fn label(self) -> &'static str {
        match self {
            ModalChoice::SaveChanges => "Save changes",
            ModalChoice::RestoreSelected => "Restore selected backup",
            ModalChoice::RestoreNow => "Restore now",
            ModalChoice::CreateBackup => "Create backup",
            ModalChoice::ConfirmBackup => "Backup",
            ModalChoice::AddScanned => "Add selected",
            ModalChoice::CloseMigration => "Close",
            ModalChoice::CloseOnlineArt => "Cancel",
            // The view shows "Use this wallpaper" when the overlay was opened
            // from the Background wallpaper group.
            ModalChoice::UseThisLogo => "Use this logo",
            ModalChoice::WriteArchive => "Write archive",
            ModalChoice::InspectImport => "Inspect archive",
            ModalChoice::ImportLibrary => "Import library",
            ModalChoice::RemoveFromLibrary => "Remove from SILO",
            ModalChoice::Uninstall => "Run the uninstaller",
            ModalChoice::DeleteInstallation => "Delete game folder",
            ModalChoice::RunSelectedUninstaller => "Run selected uninstaller",
            ModalChoice::RunUninstaller => "Run uninstaller",
            ModalChoice::DeletePermanently => "Delete permanently",
            ModalChoice::MinimiseToTray => "Minimise SILO",
            ModalChoice::RestoreSnapshot => "Restore selected snapshot",
            ModalChoice::OpenReleases => "Open the releases page",
            ModalChoice::VerifyBackups => "Verify backups",
            ModalChoice::CloseManager => "Close",
            ModalChoice::ExitApplication => "Exit SILO",
            ModalChoice::PowerSleep => "Sleep",
            ModalChoice::PowerShutdown => "Shut down",
            ModalChoice::PowerQuit => "Quit SILO",
            ModalChoice::Cancel => "Cancel",
        }
    }

    /// Destructive choices stay behind a second confirmation.
    pub fn is_destructive(self) -> bool {
        matches!(
            self,
            ModalChoice::RemoveFromLibrary
                | ModalChoice::Uninstall
                | ModalChoice::DeleteInstallation
                | ModalChoice::RunUninstaller
                | ModalChoice::DeletePermanently
        )
    }

    /// Cancelling is the only choice that needs no service.
    pub fn is_cancel(self) -> bool {
        matches!(self, ModalChoice::Cancel | ModalChoice::CloseManager)
    }
}

/// Where focus was before the current modal opened. This is the whole record of
/// "previous focus": it is stored per modal, so a nested stack restores level by
/// level instead of guessing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusOrigin {
    /// A dock button opened the modal.
    Dock(DockAction),
    /// A button inside the modal underneath opened this one.
    ModalButton(usize),
}

/// What the interface is focusing right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusTarget {
    /// The library itself: arrows walk the rail or the dock, per mode.
    Library,
    /// A dock button, while details are shown.
    Dock(DockAction),
    /// A dialog button, addressed by depth in the modal stack.
    Modal { depth: usize, button: usize },
}

/// One entry in the modal stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModalState {
    modal: Modal,
    focus: usize,
    origin: FocusOrigin,
}

impl ModalState {
    pub fn modal(&self) -> Modal {
        self.modal
    }

    pub fn focus(&self) -> usize {
        self.focus
    }

    pub fn origin(&self) -> FocusOrigin {
        self.origin
    }

    pub fn choice(&self) -> ModalChoice {
        let choices = self.modal.choices();
        choices[self.focus.min(choices.len() - 1)]
    }
}

/// The navigation state machine.
#[derive(Debug, Clone)]
pub struct Navigation {
    route: Route,
    mode: LibraryMode,
    dock: DockAction,
    /// Whether the dock's accent fill is shown. The reference enters details
    /// with no dock button focused (`openDetails` only clears the indicator),
    /// and shows the fill once `focusDock` runs, so the resting dock is dark.
    dock_focused: bool,
    modals: Vec<ModalState>,
}

impl Default for Navigation {
    fn default() -> Self {
        Self::new()
    }
}

impl Navigation {
    pub fn new() -> Self {
        Self {
            route: Route::Library,
            mode: LibraryMode::Browsing,
            dock: DockAction::Launch,
            dock_focused: false,
            modals: Vec::new(),
        }
    }

    pub fn route(&self) -> Route {
        self.route
    }

    pub fn mode(&self) -> LibraryMode {
        self.mode
    }

    pub fn dock(&self) -> DockAction {
        self.dock
    }

    /// Whether the dock draws its accent fill on the focused button.
    pub fn dock_focused(&self) -> bool {
        self.dock_focused
    }

    /// Position of the focused dock button, for the existing view code.
    pub fn dock_index(&self) -> usize {
        DockAction::ALL
            .iter()
            .position(|action| *action == self.dock)
            .unwrap_or(0)
    }

    pub fn modals(&self) -> &[ModalState] {
        &self.modals
    }

    pub fn modal(&self) -> Option<&ModalState> {
        self.modals.last()
    }

    pub fn is_modal_open(&self) -> bool {
        !self.modals.is_empty()
    }

    /// The single answer to "what has focus?".
    pub fn focus(&self) -> FocusTarget {
        match self.modals.last() {
            Some(state) => FocusTarget::Modal {
                depth: self.modals.len() - 1,
                button: state.focus,
            },
            None => match self.mode {
                LibraryMode::Browsing => FocusTarget::Library,
                LibraryMode::Details => FocusTarget::Dock(self.dock),
            },
        }
    }

    /// The control that opened the topmost modal, if that control is reachable
    /// without leaving the stack.
    pub fn previous_focus(&self) -> Option<FocusTarget> {
        let state = self.modals.last()?;
        Some(match state.origin {
            FocusOrigin::Dock(action) => FocusTarget::Dock(action),
            FocusOrigin::ModalButton(button) => FocusTarget::Modal {
                depth: self.modals.len().saturating_sub(2),
                button,
            },
        })
    }

    pub fn enter_details(&mut self) {
        if self.mode == LibraryMode::Browsing {
            self.dock = DockAction::Launch;
            self.dock_focused = false;
        }
        self.mode = LibraryMode::Details;
    }

    pub fn leave_details(&mut self) {
        self.mode = LibraryMode::Browsing;
        self.dock_focused = false;
    }

    pub fn go_route(&mut self, route: Route) {
        self.route = route;
    }

    /// Move the dock focus, wrapping. Used by arrows and by clicking.
    pub fn step_dock(&mut self, delta: isize) {
        let len = DockAction::ALL.len() as isize;
        let index = (self.dock_index() as isize + delta).rem_euclid(len);
        self.dock = DockAction::ALL[index as usize];
        self.dock_focused = true;
    }

    pub fn focus_dock(&mut self, action: DockAction) {
        self.dock = action;
        self.dock_focused = true;
    }

    /// Push a dialog.
    ///
    /// Opening from the dock replaces any open dialog (the dock is not reachable
    /// while one is open); opening from inside a dialog nests. Focus starts on
    /// the first choice, which is the primary action.
    pub fn push_modal(&mut self, modal: Modal, origin: FocusOrigin) {
        if matches!(origin, FocusOrigin::Dock(_)) && !self.modals.is_empty() {
            self.modals.clear();
        }
        self.modals.push(ModalState {
            modal,
            focus: 0,
            origin,
        });
    }

    /// Close the topmost dialog only.
    ///
    /// Returns the origin when the stack is now empty, so the caller can restore
    /// the dock focus with knowledge of which actions are currently available. A
    /// nested close restores the button inside the dialog underneath instead.
    pub fn close_modal(&mut self) -> Option<FocusOrigin> {
        let closed = self.modals.pop()?;
        match self.modals.last_mut() {
            Some(parent) => {
                if let FocusOrigin::ModalButton(button) = closed.origin {
                    parent.focus = button.min(parent.modal.choices().len() - 1);
                }
                None
            }
            None => Some(closed.origin),
        }
    }

    /// Move focus inside the topmost dialog.
    pub fn step_modal(&mut self, delta: isize) {
        let Some(state) = self.modals.last_mut() else {
            return;
        };
        let len = state.modal.choices().len() as isize;
        state.focus = (state.focus as isize + delta).rem_euclid(len) as usize;
    }

    pub fn modal_choice(&self) -> Option<ModalChoice> {
        self.modal().map(ModalState::choice)
    }

    pub fn set_modal_focus(&mut self, button: usize) {
        if let Some(state) = self.modals.last_mut() {
            state.focus = button.min(state.modal.choices().len() - 1);
        }
    }

    /// Discard everything: a freshly loaded library starts at the top.
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modal(modal: Modal) -> Navigation {
        let mut nav = Navigation::new();
        nav.enter_details();
        nav.focus_dock(DockAction::Backup);
        nav.push_modal(modal, FocusOrigin::Dock(DockAction::Backup));
        nav
    }

    #[test]
    fn a_new_navigation_focuses_the_library() {
        let nav = Navigation::new();
        assert_eq!(nav.route(), Route::Library);
        assert_eq!(nav.mode(), LibraryMode::Browsing);
        assert_eq!(nav.focus(), FocusTarget::Library);
        assert!(!nav.is_modal_open());
    }

    #[test]
    fn entering_details_clears_the_dock_fill_until_the_cursor_moves() {
        let mut nav = Navigation::new();
        nav.enter_details();
        assert_eq!(nav.dock(), DockAction::Launch);
        assert!(!nav.dock_focused(), "no accent fill at rest");

        nav.step_dock(2);
        assert!(nav.dock_focused(), "moving the cursor shows the fill");

        nav.leave_details();
        nav.enter_details();
        assert!(!nav.dock_focused(), "a fresh details view is dark again");

        nav.focus_dock(DockAction::Backup);
        assert!(
            nav.dock_focused(),
            "a click or a restored focus shows the fill"
        );
    }

    #[test]
    fn details_focus_the_dock_and_entering_resets_it() {
        let mut nav = Navigation::new();
        nav.step_dock(2);
        nav.leave_details();
        nav.enter_details();

        assert_eq!(nav.focus(), FocusTarget::Dock(DockAction::Launch));
        assert_eq!(nav.dock_index(), 0);
    }

    #[test]
    fn opening_a_modal_records_the_button_that_opened_it() {
        let nav = modal(Modal::Backup);
        assert_eq!(
            nav.focus(),
            FocusTarget::Modal {
                depth: 0,
                button: 0
            }
        );
        assert_eq!(
            nav.previous_focus(),
            Some(FocusTarget::Dock(DockAction::Backup))
        );
    }

    #[test]
    fn closing_a_modal_returns_the_origin_and_restores_nothing_else() {
        let mut nav = modal(Modal::Backup);
        assert_eq!(
            nav.close_modal(),
            Some(FocusOrigin::Dock(DockAction::Backup))
        );
        assert!(!nav.is_modal_open());
        assert_eq!(nav.mode(), LibraryMode::Details);
        assert_eq!(nav.dock(), DockAction::Backup);
    }

    #[test]
    fn a_nested_modal_restores_the_button_that_opened_it() {
        let mut nav = modal(Modal::DeleteOptions);
        nav.step_modal(1); // Uninstall
        nav.push_modal(Modal::DeleteConfirmation, FocusOrigin::ModalButton(1));

        assert_eq!(nav.modals().len(), 2);
        assert_eq!(
            nav.previous_focus(),
            Some(FocusTarget::Modal {
                depth: 0,
                button: 1
            })
        );

        assert_eq!(nav.close_modal(), None, "only the top modal closes");
        assert_eq!(nav.modals().len(), 1);
        assert_eq!(nav.modal().unwrap().focus(), 1);
        assert_eq!(nav.modal().unwrap().modal(), Modal::DeleteOptions);
    }

    #[test]
    fn modal_focus_wraps_within_the_dialog() {
        let mut nav = modal(Modal::Edit);
        let len = Modal::Edit.choices().len() as isize;
        for _ in 0..len {
            nav.step_modal(1);
        }
        assert_eq!(nav.modal().unwrap().focus(), 0, "wraps");

        nav.step_modal(-1);
        assert_eq!(nav.modal().unwrap().focus(), len as usize - 1);
    }

    #[test]
    fn closing_a_nested_modal_never_pops_more_than_one_level() {
        let mut nav = modal(Modal::DeleteOptions);
        nav.push_modal(Modal::DeleteConfirmation, FocusOrigin::ModalButton(0));
        nav.close_modal();
        assert_eq!(nav.modals().len(), 1);
        nav.close_modal();
        assert_eq!(nav.modals().len(), 0);
    }

    #[test]
    fn opening_from_the_dock_replaces_a_stale_stack() {
        let mut nav = modal(Modal::Edit);
        nav.push_modal(Modal::Backup, FocusOrigin::Dock(DockAction::Backup));
        assert_eq!(nav.modals().len(), 1);
        assert_eq!(nav.modal().unwrap().modal(), Modal::Backup);
    }

    #[test]
    fn the_choices_of_each_modal_end_with_cancel() {
        for modal in [
            Modal::Edit,
            Modal::Restore,
            Modal::Backup,
            Modal::DeleteOptions,
            Modal::Uninstall,
            Modal::RemoveConfirmation,
            Modal::UninstallConfirmation,
            Modal::DeleteConfirmation,
            Modal::ExportLibrary,
            Modal::ImportLibrary,
        ] {
            let choices = modal.choices();
            assert_eq!(choices.last(), Some(&ModalChoice::Cancel), "{modal:?}");
            assert!(!choices.is_empty());
        }
    }

    #[test]
    fn destructive_choices_are_the_ones_that_need_a_second_step() {
        assert!(ModalChoice::RemoveFromLibrary.is_destructive());
        assert!(ModalChoice::Uninstall.is_destructive());
        assert!(ModalChoice::DeletePermanently.is_destructive());
        assert!(!ModalChoice::Cancel.is_destructive());
        assert!(!ModalChoice::CreateBackup.is_destructive());
    }

    #[test]
    fn a_choice_index_beyond_the_list_is_clamped_not_panicking() {
        let mut nav = modal(Modal::Edit);
        nav.set_modal_focus(99);
        assert_eq!(nav.modal().unwrap().focus(), 1);
        assert_eq!(nav.modal_choice(), Some(ModalChoice::Cancel));
    }
}
