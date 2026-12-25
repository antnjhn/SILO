//! Reading the stores the user already has installed.
//!
//! The reference's `import_steam_library`, `import_epic_library` and
//! `import_gog_library` commands only *read*: Steam's `libraryfolders.vdf` and
//! `appmanifest_*.acf`, Epic's `.item` manifests under `%PROGRAMDATA%`, and GOG's
//! uninstall entries plus the conventional `C:\GOG Games` folder. Nothing is
//! written, and a store that is not installed simply yields nothing.
//!
//! The command layer then decided what was new and added each game through the
//! ordinary add path. That decision lives in [`fresh_candidates`], so the two
//! frontends can make it identically; the add itself stays with the caller.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::executable::{is_blacklisted_exe, score_exe_candidate};

/// Which store a candidate came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Store {
    Steam,
    Epic,
    Gog,
}

impl Store {
    /// The name the renderer showed, and the one used in every message.
    pub fn label(self) -> &'static str {
        match self {
            Store::Steam => "Steam",
            Store::Epic => "Epic",
            Store::Gog => "GOG",
        }
    }
}

/// One installed game a store knows about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreCandidate {
    pub name: String,
    pub source: String,
    #[serde(rename = "appId")]
    pub app_id: Option<String>,
    pub exe_path: Option<String>,
}

impl StoreCandidate {
    fn new(store: Store, name: String, app_id: Option<String>, exe_path: Option<PathBuf>) -> Self {
        Self {
            name,
            source: store.label().to_string(),
            app_id,
            exe_path: exe_path.map(|path| path.to_string_lossy().into_owned()),
        }
    }
}

/// Every installed game of one store, sorted by name as the reference sorted it.
pub fn library(store: Store) -> Vec<StoreCandidate> {
    match store {
        Store::Steam => steam_library(),
        Store::Epic => epic_library(),
        Store::Gog => gog_library(),
    }
}

/// The candidates the library does not already hold.
///
/// The reference compares both the executable and the name: the same game can
/// arrive from a store and from a folder scan, and those records do not always
/// agree on the executable.
pub fn fresh_candidates(
    existing: &[silo_core::Game],
    candidates: &[StoreCandidate],
) -> Vec<StoreCandidate> {
    let exes: HashSet<String> = existing
        .iter()
        .filter_map(|game| game.exe_path.as_deref())
        .map(|path| path.trim().replace('\\', "/").to_lowercase())
        .collect();
    let names: HashSet<String> = existing
        .iter()
        .map(|game| game.name.trim().to_lowercase())
        .filter(|name| !name.is_empty())
        .collect();

    candidates
        .iter()
        .filter(|candidate| {
            let Some(exe) = candidate
                .exe_path
                .as_deref()
                .map(str::trim)
                .filter(|exe| !exe.is_empty())
            else {
                return false;
            };
            let key = exe.trim().replace('\\', "/").to_lowercase();
            !exes.contains(&key) && !names.contains(&candidate.name.trim().to_lowercase())
        })
        .cloned()
        .collect()
}

// ── Steam ───────────────────────────────────────────────────────────────────

fn steam_install_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        use winreg::enums::HKEY_LOCAL_MACHINE;
        use winreg::RegKey;
        for (key, value) in [
            (r"SOFTWARE\WOW6432Node\Valve\Steam", "SteamPath"),
            (r"SOFTWARE\Valve\Steam", "SteamPath"),
        ] {
            if let Ok(steam) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(key) {
                if let Ok(path) = steam.get_value::<String, _>(value) {
                    return Some(PathBuf::from(path));
                }
            }
        }
        let fallback = PathBuf::from(r"C:\Program Files (x86)\Steam");
        fallback.is_dir().then_some(fallback)
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Every `steamapps` folder: the install's own, then each library listed in
/// `libraryfolders.vdf`.
fn steam_library_folders(steam_path: &Path) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    let main = steam_path.join("steamapps");
    if main.is_dir() {
        folders.push(main);
    }
    let vdf_path = steam_path.join("steamapps").join("libraryfolders.vdf");
    if let Ok(data) = fs::read_to_string(&vdf_path) {
        for path in library_folder_paths(&data) {
            let library = PathBuf::from(path).join("steamapps");
            if library.is_dir() && !folders.contains(&library) {
                folders.push(library);
            }
        }
    }
    folders
}

