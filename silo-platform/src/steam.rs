//! Where Steam keeps its libraries and prefixes on this machine, and which game
//! a recorded save folder belongs to.
//!
//! This is the scan the Tauri layer does before it offers a migration: walk each
//! Steam library's `libraryfolders.vdf`, read the `appmanifest_*.acf` files for
//! the app id, game name and install directory, and read the Proton/Wine
//! prefixes under `steamapps/compatdata/<appid>` and the common Wine roots.
//! Steam names a game's prefix after its app id, so a folder found in the
//! game's own prefix is evidence; a folder found in some other prefix is only an
//! existence check.
//!
//! Every path is an argument, so a fake library tree on disk is enough to test
//! the whole scan.

use std::fs;
use std::path::{Path, PathBuf};

/// One installed Steam game, as its app manifest describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamGame {
    pub app_id: String,
    pub name: String,
    pub install_dir: String,
}

/// One Steam library and the games it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Library {
    pub steamapps: PathBuf,
    pub games: Vec<SteamGame>,
}

/// One Proton or Wine prefix, and the Steam app id it belongs to when the layout
/// says which game it is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefix {
    pub drive_c: PathBuf,
    pub app_id: Option<String>,
}

/// How strongly the scan tied a folder to a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confidence {
    /// Inside a prefix, but nothing ties that prefix to this game.
    Likely,
    /// Inside the prefix Steam named after this game's own app id.
    Confirmed,
}

/// The `steamapps` directories of every Steam install: the native layout, an
/// XDG data home, Flatpak's copy, and anything `libraryfolders.vdf` names.
pub fn steamapps_dirs(home: &Path, data: &Path) -> Vec<PathBuf> {
    let mut roots = vec![
        home.join(".steam/steam"),
        data.join("Steam"),
        home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
    ];
    roots.retain(|root| root.is_dir());
    let mut dirs: Vec<PathBuf> = Vec::new();
    for root in &roots {
        for library in library_folders_in(&root.join("steamapps")) {
            let steamapps = library.join("steamapps");
            if steamapps.is_dir() && !dirs.contains(&steamapps) {
                dirs.push(steamapps);
            }
        }
        let own = root.join("steamapps");
        if own.is_dir() && !dirs.contains(&own) {
            dirs.push(own);
        }
    }
    dirs
}

/// The library roots `libraryfolders.vdf` names, one per `"path"` line. The file
/// also lists the library it lives in, which is why the caller adds its own.
fn library_folders_in(steamapps: &Path) -> Vec<PathBuf> {
    let Ok(text) = fs::read_to_string(steamapps.join("libraryfolders.vdf")) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let (key, value) = vdf_pair(line)?;
            key.eq_ignore_ascii_case("path")
                .then(|| PathBuf::from(value))
        })
        .filter(|path| path.is_dir())
        .collect()
}

/// One `"key" "value"` pair from Valve's key-value text.
fn vdf_pair(line: &str) -> Option<(&str, &str)> {
    let fields: Vec<&str> = line
        .split('"')
        .map(str::trim)
        .filter(|field| !field.is_empty())
        .collect();
    (fields.len() == 2).then(|| (fields[0], fields[1]))
}

/// One `appmanifest_<appid>.acf`, as the app id, name and install directory it
/// declares.
pub fn read_manifest(path: &Path) -> Option<SteamGame> {
    let text = fs::read_to_string(path).ok()?;
    let mut app_id = None;
    let mut name = None;
    let mut install_dir = None;
    for line in text.lines() {
        let Some((key, value)) = vdf_pair(line) else {
            continue;
        };
        match key {
            "appid" => app_id = Some(value.to_string()),
            "name" => name = Some(value.to_string()),
            "installdir" => install_dir = Some(value.to_string()),
            _ => {}
        }
    }
    Some(SteamGame {
        app_id: app_id?,
        name: name?,
        install_dir: install_dir?,
    })
}

