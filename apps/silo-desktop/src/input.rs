//! The action vocabulary shared by keyboard and controller.
//!
//! Slint delivers keys as text, using the Unicode private-use codes for named
//! keys (Up = U+F700 … Right = U+F703, Backtab = U+0019). Translating them here
//! rather than in the scene means a `.slint` file never interprets input, and
//! the gamepad and the keyboard feed the *same* enum into the same state
//! machine — the property that keeps focus from becoming two systems.
//!
//! Tab and Shift+Tab are the keyboard's shoulders: LB/RB move the top bar's
//! cursor, Tab and Shift+Tab do the same, so the bar is reachable without a
//! controller. Walking the library is up/down, exactly as it is on a d-pad.

/// Everything the shell can be asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Up,
    Down,
    Left,
    Right,
    Select,
    Back,
    /// Move the top bar's cursor forward (RB / Tab).
    NextNav,
    /// Move the top bar's cursor backward (LB / Shift+Tab).
    PreviousNav,
}

/// Translate a key's text into an action.
///
/// Keys Slint reports as characters (`a`, `4`, `/`) are intentionally unbound:
/// typing must never move the selection.
pub fn action_for_key(text: &str) -> Option<Action> {
    match text {
        "\u{F700}" => Some(Action::Up),
        "\u{F701}" => Some(Action::Down),
        "\u{F702}" => Some(Action::Left),
        "\u{F703}" => Some(Action::Right),
        // Return and Space
        "\u{000a}" | "\u{0020}" => Some(Action::Select),
        "\u{001b}" => Some(Action::Back),
        "\u{0009}" => Some(Action::NextNav),
        "\u{0019}" => Some(Action::PreviousNav),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_map_to_directions() {
        assert_eq!(action_for_key("\u{F700}"), Some(Action::Up));
        assert_eq!(action_for_key("\u{F701}"), Some(Action::Down));
        assert_eq!(action_for_key("\u{F702}"), Some(Action::Left));
        assert_eq!(action_for_key("\u{F703}"), Some(Action::Right));
    }

    #[test]
    fn enter_and_space_both_select() {
        assert_eq!(action_for_key("\n"), Some(Action::Select));
        assert_eq!(action_for_key(" "), Some(Action::Select));
    }

    #[test]
    fn escape_is_back_and_tab_is_the_top_bar() {
        assert_eq!(action_for_key("\u{001b}"), Some(Action::Back));
        assert_eq!(action_for_key("\t"), Some(Action::NextNav));
        assert_eq!(action_for_key("\u{0019}"), Some(Action::PreviousNav));
    }

    #[test]
    fn letters_are_not_navigation() {
        for text in ["a", "w", "s", "d", "/", "1"] {
            assert_eq!(action_for_key(text), None, "{text:?} must stay unbound");
        }
    }
}
