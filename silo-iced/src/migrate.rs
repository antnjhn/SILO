//! "Set up games from another PC".
//!
//! `migrate.js` runs two steps over a library that was made on another machine:
//! *relink* points a game whose save folder was recorded there at the matching
//! folder here, and *bring across* copies saves in for games that have nowhere
//! here to point — from the old PC's drive or from the game's own SILO backup.
//!
//! The Tauri application answers both with a machine survey that scans Steam
//! libraries and Proton/Wine prefixes for a folder it can tie to the game. The
//! shell has no such scan yet, so it answers with what it can prove: a folder is
//! usable when the recorded path is still a directory, and a game can be brought
//! across when SILO holds a backup of it. Anything else is named for the user to
//! set by hand in Edit, which is exactly what the reference does with a match it
//! will not act on by itself.
//!
//! Neither step deletes or moves anything.

use std::path::{Path, PathBuf};

use silo_core::Game;

/// One game that needs attention, with the reason in plain language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub game_id: String,
    pub game_name: String,
    /// The folder the library recorded, which is not usable here.
    pub recorded: String,
    pub reason: String,
}

/// What the Relink step found. Read-only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Survey {
    /// Games that record a save folder at all.
    pub with_folder: usize,
    /// Recorded folders that already work here.
    pub usable: usize,
    /// Games whose folder cannot be used on this machine.
    pub unresolved: Vec<Issue>,
}

impl Survey {
    /// The line the dialog shows when a relink has nothing it can apply.
    pub fn summary(&self) -> String {
        if self.with_folder == 0 {
            return "No game has a save folder recorded yet, so there is nothing to relink."
                .to_string();
        }
        let folders = format!(
            "{} {}",
            self.usable,
            if self.usable == 1 {
                "folder is"
            } else {
                "folders are"
            }
        );
        let by_hand = match self.unresolved.len() {
            0 => String::new(),
            1 => " 1 still needs setting by hand in Edit.".to_string(),
            count => format!(" {count} still need setting by hand in Edit."),
        };
        format!("Nothing to relink: {folders} already on this machine.{by_hand}")
    }
}

fn recorded_folder(game: &Game) -> Option<&str> {
    game.save_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
}

/// Classify every game's recorded save folder against this machine.
pub fn survey(games: &[Game]) -> Survey {
    let mut result = Survey::default();
    for game in games {
        let Some(recorded) = recorded_folder(game) else {
            continue;
        };
        result.with_folder += 1;
        if Path::new(recorded).is_dir() {
            result.usable += 1;
        } else {
            result.unresolved.push(Issue {
                game_id: game.id.clone(),
                game_name: game.name.clone(),
                recorded: recorded.to_string(),
                reason: format!(
                    "{recorded} does not exist on this machine. SILO has no scan that can tie a \
                     folder here to this game, so set the save folder in Edit."
                ),
            });
        }
    }
    result
}

/// One game whose saves can be copied in, with both ends named before anything
/// is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BringItem {
    pub game_id: String,
    pub game_name: String,
    /// The archive the saves come from.
    pub archive: PathBuf,
    /// The folder they land in on this machine.
    pub target: PathBuf,
}

/// What the Bring across step would do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BringPlan {
    pub ready: Vec<BringItem>,
    /// Games with nothing to copy in.
    pub missing: Vec<Issue>,
}

/// Plan a bring-across from the library's own SaveGuard backups.
///
/// A game can only be brought across when it records a save folder (the target
/// it should have here) and SILO holds an archive for it. The newest archive is
/// the source, because it is the one that reflects the save the user left.
pub fn plan_bring(games: &[Game], backups_root: &Path) -> BringPlan {
    let mut plan = BringPlan::default();
    for game in games {
        let Some(recorded) = recorded_folder(game) else {
            continue;
        };
        if Path::new(recorded).is_dir() {
            // Nothing to bring in: the folder already works here.
            continue;
        }
        let newest = newest_archive(&backups_root.join(&game.id));
        match newest {
            Some(archive) => plan.ready.push(BringItem {
                game_id: game.id.clone(),
                game_name: game.name.clone(),
                archive,
                target: PathBuf::from(recorded),
            }),
            None => plan.missing.push(Issue {
                game_id: game.id.clone(),
                game_name: game.name.clone(),
                recorded: recorded.to_string(),
                reason: format!(
                    "SILO has no backup of this game, so there are no saves to copy into \
                     {recorded}."
                ),
            }),
        }
    }
    plan
}