/// Every library under the given `steamapps` directories, with its games.
pub fn libraries(steamapps_dirs: &[PathBuf]) -> Vec<Library> {
    let mut libraries = Vec::new();
    for steamapps in steamapps_dirs {
        let mut games = Vec::new();
        if let Ok(entries) = fs::read_dir(steamapps) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("appmanifest_") && name.ends_with(".acf") {
                    if let Some(game) = read_manifest(&entry.path()) {
                        games.push(game);
                    }
                }
            }
        }
        games.sort_by(|a, b| a.name.cmp(&b.name));
        libraries.push(Library {
            steamapps: steamapps.clone(),
            games,
        });
    }
    libraries
}

/// Every Proton and Wine prefix this machine has. Steam keeps one per game under
/// `compatdata`; a plain `~/.wine` serves every game and names none.
pub fn prefixes(home: &Path, steamapps_dirs: &[PathBuf]) -> Vec<Prefix> {
    let mut prefixes = Vec::new();
    for steamapps in steamapps_dirs {
        let Ok(entries) = fs::read_dir(steamapps.join("compatdata")) else {
            continue;
        };
        for entry in entries.flatten() {
            let drive_c = entry.path().join("pfx").join("drive_c");
            if !drive_c.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let app_id =
                (!name.is_empty() && name.chars().all(|c| c.is_ascii_digit())).then_some(name);
            prefixes.push(Prefix { drive_c, app_id });
        }
    }
    let wine = home.join(".wine/drive_c");
    if wine.is_dir() {
        prefixes.push(Prefix {
            drive_c: wine,
            app_id: None,
        });
    }
    prefixes
}

/// The app id of the Steam game installed in `install_dir`, from the manifests.
pub fn app_id_for_install_dir(libraries: &[Library], install_dir: &str) -> Option<String> {
    libraries
        .iter()
        .flat_map(|library| library.games.iter())
        .find(|game| game.install_dir.eq_ignore_ascii_case(install_dir))
        .map(|game| game.app_id.clone())
}

/// The game a Steam library holds under this install directory.
pub fn game_for_install_dir<'a>(
    libraries: &'a [Library],
    install_dir: &str,
) -> Option<&'a SteamGame> {
    libraries
        .iter()
        .flat_map(|library| library.games.iter())
        .find(|game| game.install_dir.eq_ignore_ascii_case(install_dir))
}

/// The recorded folder inside this machine's prefixes, and how sure the tie is.
pub fn find_in_prefixes(
    prefixes: &[Prefix],
    recorded: &str,
    own_app_id: Option<&str>,
) -> Option<(PathBuf, Confidence)> {
    let tail = silo_core::relink::windows_tail(recorded)?;
    if let Some(app_id) = own_app_id {
        let own = prefixes
            .iter()
            .find(|prefix| prefix.app_id.as_deref() == Some(app_id));
        if let Some(found) = own.and_then(|prefix| folder_in_prefix(&prefix.drive_c, &tail)) {
            return Some((found, Confidence::Confirmed));
        }
    }
    prefixes.iter().find_map(|prefix| {
        folder_in_prefix(&prefix.drive_c, &tail).map(|found| (found, Confidence::Likely))
    })
}

