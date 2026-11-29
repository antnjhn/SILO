//! Game discovery: the decisions file, candidate identity and duplicate rules.
//!
//! This is the domain half of what used to live entirely in the Tauri adapter.
//! The rules are unchanged, because existing `discovery.json` files must keep
//! meaning the same thing:
//!
//! * a candidate is identified by its install folder's name plus its executable's
//!   name, lowercased — not by a full path, which is what lets the same game in
//!   two registered folders, or in a folder that moved, keep one identity;
//! * a game already in the library (by normalised executable path) is never
//!   offered again;
//! * `ignored` and `added` decisions suppress a candidate; `pending` does not,
//!   so "Not now" asks again next launch;
//! * one scan queues each identity once.
//!
//! Nothing here touches a filesystem or a launcher. `silo-platform::discovery`
//! performs the scan and hands back plain candidates.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::persistence::{self, DataBackend, PersistenceError};

pub const DISCOVERY_FILE: &str = "discovery.json";

/// Discovered, and waiting for an answer. Kept across restarts: "Not now" must
/// not count as a rejection, so the candidate stays eligible next launch.
pub const STATE_PENDING: &str = "pending";
/// The user added it and the record was saved.
pub const STATE_ADDED: &str = "added";
/// The user said no. Never offered again until they reset the decision.
pub const STATE_IGNORED: &str = "ignored";

/// One remembered decision.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryDecision {
    pub state: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "exePath")]
    pub exe_path: String,
    #[serde(default, rename = "installDir")]
    pub install_dir: String,
    #[serde(default, rename = "seenAt")]
    pub seen_at: String,
}

/// The whole on-disk record. `#[serde(default)]` keeps an older or hand-edited
/// file working; unknown keys are ignored exactly as before.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DiscoveryStore {
    pub version: u32,
    pub enabled: bool,
    pub folders: Vec<String>,
    pub decisions: BTreeMap<String, DiscoveryDecision>,
}

impl Default for DiscoveryStore {
    fn default() -> Self {
        DiscoveryStore {
            version: 1,
            // Scanning is on by default, but nothing is scanned until the user
            // registers a folder: this flag never implies scanning a drive.
            enabled: true,
            folders: Vec::new(),
            decisions: BTreeMap::new(),
        }
    }
}

/// A game the scan believes is new. `key` is the remembered identity.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryCandidate {
    pub key: String,
    pub name: String,
    #[serde(rename = "exePath")]
    pub exe_path: String,
    #[serde(rename = "installDir")]
    pub install_dir: String,
    /// The registered folder this candidate was found under.
    pub folder: String,
}

/// What the settings screen renders.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryStateView {
    pub enabled: bool,
    pub folders: Vec<String>,
    pub ignored: Vec<DiscoveryDecisionView>,
    pub pending: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryDecisionView {
    pub key: String,
    pub name: String,
    #[serde(rename = "exePath")]
    pub exe_path: String,
    pub state: String,
}

impl DiscoveryStore {
    /// Enable or disable scanning. Disabling keeps every folder and decision.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Register a folder unless the same folder is already registered. The
    /// caller is responsible for checking that it exists before calling.
    pub fn add_folder(&mut self, path: impl Into<String>) {
        let path = path.into();
        let normalised = normalize_path(&path);
        if self
            .folders
            .iter()
            .any(|known| normalize_path(known) == normalised)
        {
            return;
        }
        self.folders.push(path);
    }

    pub fn remove_folder(&mut self, path: &str) {
        let normalised = normalize_path(path);
        self.folders
            .retain(|known| normalize_path(known) != normalised);
    }

    /// Record a decision for one candidate. The state must be one of the three
    /// constants; anything else is a programming error and is refused.
    pub fn record(
        &mut self,
        candidate: &DiscoveryCandidate,
        state: &str,
        seen_at: &str,
    ) -> Result<(), String> {
        if !matches!(state, STATE_ADDED | STATE_IGNORED | STATE_PENDING) {
            return Err("Unknown discovery decision".to_string());
        }
        self.decisions.insert(
            candidate.key.clone(),
            DiscoveryDecision {
                state: state.to_string(),
                name: candidate.name.clone(),
                exe_path: candidate.exe_path.clone(),
                install_dir: candidate.install_dir.clone(),
                seen_at: seen_at.to_string(),
            },
        );
        Ok(())
    }

