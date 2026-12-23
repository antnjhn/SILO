//! SILO's navigation state machine.
//!
//! One selection, one focus, one page. The vertical rail, the top navigation and
//! the action dock are three views of this single state: they never keep a
//! focus of their own, so the keyboard and the controller can never disagree
//! about what is highlighted.
//!
//! Focus is where the directional input goes:
//!
//! * [`Focus::Rail`] — up/down walk the library, right (or A) steps into the
//!   selected game, and `Back` is inert because there is nowhere above it.
//! * [`Focus::TopNav`] — the bar is the cursor's owner; A opens the highlighted
//!   destination and B (or up) drops back to the rail.
//! * [`Focus::Dock`] — left/right move between the six actions, A activates,
//!   B closes the details layer and returns to the rail.
//!
//! The page outlives focus: Statistics, Add Game and Settings are real
//! destinations, so stepping into one hides the rail but keeps the selected
//! game, and coming back restores exactly it.
//!
//! This type holds no Slint type, so every rule below is testable without a
//! window.

use silo_core::game::Game;

use crate::input::Action;

/// The dock's six actions, in visual order.
pub const DOCK_COUNT: usize = 6;

/// The top bar's four destinations, in visual order.
pub const NAV_COUNT: usize = 4;

/// How many games either side of the selection the rail materialises.
///
/// The rest of the library exists in [`App`] but never reaches the scene: on a
/// library of hundreds of games only thirteen logos are ever decoded, and the
/// ones past the window are far enough out to be invisible anyway.
pub const RAIL_WINDOW: usize = 6;

/// What the caller has to re-render after an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Nothing visible changed.
    None,
    /// Focus, details or the status line changed.
    View,
    /// A different game is selected, so artwork and stats must be reloaded.
    Selection,
    /// A different page is showing, so the rail and the panels must be swapped.
    Page,
}

/// Where the directional input currently goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Rail,
    TopNav,
    Dock,
}

/// A top-level destination. Only [`Page::Home`] has a screen behind it; the
/// other three are honest placeholders until those screens are migrated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Home,
    Statistics,
    AddGame,
    Settings,
}

impl Page {
    /// The page a top-bar item opens. Anything unexpected is Home.
    pub fn from_nav(index: usize) -> Self {
        match index {
            1 => Page::Statistics,
            2 => Page::AddGame,
            3 => Page::Settings,
            _ => Page::Home,
        }
    }

    /// The page's top-bar index, which is also the index the scene renders.
    pub fn index(self) -> i32 {
        match self {
            Page::Home => 0,
            Page::Statistics => 1,
            Page::AddGame => 2,
            Page::Settings => 3,
        }
    }

    pub fn is_home(self) -> bool {
        self == Page::Home
    }
}

pub struct App {
    games: Vec<Game>,
    selected: usize,
    /// Whether the details layer (statistics + dock) is open.
    pub details: bool,
    /// Focused dock action, 0–5.
    pub dock: usize,
    /// Focused top-bar item, 0–3.
    pub nav: usize,
    /// Where the directional input goes.
    pub focus: Focus,
    /// The destination on screen.
    pub page: Page,
    /// The line under the dock: the last thing the user asked for.
    pub notice: String,
    /// A library-level problem worth showing (a recovered backup, bad JSON).
    pub warning: Option<String>,
}

impl App {
    pub fn new(games: Vec<Game>, warning: Option<String>) -> Self {
        Self {
            games,
            selected: 0,
            details: false,
            dock: 0,
            nav: 0,
            focus: Focus::Rail,
            page: Page::Home,
            notice: String::new(),
            warning,
        }
    }

    pub fn games(&self) -> &[Game] {
        &self.games
    }

    pub fn game(&self) -> Option<&Game> {
        self.games.get(self.selected)
    }

