//! Services the window needs: the user's library, its artwork, fonts and the
//! accent colour.
//!
//! Everything here is read-only. The shell opens the same `games.json` the
//! shipping application writes, through `silo_core`, and never creates, repairs
//! or rewrites it — opening the native application cannot change a library.

use std::path::{Path, PathBuf};

use silo_core::game::Game;
use silo_core::repository::{Artwork, LibraryRepository};
use slint::{Color, Image};

/// The library directory for this process.
///
/// `SILO_DATA_DIR` wins when it is set (fixtures, automated runs); otherwise the
/// platform application-data directory under SILO's bundle identifier is used,
/// which is where the Tauri application has always stored everything.
pub fn data_root() -> PathBuf {
    let default = dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(silo_core::paths::APP_IDENTIFIER);
    silo_core::paths::resolve(default)
}

/// A read-only view of the library on disk.
pub struct Library {
    repository: LibraryRepository,
}

impl Library {
    pub fn open() -> Self {
        Self {
            repository: LibraryRepository::new(data_root()),
        }
    }

    /// Load the library, falling back to `games.json.bak` exactly as the
    /// shipping application does. The second value is a warning worth showing.
    pub fn load(&self) -> (Vec<Game>, Option<String>) {
        let load = self.repository.load_with_recovery();
        let warning = load.warning();
        (load.games, warning)
    }

    /// The game's wallpaper and logo, resolved to files that exist right now.
    pub fn artwork(&self, game: &Game) -> Artwork {
        self.repository.artwork(game)
    }
}

/// Decode an image for the scene, or produce an empty image when there is none.
///
/// An unreadable file is an empty image rather than an error: a missing
/// wallpaper must not stop the library from opening.
pub fn image_for(path: Option<&Path>) -> Image {
    path.and_then(|path| Image::load_from_path(path).ok())
        .unwrap_or_default()
}

/// Register SILO's bundled faces with Slint's font collection.
///
/// The renderer loads Inter and JetBrains Mono from `assets/fonts`; embedding
/// the same files keeps the native window's typography identical without
/// depending on what the operating system has installed. Must be called after
/// the backend is selected, because the font collection belongs to it.
pub fn register_fonts() {
    use slint::fontique_08::{fontique, shared_collection};

    let mut collection = shared_collection();
    for bytes in [
        include_bytes!("../../../assets/fonts/inter-400.ttf").as_slice(),
        include_bytes!("../../../assets/fonts/inter-500.ttf").as_slice(),
        include_bytes!("../../../assets/fonts/inter-600.ttf").as_slice(),
        include_bytes!("../../../assets/fonts/jetbrains-mono-500.ttf").as_slice(),
    ] {
        let blob = fontique::Blob::new(std::sync::Arc::new(bytes.to_vec()));
        collection.register_fonts(blob, None);
    }
}

/// Playtime as SILO writes it: `2h 07m`, or `42m` under an hour.
pub fn playtime(game: &Game) -> String {
    let minutes = game.playtime_minutes;
    let hours = minutes / 60;
    if hours == 0 {
        format!("{minutes}m")
    } else {
        format!("{hours}h {:02}m", minutes % 60)
    }
}

/// The stored last-played timestamp reduced to its date.
///
/// Session timestamps are written as ISO-8601 (`2026-11-01T20:15:00Z`). The
/// dock only has room for the day, and the full session history lives in
/// Statistics.
pub fn last_played(game: &Game) -> String {
    match game.last_played.as_deref().map(str::trim) {
        Some(value) if !value.is_empty() => value.chars().take(10).collect(),
        _ => "—".to_string(),
    }
}

/// The accent colour and the ink that reads on it.
///
/// SILO's renderer samples the wallpaper. That sampler is not part of this
/// shell yet, so the game's stored title colour is used when it has one — real
/// library data rather than an invented colour — and a neutral ivory when it
/// does not.
pub fn accent_for(game: &Game) -> (Color, Color) {
    match game.font_color.as_deref().and_then(parse_hex) {
        Some((red, green, blue)) => (
            Color::from_rgb_u8(red, green, blue),
            ink_for(red, green, blue),
        ),
        None => (
            Color::from_rgb_u8(0xe8, 0xe8, 0xee),
            Color::from_rgb_u8(0x00, 0x00, 0x00),
        ),
    }
}

