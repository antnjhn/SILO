//! The action vocabulary shared by every input method.
//!
//! Keyboard, controller and pointer input all translate into [`UiAction`]; the
//! application only ever sees actions. That is what keeps controller and
//! keyboard navigation from drifting into two separate focus systems: there is
//! one set of meanings and several sources.
//!
//! The two navigation groups are deliberately separate:
//!
//! * `Navigate*` moves within the current layer — the game rail while browsing,
//!   the action dock while details are open.
//! * `NextGame` / `PreviousGame` walk the library from either layer, which is the
//!   job controller shoulders have always had in SILO.

use iced::keyboard::{Key, Modifiers, key};

/// The two explicit library states SILO presents.
///
/// Browsing shows artwork, the logo and nothing else. Details adds playtime,
/// sessions and the action dock. The distinction is a value, not a CSS class, so
/// the renderer cannot half-apply it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LibraryMode {
    #[default]
    Browsing,
    Details,
}

impl LibraryMode {
    pub fn label(self) -> &'static str {
        match self {
            LibraryMode::Browsing => "BROWSING",
            LibraryMode::Details => "DETAILS",
        }
    }
}

/// Everything the user can ask of the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAction {
    NavigateLeft,
    NavigateRight,
    NavigateUp,
    NavigateDown,
    /// Activate the focused control.
    Select,
    /// Back out of the current layer, or close the topmost modal.
    Back,
    /// Walk the library without leaving the current layer.
    NextGame,
    /// Move the focus one item along the top bar (the right shoulder).
    FocusNextNav,
    /// Move the focus one item back along the top bar (the left shoulder).
    FocusPreviousNav,
    PreviousGame,
    BeginDeleteHold,
    CancelDeleteHold,
    ConfirmDelete,
    /// Open the native settings screen.
    OpenSettings,
    /// Open the category rail over the library (C, the reference's accelerator).
    OpenCategories,
    /// Focus the library's search field (/ or Ctrl+K).
    FocusSearch,
    /// Save the settings draft (Ctrl+S).
    SaveSettings,
    Quit,
}

/// Translate a key press into an action, or `None` when the key is not bound.
///
/// Arrow keys drive the current layer (game rail while browsing, dock while
/// showing details); Tab and Shift+Tab walk the library itself, matching the
/// shoulder buttons a controller will send.
pub fn action_for_key(key: &Key, modifiers: Modifiers) -> Option<UiAction> {
    match key {
        Key::Named(key::Named::ArrowLeft) => Some(UiAction::NavigateLeft),
        Key::Named(key::Named::ArrowRight) => Some(UiAction::NavigateRight),
        Key::Named(key::Named::ArrowUp) => Some(UiAction::NavigateUp),
        Key::Named(key::Named::ArrowDown) => Some(UiAction::NavigateDown),
        Key::Named(key::Named::Enter) => Some(UiAction::Select),
        Key::Named(key::Named::Space) => Some(UiAction::Select),
        Key::Named(key::Named::Escape) => Some(UiAction::Back),
        // C opens the category rail, matching the controller's left shoulder.
        Key::Character(character)
            if !modifiers.control() && character.eq_ignore_ascii_case("c") =>
        {
            Some(UiAction::OpenCategories)
        }
        // F1 is the settings screen's accelerator; the header button and the
        // controller's Start button reach the same action.
        Key::Named(key::Named::F1) => Some(UiAction::OpenSettings),
        //  and Ctrl+K focus the search field, as they do in the reference.
        Key::Character(character) if !modifiers.control() && character == "/" => {
            Some(UiAction::FocusSearch)
        }
        Key::Character(character) if modifiers.control() && character.eq_ignore_ascii_case("k") => {
            Some(UiAction::FocusSearch)
        }
        Key::Character(character) if modifiers.control() && character.eq_ignore_ascii_case("s") => {
            Some(UiAction::SaveSettings)
        }
        // E is the right shoulder's twin: it reveals the top bar and moves the
        // focus one item along it, the same move the shoulder makes.
        Key::Character(character)
            if !modifiers.control() && character.eq_ignore_ascii_case("e") =>
        {
            Some(UiAction::FocusNextNav)
        }
        Key::Named(key::Named::Tab) => {
            if modifiers.shift() {
                Some(UiAction::PreviousGame)
            } else {
                Some(UiAction::NextGame)
            }
        }
        // Conventional accelerator; the window close button works regardless.
        Key::Character(character) if modifiers.control() && character.eq_ignore_ascii_case("q") => {
            Some(UiAction::Quit)
        }

        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_and_back_have_distinct_keys() {
        assert_eq!(
            action_for_key(&Key::Named(key::Named::ArrowRight), Modifiers::default()),
            Some(UiAction::NavigateRight)
        );
        assert_eq!(
            action_for_key(&Key::Named(key::Named::ArrowLeft), Modifiers::default()),
            Some(UiAction::NavigateLeft)
        );
        assert_eq!(
            action_for_key(&Key::Named(key::Named::Escape), Modifiers::default()),
            Some(UiAction::Back)
        );
    }

    #[test]
    fn enter_and_space_both_select() {
        for key in [key::Named::Enter, key::Named::Space] {
            assert_eq!(
                action_for_key(&Key::Named(key), Modifiers::default()),
                Some(UiAction::Select)
            );
        }
    }

    #[test]
    fn e_is_the_right_shoulders_twin() {
        assert_eq!(
            action_for_key(&Key::Character("e".into()), Modifiers::default()),
            Some(UiAction::FocusNextNav)
        );
    }

    #[test]
    fn tab_walks_the_library_and_shift_tab_walks_back() {
        let tab = Key::Named(key::Named::Tab);
        assert_eq!(
            action_for_key(&tab, Modifiers::default()),
            Some(UiAction::NextGame)
        );
        assert_eq!(
            action_for_key(&tab, Modifiers::SHIFT),
            Some(UiAction::PreviousGame)
        );
    }

    #[test]
    fn settings_has_a_key_and_a_save_accelerator() {
        assert_eq!(
            action_for_key(&Key::Named(key::Named::F1), Modifiers::default()),
            Some(UiAction::OpenSettings)
        );
        assert_eq!(
            action_for_key(&Key::Character("s".into()), Modifiers::CTRL),
            Some(UiAction::SaveSettings)
        );
    }

    #[test]
    fn unbound_keys_do_nothing() {
        assert_eq!(
            action_for_key(&Key::Character("j".into()), Modifiers::default()),
            None
        );
        assert_eq!(
            action_for_key(&Key::Character("q".into()), Modifiers::default()),
            None,
            "quit must require the accelerator, not a bare letter"
        );
    }
}
