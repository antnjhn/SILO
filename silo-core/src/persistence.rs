//! The persistence port both frontends write through.
//!
//! `silo_core` owns *what* a file contains and *when* it is replaced; the
//! platform layer owns *how* bytes reach the disk, including atomic replacement
//! and the cross-process write lock. That split is what keeps this crate free of
//! Windows APIs and of Tauri/Iced, while still giving both applications one
//! write implementation.
//!
//! [`DataBackend`] is deliberately small: read a named file, atomically replace
//! it, remove it, and serialise writers for the duration of a read-modify-write.
//! Every key that SILO stores is a file name directly under the data root, so a
//! backend needs no path layout of its own.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Serialize;

/// How long a writer waits for the data directory's exclusive lock. Long enough
/// for another process to finish one small JSON write, short enough that a
/// wedged holder cannot freeze an application indefinitely.
pub const WRITE_LOCK_WAIT: Duration = Duration::from_secs(10);

/// One persistence failure, with the file it belongs to.
#[derive(Debug)]
pub enum PersistenceError {
    Io {
        file: String,
        detail: String,
    },
    /// The file exists but is not JSON SILO can read.
    Malformed {
        file: String,
        detail: String,
    },
    /// Writing the value to JSON failed before any file was touched.
    Serialize(String),
    /// The data directory's write lock could not be acquired.
    Lock(String),
}

impl PersistenceError {
    pub fn io(file: impl Into<String>, detail: impl Into<String>) -> Self {
        PersistenceError::Io {
            file: file.into(),
            detail: detail.into(),
        }
    }

    pub fn malformed(file: impl Into<String>, detail: impl Into<String>) -> Self {
        PersistenceError::Malformed {
            file: file.into(),
            detail: detail.into(),
        }
    }

    pub fn lock(detail: impl Into<String>) -> Self {
        PersistenceError::Lock(detail.into())
    }
}

impl fmt::Display for PersistenceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PersistenceError::Io { file, detail } => {
                write!(formatter, "Could not access {file}: {detail}")
            }
            PersistenceError::Malformed { file, detail } => {
                write!(formatter, "{file} could not be read: {detail}")
            }
            PersistenceError::Serialize(detail) => {
                write!(formatter, "Could not prepare the data to save: {detail}")
            }
            PersistenceError::Lock(detail) => {
                write!(formatter, "SILO's data folder is busy: {detail}")
            }
        }
    }
}

impl std::error::Error for PersistenceError {}

impl From<PersistenceError> for String {
    fn from(error: PersistenceError) -> Self {
        error.to_string()
    }
}

/// Held for the whole of a read-modify-write. Dropping it releases the
/// cross-process lock.
pub trait WriteGuard {}

/// A directory of SILO-owned JSON files.
///
/// Implementations must make [`DataBackend::write`] atomic from a reader's point
/// of view: after a crash a reader sees either the previous bytes or the new
/// bytes, never a prefix.
pub trait DataBackend: Send + Sync {
    /// Read `file`, or `None` when it does not exist.
    fn read(&self, file: &str) -> Result<Option<Vec<u8>>, PersistenceError>;

    /// Atomically replace `file`, keeping the previous version as a `.bak`
    /// sibling where the platform supports it.
    fn write(&self, file: &str, bytes: &[u8]) -> Result<(), PersistenceError>;

    /// Remove `file` if it exists.
    fn remove(&self, file: &str) -> Result<(), PersistenceError>;

    /// Acquire the data directory's exclusive write lock, waiting up to `wait`.
    ///
    /// The lock is what makes a read-modify-write safe across the Tauri and Iced
    /// processes: both take it around loading, mutating and saving.
    fn lock(&self, wait: Duration) -> Result<Box<dyn WriteGuard + '_>, PersistenceError>;
}

/// Serialise a value exactly as SILO writes its files: pretty JSON.
pub fn json_bytes<T: Serialize>(value: &T) -> Result<Vec<u8>, PersistenceError> {
    serde_json::to_vec_pretty(value).map_err(|error| PersistenceError::Serialize(error.to_string()))
}

/// Parse one named file, naming it in the error.
pub fn parse_json<T: DeserializeOwned>(file: &str, bytes: &[u8]) -> Result<T, PersistenceError> {
    // A UTF-8 BOM is what Windows editors and PowerShell append; JSON does not
    // allow it, but refusing the whole file over three bytes would discard a
    // valid library.
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    serde_json::from_slice(bytes)
        .map_err(|error| PersistenceError::malformed(file, error.to_string()))
}

/// Read and parse a file; a missing file is `None`.
pub fn read_json<T: DeserializeOwned>(
    backend: &dyn DataBackend,
    file: &str,
) -> Result<Option<T>, PersistenceError> {
    match backend.read(file)? {
        Some(bytes) => parse_json(file, &bytes).map(Some),
        None => Ok(None),
    }
}

/// Serialise and atomically write a file.
pub fn write_json<T: Serialize>(
    backend: &dyn DataBackend,
    file: &str,
    value: &T,
) -> Result<(), PersistenceError> {
    let bytes = json_bytes(value)?;
    backend.write(file, &bytes)
}

