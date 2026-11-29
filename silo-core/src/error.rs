//! Typed errors for library access.
//!
//! The Tauri application has always surfaced library problems as user-facing
//! strings, and those strings are quoted in dialogs and logs. Every message here
//! is therefore the same text the application already produced, so switching the
//! reader to `silo_core` does not change what a user sees.

use std::fmt;
use std::io;
use std::path::PathBuf;

#[derive(Debug)]
pub enum LibraryError {
    /// The library file is absent. A fresh installation looks like this.
    Missing(PathBuf),
    /// The file exists but could not be read.
    Io { path: PathBuf, source: io::Error },
    /// The file is not JSON in a shape SILO reads. The message is the exact
    /// text the application has always shown.
    Malformed(String),
    /// Written by a newer SILO, whose shape this build cannot safely read.
    UnsupportedSchema(u32),
    /// A shape this build has no migration step for.
    MissingMigration(u32),
}

impl fmt::Display for LibraryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LibraryError::Missing(path) => write!(formatter, "No library at {}", path.display()),
            LibraryError::Io { path, source } => {
                write!(formatter, "Could not read {}: {source}", path.display())
            }
            LibraryError::Malformed(detail) => write!(formatter, "{detail}"),
            LibraryError::UnsupportedSchema(found) => write!(
                formatter,
                "This file was written by a newer version of SILO (schema {found}). Update SILO first."
            ),
            LibraryError::MissingMigration(from) => write!(
                formatter,
                "This library needs a migration SILO does not have (from schema {from})."
            ),
        }
    }
}

impl std::error::Error for LibraryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LibraryError::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<LibraryError> for String {
    /// Keeps the historical `Result<_, String>` call sites working with the same
    /// wording.
    fn from(error: LibraryError) -> Self {
        error.to_string()
    }
}