    /// Forget every rejection, leave `added` alone.
    pub fn reset_ignored(&mut self) {
        self.decisions
            .retain(|_, decision| decision.state != STATE_IGNORED);
    }

    pub fn clear_decision(&mut self, key: &str) {
        self.decisions.remove(key);
    }

    pub fn view(&self) -> DiscoveryStateView {
        let ignored = self
            .decisions
            .iter()
            .filter(|(_, decision)| decision.state == STATE_IGNORED)
            .map(|(key, decision)| DiscoveryDecisionView {
                key: key.clone(),
                name: decision.name.clone(),
                exe_path: decision.exe_path.clone(),
                state: decision.state.clone(),
            })
            .collect();
        let pending = self
            .decisions
            .values()
            .filter(|decision| decision.state == STATE_PENDING)
            .count();
        DiscoveryStateView {
            enabled: self.enabled,
            folders: self.folders.clone(),
            ignored,
            pending,
        }
    }
}

/// Read the decisions file. A missing or malformed file is the default store,
/// which is what keeps a broken discovery file from stopping a scan.
pub fn load(backend: &dyn DataBackend) -> DiscoveryStore {
    match backend.read(DISCOVERY_FILE) {
        Ok(Some(bytes)) => persistence::parse_json(DISCOVERY_FILE, &bytes).unwrap_or_default(),
        _ => DiscoveryStore::default(),
    }
}

pub fn save(backend: &dyn DataBackend, store: &DiscoveryStore) -> Result<(), PersistenceError> {
    persistence::write_json(backend, DISCOVERY_FILE, store)
}

/// Path comparison form: lowercase, forward slashes, no trailing slash.
pub fn normalize_path(path: &str) -> String {
    let mut normalised = path.trim().replace('\\', "/").to_ascii_lowercase();
    while normalised.ends_with('/') && normalised.len() > 1 {
        normalised.pop();
    }
    normalised
}

fn file_name_lower(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// The identity a decision is remembered under: the install folder's name and
/// the executable's name, both lowercased.
pub fn candidate_key(install_dir: &Path, exe_path: &Path) -> String {
    let folder = file_name_lower(install_dir);
    let exe = file_name_lower(exe_path);
    format!("{}|{}", folder, exe)
}

/// The folder directly under the scan root that holds this executable. When the
/// exe sits directly in the root, its parent folder is the install folder.
pub fn install_dir_for(root: &Path, exe_path: &Path) -> PathBuf {
    let Ok(relative) = exe_path.strip_prefix(root) else {
        return exe_path.parent().map(Path::to_path_buf).unwrap_or_default();
    };
    let mut components = relative.components();
    match (components.next(), components.next()) {
        (Some(first), Some(_)) => root.join(first.as_os_str()),
        _ => root.to_path_buf(),
    }
}

/// True for SILO's own binaries and for anything inside its data folders.
pub fn is_launcher_itself(exe_path: &Path, own_exe: Option<&Path>, own_dirs: &[PathBuf]) -> bool {
    if let Some(own) = own_exe {
        if file_name_lower(exe_path) == file_name_lower(own) {
            return true;
        }
    }
    let name = file_name_lower(exe_path);
    if name == "silo.exe" || name == "silo-uninstall.exe" {
        return true;
    }
    let exe = normalize_path(&exe_path.to_string_lossy());
    own_dirs.iter().any(|dir| {
        let dir = normalize_path(&dir.to_string_lossy());
        !dir.is_empty() && (exe == dir || exe.starts_with(&format!("{dir}/")))
    })
}

/// Keep the candidates that deserve a prompt, in scan order, one per identity.
pub fn keep_new_candidates(
    candidates: Vec<DiscoveryCandidate>,
    library_paths: &[String],
    store: &DiscoveryStore,
) -> Vec<DiscoveryCandidate> {
    let library: Vec<String> = library_paths
        .iter()
        .map(|path| normalize_path(path))
        .collect();
    let mut seen: HashMap<String, ()> = HashMap::new();
    let mut out = Vec::new();

    for candidate in candidates {
        let exe = normalize_path(&candidate.exe_path);
        if library.iter().any(|known| known == &exe) {
            continue;
        }
        match store
            .decisions
            .get(&candidate.key)
            .map(|d| d.state.as_str())
        {
            Some(STATE_IGNORED) | Some(STATE_ADDED) => continue,
            _ => {}
        }
        if seen.insert(candidate.key.clone(), ()).is_some() {
            continue;
        }
        out.push(candidate);
    }
    out
}

/// Mark every candidate of one scan pending, so a dismissed prompt is asked
/// again next time.
pub fn remember_pending(
    store: &mut DiscoveryStore,
    candidates: &[DiscoveryCandidate],
    seen_at: &str,
) {
    for candidate in candidates {
        let _ = store.record(candidate, STATE_PENDING, seen_at);
    }
}

/// What importing selected candidates changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryImport {
    /// Records added to the library, in selection order.
    pub added: Vec<crate::Game>,
    /// Candidates skipped because the library already had them, with the
    /// existing record's name. A rediscovered game never creates a second entry.
    pub skipped: Vec<String>,
}

