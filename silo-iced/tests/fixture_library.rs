//! The native frontend against a real, isolated library.
//!
//! Every test here builds a temporary data root with a `games.json` and artwork
//! files, then drives the same code the application uses. The real
//! application-data directory is never read or written.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use silo_core::LibraryRepository;
use silo_iced::action::{LibraryMode, UiAction};
use silo_iced::app::{ArtworkRole, LibraryStatus, LoadedLibrary, Silo};
use silo_iced::artwork::{self, LOGO_MAX_DIMENSION, WALLPAPER_MAX_DIMENSION};

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn env_lock() -> MutexGuard<'static, ()> {
    ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "silo_iced_fixture_{}_{}_{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("wallpapers")).unwrap();
        Self { root }
    }

    fn write(&self, name: &str, contents: &str) {
        let path = self.root.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, contents).unwrap();
    }

    /// Write a small valid PNG so decoding follows the real path.
    fn artwork(&self, relative: &str, size: u32) -> PathBuf {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let pixels = vec![160u8; (size * size * 4) as usize];
        image::save_buffer(&path, &pixels, size, size, image::ColorType::Rgba8).unwrap();
        path
    }

    /// A library of `count` games; `one` and `two` have artwork, the rest do not.
    ///
    /// Takes ownership so the temporarily constructed fixture is not dropped
    /// (and its directory deleted) before the library is written.
    fn library(self, count: usize) -> Self {
        let mut games = Vec::new();
        for index in 0..count {
            let id = format!("game-{}", index + 1);
            let name = format!("Fixture Game {}", index + 1);
            let artwork = match index {
                0 => {
                    let wallpaper = self.artwork("wallpapers/game-1.png", 8);
                    let logo = self.artwork("wallpapers/logo_game-1.png", 4);
                    // `{:?}` produces a quoted, correctly escaped JSON string.
                    format!(
                        r#","wallpaper":{:?},"logoPath":{:?}"#,
                        wallpaper.to_string_lossy(),
                        logo.to_string_lossy()
                    )
                }
                1 => {
                    let wallpaper = self.artwork("wallpapers/game-2.png", 8);
                    format!(r#","wallpaper":{:?}"#, wallpaper.to_string_lossy())
                }
                _ => String::new(),
            };
            games.push(format!(
                r#"{{"id":"{id}","name":"{name}","playtimeMinutes":{},"sessionCount":{},"status":"Playing"{artwork}}}"#,
                (index as u32 + 1) * 61,
                index + 2
            ));
        }
        self.write(
            "games.json",
            &format!(r#"{{"schemaVersion":1,"games":[{}]}}"#, games.join(",")),
        );
        self
    }

    fn silo(&self) -> Silo {
        load(self.root.clone())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Load exactly the way `Silo::boot` does, without needing a running executor.
fn load(root: PathBuf) -> Silo {
    let repository = LibraryRepository::new(root.clone());
    let loaded = LoadedLibrary::from(repository.load_with_recovery());

    let mut silo = Silo::at_root(root);
    let task = silo.absorb(loaded);
    // Decode tasks only resolve inside the runtime; the tests drive their results
    // explicitly when they care about artwork.
    std::mem::drop(task);
    silo
}

fn step(silo: &mut Silo, action: UiAction) {
    let task = silo.apply(action);
    std::mem::drop(task);
}

#[test]
fn a_fixture_library_loads_and_shows_real_records() {
    let fixture = Fixture::new("loaded").library(3);
    let silo = fixture.silo();

    assert_eq!(silo.status(), &LibraryStatus::Loaded);
    assert_eq!(silo.games().len(), 3);
    assert_eq!(silo.selected().unwrap().name, "Fixture Game 1");
    assert_eq!(silo.selected().unwrap().playtime_minutes, 61);
    assert_eq!(silo.mode(), LibraryMode::Browsing);
}

#[test]
fn artwork_is_resolved_from_the_real_files() {
    let fixture = Fixture::new("artwork").library(2);
    let silo = fixture.silo();

    let game = silo.selected().unwrap().clone();
    let repository = LibraryRepository::new(fixture.root.clone());
    let artwork = repository.artwork(&game);

    assert!(
        artwork.wallpaper.is_some(),
        "the fixture wallpaper must resolve"
    );
    assert!(artwork.logo.is_some(), "the fixture logo must resolve");

    // Decoding the resolved file is what the application's decode task does.
    let decoded = artwork::decode(
        artwork.wallpaper.as_deref().unwrap(),
        WALLPAPER_MAX_DIMENSION,
    )
    .unwrap();
    assert_eq!(decoded.width, 8);
    assert_eq!(decoded.pixels.len(), 8 * 8 * 4);
}

#[test]
fn a_decoded_wallpaper_becomes_a_renderable_handle() {
    let fixture = Fixture::new("handle").library(1);
    let mut silo = fixture.silo();

    let game = silo.selected().unwrap().clone();
    let wallpaper = LibraryRepository::new(fixture.root.clone())
        .artwork(&game)
        .wallpaper
        .unwrap();
    let decoded = artwork::decode(&wallpaper, WALLPAPER_MAX_DIMENSION).unwrap();

    let task = silo.receive_artwork(
        ArtworkRole::Wallpaper,
        wallpaper,
        Some(std::sync::Arc::new(decoded)),
        None,
    );
    std::mem::drop(task);

    let layers = silo.wallpaper_layers();
    assert!(
        layers.iter().any(|(handle, _)| handle.is_some()),
        "the wallpaper is ready to draw"
    );
    assert_eq!(
        layers
            .iter()
            .map(|(_, alpha)| *alpha)
            .fold(0.0_f32, f32::max),
        0.0,
        "a new wallpaper fades in from nothing"
    );
}

#[test]
fn a_broken_artwork_file_degrades_instead_of_failing() {
    let fixture = Fixture::new("broken-art");
    fixture.write("wallpapers/game-1.png", "not an image");
    fixture.write(
        "games.json",
        r#"{"schemaVersion":1,"games":[{"id":"game-1","name":"Broken Art","wallpaper":"C:/gone/none.png"}]}"#,
    );

    let mut silo = load(fixture.root.clone());
    assert_eq!(silo.status(), &LibraryStatus::Loaded);
    assert!(
        silo.wallpaper_layers()
            .iter()
            .all(|(handle, _)| handle.is_none()),
        "the game renders without artwork"
    );

    // A decode failure for the visible slot clears it and says why.
    let task = silo.receive_artwork(
        ArtworkRole::Wallpaper,
        fixture.root.join("wallpapers/game-1.png"),
        None,
        Some("the image is corrupt".into()),
    );
    std::mem::drop(task);

    assert!(
        silo.wallpaper_layers()
            .iter()
            .all(|(handle, _)| handle.is_none()),
        "a failed decode leaves the background as it was"
    );
    assert_eq!(silo.notice(), "the image is corrupt");
}

#[test]
fn a_missing_library_is_its_own_state() {
    let fixture = Fixture::new("missing");
    let silo = fixture.silo();

    assert_eq!(silo.status(), &LibraryStatus::Missing);
    assert!(silo.games().is_empty());
    assert!(silo.selected().is_none());
}

#[test]
fn a_malformed_library_reports_why_without_panicking() {
    let fixture = Fixture::new("malformed");
    fixture.write("games.json", "{ not json");

    let silo = fixture.silo();

    match silo.status() {
        LibraryStatus::Failed(reason) => assert!(!reason.is_empty()),
        other => panic!("expected a failure state, got {other:?}"),
    }
}

#[test]
fn an_empty_library_loads_as_empty() {
    let fixture = Fixture::new("empty");
    fixture.write("games.json", r#"{"schemaVersion":1,"games":[]}"#);

    let silo = fixture.silo();
    assert_eq!(silo.status(), &LibraryStatus::Empty);
    assert!(silo.games().is_empty());
}

#[test]
fn selection_and_layers_follow_the_shared_actions() {
    let fixture = Fixture::new("navigation").library(3);
    let mut silo = fixture.silo();

    step(&mut silo, UiAction::NavigateDown);
    assert_eq!(silo.selected().unwrap().id, "game-2");
    assert_eq!(silo.mode(), LibraryMode::Browsing);

    step(&mut silo, UiAction::NavigateRight);
    assert_eq!(silo.mode(), LibraryMode::Details);
    assert_eq!(silo.selected().unwrap().id, "game-2");

    step(&mut silo, UiAction::NavigateDown);
    assert_eq!(
        silo.mode(),
        LibraryMode::Details,
        "arrows move the dock now"
    );
    assert_eq!(silo.selected().unwrap().id, "game-2", "the game stays put");

    step(&mut silo, UiAction::NextGame);
    assert_eq!(silo.selected().unwrap().id, "game-3");
    assert_eq!(silo.mode(), LibraryMode::Details);

    step(&mut silo, UiAction::NavigateLeft);
    assert_eq!(silo.mode(), LibraryMode::Browsing);
}

#[test]
fn switching_games_replaces_every_displayed_value() {
    let fixture = Fixture::new("values").library(3);
    let mut silo = fixture.silo();

    let first = silo.selected().unwrap().clone();
    step(&mut silo, UiAction::NextGame);
    let second = silo.selected().unwrap().clone();

    assert_ne!(first.id, second.id);
    assert_ne!(first.playtime_minutes, second.playtime_minutes);
    assert_ne!(first.session_count, second.session_count);
}

#[test]
fn silo_data_dir_points_the_native_frontend_at_a_fixture() {
    let _lock = env_lock();
    let fixture = Fixture::new("env").library(1);

    let previous = std::env::var_os(silo_core::paths::DATA_DIR_ENV);
    // Edition 2024 marks environment mutation unsafe. `ENV_LOCK` makes this test
    // the only one touching the variable, and it restores the previous value.
    unsafe { std::env::set_var(silo_core::paths::DATA_DIR_ENV, &fixture.root) };

    let root = silo_iced::app_paths::data_root();
    assert_eq!(
        root, fixture.root,
        "the override must win over the platform default"
    );

    let silo = load(root.clone());
    assert_eq!(silo.games().len(), 1);
    assert_eq!(silo.root(), root.as_path());

    unsafe {
        match previous {
            Some(value) => std::env::set_var(silo_core::paths::DATA_DIR_ENV, value),
            None => std::env::remove_var(silo_core::paths::DATA_DIR_ENV),
        }
    }
}

#[test]
fn the_logo_limit_is_smaller_than_the_wallpaper_limit() {
    const { assert!(LOGO_MAX_DIMENSION < WALLPAPER_MAX_DIMENSION) };
    assert_eq!(ArtworkRole::Logo.max_dimension(), LOGO_MAX_DIMENSION);
    assert_eq!(
        ArtworkRole::Wallpaper.max_dimension(),
        WALLPAPER_MAX_DIMENSION
    );
}
