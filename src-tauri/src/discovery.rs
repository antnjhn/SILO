/* ── discovery.rs — the Tauri adapter over the shared discovery services ─────
The model, the decisions file and every duplicate rule live in
`silo_core::discovery`; the scan lives in `silo_platform::discovery`. This module
only keeps the IPC command names and the AppHandle plumbing the renderer already
uses, so both applications record one decisions file through one locked,
atomic writer.

The file itself is still `discovery.json` beside `games.json`:

    {
      "version": 1,
      "enabled": true,
      "folders": ["C:\\Games"],
      "decisions": { "<install-folder>|<exe>": { "state": "pending", … } }
    }
───────────────────────────────────────────────────────────────────────── */

use tauri::AppHandle;

pub use silo_core::discovery::{
    candidate_key, install_dir_for, is_launcher_itself, keep_new_candidates, normalize_path, DiscoveryCandidate,
    DiscoveryDecision, DiscoveryStateView, DiscoveryStore, STATE_ADDED, STATE_IGNORED, STATE_PENDING,
};

use silo_platform::storage::DirectoryBackend;

fn backend(app: &AppHandle) -> DirectoryBackend {
    DirectoryBackend::new(crate::data_paths::data_paths(app).root())
}

pub fn load_store(app: &AppHandle) -> DiscoveryStore {
    silo_core::discovery::load(&backend(app))
}

fn save_store(app: &AppHandle, store: &DiscoveryStore) -> Result<(), String> {
    silo_core::discovery::save(&backend(app), store).map_err(String::from)
}

fn now_rfc3339() -> String {
    chrono::Local::now().to_rfc3339()
}

#[tauri::command]
pub fn get_discovery_state(app: AppHandle) -> DiscoveryStateView {
    load_store(&app).view()
}

#[tauri::command]
pub fn discovery_add_folder(app: AppHandle, path: String) -> Result<DiscoveryStateView, String> {
    // The same validation the native screen uses: absolute, existing folder.
    let folder = silo_platform::discovery::validate_folder(&path)?;
    let mut store = load_store(&app);
    store.add_folder(folder.to_string_lossy().into_owned());
    save_store(&app, &store)?;
    Ok(store.view())
}

#[tauri::command]
pub fn discovery_remove_folder(app: AppHandle, path: String) -> Result<DiscoveryStateView, String> {
    let mut store = load_store(&app);
    store.remove_folder(&path);
    save_store(&app, &store)?;
    Ok(store.view())
}

#[tauri::command]
pub fn discovery_set_enabled(app: AppHandle, enabled: bool) -> Result<DiscoveryStateView, String> {
    let mut store = load_store(&app);
    store.set_enabled(enabled);
    save_store(&app, &store)?;
    Ok(store.view())
}

/// Records what the user decided about one candidate. Closing the prompt does
/// not call this at all, which keeps a dismissed candidate pending.
#[tauri::command]
pub fn record_discovery_decision(
    app: AppHandle,
    candidate: DiscoveryCandidate,
    state: String,
) -> Result<DiscoveryStateView, String> {
    let mut store = load_store(&app);
    store.record(&candidate, &state, &now_rfc3339())?;
    save_store(&app, &store)?;
    Ok(store.view())
}

#[tauri::command]
pub fn clear_discovery_decision(app: AppHandle, key: String) -> Result<DiscoveryStateView, String> {
    let mut store = load_store(&app);
    store.clear_decision(&key);
    save_store(&app, &store)?;
    Ok(store.view())
}

/// "Reconsider ignored games": forget every rejection, leave `added` alone.
#[tauri::command]
pub fn reset_ignored_discoveries(app: AppHandle) -> Result<DiscoveryStateView, String> {
    let mut store = load_store(&app);
    store.reset_ignored();
    save_store(&app, &store)?;
    Ok(store.view())
}

/// Scan the registered folders for games that are not in the library yet.
///
/// Runs off the UI thread and never fails the caller: an unreadable folder is
/// logged and skipped, so a disconnected drive cannot break startup. The 30 s
/// cooldown applies to this process only and is unchanged.
#[tauri::command]
pub async fn discover_games(app: AppHandle) -> Vec<DiscoveryCandidate> {
    let store = load_store(&app);
    if !store.enabled || store.folders.is_empty() {
        return Vec::new();
    }
    if !scan_allowed_now() {
        log::info!("discovery scan skipped: a scan already ran moments ago");
        return Vec::new();
    }

    let games = crate::commands::get_games(app.clone());
    let library_paths: Vec<String> = games.iter().filter_map(|game| game.exe_path.clone()).collect();

    let own_exe = std::env::current_exe().ok();
    let own_dirs: Vec<std::path::PathBuf> = {
        let mut dirs = Vec::new();
        if let Some(exe) = own_exe.as_deref() {
            if let Some(parent) = exe.parent() {
                dirs.push(parent.to_path_buf());
            }
        }
        dirs.push(crate::data_paths::app_data_dir(&app));
        if let Ok(local) = app.path().app_local_data_dir() {
            dirs.push(local);
        }
        dirs
    };

    let folders = store.folders.clone();
    let own = own_exe.clone();
    let scanned = tauri::async_runtime::spawn_blocking(move || {
        silo_platform::discovery::scan_candidates(&folders, own.as_deref(), &own_dirs)
    })
    .await
    .unwrap_or_default();

    let mut store = load_store(&app);
    let fresh = keep_new_candidates(scanned, &library_paths, &store);
    let seen_at = now_rfc3339();
    silo_core::discovery::remember_pending(&mut store, &fresh, &seen_at);
    if !fresh.is_empty() {
        if let Err(error) = save_store(&app, &store) {
            log::warn!("discovery: could not save pending candidates: {}", error);
        }
    }
    log::info!("discovery: {} new candidate(s) to offer", fresh.len());
    fresh
}