/// Add the selected candidates to the library under its exclusive lock.
///
/// The duplicate rule is the one `add_game` has always applied: the same
/// executable identity (case- and separator-insensitive) or the same name means
/// "already in your library". Identical names are only treated as duplicates
/// here because the caller selected an actual discovered installation; two
/// different games that merely share a name still keep separate identities in
/// the decisions file.
pub fn import_candidates(
    backend: &dyn DataBackend,
    store: &mut DiscoveryStore,
    candidates: &[DiscoveryCandidate],
    seen_at: &str,
) -> Result<DiscoveryImport, PersistenceError> {
    let mut added = Vec::new();
    let mut skipped = Vec::new();
    let mut games = crate::library_write::load_games(backend)?;

    for candidate in candidates {
        let exe = normalize_path(&candidate.exe_path);
        let name = candidate.name.trim().to_lowercase();
        let existing = games.iter().find(|game| {
            let same_exe = game
                .exe_path
                .as_deref()
                .map(normalize_path)
                .is_some_and(|known| known == exe);
            let same_name = !name.is_empty() && game.name.trim().to_lowercase() == name;
            same_exe || same_name
        });
        if let Some(existing) = existing {
            skipped.push(format!("{} is already in your library.", existing.name));
            let _ = store.record(candidate, STATE_ADDED, seen_at);
            continue;
        }

        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0);
        let game = crate::Game {
            id: format!("{}-{}", millis, added.len()),
            name: candidate.name.clone(),
            exe_path: Some(candidate.exe_path.clone()),
            wallpaper: None,
            logo_path: None,
            font_family: None,
            font_color: None,
            playtime_minutes: 0,
            uncertain_playtime_minutes: 0,
            session_count: 0,
            last_played: None,
            status: None,
            added_at: format!("{:?}", std::time::SystemTime::now()),
            save_path: None,
            save_path_source: None,
            backup_count: Some(5),
            is_installed: Some(true),
            favorite: false,
            tags: Vec::new(),
            sgdb_id: None,
            launch_target: None,
            launch_child_path: None,
            exe_dir: None,
        };
        games.push(game.clone());
        let _ = store.record(candidate, STATE_ADDED, seen_at);
        added.push(game);
    }

    if !added.is_empty() {
        crate::library_write::save_games(backend, &games)?;
    }
    Ok(DiscoveryImport { added, skipped })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::MemoryBackend;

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

    #[cfg(target_os = "windows")]
    #[test]
    fn the_same_game_in_two_roots_shares_one_identity() {
        let a = candidate_key(
            Path::new("C:\\Games\\Hades"),
            Path::new("C:\\Games\\Hades\\Hades.exe"),
        );
        let b = candidate_key(
            Path::new("D:\\Backup\\Hades"),
            Path::new("D:\\Backup\\Hades\\Hades.exe"),
        );
        assert_eq!(a, b);
    }

    #[test]
    fn different_executables_in_one_folder_are_different_games() {
        let a = candidate_key(
            Path::new("C:\\Games\\Hades"),
            Path::new("C:\\Games\\Hades\\Hades.exe"),
        );
        let b = candidate_key(
            Path::new("C:\\Games\\Hades"),
            Path::new("C:\\Games\\Hades\\Hades2.exe"),
        );
        assert_ne!(a, b);
    }

    #[test]
    fn installed_games_are_not_offered_again() {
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
    fn ignored_and_added_are_skipped_but_pending_is_kept() {
        let mut store = DiscoveryStore::default();
        store
            .decisions
            .insert("a|a.exe".into(), decision(STATE_IGNORED));
        store
            .decisions
            .insert("b|b.exe".into(), decision(STATE_ADDED));
        store
            .decisions
            .insert("c|c.exe".into(), decision(STATE_PENDING));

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
    fn one_scan_queues_an_identity_once() {
        let store = DiscoveryStore::default();
        let fresh = keep_new_candidates(
            vec![
                candidate("hades|hades.exe", "C:/Games/Hades/Hades.exe"),
                candidate("hades|hades.exe", "D:/Backup/Hades/Hades.exe"),
            ],
            &[],
            &store,
        );
        assert_eq!(fresh.len(), 1);
    }

    #[test]
    fn the_store_round_trips_through_the_backend_and_tolerates_a_missing_file() {
        let backend = MemoryBackend::new();
        assert!(load(&backend).folders.is_empty());
        assert!(load(&backend).enabled);

        let mut store = load(&backend);
        store.add_folder("C:\\Games");
        store.add_folder("c:/games/");
        assert_eq!(
            store.folders.len(),
            1,
            "a duplicate spelling is the same folder"
        );
        store
            .record(
                &candidate("hades|hades.exe", "C:/G/Hades/Hades.exe"),
                STATE_IGNORED,
                "now",
            )
            .unwrap();
        save(&backend, &store).unwrap();

        let loaded = load(&backend);
        assert_eq!(loaded.folders, vec!["C:\\Games".to_string()]);
        assert_eq!(loaded.decisions.len(), 1);
        assert_eq!(loaded.view().ignored.len(), 1);
    }

    #[test]
    fn a_malformed_store_reads_as_defaults_instead_of_failing() {
        let backend = MemoryBackend::new();
        backend.put(DISCOVERY_FILE, "{ not json");
        let store = load(&backend);
        assert!(store.enabled);
        assert!(store.folders.is_empty());
    }

    #[test]
    fn unknown_decisions_are_refused_and_reset_only_clears_rejections() {
        let mut store = DiscoveryStore::default();
        let first = candidate("a|a.exe", "C:/G/a/a.exe");
        assert!(store.record(&first, "maybe", "now").is_err());

        store.record(&first, STATE_IGNORED, "now").unwrap();
        store
            .record(&candidate("b|b.exe", "C:/G/b/b.exe"), STATE_ADDED, "now")
            .unwrap();
        store.reset_ignored();
        assert_eq!(store.decisions.len(), 1);
        assert_eq!(store.view().ignored.len(), 0);
    }

    #[test]
    fn removing_a_folder_matches_case_and_separators() {
        let mut store = DiscoveryStore::default();
        store.add_folder("C:\\Games");
        store.remove_folder("c:/games/");
        assert!(store.folders.is_empty());
    }

    #[test]
    fn a_launcher_install_is_never_a_candidate() {
        let own = PathBuf::from("C:\\Users\\me\\AppData\\Local\\SILO\\silo.exe");
        let dirs = vec![PathBuf::from("C:\\Users\\me\\AppData\\Local\\SILO")];
        assert!(is_launcher_itself(&own, Some(&own), &dirs));
        assert!(is_launcher_itself(
            Path::new("C:\\Users\\me\\AppData\\Local\\SILO\\silo-uninstall.exe"),
            None,
            &dirs
        ));
        assert!(!is_launcher_itself(
            Path::new("C:\\Games\\Hades\\Hades.exe"),
            Some(&own),
            &dirs
        ));
    }
}