fn steam_library() -> Vec<StoreCandidate> {
    let Some(steam_path) = steam_install_path() else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for steamapps in steam_library_folders(&steam_path) {
        let Ok(entries) = fs::read_dir(&steamapps) else {
            continue;
        };
        for entry in entries.filter_map(|entry| entry.ok()) {
            let path = entry.path();
            let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !file_name.starts_with("appmanifest_") || !file_name.ends_with(".acf") {
                continue;
            }
            let app_id = file_name
                .trim_start_matches("appmanifest_")
                .trim_end_matches(".acf")
                .to_string();
            let Ok(data) = fs::read_to_string(&path) else {
                continue;
            };
            let Some(state) = app_state(&data) else {
                continue;
            };
            let name = state
                .iter()
                .find(|(key, _)| key == "name")
                .and_then(|(_, value)| value.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| app_id.clone());
            let exe = state
                .iter()
                .find(|(key, _)| key == "installdir")
                .and_then(|(_, value)| value.as_str())
                .and_then(|dir| find_best_game_exe(&steamapps.join("common").join(dir)));
            candidates.push(StoreCandidate::new(Store::Steam, name, Some(app_id), exe));
        }
    }
    candidates.sort_by_key(|candidate| candidate.name.to_lowercase());
    candidates
}

/// The `AppState` map of an `appmanifest_*.acf`.
fn app_state(data: &str) -> Option<Vec<(String, Vdf)>> {
    let root = vdf_parse(data)?;
    root.into_iter()
        .find(|(key, _)| key == "AppState")
        .and_then(|(_, value)| match value {
            Vdf::Map(entries) => Some(entries),
            Vdf::Str(_) => None,
        })
}

/// Every `path` a `libraryfolders.vdf` names.
///
/// Newer Steam writes `"1" { "path" "D:\\SteamLibrary" }`; older versions wrote
/// `"1" "D:\\SteamLibrary"`. Both shapes are read.
pub fn library_folder_paths(data: &str) -> Vec<String> {
    let Some(root) = vdf_parse(data) else {
        return Vec::new();
    };
    let Some((_, folders)) = root.iter().find(|(key, _)| key == "libraryfolders") else {
        return Vec::new();
    };
    let Vdf::Map(entries) = folders else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for (key, value) in entries {
        match value {
            Vdf::Map(inner) => {
                if let Some((_, Vdf::Str(path))) = inner.iter().find(|(key, _)| key == "path") {
                    paths.push(path.clone());
                }
            }
            Vdf::Str(path) if key.chars().all(|c| c.is_ascii_digit()) => paths.push(path.clone()),
            Vdf::Str(_) => {}
        }
    }
    paths
}

// ── Epic ────────────────────────────────────────────────────────────────────

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EpicManifest {
    display_name: Option<String>,
    app_name: Option<String>,
    install_location: Option<String>,
    launch_executable: Option<String>,
    main_game_executable: Option<String>,
}

fn epic_manifests_dir() -> Option<PathBuf> {
    let program_data = std::env::var("PROGRAMDATA").ok()?;
    Some(
        PathBuf::from(program_data)
            .join("Epic")
            .join("EpicGamesLauncher")
            .join("Data")
            .join("Manifests"),
    )
}