    /// The selected game's index in the full library.
    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// The slice of the library the rail must materialise: `start..end`.
    ///
    /// The window is clamped rather than wrapped. Selection wraps (stepping
    /// down from the last game goes to the first), but the rail itself is a
    /// stack that re-centres, exactly as the shipping renderer's carousel does.
    pub fn rail_window(&self) -> (usize, usize) {
        let end = (self.selected + RAIL_WINDOW + 1).min(self.games.len());
        let start = self.selected.saturating_sub(RAIL_WINDOW);
        (start, end)
    }

    /// Move the library selection, wrapping at both ends.
    fn step(&mut self, delta: isize) -> Effect {
        if self.games.len() < 2 {
            return Effect::None;
        }
        let len = self.games.len() as isize;
        let next = (self.selected as isize + delta).rem_euclid(len);
        self.selected = next as usize;
        self.notice.clear();
        Effect::Selection
    }

    fn move_dock(&mut self, delta: isize) -> Effect {
        let len = DOCK_COUNT as isize;
        let next = (self.dock as isize + delta).rem_euclid(len);
        self.dock = next as usize;
        self.notice.clear();
        Effect::View
    }

    /// Move the top-bar cursor and take focus, revealing the bar.
    fn move_nav(&mut self, delta: isize) -> Effect {
        let len = NAV_COUNT as isize;
        let next = (self.nav as isize + delta).rem_euclid(len);
        self.nav = next as usize;
        self.focus = Focus::TopNav;
        self.notice.clear();
        Effect::View
    }

    /// Open the destination the top-bar cursor is on.
    fn activate_nav(&mut self) -> Effect {
        self.page = Page::from_nav(self.nav);
        self.notice.clear();
        if self.page.is_home() {
            // Home is the rail itself, so focus goes back where the user was.
            self.focus = Focus::Rail;
            if self.details {
                self.details = false;
            }
        }
        Effect::Page
    }

    /// Activate a dock action. Until the matching service is connected, the
    /// action says so instead of pretending to work.
    pub fn activate(&mut self, index: usize) -> Effect {
        self.dock = index.min(DOCK_COUNT - 1);
        let label = ["Launch", "Edit", "Restore", "Backup", "Favourite", "Remove"][self.dock];
        self.notice = format!("{label} is not connected to the native services yet.");
        Effect::View
    }

    /// Which dock actions have the information they need.
    pub fn availability(&self) -> Vec<bool> {
        let game = self.game();
        let has_exe = game
            .and_then(|game| game.exe_path.as_deref())
            .map(str::trim)
            .is_some_and(|path| !path.is_empty());
        let has_saves = game
            .and_then(|game| game.save_path.as_deref())
            .map(str::trim)
            .is_some_and(|path| !path.is_empty());
        vec![
            has_exe,
            game.is_some(),
            has_saves,
            has_saves,
            game.is_some(),
            game.is_some(),
        ]
    }