/// Parse `#rgb` or `#rrggbb`. Anything else is not a colour.
fn parse_hex(value: &str) -> Option<(u8, u8, u8)> {
    let hex = value.trim().strip_prefix('#')?;
    match hex.len() {
        3 => {
            let mut channels = [0u8; 3];
            for (index, character) in hex.chars().enumerate() {
                let digit = character.to_digit(16)? as u8;
                channels[index] = digit * 17;
            }
            Some((channels[0], channels[1], channels[2]))
        }
        6 => {
            let red = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let green = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let blue = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some((red, green, blue))
        }
        _ => None,
    }
}

/// Black on light accents, near-white on dark ones, by perceived luminance.
fn ink_for(red: u8, green: u8, blue: u8) -> Color {
    let luminance =
        (0.299 * f32::from(red) + 0.587 * f32::from(green) + 0.114 * f32::from(blue)) / 255.0;
    if luminance > 0.55 {
        Color::from_rgb_u8(0x00, 0x00, 0x00)
    } else {
        Color::from_rgb_u8(0xf4, 0xf4, 0xf8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(json: &str) -> Game {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn playtime_is_readable_at_every_scale() {
        assert_eq!(playtime(&game(r#"{"id":"a","name":"A"}"#)), "0m");
        assert_eq!(
            playtime(&game(r#"{"id":"a","name":"A","playtimeMinutes":42}"#)),
            "42m"
        );
        assert_eq!(
            playtime(&game(r#"{"id":"a","name":"A","playtimeMinutes":127}"#)),
            "2h 07m"
        );
    }

    #[test]
    fn last_played_shows_a_date_or_a_dash() {
        assert_eq!(last_played(&game(r#"{"id":"a","name":"A"}"#)), "—");
        assert_eq!(
            last_played(&game(
                r#"{"id":"a","name":"A","lastPlayed":"2026-11-01T20:15:00Z"}"#
            )),
            "2026-11-01"
        );
    }

    #[test]
    fn stored_title_colours_become_the_accent() {
        let (accent, ink) = accent_for(&game(r##"{"id":"a","name":"A","fontColor":"#ffcc00"}"##));
        assert_eq!(accent, Color::from_rgb_u8(0xff, 0xcc, 0x00));
        assert_eq!(
            ink,
            Color::from_rgb_u8(0, 0, 0),
            "dark ink on a light accent"
        );

        let (_, ink) = accent_for(&game(r##"{"id":"a","name":"A","fontColor":"#101020"}"##));
        assert_eq!(ink, Color::from_rgb_u8(0xf4, 0xf4, 0xf8));
    }

    #[test]
    fn an_unset_or_invalid_colour_falls_back_to_ivory() {
        for json in [
            r#"{"id":"a","name":"A"}"#,
            r#"{"id":"a","name":"A","fontColor":"not-a-colour"}"#,
            r##"{"id":"a","name":"A","fontColor":"#12345"}"##,
        ] {
            let (accent, ink) = accent_for(&game(json));
            assert_eq!(accent, Color::from_rgb_u8(0xe8, 0xe8, 0xee), "{json}");
            assert_eq!(ink, Color::from_rgb_u8(0, 0, 0), "{json}");
        }
    }

    #[test]
    fn short_and_long_hex_agree() {
        assert_eq!(parse_hex("#fff"), Some((0xff, 0xff, 0xff)));
        assert_eq!(parse_hex("#ffffff"), Some((0xff, 0xff, 0xff)));
        assert_eq!(parse_hex("  #0a0B0c "), Some((0x0a, 0x0b, 0x0c)));
        assert_eq!(parse_hex("ffffff"), None, "the hash is required");
    }

    #[test]
    fn the_data_root_ends_with_the_identifier_both_frontends_use() {
        assert!(data_root().ends_with(silo_core::paths::APP_IDENTIFIER));
    }
}
