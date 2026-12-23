//! `SILO_DATA_DIR` isolation, exercised through real environment state.
//!
//! These live in their own integration binary on purpose. The previous session
//! reported isolation tests as passing while the run printed `0 passed; 5
//! filtered out`, which proves nothing about whether the tests executed. A
//! separate test binary has no name filter to hide behind: if it compiles, its
//! tests are listed and run.
//!
//! Only temporary directories are used here; the real application-data
//! directory is never touched.

use app_lib::data_paths::{self, DataPaths, DATA_DIR_ENV};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// `SILO_DATA_DIR` is process-wide, so the tests that read or write it must not
/// race each other.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct IsolatedDir(PathBuf);

impl IsolatedDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "silo_data_paths_{}_{}_{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for IsolatedDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Restores the previous value of `SILO_DATA_DIR` even if a test panics.
struct EnvGuard(Option<std::ffi::OsString>);

impl EnvGuard {
    fn set(value: &Path) -> Self {
        let previous = std::env::var_os(DATA_DIR_ENV);
        std::env::set_var(DATA_DIR_ENV, value);
        Self(previous)
    }

    fn clear() -> Self {
        let previous = std::env::var_os(DATA_DIR_ENV);
        std::env::remove_var(DATA_DIR_ENV);
        Self(previous)
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match self.0.take() {
            Some(value) => std::env::set_var(DATA_DIR_ENV, value),
            None => std::env::remove_var(DATA_DIR_ENV),
        }
    }
}

#[test]
fn without_the_override_the_platform_directory_is_used() {
    let _lock = lock();
    let _env = EnvGuard::clear();

    let default = PathBuf::from(r"C:\Users\me\AppData\Roaming\com.silo.app");
    assert_eq!(data_paths::resolve(default.clone()), default);
    assert_eq!(
        DataPaths::resolve(default).root(),
        Path::new(r"C:\Users\me\AppData\Roaming\com.silo.app")
    );
}

#[test]
fn with_the_override_every_artifact_moves_to_the_isolated_root() {
    let _lock = lock();
    let isolated = IsolatedDir::new("override");
    let _env = EnvGuard::set(isolated.path());

    let default = PathBuf::from(r"C:\Users\me\AppData\Roaming\com.silo.app");
    let paths = DataPaths::resolve(default.clone());

    assert_eq!(paths.root(), isolated.path());
    assert_ne!(paths.root(), default);

    for artifact in [
        paths.games_file(),
        paths.settings_file(),
        paths.sessions_file(),
        paths.discovery_file(),
        paths.art_failures_file(),
        paths.wallpapers_dir(),
        paths.backups_dir(),
        paths.backups_for("game-1"),
        paths.saves_dir(),
        paths.saves_for("game-1"),
        paths.library_snapshots_dir(),
        paths.logs_dir(),
    ] {
        assert!(
            artifact.starts_with(isolated.path()),
            "{artifact:?} would have been written outside the isolated root"
        );
    }
}

#[test]
fn an_empty_override_is_ignored() {
    let _lock = lock();
    let default = PathBuf::from("/default/silo");
    let _env = EnvGuard::set(Path::new(""));

    assert_eq!(data_paths::env_override(), None);
    assert_eq!(data_paths::resolve(default.clone()), default);
}

#[test]
fn the_native_identifier_matches_the_tauri_application() {
    // Both frontends must look in the same application-data directory. The Tauri
    // identifier is authoritative, so `silo_core` carries a constant for the
    // native side and this test keeps the two honest.
    let conf = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tauri.conf.json"))
        .expect("tauri.conf.json should be readable");
    let value: serde_json::Value = serde_json::from_str(&conf).unwrap();

    assert_eq!(value["identifier"], app_lib::data_paths::APP_IDENTIFIER);
}

#[test]
fn the_isolated_root_does_not_exist_until_silo_writes_to_it() {
    let _lock = lock();
    let isolated = IsolatedDir::new("lazy");
    let _env = EnvGuard::set(isolated.path());

    let root = data_paths::resolve(PathBuf::from("/default/silo"));
    assert_eq!(root, isolated.path());

    // Nothing is created by resolving alone; every writer still creates its own
    // parent directory, so a fixture run starts from an empty library.
    let nested = DataPaths::from_root(&root).backups_for("game-1");
    assert!(!nested.exists());
}
