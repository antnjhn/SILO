//! Reading `games.json` in every shape a released SILO has written.
//!
//! The document is `{ "schemaVersion": N, "games": [...] }`. Version 0 is the
//! bare array every release before 0.5.4 wrote, which a snapshot or an exported
//! ZIP can still hold. Migrations chain, so an old library is walked up to the
//! current shape one step at a time instead of being guessed at.
//!
//! Nothing here writes. Parsing a library and re-serializing it must produce the
//! same document, so opening a library never normalizes or reorders user data.

use serde_json::{json, Value};

use crate::error::LibraryError;
use crate::game::Game;

/// The schema version written into `games.json` and into every library zip.
///
/// Bump it and add the step for the old shape to `LIBRARY_MIGRATIONS`; a test
/// refuses a bump without one.
pub const LIBRARY_SCHEMA_VERSION: u32 = 1;

/// The on-disk shape of the library: the version beside the games, so a future
/// version can be recognised before it is misread.
pub fn library_document(games: &[Game]) -> Value {
    json!({
        "schemaVersion": LIBRARY_SCHEMA_VERSION,
        "games": games,
    })
}

/// One step from an older on-disk shape to the next.
struct LibraryMigration {
    from: u32,
    to: u32,
    apply: fn(Value) -> Result<Value, LibraryError>,
}

const LIBRARY_MIGRATIONS: &[LibraryMigration] = &[LibraryMigration {
    from: 0,
    to: 1,
    apply: wrap_bare_library,
}];

/// Schema 0: a bare array of games, which is what every version before 0.5.4
/// wrote and what an older snapshot still holds.
fn wrap_bare_library(value: Value) -> Result<Value, LibraryError> {
    if !value.is_array() {
        return Err(LibraryError::Malformed(
            "This library file is not in a shape SILO reads.".to_string(),
        ));
    }
    Ok(json!({ "schemaVersion": 1, "games": value }))
}

/// The version a document says it is. A bare array is schema 0 by definition;
/// a versioned object without a number is refused rather than guessed at.
fn document_version(value: &Value) -> Result<u32, LibraryError> {
    if value.is_array() {
        return Ok(0);
    }
    let Some(object) = value.as_object() else {
        return Err(LibraryError::Malformed(
            "This library file is not in a shape SILO reads.".to_string(),
        ));
    };
    object
        .get("schemaVersion")
        .and_then(|version| version.as_u64())
        .map(|version| version as u32)
        .ok_or_else(|| {
            LibraryError::Malformed("This library file has no schema version.".to_string())
        })
}

/// Walks `value` up to `target` using `steps`. A missing step is an error, not a
/// fallback: reading a shape nobody wrote a migration for is how a library file
/// ends up emptied.
fn migrate_library_document(
    mut value: Value,
    target: u32,
    steps: &[LibraryMigration],
) -> Result<Value, LibraryError> {
    let mut version = document_version(&value)?;
    if version > target {
        return Err(LibraryError::UnsupportedSchema(version));
    }
    while version < target {
        let step = steps
            .iter()
            .find(|step| step.from == version)
            .ok_or(LibraryError::MissingMigration(version))?;
        value = (step.apply)(value)?;
        version = step.to;
    }
    Ok(value)
}

/// Reads any shape a released SILO has written, by migrating it to the shape
/// this build reads. A library from a newer SILO is refused with its number
/// named, because reading it as this version's shape would lose data.
pub fn parse_library_json(text: &str) -> Result<Vec<Game>, LibraryError> {
    // A library edited by hand (or written by a tool that prefixes a UTF-8 BOM)
    // is still a library. serde_json rejects the BOM as an unexpected token, so
    // it is removed before parsing; SILO itself never writes one.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);

    let value: Value =
        serde_json::from_str(text).map_err(|error| LibraryError::Malformed(error.to_string()))?;
    let value = migrate_library_document(value, LIBRARY_SCHEMA_VERSION, LIBRARY_MIGRATIONS)?;
    let games = value.get("games").cloned().ok_or_else(|| {
        LibraryError::Malformed("This library file has no games in it.".to_string())
    })?;
    serde_json::from_value(games).map_err(|error| LibraryError::Malformed(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Game;

    fn one_game() -> Game {
        serde_json::from_str(r#"{"id":"g1","name":"Tunic"}"#).unwrap()
    }

    #[test]
    fn a_leading_utf8_bom_is_tolerated() {
        // What `Set-Content -Encoding UTF8` on Windows and several editors write.
        // SILO itself never writes a BOM, but a hand-edited library may have one.
        let games = parse_library_json(
            "\u{feff}{\"schemaVersion\":1,\"games\":[{\"id\":\"g1\",\"name\":\"Tunic\"}]}",
        )
        .unwrap();

        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "Tunic");
    }

    #[test]
    fn current_documents_round_trip() {
        let document = library_document(&[one_game()]);
        let games = parse_library_json(&document.to_string()).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "Tunic");
    }

    #[test]
    fn a_bare_array_is_schema_zero_and_still_reads() {
        let games = parse_library_json(r#"[{"id":"g1","name":"Tunic"}]"#).unwrap();
        assert_eq!(games.len(), 1);
    }

    #[test]
    fn an_empty_library_is_not_an_error() {
        assert!(parse_library_json(r#"{"schemaVersion":1,"games":[]}"#)
            .unwrap()
            .is_empty());
        assert!(parse_library_json("[]").unwrap().is_empty());
    }

    #[test]
    fn a_newer_schema_is_refused_by_name() {
        let error = parse_library_json(r#"{"schemaVersion":99,"games":[]}"#).unwrap_err();
        assert!(matches!(error, LibraryError::UnsupportedSchema(99)));
        assert!(error.to_string().contains("schema 99"));
    }

    #[test]
    fn malformed_documents_are_rejected_with_the_historical_wording() {
        assert_eq!(
            parse_library_json("{}").unwrap_err().to_string(),
            "This library file has no schema version."
        );
        assert_eq!(
            parse_library_json("null").unwrap_err().to_string(),
            "This library file is not in a shape SILO reads."
        );
        assert_eq!(
            parse_library_json(r#"{"schemaVersion":1}"#)
                .unwrap_err()
                .to_string(),
            "This library file has no games in it."
        );
        assert!(parse_library_json("not json at all").is_err());
    }

    #[test]
    fn every_schema_version_has_one_migration_step() {
        for version in 0..LIBRARY_SCHEMA_VERSION {
            let step = LIBRARY_MIGRATIONS
                .iter()
                .find(|step| step.from == version)
                .unwrap_or_else(|| panic!("schema {version} has no migration step"));
            assert_eq!(
                step.to,
                version + 1,
                "the step from schema {version} must land on the next version"
            );
        }
        assert!(LIBRARY_MIGRATIONS
            .iter()
            .all(|step| step.to <= LIBRARY_SCHEMA_VERSION));
    }

    #[test]
    fn a_missing_migration_is_reported_rather_than_skipped() {
        let error = migrate_library_document(serde_json::json!([]), 2, &[]).unwrap_err();
        assert!(error.to_string().contains("does not have"), "{error}");
    }

    #[test]
    fn parsing_does_not_rewrite_the_document() {
        let original = r#"[
            {"id":"a","name":"A","playtimeMinutes":5},
            {"id":"b","name":"B"}
        ]"#;

        let games = parse_library_json(original).unwrap();
        let written = library_document(&games);

        assert_eq!(written["schemaVersion"], 1);
        assert_eq!(written["games"][0]["id"], "a");
        assert_eq!(written["games"][1]["id"], "b");
        assert_eq!(written["games"][0]["playtimeMinutes"], 5);
    }
}
