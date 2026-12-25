//! The rolling copies of `games.json` that make a bad import undoable.
//!
//! The desktop application wrote these from `rotate_library_snapshot` in its
//! command layer: a copy named `library-<timestamp>.json` in `library-backups/`,
//! at most one per hour, keeping the ten newest. The native frontend has to do
//! the same, or its Settings page would offer a restore list that is always
//! empty while the Tauri build's is not.
//!
//! The rules live here, away from the filesystem: which names count, whether a
//! new copy is due, and which of the existing copies have aged out. The platform
//! layer does the copying and deleting.

/// Name prefix every snapshot carries.
pub const SNAPSHOT_PREFIX: &str = "library-";
/// Extension every snapshot carries.
pub const SNAPSHOT_SUFFIX: &str = ".json";
/// How many snapshots are kept. The reference's `KEEP`.
pub const KEEP: usize = 10;
/// The shortest interval between two snapshots, in seconds. The reference's
/// `MIN_GAP_SECS`: library writes can happen many times a minute, and a copy per
/// write would rotate the useful history away in minutes.
pub const MIN_GAP_SECONDS: i64 = 3600;

/// Whether `name` is a snapshot file name.
///
/// A snapshot name is a bare file name inside the snapshot folder: the restore
/// command is given this string, so it must never be able to name a path.
pub fn is_snapshot_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['/', '\\'])
        && !name.contains("..")
        && name.starts_with(SNAPSHOT_PREFIX)
        && name.ends_with(SNAPSHOT_SUFFIX)
        && name.len() > SNAPSHOT_PREFIX.len() + SNAPSHOT_SUFFIX.len()
}

/// Whether a new snapshot should be written, given the age of the newest one.
///
/// `None` means there is no snapshot yet, which is always worth one.
pub fn snapshot_due(newest_age_seconds: Option<i64>) -> bool {
    match newest_age_seconds {
        None => true,
        Some(age) => age >= MIN_GAP_SECONDS,
    }
}

/// The snapshots that must be deleted to keep [`KEEP`] newest.
///
/// `oldest_first` is the snapshot list ordered oldest to newest, as the caller
/// read it from the folder's modification times. When a new snapshot is about to
/// be written the caller adds it to the end first, so the result never leaves
/// more than `KEEP` behind.
pub fn expired(oldest_first: &[String]) -> Vec<String> {
    if oldest_first.len() <= KEEP {
        return Vec::new();
    }
    oldest_first[..oldest_first.len() - KEEP].to_vec()
}

/// The timestamp a new snapshot file name uses, in the reference's format.
pub fn snapshot_name(timestamp: &str) -> String {
    format!("{SNAPSHOT_PREFIX}{timestamp}{SNAPSHOT_SUFFIX}")
}

/// Add snapshot entries absent from the live library, preserving existing records.
pub fn add_missing_games(live: &mut Vec<crate::Game>, snapshot: Vec<crate::Game>) -> usize {
    fn executable_key(path: &str) -> String {
        path.trim()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_lowercase()
    }
    let mut added = 0;
    for game in snapshot {
        let path = game
            .exe_path
            .as_deref()
            .map(executable_key)
            .filter(|p| !p.is_empty());
        let exists = live.iter().any(|existing| {
            existing.id == game.id
                || path.as_ref().is_some_and(|path| {
                    existing.exe_path.as_deref().map(executable_key).as_ref() == Some(path)
                })
        });
        if !exists {
            live.push(game);
            added += 1;
        }
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_bare_library_json_names_are_snapshots() {
        assert!(is_snapshot_name("library-20260116-120000.json"));
        assert!(!is_snapshot_name("library-backups/library-20260116.json"));
        assert!(!is_snapshot_name("..\\library-20260116.json"));
        assert!(!is_snapshot_name("library-.json"));
        assert!(!is_snapshot_name("games.json"));
        assert!(!is_snapshot_name("library-20260116-120000.json.bak"));
    }

    #[test]
    fn a_snapshot_is_due_when_none_exists_or_the_newest_is_an_hour_old() {
        assert!(snapshot_due(None));
        assert!(!snapshot_due(Some(0)));
        assert!(!snapshot_due(Some(MIN_GAP_SECONDS - 1)));
        assert!(snapshot_due(Some(MIN_GAP_SECONDS)));
        assert!(snapshot_due(Some(MIN_GAP_SECONDS * 3)));
    }

    #[test]
    fn only_the_oldest_copies_beyond_ten_expire() {
        let names = (0..12)
            .map(|index| snapshot_name(&format!("2026010{index}-120000")))
            .collect::<Vec<_>>();
        assert!(expired(&names[..KEEP]).is_empty());
        let gone = expired(&names);
        assert_eq!(gone, names[..2].to_vec(), "the two oldest are removed");
        assert_eq!(names.len() - gone.len(), KEEP);
    }
}
