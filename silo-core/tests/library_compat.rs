//! Compatibility of `silo_core` with library files SILO has already written.
//!
//! The fixtures here are literal documents in the shapes released builds produce:
//! a versioned document, the bare array older builds wrote, a minimal record, and
//! a record with every field. They exist so a future refactor cannot quietly
//! rename a field or change a default and strand an existing library.

use serde_json::Value;
use silo_core::{library_document, parse_library_json, Game, LibraryError, LibraryRepository};

/// A representative modern record: every field a released build writes.
const FULL_RECORD: &str = r##"{
    "id": "1f0a2f8e-6d7c-4a1f-9d2e-7c2b5f0b9a11",
    "name": "Assassin's Creed",
    "exePath": "D:\\Games\\Assassin's Creed\\AC.exe",
    "wallpaper": "C:\\Users\\me\\AppData\\Roaming\\com.silo.launcher\\wallpapers\\1f0a2f8e-6d7c-4a1f-9d2e-7c2b5f0b9a11.jpg",
    "logoPath": "C:\\Users\\me\\AppData\\Roaming\\com.silo.launcher\\wallpapers\\logo_1f0a2f8e-6d7c-4a1f-9d2e-7c2b5f0b9a11.png",
    "fontFamily": "Inter",
    "fontColor": "#e8e8ee",
    "playtimeMinutes": 1234,
    "uncertainPlaytimeMinutes": 15,
    "sessionCount": 42,
    "lastPlayed": "2026-11-20T21:12:00Z",
    "status": "Playing",
    "addedAt": "2025-03-04T18:00:00Z",
    "savePath": "C:\\Users\\me\\Documents\\My Games\\AC",
    "savePathSource": "auto",
    "backupCount": 7,
    "isInstalled": true,
    "favorite": true,
    "tags": ["action", "stealth"],
    "sgdbId": "4231",
    "launchTarget": "game",
    "launchChildPath": "D:\\Games\\Assassin's Creed\\AC.exe"
}"##;

fn temp_root(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!(
        "silo_core_compat_{}_{}_{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn a_versioned_library_round_trips_field_for_field() {
    let document = format!(r#"{{"schemaVersion":1,"games":[{FULL_RECORD}]}}"#);

    let games = parse_library_json(&document).unwrap();
    assert_eq!(games.len(), 1);

    let game = &games[0];
    assert_eq!(game.id, "1f0a2f8e-6d7c-4a1f-9d2e-7c2b5f0b9a11");
    assert_eq!(game.name, "Assassin's Creed");
    assert_eq!(
        game.exe_path.as_deref(),
        Some(r"D:\Games\Assassin's Creed\AC.exe")
    );
    assert_eq!(game.playtime_minutes, 1234);
    assert_eq!(game.uncertain_playtime_minutes, 15);
    assert_eq!(game.session_count, 42);
    assert_eq!(game.last_played.as_deref(), Some("2026-11-20T21:12:00Z"));
    assert_eq!(game.stage(), "Playing");
    assert_eq!(game.font_color.as_deref(), Some("#e8e8ee"));
    assert!(game.favorite);
    assert_eq!(game.tags, ["action", "stealth"]);
    assert_eq!(game.backup_count, Some(7));
    assert_eq!(game.is_installed, Some(true));

    // Re-serializing must keep every on-disk name and value intact.
    let written = library_document(&games);
    let original: Value = serde_json::from_str(&document).unwrap();
    for key in [
        "id",
        "name",
        "exePath",
        "wallpaper",
        "logoPath",
        "fontFamily",
        "fontColor",
        "playtimeMinutes",
        "uncertainPlaytimeMinutes",
        "sessionCount",
        "lastPlayed",
        "status",
        "addedAt",
        "savePath",
        "savePathSource",
        "backupCount",
        "isInstalled",
        "favorite",
        "tags",
        "sgdbId",
        "launchTarget",
        "launchChildPath",
    ] {
        assert_eq!(
            written["games"][0].get(key),
            original["games"][0].get(key),
            "{key} changed on the way through silo_core"
        );
    }
    assert_eq!(
        written.as_object().unwrap().len(),
        2,
        "the document is exactly the version and the games"
    );
}

#[test]
fn the_pre_0_5_4_bare_array_still_loads() {
    let old = format!("[{FULL_RECORD}]");
    let games = parse_library_json(&old).unwrap();
    assert_eq!(games[0].name, "Assassin's Creed");
}

#[test]
fn a_minimal_record_loads_with_defaults() {
    let games =
        parse_library_json(r#"{"schemaVersion":1,"games":[{"id":"x","name":"Tiny"}]}"#).unwrap();

    let game = &games[0];
    assert_eq!(game.playtime_minutes, 0);
    assert_eq!(game.last_played, None);
    assert_eq!(game.stage(), "Playing");
    assert!(game.tags.is_empty());
    assert_eq!(game.wallpaper, None);
}

#[test]
fn unknown_fields_are_tolerated() {
    let games = parse_library_json(
        r#"{"schemaVersion":1,"games":[{"id":"x","name":"Tiny","futureField":42}],"futureTopLevel":{}}"#,
    )
    .unwrap();
    assert_eq!(games.len(), 1);
}

#[test]
fn malformed_and_missing_files_are_reported_not_guessed() {
    assert!(parse_library_json("").is_err());
    assert!(parse_library_json("[{").is_err());
    assert!(matches!(
        parse_library_json(r#"{"schemaVersion":2,"games":[]}"#),
        Err(LibraryError::UnsupportedSchema(2))
    ));

    let root = temp_root("missing");
    let repository = LibraryRepository::new(&root);

    assert!(matches!(repository.load(), Err(LibraryError::Missing(_))));
    assert!(repository.load_with_recovery().games.is_empty());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_loaded_library_can_be_queried_and_has_artwork_resolved() {
    let root = temp_root("fixture");
    std::fs::create_dir_all(root.join("wallpapers")).unwrap();
    std::fs::write(
        root.join("games.json"),
        r#"{"schemaVersion":1,"games":[
            {"id":"one","name":"One","wallpaper":"C:/gone/one.jpg"},
            {"id":"two","name":"Two"}
        ]}"#,
    )
    .unwrap();
    std::fs::write(root.join("wallpapers/one.jpg"), b"art").unwrap();

    let repository = LibraryRepository::new(&root);
    let load = repository.load_with_recovery();
    assert_eq!(load.games.len(), 2);

    let one = &load.games[0];
    let artwork = repository.artwork(one);
    assert_eq!(
        artwork.wallpaper.as_deref(),
        Some(root.join("wallpapers/one.jpg").as_path()),
        "a vanished stored path falls back to the conventional artwork file"
    );
    assert_eq!(artwork.logo, None);

    let two: Game = repository.get("two").unwrap().unwrap();
    assert!(repository.artwork(&two).is_empty());

    let _ = std::fs::remove_dir_all(root);
}