/// In-memory [`DataBackend`] for tests and for code paths that must not touch a
/// directory. It can be told to fail every write, which is how the failure paths
/// of the library and session stores are exercised without a broken disk.
#[derive(Debug, Default)]
pub struct MemoryBackend {
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    fail_writes: AtomicBool,
    locked: AtomicBool,
}

impl MemoryBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Seed a file with bytes, as if it already existed on disk.
    pub fn put(&self, file: &str, bytes: impl Into<Vec<u8>>) {
        self.files
            .lock()
            .expect("memory backend")
            .insert(file.to_string(), bytes.into());
    }

    /// Make every subsequent write fail, simulating a full or read-only disk.
    pub fn set_fail_writes(&self, fail: bool) {
        self.fail_writes.store(fail, Ordering::SeqCst);
    }

    pub fn get(&self, file: &str) -> Option<Vec<u8>> {
        self.files
            .lock()
            .expect("memory backend")
            .get(file)
            .cloned()
    }

    pub fn contains(&self, file: &str) -> bool {
        self.files
            .lock()
            .expect("memory backend")
            .contains_key(file)
    }

    /// Every file name currently stored, for assertions about side files.
    pub fn names(&self) -> Vec<String> {
        self.files
            .lock()
            .expect("memory backend")
            .keys()
            .cloned()
            .collect()
    }
}

impl WriteGuard for () {}

impl DataBackend for MemoryBackend {
    fn read(&self, file: &str) -> Result<Option<Vec<u8>>, PersistenceError> {
        Ok(self.get(file))
    }

    fn write(&self, file: &str, bytes: &[u8]) -> Result<(), PersistenceError> {
        if self.fail_writes.load(Ordering::SeqCst) {
            return Err(PersistenceError::io(file, "the disk is not writable"));
        }
        self.files
            .lock()
            .expect("memory backend")
            .insert(file.to_string(), bytes.to_vec());
        Ok(())
    }

    fn remove(&self, file: &str) -> Result<(), PersistenceError> {
        self.files.lock().expect("memory backend").remove(file);
        Ok(())
    }

    fn lock(&self, wait: Duration) -> Result<Box<dyn WriteGuard + '_>, PersistenceError> {
        // Match the real backend: wait for the holder instead of failing at
        // once, so two independent writers serialise the same way in tests.
        let deadline = std::time::Instant::now() + wait;
        loop {
            if !self.locked.swap(true, Ordering::SeqCst) {
                return Ok(Box::new(MemoryGuard { backend: self }));
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return Err(PersistenceError::lock(format!(
                    "another write is already in progress (waited {} ms)",
                    wait.as_millis()
                )));
            }
            std::thread::sleep((deadline - now).min(Duration::from_millis(5)));
        }
    }
}

struct MemoryGuard<'a> {
    backend: &'a MemoryBackend,
}

impl Drop for MemoryGuard<'_> {
    fn drop(&mut self) {
        self.backend.locked.store(false, Ordering::SeqCst);
    }
}

impl WriteGuard for MemoryGuard<'_> {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_reads_as_none_and_writes_round_trip() {
        let backend = MemoryBackend::new();
        assert!(read_json::<Vec<u32>>(&backend, "x.json").unwrap().is_none());

        write_json(&backend, "x.json", &vec![1, 2, 3]).unwrap();
        assert_eq!(
            read_json::<Vec<u32>>(&backend, "x.json").unwrap(),
            Some(vec![1, 2, 3])
        );
    }

    #[test]
    fn malformed_bytes_name_the_file_and_never_parse_as_empty() {
        let backend = MemoryBackend::new();
        backend.put("games.json", "{ nope");
        let error = read_json::<Vec<u32>>(&backend, "games.json").unwrap_err();
        assert!(error.to_string().contains("games.json"), "{error}");
    }

    #[test]
    fn a_utf8_bom_is_tolerated_when_reading_json() {
        let backend = MemoryBackend::new();
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(br#"{"games":[]}"#);
        backend.put("games.json", bytes);
        let parsed: serde_json::Value = read_json(&backend, "games.json").unwrap().unwrap();
        assert_eq!(parsed["games"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn a_failed_write_leaves_the_previous_bytes_untouched() {
        let backend = MemoryBackend::new();
        write_json(&backend, "x.json", &vec![1]).unwrap();
        backend.set_fail_writes(true);
        assert!(write_json(&backend, "x.json", &vec![2]).is_err());
        assert_eq!(
            read_json::<Vec<u32>>(&backend, "x.json").unwrap(),
            Some(vec![1])
        );
    }

    #[test]
    fn the_write_lock_is_exclusive_until_dropped() {
        let backend = MemoryBackend::new();
        let first = backend.lock(Duration::from_millis(0)).unwrap();
        assert!(backend.lock(Duration::from_millis(0)).is_err());
        drop(first);
        assert!(backend.lock(Duration::from_millis(0)).is_ok());
    }
}
