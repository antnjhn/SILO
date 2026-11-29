//! The library screen's state machine.
//!
//! This is the whole navigation model: which game is selected, whether details
//! are open, which dock action has focus, and what the status line says. It holds
//! no Slint type, so every rule below is testable without a window — the UI only
//! renders this state.
//!
//! Keyboard and gamepad both reach [`App::apply`]; neither has its own focus
//! index.

use silo_core::game::Game;

use crate::input::Action;

/// The dock's six actions, in visual order.
pub const DOCK_COUNT: usize = 6;

/// What the caller has to re-render after an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Nothing visible changed.
    None,
    /// Focus, details or the status line changed.
    View,
    /// A different game is selected, so artwork and stats must be reloaded.
    Selection,
}

pub struct App {
    games: Vec<Game>,
    selected: usize,
    /// Whether the details layer (statistics + dock) is open.
    pub details: bool,
    /// Focused dock action, 0–5.
    pub dock: usize,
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
        if self.games.is_empty() {
            return Effect::None;
        }

        match (action, self.details) {
            // Browsing: the rail moves up/down, right opens details.
            (Action::Up, false) => self.step(-1),
            (Action::Down, false) => self.step(1),
            (Action::Right, false) | (Action::Select, false) => {
                self.details = true;
                self.notice.clear();
                Effect::View
            }
            (Action::Left, false) => Effect::None,

            // Details: the dock runs left/right; back closes the layer.
            (Action::Left, true) => self.move_dock(-1),
            (Action::Right, true) => self.move_dock(1),
            (Action::Up, true) | (Action::Down, true) => Effect::None,
            (Action::Select, true) => {
                let index = self.dock;
                self.activate(index)
            }
            (Action::Back, true) => {
                self.details = false;
                self.notice.clear();
                Effect::View
            }
            (Action::Back, false) => Effect::None,

            // Shoulders walk the library from either layer.
            (Action::NextGame, _) => self.step(1),
            (Action::PreviousGame, _) => self.step(-1),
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
    fn right_opens_details_and_back_closes_them() {
        let mut app = app();
        assert_eq!(app.apply(Action::Right), Effect::View);
        assert!(app.details);
        assert_eq!(app.apply(Action::Back), Effect::View);
        assert!(!app.details);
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
    fn shoulders_change_games_without_closing_details() {
        let mut app = app();
        app.apply(Action::Right);
        assert_eq!(app.apply(Action::NextGame), Effect::Selection);
        assert!(app.details, "details stay open across a game change");
        assert_eq!(app.game().unwrap().id, "b");
        assert_eq!(app.apply(Action::PreviousGame), Effect::Selection);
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
    fn an_empty_library_ignores_every_action() {
        let mut app = App::new(Vec::new(), None);
        for action in [
            Action::Up,
            Action::Down,
            Action::Right,
            Action::Select,
            Action::NextGame,
        ] {
            assert_eq!(app.apply(action), Effect::None);
        }
        assert!(!app.details);
    }

    #[test]
    fn a_recovered_library_keeps_its_warning() {
        let app = App::new(vec![game("a", None, None)], Some("recovered".into()));
        assert_eq!(app.warning.as_deref(), Some("recovered"));
    }
}
