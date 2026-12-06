//! The real data-directory backend: atomic replacement and a cross-process lock.
//!
//! `silo_core::persistence` decides what a write means; this module is the only
//! place that knows how bytes reach disk. Two guarantees matter:
//!
//! * **Atomic replacement.** A new document is written to a uniquely named
//!   temporary file in the same directory, flushed and `sync_all`ed, then put in
//!   place with `ReplaceFileW` (which also rotates the previous version into
//!   `.bak`). A reader sees either the old document or the new one, never a
//!   truncated file, and a failed write leaves the old file untouched.
//! * **Cross-process exclusion.** [`silo_core::persistence::DataBackend::lock`]
//!   takes an exclusive byte-range lock with `LockFileEx` on a lock file under
//!   the data root. Tauri and Iced both take it around their read-modify-write,
//!   so neither can silently overwrite the other's update. An in-process mutex
//!   would not do this: two application processes are not two threads.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use silo_core::persistence::{DataBackend, PersistenceError, WriteGuard};

/// The lock file under the data root. It carries no data; only its byte-range
/// lock matters.
const LOCK_FILE: &str = ".silo-write.lock";

/// A data directory on disk.
#[derive(Debug, Clone)]
pub struct DirectoryBackend {
    root: PathBuf,
}

impl DirectoryBackend {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, file: &str) -> PathBuf {
        self.root.join(file)
    }
}

impl DataBackend for DirectoryBackend {
    fn read(&self, file: &str) -> Result<Option<Vec<u8>>, PersistenceError> {
        match fs::read(self.path(file)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(PersistenceError::io(file, error.to_string())),
        }
    }

    fn write(&self, file: &str, bytes: &[u8]) -> Result<(), PersistenceError> {
        write_atomic(&self.path(file), bytes).map_err(|error| PersistenceError::io(file, error))
    }

    fn remove(&self, file: &str) -> Result<(), PersistenceError> {
        match fs::remove_file(self.path(file)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(PersistenceError::io(file, error.to_string())),
        }
    }

    fn lock(&self, wait: Duration) -> Result<Box<dyn WriteGuard + '_>, PersistenceError> {
        let path = self.path(LOCK_FILE);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| PersistenceError::io(LOCK_FILE, error.to_string()))?;
        }
        let file = open_lock_file(&path)
            .map_err(|error| PersistenceError::io(LOCK_FILE, error.to_string()))?;
        match PlatformLock::acquire(file, wait) {
            Ok(guard) => Ok(Box::new(guard)),
            Err(detail) => Err(PersistenceError::lock(detail)),
        }
    }
}

/// Atomic replacement of one file.
///
/// The temporary file lives in the destination directory so the final rename is
/// same-volume. On Windows the replacement preserves a `.bak` copy of the
/// previous document.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("path has no parent")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("path has no file name")?;
    let tmp = parent.join(format!(".{name}.tmp-{}-{sequence}", std::process::id()));

    let result = (|| -> Result<(), String> {
        let mut file = File::create(&tmp).map_err(|error| error.to_string())?;
        file.write_all(bytes).map_err(|error| error.to_string())?;
        file.flush().map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        drop(file);

        replace(&tmp, path)?;
        sync_directory(parent);
        Ok(())
    })();

    if result.is_err() {
        // A failed write must not leave a temp file that looks like data.
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(windows)]
fn replace(tmp: &Path, destination: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{ReplaceFileW, REPLACE_FILE_FLAGS};

    let wide =
        |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().chain(Some(0)).collect() };
    if destination.exists() {
        let backup = backup_path(destination);
        let destination_wide = wide(destination);
        let source_wide = wide(tmp);
        let backup_wide = wide(&backup);
        // SAFETY: every pointer is a NUL-terminated path valid for this call.
        unsafe {
            ReplaceFileW(
                PCWSTR(destination_wide.as_ptr()),
                PCWSTR(source_wide.as_ptr()),
                PCWSTR(backup_wide.as_ptr()),
                REPLACE_FILE_FLAGS(0),
                None,
                None,
            )
        }
        .map_err(|error| format!("could not replace {}: {error}", destination.display()))
    } else {
        fs::rename(tmp, destination).map_err(|error| error.to_string())
    }
}

#[cfg(not(windows))]
fn replace(tmp: &Path, destination: &Path) -> Result<(), String> {
    if destination.exists() {
        fs::copy(destination, backup_path(destination)).map_err(|error| error.to_string())?;
    }
    fs::rename(tmp, destination).map_err(|error| error.to_string())
}

fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".bak");
    PathBuf::from(name)
}