/// The newest `.zip` in one game's backup folder, whatever SILO named it.
fn newest_archive(folder: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(folder).ok()?;
    let mut best: Option<(String, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("zip") {
            continue;
        }
        let name = path.file_name()?.to_string_lossy().into_owned();
        if best.as_ref().is_none_or(|(seen, _)| name > *seen) {
            best = Some((name, path));
        }
    }
    best.map(|(_, path)| path)
}

/// The dialog's per-game report, as the reference prints it: the first eight
/// games named, then a count of the rest.
pub fn report(issues: &[Issue], lead: &str) -> String {
    if issues.is_empty() {
        return String::new();
    }
    let mut lines: Vec<String> = issues
        .iter()
        .take(8)
        .map(|issue| format!("• {}\n    {}", issue.game_name, issue.reason))
        .collect();
    if issues.len() > 8 {
        lines.push(format!("…and {} more.", issues.len() - 8));
    }
    format!("{lead}\n\n{}", lines.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: &str, name: &str, save: Option<&str>) -> Game {
        let mut value = serde_json::json!({ "id": id, "name": name, "tags": [] });
        if let Some(save) = save {
            value["savePath"] = serde_json::json!(save);
        }
        serde_json::from_value(value).unwrap()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("silo-migrate-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_usable_folder_is_not_an_issue_and_a_missing_one_is() {
        let dir = scratch("survey");
        let saves = dir.join("saves");
        std::fs::create_dir_all(&saves).unwrap();
        let games = vec![
            game("one", "Here", Some(&saves.to_string_lossy())),
            game("two", "Elsewhere", Some("/old-pc/Documents/Saves")),
            game("three", "No folder", None),
        ];
        let survey = survey(&games);
        assert_eq!(survey.with_folder, 2);
        assert_eq!(survey.usable, 1);
        assert_eq!(survey.unresolved.len(), 1);
        assert_eq!(survey.unresolved[0].game_name, "Elsewhere");
        assert!(
            survey
                .summary()
                .starts_with("Nothing to relink: 1 folder is")
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn with_no_recorded_folders_the_summary_says_so() {
        let survey = survey(&[game("one", "Only", None)]);
        assert_eq!(
            survey.summary(),
            "No game has a save folder recorded yet, so there is nothing to relink."
        );
    }

    #[test]
    fn bring_across_uses_the_newest_archive_and_names_what_it_cannot_reach() {
        let dir = scratch("bring");
        let backups = dir.join("backups");
        let one = backups.join("one");
        std::fs::create_dir_all(&one).unwrap();
        std::fs::write(one.join("manual_20240101-000000.zip"), b"a").unwrap();
        std::fs::write(one.join("manual_20240202-000000.zip"), b"b").unwrap();
        std::fs::write(one.join("notes.txt"), b"c").unwrap();

        let games = vec![
            game("one", "Has a backup", Some("/old-pc/one")),
            game("two", "No backup", Some("/old-pc/two")),
        ];
        let plan = plan_bring(&games, &backups);
        assert_eq!(plan.ready.len(), 1);
        assert!(
            plan.ready[0]
                .archive
                .to_string_lossy()
                .ends_with("manual_20240202-000000.zip")
        );
        assert_eq!(plan.missing.len(), 1);
        assert_eq!(plan.missing[0].game_name, "No backup");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_folder_that_works_is_left_out_of_the_plan() {
        let dir = scratch("skip");
        let saves = dir.join("saves");
        std::fs::create_dir_all(&saves).unwrap();
        let plan = plan_bring(
            &[game("one", "Works", Some(&saves.to_string_lossy()))],
            &dir.join("backups"),
        );
        assert!(plan.ready.is_empty());
        assert!(plan.missing.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_report_names_eight_games_then_counts_the_rest() {
        let issues: Vec<Issue> = (0..10)
            .map(|index| Issue {
                game_id: index.to_string(),
                game_name: format!("Game {index}"),
                recorded: String::new(),
                reason: "why".to_string(),
            })
            .collect();
        let text = report(&issues, "Lead:");
        assert!(text.starts_with("Lead:"));
        assert_eq!(text.matches("• ").count(), 8);
        assert!(text.contains("…and 2 more."));
    }
}
