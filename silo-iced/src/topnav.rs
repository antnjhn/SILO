//! The auto-hiding top navigation.
//!
//! Ported from `src/renderer/js/nav.js`: the bar starts hidden so the artwork
//! owns the screen, is revealed by the pointer coming near the top edge or by
//! any key press, and hides itself again after [`IDLE`]. With no games saved the
//! bar is the only way into the app, so it is pinned on screen instead of timing
//! out.
//!
//! The state machine takes the current instant as an argument, so every rule
//! here is decided without a window or a clock.

use std::time::{Duration, Instant};

use silo_core::Game;

/// How close to the top edge the pointer has to come to reveal the bar.
pub const TOP_ZONE: f32 = 130.0;
/// How long the bar lingers after the last interaction.
pub const IDLE: Duration = Duration::from_millis(2600);
/// The reference fades the row in over 240ms and the wash over 280ms; the bar's
/// own reveal is 350ms end to end.
pub const FADE: Duration = Duration::from_millis(350);

/// Whether the bar is up, and when it was last asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TopNav {
    open: bool,
    pinned: bool,
    last_activity: Instant,
}

impl TopNav {
    pub fn new(now: Instant) -> Self {
        Self {
            open: false,
            pinned: false,
            last_activity: now,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn is_pinned(&self) -> bool {
        self.pinned
    }

    /// Reveal the bar and restart the idle countdown.
    pub fn reveal(&mut self, now: Instant) {
        self.open = true;
        self.last_activity = now;
    }

    /// Any input keeps an already-visible bar up for another idle window.
    pub fn touched(&mut self, now: Instant) {
        if self.open {
            self.last_activity = now;
        }
    }

    /// The pointer is at `y` in the window. Coming near the top edge reveals the
    /// bar; moving away from it only restarts the countdown, exactly as
    /// `nav.js` treats `pointermove`.
    pub fn pointer_moved(&mut self, y: f32, now: Instant) {
        if y <= TOP_ZONE {
            self.reveal(now);
        } else {
            self.touched(now);
        }
    }

    /// An empty library pins the bar on screen: there is nothing behind it to
    /// look at, and it is the only way in.
    pub fn set_pinned(&mut self, pinned: bool, now: Instant) {
        if pinned == self.pinned {
            return;
        }
        self.pinned = pinned;
        if pinned {
            self.reveal(now);
        } else {
            // The bar stays for one more idle window, then fades as usual.
            self.last_activity = now;
        }
    }

    /// Hide the bar unless it is pinned or something in it is still in use.
    pub fn hide(&mut self) {
        if self.pinned {
            return;
        }
        self.open = false;
    }

    /// The frame clock: hides the bar once the idle window has passed.
    /// Returns whether the visibility changed, so the caller knows to keep
    /// animating.
    pub fn tick(&mut self, now: Instant) -> bool {
        if !self.open || self.pinned {
            return false;
        }
        if now.saturating_duration_since(self.last_activity) >= IDLE {
            self.open = false;
            return true;
        }
        false
    }
}

/// How the library list is ordered. `sort-select` in the reference nav.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibrarySort {
    Name,
    Playtime,
    Recent,
}

impl LibrarySort {
    pub const ALL: [LibrarySort; 3] = [
        LibrarySort::Name,
        LibrarySort::Playtime,
        LibrarySort::Recent,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LibrarySort::Name => "Name A-Z",
            LibrarySort::Playtime => "Most Played",
            LibrarySort::Recent => "Recently Played",
        }
    }

    /// The value stored in `settings.json`, or `None` for a mode this build does
    /// not know.
    pub fn from_stored(value: &str) -> Option<Self> {
        match value {
            "name" => Some(LibrarySort::Name),
            "playtime" => Some(LibrarySort::Playtime),
            "recent" => Some(LibrarySort::Recent),
            _ => None,
        }
    }

    pub fn stored(self) -> &'static str {
        match self {
            LibrarySort::Name => "name",
            LibrarySort::Playtime => "playtime",
            LibrarySort::Recent => "recent",
        }
    }

    /// The display order as indices into `games`.
    ///
    /// Names compare case-insensitively and fall back to the stored order, so
    /// two "Half-Life" entries never swap between frames. Playtime is longest
    /// first; recency puts games that were never played last.
    pub fn order(self, games: &[Game]) -> Vec<usize> {
        let mut order: Vec<usize> = (0..games.len()).collect();
        match self {
            LibrarySort::Name => order.sort_by(|left, right| {
                let left_name = games[*left].name.to_lowercase();
                let right_name = games[*right].name.to_lowercase();
                left_name
                    .cmp(&right_name)
                    .then_with(|| games[*left].name.cmp(&games[*right].name))
            }),
            LibrarySort::Playtime => order.sort_by(|left, right| {
                games[*right]
                    .playtime_minutes
                    .cmp(&games[*left].playtime_minutes)
                    .then_with(|| {
                        games[*left]
                            .name
                            .to_lowercase()
                            .cmp(&games[*right].name.to_lowercase())
                    })
            }),
            LibrarySort::Recent => order.sort_by(|left, right| {
                let left_played = games[*left].last_played.as_deref();
                let right_played = games[*right].last_played.as_deref();
                match (left_played, right_played) {
                    (Some(left_at), Some(right_at)) => right_at
                        .cmp(left_at)
                        .then_with(|| games[*left].name.cmp(&games[*right].name)),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => games[*left].name.cmp(&games[*right].name),
                }
            }),
        }
        order
    }
}