use tauri::Manager;

// Scans run inside one process at most once every few seconds: the renderer
// asks once at startup, and a second request must not walk the folders again.
static LAST_SCAN: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
const RESCAN_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(30);

fn scan_allowed_now() -> bool {
    let mut last = match LAST_SCAN.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    match *last {
        Some(at) if at.elapsed() < RESCAN_COOLDOWN => false,
        _ => {
            *last = Some(std::time::Instant::now());
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use silo_core::persistence::MemoryBackend;

    fn decision(state: &str) -> DiscoveryDecision {
        DiscoveryDecision {
            state: state.to_string(),
            name: String::new(),
            exe_path: String::new(),
            install_dir: String::new(),
            seen_at: String::new(),
        }
    }

    fn candidate(key: &str, exe: &str) -> DiscoveryCandidate {
        DiscoveryCandidate {
            key: key.to_string(),
            name: key.to_string(),
            exe_path: exe.to_string(),
            install_dir: String::new(),
            folder: String::new(),
        }
    }

    #[test]
    fn normalize_path_ignores_case_and_separators() {
        assert_eq!(
            normalize_path("C:\\Games\\Hades\\Hades.exe"),
            normalize_path("c:/games/hades/hades.exe")
        );
        assert_eq!(normalize_path("C:\\Games\\"), "c:/games");
    }

    // Windows drive-letter paths: the grouping key is built from the path
    // components, so the cross-drive same-folder-name case only exists there.
    #[cfg(target_os = "windows")]
    #[test]
    fn candidate_key_groups_the_same_game_in_two_roots() {
        let a = candidate_key(
            std::path::Path::new("C:\\Games\\Hades"),
            std::path::Path::new("C:\\Games\\Hades\\Hades.exe"),
        );
        let b = candidate_key(
            std::path::Path::new("D:\\Backup\\Hades"),
            std::path::Path::new("D:\\Backup\\Hades\\Hades.exe"),
        );
        assert_eq!(a, b);
    }

    #[test]
    fn candidate_key_separates_games_in_the_same_base_folder_name() {
        let a = candidate_key(
            std::path::Path::new("C:\\Games\\Hades"),
            std::path::Path::new("C:\\Games\\Hades\\Hades.exe"),
        );
        let b = candidate_key(
            std::path::Path::new("C:\\Games\\Hades"),
            std::path::Path::new("C:\\Games\\Hades\\Hades2.exe"),
        );
        assert_ne!(a, b);
    }

    #[test]
    fn library_games_are_not_offered_again() {
        let store = DiscoveryStore::default();
        let fresh = keep_new_candidates(
            vec![
                candidate("hades|hades.exe", "c:/games/hades/hades.exe"),
                candidate("celeste|celeste.exe", "C:\\Games\\Celeste\\Celeste.exe"),
            ],
            &["C:\\Games\\Hades\\Hades.exe".to_string()],
            &store,
        );
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].key, "celeste|celeste.exe");
    }

    #[test]
    fn ignored_and_added_candidates_are_skipped_but_pending_is_kept() {
        let mut store = DiscoveryStore::default();
        store.decisions.insert("a|a.exe".into(), decision(STATE_IGNORED));
        store.decisions.insert("b|b.exe".into(), decision(STATE_ADDED));
        store.decisions.insert("c|c.exe".into(), decision(STATE_PENDING));

        let fresh = keep_new_candidates(
            vec![
                candidate("a|a.exe", "C:/G/a/a.exe"),
                candidate("b|b.exe", "C:/G/b/b.exe"),
                candidate("c|c.exe", "C:/G/c/c.exe"),
                candidate("d|d.exe", "C:/G/d/d.exe"),
            ],
            &[],
            &store,
        );
        let keys: Vec<&str> = fresh.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, vec!["c|c.exe", "d|d.exe"]);
    }

    #[test]
    fn the_store_round_trips_through_the_shared_backend() {
        let backend = MemoryBackend::new();
        let mut store = silo_core::discovery::load(&backend);
        store.add_folder("C:\\Games");
        store
            .record(&candidate("a|a.exe", "C:/G/a/a.exe"), STATE_IGNORED, "now")
            .unwrap();
        silo_core::discovery::save(&backend, &store).unwrap();

        let loaded = silo_core::discovery::load(&backend);
        assert_eq!(loaded.folders, vec!["C:\\Games".to_string()]);
        assert_eq!(loaded.decisions.len(), 1);
        assert_eq!(loaded.view().ignored.len(), 1);
    }

    #[test]
    fn a_missing_folder_is_reported_instead_of_panicking() {
        match silo_platform::discovery::scan_folder("C:\\__silo_no_such_folder__") {
            Ok(games) => assert!(games.is_empty()),
            Err(message) => assert!(!message.trim().is_empty()),
        }
    }
}
