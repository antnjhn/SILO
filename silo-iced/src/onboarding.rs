//! The four-step first-run setup.
//!
//! `onboarding.js` shows this once, on the first start with an empty library. It
//! asks the two things SILO cannot guess — where the games live and the
//! SteamGridDB key — offers the store libraries, then runs the first scan and
//! finishes. Nothing is added without an answer, so every step can be skipped.

/// How many steps the setup has.
pub const STEPS_COUNT: usize = 4;

/// The steps, in reference order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Folders,
    Artwork,
    Stores,
    Scan,
}

impl Step {
    pub const ALL: [Step; 4] = [Step::Folders, Step::Artwork, Step::Stores, Step::Scan];

    /// One-based position, for the rail's "1 of 4".
    pub fn number(self) -> usize {
        match self {
            Step::Folders => 1,
            Step::Artwork => 2,
            Step::Stores => 3,
            Step::Scan => 4,
        }
    }

    pub fn from_number(number: usize) -> Step {
        match number {
            2 => Step::Artwork,
            3 => Step::Stores,
            4 => Step::Scan,
            _ => Step::Folders,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Step::Folders => "Where are your games?",
            Step::Artwork => "Artwork, automatically.",
            Step::Stores => "Bring in your libraries.",
            Step::Scan => "Looking for games…",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Step::Folders => {
                "Point SILO at the folder your installed games live in — usually C:\\Games. \
                 Only the folders you list here are scanned, and SILO always asks before \
                 adding anything."
            }
            Step::Artwork => {
                "SILO pulls covers and hero images from SteamGridDB. It needs a free personal \
                 API key to do that — create one on your SteamGridDB profile, then paste it here."
            }
            Step::Stores => {
                "SILO can read the games Steam, Epic and GOG already have installed, and add \
                 them with their artwork. Pick a store. Nothing is imported unless you ask."
            }
            Step::Scan => {
                "The folders you listed are being scanned, in the same way Settings scans them."
            }
        }
    }

    /// The step's two buttons: the quiet one and the primary one.
    pub fn actions(self) -> (&'static str, &'static str) {
        match self {
            Step::Folders => ("Not now", "Continue"),
            Step::Artwork => ("Skip", "Save & continue"),
            Step::Stores => ("Skip", "Continue"),
            Step::Scan => ("", "Finish"),
        }
    }
}

/// The setup while it is on screen.
#[derive(Debug, Clone, Default)]
pub struct OnboardingState {
    pub step: usize,
    /// The key as typed; it reaches the settings on Save & continue.
    pub key: String,
    pub busy: bool,
    /// What the scan found, once it has finished.
    pub found: Option<usize>,
    /// The last line the setup itself produced.
    pub status: Option<String>,
}

impl OnboardingState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current(&self) -> Step {
        Step::from_number(self.step + 1)
    }

    /// Advance one step. The scan step is entered by advancing from Stores, so
    /// the caller knows when to start scanning.
    pub fn advance(&mut self) -> Step {
        self.step = (self.step + 1).min(Step::ALL.len() - 1);
        self.current()
    }

    /// "N new games found." once the scan is done, and nothing before it.
    pub fn scan_line(&self) -> Option<String> {
        let found = self.found?;
        Some(if found == 0 {
            "No new games were found.".to_string()
        } else {
            format!(
                "Found {found} new {}.",
                if found == 1 { "game" } else { "games" }
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_four_steps_report_one_based_positions() {
        for step in Step::ALL {
            assert_eq!(Step::from_number(step.number()), step);
        }
        assert_eq!(Step::Folders.title(), "Where are your games?");
        assert_eq!(Step::Scan.number(), 4);
    }

    #[test]
    fn every_step_but_the_last_has_a_quiet_way_out() {
        for step in Step::ALL {
            let (quiet, primary) = step.actions();
            assert!(!primary.is_empty(), "{step:?} needs a way forward");
            if step != Step::Scan {
                assert!(!quiet.is_empty(), "{step:?} needs a skip");
            }
        }
    }

    #[test]
    fn advancing_stops_at_the_last_step() {
        let mut state = OnboardingState::new();
        assert_eq!(state.current(), Step::Folders);
        assert_eq!(state.advance(), Step::Artwork);
        assert_eq!(state.advance(), Step::Stores);
        assert_eq!(state.advance(), Step::Scan);
        assert_eq!(state.advance(), Step::Scan, "the last step is the end");
    }

    #[test]
    fn the_scan_line_speaks_only_after_a_scan() {
        let mut state = OnboardingState::new();
        assert_eq!(state.scan_line(), None);
        state.found = Some(1);
        assert_eq!(state.scan_line().as_deref(), Some("Found 1 new game."));
        state.found = Some(3);
        assert_eq!(state.scan_line().as_deref(), Some("Found 3 new games."));
        state.found = Some(0);
        assert_eq!(
            state.scan_line().as_deref(),
            Some("No new games were found.")
        );
    }
}