fn epic_library() -> Vec<StoreCandidate> {
    let Some(manifest_dir) = epic_manifests_dir() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&manifest_dir) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for entry in entries.filter_map(|entry| entry.ok()) {
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("item") {
            continue;
        }
        let Ok(data) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<EpicManifest>(&data) else {
            continue;
        };
        let Some(name) = manifest.display_name else {
            continue;
        };
        if name.trim().is_empty() {
            continue;
        }
        let exe = manifest.install_location.as_deref().and_then(|install| {
            manifest
                .launch_executable
                .as_deref()
                .map(|launch| Path::new(install).join(launch))
                .filter(|candidate| candidate.exists())
                .or_else(|| {
                    manifest
                        .main_game_executable
                        .as_deref()
                        .map(|main| Path::new(install).join(main))
                        .filter(|candidate| candidate.exists())
                })
        });
        candidates.push(StoreCandidate::new(
            Store::Epic,
            name,
            manifest.app_name,
            exe,
        ));
    }
    candidates.sort_by_key(|candidate| candidate.name.to_lowercase());
    candidates
}

// ── GOG ─────────────────────────────────────────────────────────────────────

/// Whether an uninstall entry describes a GOG game.
///
/// The reference accepted an entry when the publisher mentions GOG, the name
/// does, or the install folder is the conventional one.
pub fn is_gog_entry(name: &str, publisher: Option<&str>, install_location: Option<&str>) -> bool {
    publisher
        .map(|publisher| publisher.to_lowercase().contains("gog"))
        .unwrap_or(false)
        || name.to_lowercase().contains("gog")
        || install_location
            .map(|path| path.to_lowercase().contains("gog games"))
            .unwrap_or(false)
}

fn gog_library() -> Vec<StoreCandidate> {
    let mut candidates = gog_registry_candidates();

    let gog_root = PathBuf::from(r"C:\GOG Games");
    if let Ok(entries) = fs::read_dir(&gog_root) {
        for entry in entries.filter_map(|entry| entry.ok()) {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            if name.is_empty() {
                continue;
            }
            let exe = find_best_game_exe(&path);
            candidates.push(StoreCandidate::new(Store::Gog, name, None, exe));
        }
    }

    // Deduplicate by resolved executable: the registry entry and the folder
    // entry are often the same installation.
    let mut seen = HashSet::new();
    candidates.retain(|candidate| match &candidate.exe_path {
        Some(path) => seen.insert(path.to_lowercase()),
        None => true,
    });
    candidates.sort_by_key(|candidate| candidate.name.to_lowercase());
    candidates
}

#[cfg(target_os = "windows")]
fn gog_registry_candidates() -> Vec<StoreCandidate> {
    use winreg::enums::HKEY_LOCAL_MACHINE;
    use winreg::RegKey;

    let mut candidates = Vec::new();
    for root in [
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    ] {
        let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(root) else {
            continue;
        };
        for subkey_name in key.enum_keys().filter_map(|name| name.ok()) {
            let Ok(app) = key.open_subkey(&subkey_name) else {
                continue;
            };
            let Some(name) = app.get_value::<String, _>("DisplayName").ok() else {
                continue;
            };
            if name.trim().is_empty() {
                continue;
            }
            let publisher: Option<String> = app.get_value("Publisher").ok();
            let install_location: Option<String> = app.get_value("InstallLocation").ok();
            let display_icon: Option<String> = app.get_value("DisplayIcon").ok();
            if !is_gog_entry(&name, publisher.as_deref(), install_location.as_deref()) {
                continue;
            }

            let mut exe = None;
            if let Some(icon) = &display_icon {
                let icon_path = icon.split(',').next().unwrap_or(icon);
                let icon = PathBuf::from(icon_path);
                if icon.extension().and_then(|extension| extension.to_str()) == Some("exe")
                    && icon.exists()
                {
                    exe = Some(icon);
                }
            }
            if exe.is_none() {
                if let Some(location) = &install_location {
                    let location = Path::new(location);
                    if location.is_dir() {
                        exe = find_best_game_exe(location);
                    }
                }
            }
            candidates.push(StoreCandidate::new(Store::Gog, name, None, exe));
        }
    }
    candidates
}

#[cfg(not(target_os = "windows"))]
fn gog_registry_candidates() -> Vec<StoreCandidate> {
    Vec::new()
}

// ── Shared executable scanning ──────────────────────────────────────────────