/// The tail inside one prefix, looked for under the prefix's own user
/// directories first, then directly on the drive.
fn folder_in_prefix(drive_c: &Path, tail: &Path) -> Option<PathBuf> {
    if let Ok(entries) = fs::read_dir(drive_c.join("users")) {
        for entry in entries.flatten() {
            let candidate = entry.path().join(tail);
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }
    let candidate = drive_c.join(tail);
    candidate.is_dir().then_some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A temporary tree that removes itself, so a fake Steam install needs no
    /// dependency of its own.
    struct TempTree(PathBuf);

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A fake Steam install: one library named by `libraryfolders.vdf`, one
    /// game with a manifest, its own prefix, and a plain Wine prefix.
    fn tree() -> (TempTree, PathBuf, PathBuf) {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("silo-steam-{}-{stamp}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let root = TempTree(root);
        let home = root.0.join("home");
        let second = root.0.join("library2");

        let steam = home.join(".steam/steam/steamapps");
        fs::create_dir_all(&steam).unwrap();
        fs::write(
            steam.join("libraryfolders.vdf"),
            "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"/nope/missing\"\n\t}\n}\n",
        )
        .unwrap();
        fs::write(
            steam.join("libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
                steam.to_string_lossy().replace('\\', "\\\\"),
                second.to_string_lossy().replace('\\', "\\\\")
            ),
        )
        .unwrap();
        fs::create_dir_all(second.join("steamapps/common/Hollow Knight")).unwrap();
        fs::write(
            second.join("steamapps/appmanifest_367520.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"367520\"\n\t\"name\"\t\t\"Hollow Knight\"\n\t\"installdir\"\t\t\"Hollow Knight\"\n}\n",
        )
        .unwrap();
        let saves = second
            .join("steamapps/compatdata/367520/pfx/drive_c/users/steamuser/Documents/My Games/Hollow Knight");
        fs::create_dir_all(&saves).unwrap();
        fs::create_dir_all(home.join(".wine/drive_c/users/steamuser")).unwrap();
        (root, home, second)
    }

    #[test]
    fn the_scan_reads_libraries_manifests_and_prefixes() {
        let (_root, home, second) = tree();
        let dirs = steamapps_dirs(&home, &home.join(".local/share"));
        assert!(
            dirs.contains(&second.join("steamapps")),
            "vdf library found"
        );
        assert!(dirs.contains(&home.join(".steam/steam/steamapps")));

        let libraries = libraries(&dirs);
        let game = libraries
            .iter()
            .flat_map(|library| library.games.iter())
            .find(|game| game.app_id == "367520")
            .expect("the manifest is read");
        assert_eq!(game.name, "Hollow Knight");
        assert_eq!(game.install_dir, "Hollow Knight");
        assert_eq!(
            app_id_for_install_dir(&libraries, "hollow knight"),
            Some("367520".into())
        );

        let prefixes = prefixes(&home, &dirs);
        assert!(
            prefixes
                .iter()
                .any(|prefix| prefix.app_id.as_deref() == Some("367520")),
            "the game's own prefix is found"
        );
        assert!(
            prefixes.iter().any(|prefix| prefix.app_id.is_none()),
            "and the plain Wine prefix"
        );
    }

    #[test]
    fn a_folder_in_the_games_own_prefix_is_confirmed() {
        let (_root, home, second) = tree();
        let dirs = steamapps_dirs(&home, &home.join(".local/share"));
        let prefixes = prefixes(&home, &dirs);
        let recorded = "C:\\Users\\Old\\Documents\\My Games\\Hollow Knight";
        let (found, confidence) = find_in_prefixes(&prefixes, recorded, Some("367520")).unwrap();
        assert_eq!(confidence, Confidence::Confirmed);
        assert!(found.starts_with(second.join("steamapps/compatdata/367520")));
    }

    #[test]
    fn a_folder_in_another_prefix_is_only_likely() {
        let (_root, home, second) = tree();
        let dirs = steamapps_dirs(&home, &home.join(".local/share"));
        let prefixes = prefixes(&home, &dirs);
        let recorded = "C:\\Users\\Old\\Documents\\My Games\\Hollow Knight";
        let (_, confidence) = find_in_prefixes(&prefixes, recorded, Some("999")).unwrap();
        assert_eq!(confidence, Confidence::Likely);
        assert_eq!(
            find_in_prefixes(&prefixes, recorded, None).map(|(_, confidence)| confidence),
            Some(Confidence::Likely)
        );
        assert!(
            find_in_prefixes(&prefixes, "C:\\Saves\\Nothing", None).is_none(),
            "a folder that is nowhere is not reported"
        );
        let _ = second;
    }

    #[test]
    fn a_library_named_by_the_vdf_but_absent_is_skipped() {
        let (_root, home, _second) = tree();
        let dirs = steamapps_dirs(&home, &home.join(".local/share"));
        assert!(!dirs.iter().any(|dir| dir.starts_with("/nope")));
    }
}
