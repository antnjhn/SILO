//! The "new game found" prompt.
//!
//! `discovery.js` asks about the games a scan found one at a time: Add creates
//! the game through the normal add path, Don't Add is remembered forever, and
//! Not Now records nothing so the game is offered again another time. Closing
//! the card (Escape or the ✕) is also Not Now, never a rejection.

use silo_core::discovery::DiscoveryCandidate;

/// The queue the prompt walks, and where it has got to.
#[derive(Debug, Clone, Default)]
pub struct PromptState {
    pub candidates: Vec<DiscoveryCandidate>,
    pub index: usize,
}

impl PromptState {
    pub fn new(candidates: Vec<DiscoveryCandidate>) -> Self {
        Self {
            candidates,
            index: 0,
        }
    }

    pub fn current(&self) -> Option<&DiscoveryCandidate> {
        self.candidates.get(self.index)
    }

    /// "2 of 3 new games", or nothing when there is only one to ask about.
    pub fn progress_line(&self) -> Option<String> {
        if self.candidates.len() <= 1 {
            return None;
        }
        let total = self.candidates.len();
        Some(format!("{} of {total} new games", self.index + 1))
    }

    /// Move to the next candidate. Returns false when the queue is finished.
    pub fn advance(&mut self) -> bool {
        self.index += 1;
        self.index < self.candidates.len()
    }

    /// "Found in <folder>", the line the reference shows under the path.
    pub fn folder_line(&self) -> Option<String> {
        let folder = self.current().map(|candidate| candidate.folder.trim())?;
        if folder.is_empty() {
            None
        } else {
            Some(format!("Found in {folder}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(name: &str, folder: &str) -> DiscoveryCandidate {
        DiscoveryCandidate {
            key: name.to_lowercase(),
            name: name.to_string(),
            exe_path: format!("C:\\Games\\{name}\\{name}.exe"),
            install_dir: format!("C:\\Games\\{name}"),
            folder: folder.to_string(),
        }
    }

    #[test]
    fn one_candidate_has_no_progress_line() {
        let state = PromptState::new(vec![candidate("Hades", "C:\\Games")]);
        assert_eq!(state.progress_line(), None);
        assert_eq!(state.folder_line().as_deref(), Some("Found in C:\\Games"));
    }

    #[test]
    fn several_candidates_count_their_position() {
        let mut state = PromptState::new(vec![
            candidate("Hades", "C:\\Games"),
            candidate("Celeste", ""),
        ]);
        assert_eq!(state.progress_line().as_deref(), Some("1 of 2 new games"));
        assert!(state.advance());
        assert_eq!(state.progress_line().as_deref(), Some("2 of 2 new games"));
        assert_eq!(state.folder_line(), None, "an empty folder says nothing");
        assert!(!state.advance(), "the queue ends");
        assert!(state.current().is_none());
    }
}