/// The best executable inside a game folder, by the same score the folder scan
/// uses. Small files are skipped: they are launchers, crash reporters or
/// redistributables, never the game.
pub fn find_best_game_exe(game_dir: &Path) -> Option<PathBuf> {
    let dir_name = game_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_lowercase();
    let mut best: Option<(i32, PathBuf)> = None;
    for entry in walkdir::WalkDir::new(game_dir)
        .max_depth(3)
        .into_iter()
        .filter_map(|entry| entry.ok())
    {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("")
            .to_lowercase();
        if extension != "exe" {
            continue;
        }
        let file_name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        if is_blacklisted_exe(&file_name) {
            continue;
        }
        let Ok(metadata) = fs::metadata(path) else {
            continue;
        };
        if metadata.len() < 500_000 {
            continue;
        }
        let stem = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let score = score_exe_candidate(&stem, &dir_name, entry.depth(), metadata.len());
        if best.as_ref().map(|(best, _)| score > *best).unwrap_or(true) {
            best = Some((score, path.to_path_buf()));
        }
    }
    best.map(|(_, path)| path)
}

// ── Minimal Valve VDF parser ────────────────────────────────────────────────

/// One VDF value: a string, or a nested map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Vdf {
    Str(String),
    Map(Vec<(String, Vdf)>),
}

impl Vdf {
    fn as_str(&self) -> Option<&str> {
        match self {
            Vdf::Str(value) => Some(value),
            Vdf::Map(_) => None,
        }
    }
}

/// Split VDF text into quoted strings and braces. Unquoted bytes and
/// unterminated strings are skipped, as the reference's tokenizer did.
pub fn vdf_tokenize(input: &str) -> Vec<String> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut position = 0;
    while position < bytes.len() {
        match bytes[position] {
            byte if byte.is_ascii_whitespace() => position += 1,
            b'{' => {
                tokens.push("{".to_string());
                position += 1;
            }
            b'}' => {
                tokens.push("}".to_string());
                position += 1;
            }
            b'"' => {
                position += 1;
                let mut value = String::new();
                let mut closed = false;
                while position < bytes.len() {
                    let byte = bytes[position];
                    if byte == b'\\' {
                        position += 1;
                        if position < bytes.len() {
                            match bytes[position] {
                                b'n' => value.push('\n'),
                                b't' => value.push('\t'),
                                b'r' => value.push('\r'),
                                b'"' => value.push('"'),
                                b'\\' => value.push('\\'),
                                other => value.push(other as char),
                            }
                            position += 1;
                        }
                    } else if byte == b'"' {
                        position += 1;
                        closed = true;
                        break;
                    } else {
                        value.push(byte as char);
                        position += 1;
                    }
                }
                if closed {
                    tokens.push(value);
                }
            }
            _ => position += 1,
        }
    }
    tokens
}

/// Parse one VDF document into its top-level key/value pairs.
///
/// Unbalanced braces are a parse failure, not a partial result: a truncated
/// `libraryfolders.vdf` must not look like a library folder called "".
pub fn vdf_parse(input: &str) -> Option<Vec<(String, Vdf)>> {
    let tokens = vdf_tokenize(input);
    if tokens.is_empty() {
        return None;
    }
    let mut position = 0;
    let mut root = Vec::new();
    while position < tokens.len() {
        root.push(vdf_pair(&tokens, &mut position)?);
    }
    Some(root)
}

