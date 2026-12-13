//! `osk.js` — the on-screen keyboard that makes a text field reachable with a
//! controller.
//!
//! The reference builds a 45-key panel (ten columns, four full rows and a short
//! last row of `@ : Delete Space Done`) and lets the pad walk it: left/right move
//! by one, up/down by a row, A types the focused key, B closes. A mouse can click
//! every key because the keys are plain buttons.
//!
//! Two limits of Iced are visible here and are labelled rather than hidden:
//!
//! * The reference inserts at the caret and deletes the selection. Iced's
//!   `text_input` owns its caret and does not expose it, so a key appends and
//!   Delete removes the last character. Typing a field from the keyboard is
//!   unaffected.
//! * The reference opens the panel when A is pressed while an input has focus.
//!   A focused Iced text input is an `Id`, not a widget that can be "activated",
//!   so the three fields that need it carry a small *Keyboard* button instead.

/// The number of keys in a full row. Up and down move by this much.
pub const COLUMNS: usize = 10;

/// The panel's keys, in reading order.
pub const ROWS: [&[&str]; 5] = [
    &["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"],
    &["k", "l", "m", "n", "o", "p", "q", "r", "s", "t"],
    &["u", "v", "w", "x", "y", "z", "0", "1", "2", "3"],
    &["4", "5", "6", "7", "8", "9", "-", "_", ".", "/"],
    &["@", ":", "BACKSPACE", "SPACE", "DONE"],
];

/// Every key flattened, which is also the pad's order.
pub const KEYS: [&str; 45] = [
    "a",
    "b",
    "c",
    "d",
    "e",
    "f",
    "g",
    "h",
    "i",
    "j",
    "k",
    "l",
    "m",
    "n",
    "o",
    "p",
    "q",
    "r",
    "s",
    "t",
    "u",
    "v",
    "w",
    "x",
    "y",
    "z",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "-",
    "_",
    ".",
    "/",
    "@",
    ":",
    "BACKSPACE",
    "SPACE",
    "DONE",
];

/// The text drawn on a key. Long keys are labelled, not spelled out.
pub fn label(key: &str) -> &str {
    match key {
        // The reference's wide keys are upper case on the panel.
        "BACKSPACE" => "DELETE",
        "SPACE" => "SPACE",
        "DONE" => "DONE",
        other => other,
    }
}

/// Whether a key is one of the wide, upper-case ones on the last row.
pub fn is_wide(key: &str) -> bool {
    key.len() > 1
}

/// The field the panel is typing into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OskTarget {
    /// SteamGridDB key on the Settings page.
    ApiKey,
    /// The scan folder field on the Settings page.
    DiscoveryFolder,
    /// `#input-backup-name`.
    BackupName,
}

/// Which key the pad is on, and the field it types into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    pub target: OskTarget,
    pub index: usize,
}

impl Session {
    pub fn new(target: OskTarget) -> Self {
        Self { target, index: 0 }
    }

    /// Move one key left or right, wrapping at either end.
    pub fn step(&mut self, delta: i32) {
        self.index = wrap(self.index, delta, 1);
    }

    /// Move one row up or down, wrapping like [`Session::step`]. The reference
    /// moves by a flat [`COLUMNS`] and lets the modulus land where it lands.
    pub fn line(&mut self, delta: i32) {
        self.index = wrap(self.index, delta, COLUMNS);
    }
}

fn wrap(index: usize, delta: i32, scale: usize) -> usize {
    let count = KEYS.len() as i32;
    let raw = index as i32 + delta * scale as i32;
    (raw.rem_euclid(count)) as usize
}

/// What a key does to the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// The field changed and the panel stays up.
    Typed,
    /// `Done`: the panel closes and the field keeps its value.
    Done,
}

/// Apply one key to `value`, as `press()` does in the reference.
pub fn press(key: &str, value: &mut String) -> Effect {
    match key {
        "DONE" => Effect::Done,
        "BACKSPACE" => {
            value.pop();
            Effect::Typed
        }
        "SPACE" => {
            value.push(' ');
            Effect::Typed
        }
        other => {
            // Keys are single characters by construction; anything else would
            // otherwise be pasted in as a word.
            if let Some(character) = other.chars().next()
                && other.chars().count() == 1
            {
                value.push(character);
            }
            Effect::Typed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_is_the_references_five_rows_and_forty_five_keys() {
        assert_eq!(ROWS.len(), 5);
        assert_eq!(ROWS[4].len(), 5, "the last row is short");
        assert_eq!(KEYS.len(), 45);
        assert_eq!(&KEYS[KEYS.len() - 3..], &["BACKSPACE", "SPACE", "DONE"]);
        assert_eq!(label("BACKSPACE"), "DELETE");
        assert!(is_wide("DONE") && !is_wide("a"));
    }

    #[test]
    fn the_pad_wraps_at_both_ends_and_moves_by_a_row() {
        let mut session = Session::new(OskTarget::ApiKey);
        session.step(-1);
        assert_eq!(
            session.index,
            KEYS.len() - 1,
            "left from the first key wraps"
        );
        session.step(1);
        assert_eq!(session.index, 0);
        session.line(1);
        assert_eq!(KEYS[session.index], "k", "down from a lands 10 keys on");
    }

    #[test]
    fn a_key_types_and_delete_removes_the_last_character() {
        let mut value = String::from("ab");
        assert_eq!(press("c", &mut value), Effect::Typed);
        assert_eq!(value, "abc");
        press("SPACE", &mut value);
        assert_eq!(value, "abc ");
        press("BACKSPACE", &mut value);
        assert_eq!(value, "abc");
        press("BACKSPACE", &mut value);
        press("BACKSPACE", &mut value);
        press("BACKSPACE", &mut value);
        assert_eq!(
            value, "",
            "delete on an empty field stops, it does not panic"
        );
        assert_eq!(press("@", &mut value), Effect::Typed);
        assert_eq!(value, "@");
    }

    #[test]
    fn done_closes_without_touching_the_field() {
        let mut value = String::from("keep");
        assert_eq!(press("DONE", &mut value), Effect::Done);
        assert_eq!(value, "keep");
    }
}