impl std::fmt::Display for LibrarySort {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.label())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(name: &str, minutes: u32, last_played: Option<&str>) -> Game {
        Game {
            id: name.to_lowercase(),
            name: name.to_string(),
            exe_path: None,
            wallpaper: None,
            logo_path: None,
            font_family: None,
            font_color: None,
            playtime_minutes: minutes,
            uncertain_playtime_minutes: 0,
            session_count: 0,
            last_played: last_played.map(str::to_string),
            status: None,
            added_at: String::new(),
            save_path: None,
            save_path_source: None,
            backup_count: None,
            is_installed: None,
            favorite: false,
            tags: Vec::new(),
            sgdb_id: None,
            launch_target: None,
            launch_child_path: None,
            exe_dir: None,
        }
    }

    #[test]
    fn the_bar_starts_hidden_and_stays_up_after_it_is_revealed() {
        let start = Instant::now();
        let mut nav = TopNav::new(start);
        assert!(!nav.is_open(), "the artwork owns the screen at first");

        nav.pointer_moved(40.0, start);
        assert!(nav.is_open(), "the top edge reveals the bar");
        assert!(
            !nav.tick(start + Duration::from_millis(1000)),
            "still fresh"
        );
        assert!(nav.is_open());
    }

    #[test]
    fn the_bar_hides_after_the_idle_window() {
        let start = Instant::now();
        let mut nav = TopNav::new(start);
        nav.reveal(start);
        assert!(!nav.tick(start + IDLE - Duration::from_millis(1)));
        assert!(nav.tick(start + IDLE), "the idle window elapsed");
        assert!(!nav.is_open());
    }

    #[test]
    fn movement_below_the_top_zone_restarts_the_countdown() {
        let start = Instant::now();
        let mut nav = TopNav::new(start);
        nav.pointer_moved(10.0, start);
        // Two seconds later the pointer is far from the top: the bar stays up
        // and the countdown starts again from here.
        nav.pointer_moved(600.0, start + Duration::from_millis(2000));
        assert!(!nav.tick(start + Duration::from_millis(3600)));
        assert!(nav.tick(start + Duration::from_millis(4600)));
    }

    #[test]
    fn an_empty_library_pins_the_bar_until_a_game_exists() {
        let start = Instant::now();
        let mut nav = TopNav::new(start);
        nav.set_pinned(true, start);
        assert!(nav.is_open(), "a pinned bar is on screen");
        assert!(!nav.tick(start + IDLE * 4), "a pinned bar never times out");
        nav.hide();
        assert!(nav.is_open(), "a pinned bar cannot be dismissed");

        nav.set_pinned(false, start);
        assert!(!nav.tick(start + IDLE / 2), "one more idle window");
        assert!(nav.is_open());
        assert!(
            nav.tick(start + IDLE + Duration::from_millis(1)),
            "once released, the ordinary idle rule applies"
        );
        assert!(!nav.is_open());
    }

    #[test]
    fn sorting_by_name_is_case_insensitive() {
        let games = vec![
            game("zeta", 0, None),
            game("Alpha", 0, None),
            game("beta", 0, None),
        ];
        let order = LibrarySort::Name.order(&games);
        let names: Vec<&str> = order.iter().map(|i| games[*i].name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "beta", "zeta"]);
    }

    #[test]
    fn playtime_sorts_longest_first_and_recency_puts_never_played_last() {
        let games = vec![
            game("short", 10, Some("2026-01-01T00:00:00Z")),
            game("long", 900, None),
            game("medium", 100, Some("2026-03-01T00:00:00Z")),
        ];
        let by_playtime = LibrarySort::Playtime.order(&games);
        let names: Vec<&str> = by_playtime
            .iter()
            .map(|i| games[*i].name.as_str())
            .collect();
        assert_eq!(names, vec!["long", "medium", "short"]);

        let by_recent = LibrarySort::Recent.order(&games);
        let names: Vec<&str> = by_recent.iter().map(|i| games[*i].name.as_str()).collect();
        assert_eq!(names, vec!["medium", "short", "long"]);
    }

    #[test]
    fn every_sort_mode_round_trips_through_its_stored_value() {
        for mode in LibrarySort::ALL {
            assert_eq!(LibrarySort::from_stored(mode.stored()), Some(mode));
        }
        assert_eq!(LibrarySort::from_stored("alphabetical"), None);
    }
}