fn vdf_pair(tokens: &[String], position: &mut usize) -> Option<(String, Vdf)> {
    let key = tokens.get(*position)?.clone();
    *position += 1;
    if tokens.get(*position).map(String::as_str) == Some("{") {
        *position += 1;
        let mut entries = Vec::new();
        loop {
            match tokens.get(*position).map(String::as_str) {
                Some("}") => {
                    *position += 1;
                    break;
                }
                Some(_) => entries.push(vdf_pair(tokens, position)?),
                None => return None,
            }
        }
        Some((key, Vdf::Map(entries)))
    } else {
        let value = tokens.get(*position)?.clone();
        *position += 1;
        Some((key, Vdf::Str(value)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_manifest_yields_its_name_and_install_folder() {
        let data = "\"AppState\"\n{\n\t\"appid\"\t\t\"1234\"\n\t\"name\"\t\t\"Witcher 3\"\n\t\"installdir\"\t\"The Witcher 3\"\n}\n";
        let state = app_state(data).expect("AppState parses");
        let name = state
            .iter()
            .find(|(key, _)| key == "name")
            .and_then(|(_, value)| value.as_str());
        let install = state
            .iter()
            .find(|(key, _)| key == "installdir")
            .and_then(|(_, value)| value.as_str());
        assert_eq!(name, Some("Witcher 3"));
        assert_eq!(install, Some("The Witcher 3"));
    }

    #[test]
    fn library_folders_are_read_in_both_shapes_steam_wrote() {
        let modern = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\SteamLibrary\"\n\t}\n}";
        assert_eq!(
            library_folder_paths(modern),
            vec![
                r"C:\Program Files (x86)\Steam".to_string(),
                r"D:\SteamLibrary".to_string()
            ]
        );

        let legacy = "\"libraryfolders\"\n{\n\t\"1\"\t\t\"D:\\\\SteamLibrary\"\n\t\"TimeNextStatsReport\"\t\t\"0\"\n}";
        assert_eq!(
            library_folder_paths(legacy),
            vec![r"D:\SteamLibrary".to_string()],
            "an unkeyed entry is not a folder"
        );
    }

    #[test]
    fn a_truncated_vdf_is_not_a_library() {
        assert!(vdf_parse("\"libraryfolders\" { \"1\" { \"path\" \"D:\\Steam\" }").is_none());
        assert!(vdf_parse("").is_none());
        assert!(library_folder_paths("not a vdf {").is_empty());
    }

    #[test]
    fn gog_entries_are_recognised_by_publisher_name_or_folder() {
        assert!(is_gog_entry("Cyberpunk 2077", Some("GOG.com"), None));
        assert!(is_gog_entry("GOG Galaxy", None, None));
        assert!(is_gog_entry(
            "Some Game",
            Some("CD Projekt"),
            Some(r"D:\GOG Games\Some Game")
        ));
        assert!(!is_gog_entry(
            "Some Game",
            Some("Valve"),
            Some(r"D:\Steam\Some Game")
        ));
    }

    fn game(name: &str, exe: Option<&str>) -> silo_core::Game {
        let mut value = serde_json::json!({ "id": name, "name": name });
        if let Some(exe) = exe {
            value["exePath"] = serde_json::json!(exe);
        }
        serde_json::from_value(value).unwrap()
    }

    fn candidate(name: &str, exe: Option<&str>) -> StoreCandidate {
        StoreCandidate {
            name: name.to_string(),
            source: "Steam".to_string(),
            app_id: None,
            exe_path: exe.map(str::to_string),
        }
    }

    #[test]
    fn a_game_is_new_only_if_neither_its_exe_nor_its_name_is_known() {
        let existing = vec![
            game("Hades", Some(r"D:\Steam\Hades\hades.exe")),
            game("Tunic", None),
        ];
        let candidates = vec![
            candidate("Hades", Some(r"d:/steam/hades.exe")),
            candidate("TUNIC", Some(r"D:\Epic\Tunic\Tunic.exe")),
            candidate("Celeste", Some(r"D:\Steam\Celeste\Celeste.exe")),
        ];
        let fresh = fresh_candidates(&existing, &candidates);
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].name, "Celeste");
    }

    #[test]
    fn a_candidate_without_an_executable_is_never_added() {
        let fresh = fresh_candidates(&[], &[candidate("No Exe", None)]);
        assert!(fresh.is_empty(), "the add path needs something to launch");
    }

    #[test]
    fn store_labels_are_the_ones_the_messages_use() {
        assert_eq!(Store::Steam.label(), "Steam");
        assert_eq!(Store::Epic.label(), "Epic");
        assert_eq!(Store::Gog.label(), "GOG");
    }
}