    pub fn apply(&mut self, action: Action) -> Effect {
        // The shoulders belong to the bar from every context, so they are
        // handled before focus: they are how the bar is reached at all.
        match action {
            Action::NextNav => return self.move_nav(1),
            Action::PreviousNav => return self.move_nav(-1),
            _ => {}
        }

        // A page that is not Home has no content yet: only Back leaves it.
        // Treating this as a guard keeps every page honest instead of letting
        // the rail's shortcuts act on a screen that is not showing.
        if !self.page.is_home() {
            return match action {
                Action::Back => {
                    self.page = Page::Home;
                    self.focus = Focus::Rail;
                    self.notice.clear();
                    Effect::Page
                }
                _ => Effect::None,
            };
        }

        match self.focus {
            Focus::TopNav => match action {
                Action::Select => self.activate_nav(),
                Action::Back | Action::Up => {
                    self.focus = Focus::Rail;
                    self.notice.clear();
                    Effect::View
                }
                _ => Effect::None,
            },

            Focus::Dock => match action {
                Action::Left => self.move_dock(-1),
                Action::Right => self.move_dock(1),
                Action::Select => {
                    let index = self.dock;
                    self.activate(index)
                }
                Action::Back => {
                    self.details = false;
                    self.focus = Focus::Rail;
                    self.notice.clear();
                    Effect::View
                }
                _ => Effect::None,
            },

            Focus::Rail => match action {
                Action::Up => self.step(-1),
                Action::Down => self.step(1),
                // Right and A both step into the game; the dock takes the
                // focus so the next press lands on an action.
                Action::Right | Action::Select if self.game().is_some() => {
                    self.details = true;
                    self.focus = Focus::Dock;
                    self.notice.clear();
                    Effect::View
                }
                // Back from the rail has nowhere to go: the rail is the root.
                _ => Effect::None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: &str, exe: Option<&str>, save: Option<&str>) -> Game {
        Game {
            id: id.into(),
            name: id.into(),
            exe_path: exe.map(Into::into),
            save_path: save.map(Into::into),
            ..serde_json::from_str(r#"{"id":"x","name":"x"}"#).unwrap()
        }
    }

    fn app() -> App {
        App::new(
            vec![
                game("a", Some(r"C:\a.exe"), None),
                game("b", None, Some(r"C:\saves")),
                game("c", None, None),
            ],
            None,
        )
    }

    #[test]
    fn the_first_game_is_selected_and_the_rail_wraps() {
        let mut app = app();
        assert_eq!(app.game().unwrap().id, "a");

        assert_eq!(app.apply(Action::Down), Effect::Selection);
        assert_eq!(app.game().unwrap().id, "b");
        app.apply(Action::Down);
        assert_eq!(app.game().unwrap().id, "c");
        app.apply(Action::Down);
        assert_eq!(app.game().unwrap().id, "a", "the rail wraps forward");
        app.apply(Action::Up);
        assert_eq!(app.game().unwrap().id, "c", "the rail wraps backward");
    }

    #[test]
    fn right_opens_details_and_takes_the_dock_focus() {
        let mut app = app();
        assert_eq!(app.apply(Action::Right), Effect::View);
        assert!(app.details);
        assert_eq!(app.focus, Focus::Dock);

        assert_eq!(app.apply(Action::Back), Effect::View);
        assert!(!app.details);
        assert_eq!(app.focus, Focus::Rail, "back returns to the rail");
    }

    #[test]
    fn a_also_steps_into_the_game() {
        let mut app = app();
        assert_eq!(app.apply(Action::Select), Effect::View);
        assert!(app.details, "A on the rail activates the focused game");
        assert_eq!(app.focus, Focus::Dock);
    }

    #[test]
    fn the_dock_wraps_in_both_directions() {
        let mut app = app();
        app.apply(Action::Right); // open details

        app.apply(Action::Left);
        assert_eq!(app.dock, DOCK_COUNT - 1, "left wraps to the remove tile");
        app.apply(Action::Right);
        assert_eq!(app.dock, 0);
    }

    #[test]
    fn the_shoulders_move_the_top_bar_and_reveal_it() {
        let mut app = app();
        assert_eq!(app.focus, Focus::Rail);

        assert_eq!(app.apply(Action::NextNav), Effect::View);
        assert_eq!(app.nav, 1);
        assert_eq!(app.focus, Focus::TopNav, "RB takes the bar's focus");

        app.apply(Action::NextNav);
        app.apply(Action::NextNav);
        app.apply(Action::NextNav);
        assert_eq!(app.nav, 0, "the cursor wraps");
        assert_eq!(app.game().unwrap().id, "a", "the bar never moves the game");

        app.apply(Action::PreviousNav);
        assert_eq!(app.nav, NAV_COUNT - 1, "left wraps backwards");
    }

    #[test]
    fn activating_a_top_bar_item_opens_that_page() {
        let mut app = app();
        app.apply(Action::NextNav); // Statistics
        assert_eq!(app.apply(Action::Select), Effect::Page);
        assert_eq!(app.page, Page::Statistics);
        assert_eq!(app.focus, Focus::TopNav, "focus stays with the bar");
        assert!(!app.details);
    }

    #[test]
    fn a_page_keeps_the_selection_and_back_restores_it() {
        let mut app = app();
        app.apply(Action::Down); // b
        app.apply(Action::NextNav); // Statistics
        app.apply(Action::NextNav); // Add Game
        app.apply(Action::Select);
        assert_eq!(app.page, Page::AddGame);

        // Nothing on the rail's vocabulary reaches the library while a page is up.
        assert_eq!(app.apply(Action::Down), Effect::None);
        assert_eq!(app.game().unwrap().id, "b");

        assert_eq!(app.apply(Action::Back), Effect::Page);
        assert_eq!(app.page, Page::Home);
        assert_eq!(app.focus, Focus::Rail);
        assert_eq!(
            app.game().unwrap().id,
            "b",
            "the selection survived the page"
        );
    }

    #[test]
    fn every_top_bar_item_has_a_destination() {
        let mut app = app();
        for (nav, page) in [
            (0, Page::Home),
            (1, Page::Statistics),
            (2, Page::AddGame),
            (3, Page::Settings),
        ] {
            app.nav = nav;
            app.focus = Focus::TopNav;
            app.apply(Action::Select);
            assert_eq!(app.page, page, "nav item {nav}");
            if !page.is_home() {
                app.apply(Action::Back);
            }
        }
    }

    #[test]
    fn back_from_the_bar_returns_to_the_rail() {
        let mut app = app();
        app.apply(Action::NextNav);
        assert_eq!(app.apply(Action::Back), Effect::View);
        assert_eq!(app.focus, Focus::Rail);
        assert!(app.page.is_home());
    }

    #[test]
    fn shoulders_change_page_focus_without_closing_details() {
        let mut app = app();
        app.apply(Action::Right);
        assert_eq!(app.apply(Action::NextNav), Effect::View);
        assert!(app.details, "details stay open across a bar visit");
        assert_eq!(app.focus, Focus::TopNav);
        app.apply(Action::Back);
        assert_eq!(app.focus, Focus::Rail, "back returns to the rail");
        assert!(app.details, "and the layer is still open");
    }

    #[test]
    fn selecting_an_action_reports_it_instead_of_acting() {
        let mut app = app();
        app.apply(Action::Right);
        app.apply(Action::Select);
        assert!(app.notice.contains("Launch"));
        assert!(app.details, "the dialog layer stays where the user was");

        app.dock = 5;
        app.apply(Action::Select);
        assert!(app.notice.contains("Remove"));
    }

    #[test]
    fn availability_follows_the_stored_paths() {
        let mut app = app();
        assert!(app.availability()[0], "a has an executable");
        assert!(!app.availability()[2], "a has no save folder");

        app.apply(Action::Down); // b
        assert!(!app.availability()[0]);
        assert!(app.availability()[2]);
        assert!(app.availability()[5], "remove never needs a path");
    }

    #[test]
    fn the_rail_window_holds_the_selection_and_clamps_at_the_edges() {
        let mut app = App::new(
            (0..20)
                .map(|i| game(&format!("g{i}"), None, None))
                .collect(),
            None,
        );
        assert_eq!(app.rail_window(), (0, 7), "the top of the library");

        for _ in 0..10 {
            app.apply(Action::Down);
        }
        assert_eq!(app.selected_index(), 10);
        assert_eq!(app.rail_window(), (4, 17), "a symmetric window mid-library");

        for _ in 0..9 {
            app.apply(Action::Down);
        }
        assert_eq!(app.rail_window(), (13, 20), "the bottom of the library");
    }

    #[test]
    fn an_empty_library_ignores_the_rail_but_keeps_the_bar() {
        let mut app = App::new(Vec::new(), None);
        for action in [Action::Up, Action::Down, Action::Right, Action::Select] {
            assert_eq!(app.apply(action), Effect::None);
        }
        assert!(!app.details);

        assert_eq!(app.apply(Action::NextNav), Effect::View);
        assert_eq!(app.apply(Action::Select), Effect::Page);
        assert_eq!(app.page, Page::Statistics);
    }

    #[test]
    fn a_recovered_library_keeps_its_warning() {
        let app = App::new(vec![game("a", None, None)], Some("recovered".into()));
        assert_eq!(app.warning.as_deref(), Some("recovered"));
    }
}