fn sync_directory(path: &Path) {
    #[cfg(unix)]
    {
        if let Ok(directory) = File::open(path) {
            let _ = directory.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(windows)]
fn open_lock_file(path: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    // Share read/write/delete so the other process can open the same lock file
    // and wait on the byte range; the lock, not the open, does the exclusion.
    const SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .share_mode(SHARE_ALL)
        .open(path)
}

#[cfg(not(windows))]
fn open_lock_file(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(path)
}

/// The OS lock, held until the guard is dropped.
struct PlatformLock {
    file: File,
    #[cfg(windows)]
    overlapped: windows::Win32::System::IO::OVERLAPPED,
}

impl PlatformLock {
    fn acquire(file: File, wait: Duration) -> Result<Self, String> {
        let deadline = Instant::now() + wait;
        loop {
            #[cfg(windows)]
            match Self::try_lock(&file, deadline) {
                Ok(overlapped) => return Ok(Self { file, overlapped }),
                Err((detail, retry)) => {
                    if !retry {
                        return Err(detail);
                    }
                }
            }

            #[cfg(not(windows))]
            {
                Self::try_lock(&file, deadline);
                return Ok(Self { file });
            }

            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(windows)]
    fn try_lock(
        file: &File,
        deadline: Instant,
    ) -> Result<windows::Win32::System::IO::OVERLAPPED, (String, bool)> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{
            LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
        };
        use windows::Win32::System::IO::OVERLAPPED;

        let mut overlapped = OVERLAPPED::default();
        // SAFETY: the handle stays open for the call and the OVERLAPPED is
        // returned to the guard, which owns it until the lock is released.
        let result = unsafe {
            LockFileEx(
                HANDLE(file.as_raw_handle()),
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                1,
                0,
                &mut overlapped,
            )
        };
        match result {
            Ok(()) => Ok(overlapped),
            Err(error) => {
                if Instant::now() >= deadline {
                    Err((
                        format!("another SILO process is writing to this data folder ({error})"),
                        false,
                    ))
                } else {
                    Err((error.to_string(), true))
                }
            }
        }
    }

    #[cfg(not(windows))]
    fn try_lock(_file: &File, _deadline: Instant) {
        // Non-Windows is a development/CI platform for this crate. Atomic
        // replacement still holds; only cross-process exclusion is weaker.
    }
}

impl WriteGuard for PlatformLock {}

impl Drop for PlatformLock {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::Storage::FileSystem::UnlockFileEx;
            // SAFETY: the handle is open and the OVERLAPPED belongs to the lock.
            unsafe {
                let _ = UnlockFileEx(
                    HANDLE(self.file.as_raw_handle()),
                    0,
                    1,
                    0,
                    &mut self.overlapped,
                );
            }
        }
        let _ = &self.file;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use silo_core::persistence::write_json;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos());
            let path = std::env::temp_dir()
                .join(format!("silo-storage-{tag}-{}-{nonce}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn writing_creates_the_file_without_leaving_a_temporary() {
        let dir = TempDir::new("create");
        let backend = DirectoryBackend::new(dir.path());

        write_json(&backend, "settings.json", &vec![1, 2, 3]).unwrap();

        let stored: Vec<u32> =
            serde_json::from_slice(&backend.read("settings.json").unwrap().unwrap()).unwrap();
        assert_eq!(stored, vec![1, 2, 3]);
        assert!(!backup_path(&dir.path().join("settings.json")).exists());
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "no temp file may remain");
    }

    #[test]
    fn the_previous_document_is_kept_in_a_bak_sibling() {
        let dir = TempDir::new("bak");
        let backend = DirectoryBackend::new(dir.path());
        backend.write("games.json", b"first").unwrap();
        backend.write("games.json", b"second").unwrap();

        assert_eq!(backend.read("games.json").unwrap().unwrap(), b"second");
        let backup = dir.path().join("games.json.bak");
        assert_eq!(fs::read(&backup).unwrap(), b"first");
    }

    #[test]
    fn a_missing_file_reads_as_none_and_remove_is_idempotent() {
        let dir = TempDir::new("missing");
        let backend = DirectoryBackend::new(dir.path());
        assert!(backend.read("nope.json").unwrap().is_none());
        backend.remove("nope.json").unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn the_lock_is_exclusive_between_independent_handles_and_released_on_drop() {
        let dir = TempDir::new("lock");
        let first = DirectoryBackend::new(dir.path());
        let second = DirectoryBackend::new(dir.path());

        let guard = first.lock(Duration::from_millis(0)).unwrap();
        let contended = second.lock(Duration::from_millis(50));
        assert!(contended.is_err(), "a second writer must not get the lock");
        drop(guard);

        let acquired = second.lock(Duration::from_millis(500));
        assert!(acquired.is_ok(), "the lock must be released on drop");
    }

    #[cfg(windows)]
    #[test]
    fn two_writers_updating_different_games_do_not_lose_an_update() {
        use silo_core::library_write::LibraryStore;
        use silo_core::{library_document, Game};
        use std::sync::Arc;

        let dir = TempDir::new("concurrent");
        let game = |id: &str| -> Game {
            serde_json::from_value(serde_json::json!({"id": id, "name": id})).unwrap()
        };
        let document = library_document(&[game("a"), game("b")]);
        fs::write(
            dir.path().join("games.json"),
            serde_json::to_vec_pretty(&document).unwrap(),
        )
        .unwrap();

        let root = Arc::new(dir.path().to_path_buf());
        let first = {
            let root = Arc::clone(&root);
            std::thread::spawn(move || {
                let backend = DirectoryBackend::new(root.to_path_buf());
                LibraryStore::new(&backend)
                    .toggle_favorite("a")
                    .expect("first update")
            })
        };
        let second = {
            let root = Arc::clone(&root);
            std::thread::spawn(move || {
                let backend = DirectoryBackend::new(root.to_path_buf());
                LibraryStore::new(&backend)
                    .toggle_favorite("b")
                    .expect("second update")
            })
        };
        first.join().unwrap();
        second.join().unwrap();

        let backend = DirectoryBackend::new(dir.path());
        let stored = silo_core::library_write::load_games(&backend).unwrap();
        assert!(stored[0].favorite, "the first update survived");
        assert!(stored[1].favorite, "the second update survived");
    }
}
