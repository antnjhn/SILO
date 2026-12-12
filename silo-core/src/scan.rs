//! The Add game page's folder scan: which results are shown.
//!
//! The walk itself is OS work and lives in `silo_platform::discovery`, which
//! also decides what counts as a game executable. What is left is a rule: a
//! scan can turn up the same executable twice (two names, one path) and can
//! turn up hundreds of files, and the panel must show one list of a readable
//! size. That rule is here, so both frontends agree on it and it is testable
//! without a filesystem.

/// The most results the Add game panel shows after a folder scan.
pub const MAX_RESULTS: usize = 50;

/// Clean up a scan's output for display: drop later entries with the same
/// executable path (comparison ignores case, because Windows paths do), sort by
/// name and then path, and keep at most [`MAX_RESULTS`].
pub fn keep(results: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<(String, String)> = Vec::new();
    for (name, path) in results {
        let key = path.to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push((name, path));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    out.truncate(MAX_RESULTS);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, path: &str) -> (String, String) {
        (name.to_string(), path.to_string())
    }

    #[test]
    fn keeps_the_first_entry_for_each_path() {
        let kept = keep(vec![
            entry("Hades", "C:/Games/Hades/Hades.exe"),
            entry("Hades (copy)", "C:/Games/Hades/Hades.exe"),
            entry("Celeste", "C:/Games/Celeste/Celeste.exe"),
        ]);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].0, "Celeste");
        assert_eq!(kept[1].0, "Hades");
    }

    #[test]
    fn path_comparison_ignores_case() {
        let kept = keep(vec![
            entry("One", "C:/Games/One/Game.exe"),
            entry("Two", "c:/games/one/game.exe"),
        ]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, "One");
    }

    #[test]
    fn sorts_by_name_then_path() {
        let kept = keep(vec![
            entry("Zeta", "C:/Zeta/Zeta.exe"),
            entry("Alpha", "C:/Alpha/B.exe"),
            entry("Alpha", "C:/Alpha/A.exe"),
        ]);
        let names: Vec<&str> = kept.iter().map(|entry| entry.0.as_str()).collect();
        assert_eq!(names, ["Alpha", "Alpha", "Zeta"]);
        assert_eq!(kept[0].1, "C:/Alpha/A.exe");
    }

    #[test]
    fn caps_the_list_at_max_results() {
        let many: Vec<(String, String)> = (0..MAX_RESULTS + 10)
            .map(|index| entry(&format!("Game {index:03}"), &format!("C:/G/{index}.exe")))
            .collect();
        assert_eq!(keep(many).len(), MAX_RESULTS);
    }

    #[test]
    fn an_empty_scan_stays_empty() {
        assert!(keep(Vec::new()).is_empty());
    }
}
