//! SteamGridDB metadata: the picker's models and the decisions around them.
//!
//! This is the part of `src-tauri/src/metadata.rs` that has nothing to do with
//! Tauri or with HTTP: how a title is compared, how a search page is ordered,
//! how an art entry is parsed and which still image is usable. The Tauri
//! application and the native frontend run these exact functions, so both pick
//! the same image for the same response.
//!
//! Network access and file writes live in `silo-platform::metadata`.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// The provider's API root. Kept here so both frontends build identical URLs.
pub const SGDB_BASE: &str = "https://www.steamgriddb.com/api/v2";
/// The message the settings screen shows when no key is configured.
pub const SGDB_NO_KEY: &str = "SteamGridDB API key is not set. Add it in Settings.";
/// The artwork kinds SILO stores. `grids` are the vertical covers.
pub const SGDB_ART_KINDS: [&str; 3] = ["heroes", "logos", "grids"];
pub const SGDB_DEFAULT_LIMIT: u32 = 50;
pub const SGDB_MAX_LIMIT: u32 = 50;
pub const SGDB_MAX_GAMES: usize = 20;
/// A title match must score this well before art is applied without asking.
pub const AUTO_ART_MIN_CONFIDENCE: u8 = 60;

/// One SteamGridDB game, as the picker lists it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SgdbGame {
    pub id: String,
    pub name: String,
    pub year: Option<String>,
}

/// One artwork entry, in native dimensions rather than thumbnail dimensions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SgdbArt {
    pub id: u32,
    pub url: String,
    pub thumb: String,
    pub width: u32,
    pub height: u32,
    pub mime: String,
    pub style: Option<String>,
    pub author: Option<String>,
    pub animated: bool,
}

/// A monitor's pixel size. The domain needs only this much of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    pub width: u32,
    pub height: u32,
}

/// `ASPECT_TOLERANCE` in `display.js`: 3% counts as the same shape.
pub const ASPECT_TOLERANCE: f32 = 0.03;

/// How one wallpaper will render on a monitor, in the reference's four tiers:
/// 0 native match, 1 larger but a different shape, 2 smaller than the screen,
/// 3 dimensions (or the monitor) unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fit {
    pub tier: u8,
    pub label: &'static str,
    pub note: &'static str,
}

impl Fit {
    const UNKNOWN: Self = Self {
        tier: 3,
        label: "Size unknown",
        note: "Dimensions unavailable — SILO crops it to fill.",
    };
    const NATIVE: Self = Self {
        tier: 0,
        label: "Fits this monitor",
        note: "Matches your screen. No cropping.",
    };
    const LARGER: Self = Self {
        tier: 1,
        label: "Larger, different shape",
        note: "Higher resolution than your screen but a different shape — SILO crops it to fill.",
    };
    const SMALLER: Self = Self {
        tier: 2,
        label: "Below display size",
        note: "Smaller than your monitor — SILO upscales it, so it will look softer.",
    };
}

/// `describeWallpaper` from `display.js`, tier for tier.
pub fn describe_wallpaper(width: u32, height: u32, screen: Option<Screen>) -> Fit {
    if width == 0 || height == 0 {
        return Fit::UNKNOWN;
    }
    let Some(screen) = screen else {
        return Fit::UNKNOWN;
    };
    if screen.width == 0 || screen.height == 0 {
        return Fit::UNKNOWN;
    }
    let image_ratio = width as f32 / height as f32;
    let screen_ratio = screen.width as f32 / screen.height as f32;
    let same_shape = (image_ratio - screen_ratio).abs() / screen_ratio <= ASPECT_TOLERANCE;
    let large_enough = width >= screen.width && height >= screen.height;
    match (large_enough, same_shape) {
        (true, true) => Fit::NATIVE,
        (true, false) => Fit::LARGER,
        _ => Fit::SMALLER,
    }
}

/// `sortWallpapers` from `display.js`: tier, then pixel area, then the order the
/// API sent. Stable, and every art stays in the list.
pub fn sort_sgdb_arts_by_fit(arts: Vec<SgdbArt>, screen: Option<Screen>) -> Vec<SgdbArt> {
    let mut entries: Vec<(usize, SgdbArt)> = arts.into_iter().enumerate().collect();
    entries.sort_by(|(a_index, a), (b_index, b)| {
        let a_fit = describe_wallpaper(a.width, a.height, screen);
        let b_fit = describe_wallpaper(b.width, b.height, screen);
        let a_area = a.width as u64 * a.height as u64;
        let b_area = b.width as u64 * b.height as u64;
        a_fit
            .tier
            .cmp(&b_fit.tier)
            .then_with(|| b_area.cmp(&a_area))
            .then_with(|| a_index.cmp(b_index))
    });
    entries.into_iter().map(|(_, art)| art).collect()
}

#[cfg(test)]
mod display_tests {
    use super::*;

    fn screen() -> Screen {
        Screen {
            width: 1920,
            height: 1080,
        }
    }

    #[test]
    fn a_matching_screen_is_the_native_tier() {
        assert_eq!(describe_wallpaper(1920, 1080, Some(screen())).tier, 0);
        assert_eq!(describe_wallpaper(2560, 1440, Some(screen())).tier, 0);
    }

    #[test]
    fn a_bigger_other_shape_is_the_second_tier() {
        assert_eq!(describe_wallpaper(3440, 1440, Some(screen())).tier, 1);
    }

    #[test]
    fn anything_smaller_is_the_third_tier() {
        assert_eq!(describe_wallpaper(1280, 720, Some(screen())).tier, 2);
        assert_eq!(describe_wallpaper(1920, 1000, Some(screen())).tier, 2);
    }

    #[test]
    fn missing_dimensions_or_a_missing_monitor_are_unknown() {
        assert_eq!(describe_wallpaper(0, 0, Some(screen())).tier, 3);
        assert_eq!(describe_wallpaper(1920, 1080, None).tier, 3);
        assert_eq!(
            describe_wallpaper(1920, 1080, Some(screen())).label,
            "Fits this monitor"
        );
    }

    #[test]
    fn the_sort_keeps_every_art_and_orders_by_fit_then_area() {
        let art = |id, width, height| SgdbArt {
            id,
            url: String::new(),
            thumb: String::new(),
            width,
            height,
            mime: "image/png".into(),
            style: None,
            author: None,
            animated: false,
        };
        let arts = vec![
            art(1, 1280, 720),  // tier 2
            art(2, 3840, 2160), // tier 0, bigger area
            art(3, 1920, 1080), // tier 0, smaller area
            art(4, 3440, 1440), // tier 1
        ];
        let sorted = sort_sgdb_arts_by_fit(arts, Some(screen()));
        let ids: Vec<u32> = sorted.iter().map(|art| art.id).collect();
        assert_eq!(ids, vec![2, 3, 4, 1]);
        assert_eq!(sorted.len(), 4, "nothing is filtered out");
    }
}

/// One page of a game's artwork catalogue.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SgdbArtPage {
    pub page: u32,
    pub total: u32,
    pub limit: u32,
    pub arts: Vec<SgdbArt>,
}

/// Why a metadata request did not produce a usable answer. The text is what the
/// interface shows; a missing key is distinguished because it has a fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetadataError {
    NoApiKey,
    RejectedApiKey,
    Http(u16),
    Network(String),
    Malformed(String),
    UnsupportedKind(String),
    TooLarge(u64),
    Io(String),
}

impl MetadataError {
    pub fn message(&self) -> String {
        match self {
            MetadataError::NoApiKey => SGDB_NO_KEY.to_string(),
            MetadataError::RejectedApiKey => "SteamGridDB rejected that key.".to_string(),
            MetadataError::Http(status) => format!("SteamGridDB answered HTTP {status}."),
            MetadataError::Network(reason) => format!("Could not reach SteamGridDB: {reason}"),
            MetadataError::Malformed(reason) => {
                format!("SteamGridDB sent an answer SILO could not read: {reason}")
            }
            MetadataError::UnsupportedKind(kind) => {
                format!("Unsupported artwork kind: {kind}")
            }
            MetadataError::TooLarge(bytes) => {
                format!("The artwork is too large to store: {bytes} bytes")
            }
            MetadataError::Io(reason) => format!("Could not save the artwork: {reason}"),
        }
    }
}

impl std::fmt::Display for MetadataError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message())
    }
}

impl std::error::Error for MetadataError {}

/// Latin letters with their diacritics folded to the plain letter, so "Pokémon"
/// and "POKEMON" are the same word.
fn fold_diacritics(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'ď' | 'đ' => 'd',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
            'ĝ' | 'ğ' => 'g',
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ĭ' | 'į' => 'i',
            'ł' => 'l',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
            'ŕ' | 'ř' => 'r',
            'ś' | 'š' | 'ş' => 's',
            'ť' | 'ţ' => 't',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            'ß' => 's',
            other => other,
        })
        .collect()
}

fn normalize_tokens(text: &str) -> HashSet<String> {
    fold_diacritics(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty() && (t.len() > 1 || t.chars().all(|c| c.is_ascii_digit())))
        // SteamGridDB names the handheld Pokémon entries "<name> Version". The
        // word is catalogue formatting, not part of the title.
        .filter(|t| *t != "version")
        .map(|t| t.to_string())
        .collect()
}

/// Token-overlap similarity in 0-100. Returns 100 for identical token sets.
pub fn name_similarity(query: &str, candidate: &str) -> u8 {
    let query_tokens = normalize_tokens(query);
    let candidate_tokens = normalize_tokens(candidate);
    if query_tokens.is_empty() || candidate_tokens.is_empty() {
        return 0;
    }
    let intersection = query_tokens.intersection(&candidate_tokens).count();
    let overlap = (2 * intersection) as f32 / (query_tokens.len() + candidate_tokens.len()) as f32;
    let mut confidence = (overlap * 100.0).round() as u8;
    if query_tokens == candidate_tokens {
        confidence = 100;
    }
    confidence.min(100)
}

/// A string field, trimmed, with empty treated as absent — SGDB sends `""` for
/// values it does not have.
fn non_blank(value: Option<&serde_json::Value>) -> Option<String> {
    value
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn json_u32(value: &serde_json::Value) -> Option<u32> {
    value
        .as_u64()
        .or_else(|| value.as_i64().and_then(|n| u64::try_from(n).ok()))
        .map(|n| n.min(u32::MAX as u64) as u32)
}

fn u32_field(item: &serde_json::Value, key: &str) -> u32 {
    item.get(key).and_then(json_u32).unwrap_or(0)
}

/// `release_date` is a date for most games, a bare year for some re-releases,
/// and absent for unreleased titles.
fn sgdb_year(item: &serde_json::Value) -> Option<String> {
    let raw = non_blank(item.get("release_date"))?;
    if let Some(head) = raw
        .get(..4)
        .filter(|head| head.chars().all(|c| c.is_ascii_digit()))
    {
        return Some(head.to_string());
    }
    Some(raw)
}

fn parse_sgdb_game(item: &serde_json::Value) -> Option<SgdbGame> {
    let id = item.get("id").and_then(|i| i.as_i64())?.to_string();
    Some(SgdbGame {
        id,
        name: non_blank(item.get("name")).unwrap_or_default(),
        year: sgdb_year(item),
    })
}

/// Parse an autocomplete response body.
pub fn parse_sgdb_game_list(json: &serde_json::Value) -> Vec<SgdbGame> {
    json.get("data")
        .and_then(|d| d.as_array())
        .map(|items| items.iter().filter_map(parse_sgdb_game).collect())
        .unwrap_or_default()
}

/// Order search hits for the picker: the game the user actually typed comes
/// first, then the closest token matches, then alphabetically.
pub fn order_sgdb_games(query: &str, mut games: Vec<SgdbGame>) -> Vec<SgdbGame> {
    let needle = query.trim().to_lowercase();
    games.sort_by(|a, b| {
        let a_exact = a.name.trim().to_lowercase() == needle;
        let b_exact = b.name.trim().to_lowercase() == needle;
        b_exact
            .cmp(&a_exact)
            .then_with(|| name_similarity(query, &b.name).cmp(&name_similarity(query, &a.name)))
            .then_with(|| a.name.cmp(&b.name))
    });
    games.truncate(SGDB_MAX_GAMES);
    games
}

/// The artwork endpoint for one game, one kind, one page.
pub fn sgdb_art_url(kind: &str, game_id: &str, page: u32, limit: u32) -> String {
    let kind = kind.trim().to_ascii_lowercase();
    let mut url = format!(
        "{}/{}/game/{}?page={}&limit={}",
        SGDB_BASE,
        kind,
        game_id.trim(),
        page,
        limit
    );
    if kind == "logos" {
        url.push_str("&types=static,animated");
    }
    url
}

/// The autocomplete endpoint for a search query.
pub fn sgdb_search_url(query: &str) -> String {
    format!(
        "{}/search/autocomplete/{}",
        SGDB_BASE,
        urlencoding::encode(query)
    )
}

/// The endpoint used to check a key without downloading anything.
pub fn sgdb_validate_url() -> String {
    sgdb_search_url("portal")
}

fn sgdb_author(item: &serde_json::Value) -> Option<String> {
    let author = item.get("author")?;
    let name = match author {
        serde_json::Value::String(name) => Some(name.as_str()),
        serde_json::Value::Object(_) => author.get("name").and_then(|n| n.as_str()),
        _ => None,
    }?;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// One art item -> the fields the picker needs. Returns `None` when the item
/// carries no usable image URL at all.
pub fn parse_sgdb_art(item: &serde_json::Value) -> Option<SgdbArt> {
    let url = ["url", "full", "thumb"]
        .iter()
        .find_map(|key| non_blank(item.get(*key)))?;
    let thumb = non_blank(item.get("thumb")).unwrap_or_else(|| url.clone());
    let mime = non_blank(item.get("mime")).unwrap_or_else(|| "image/png".to_string());
    let style = non_blank(item.get("style"));
    let animated = style
        .as_deref()
        .is_some_and(|style| style.eq_ignore_ascii_case("animated"))
        || mime.eq_ignore_ascii_case("image/webp");
    Some(SgdbArt {
        id: u32_field(item, "id"),
        url,
        thumb,
        width: u32_field(item, "width"),
        height: u32_field(item, "height"),
        mime,
        style,
        author: sgdb_author(item),
        animated,
    })
}

/// Parse one artwork page, keeping the requested page and limit when the body
/// omits its pagination.
pub fn parse_sgdb_art_page(
    json: &serde_json::Value,
    requested_page: u32,
    requested_limit: u32,
) -> SgdbArtPage {
    let arts: Vec<SgdbArt> = json
        .get("data")
        .and_then(|d| d.as_array())
        .map(|items| items.iter().filter_map(parse_sgdb_art).collect())
        .unwrap_or_default();
    let page = json
        .get("page")
        .and_then(json_u32)
        .unwrap_or(requested_page);
    let limit = json
        .get("limit")
        .and_then(json_u32)
        .unwrap_or(requested_limit);
    let total = json.get("total").and_then(json_u32).unwrap_or_else(|| {
        requested_page
            .saturating_mul(requested_limit)
            .saturating_add(u32::try_from(arts.len()).unwrap_or(u32::MAX))
    });
    SgdbArtPage {
        page,
        total,
        limit,
        arts,
    }
}

/// Refuse a kind SILO does not store, so a typo cannot create a stray file.
pub fn normalize_art_kind(kind: &str) -> Result<String, String> {
    let kind = kind.trim().to_ascii_lowercase();
    if SGDB_ART_KINDS.contains(&kind.as_str()) {
        Ok(kind)
    } else {
        Err("Unsupported artwork kind".to_string())
    }
}

/// Drops bracketed segments (`(1993)`, `[Remastered]`).
fn without_bracketed(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0i32;
    for ch in text.chars() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

/// Number tokens in a title, which is what separates a game from its sequel.
fn number_tokens(text: &str) -> std::collections::BTreeSet<String> {
    const ROMAN: [&str; 10] = ["i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x"];
    without_bracketed(&text.to_lowercase())
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .filter(|token| token.chars().all(|c| c.is_ascii_digit()) || ROMAN.contains(token))
        .map(str::to_string)
        .collect()
}

/// True when the autocomplete hit is close enough to the title being added.
/// A title whose numbers differ is never a confident match, so sequels and
/// differently numbered remasters are left for the user.
pub fn is_confident_title_match(query: &str, candidate: &str) -> bool {
    name_similarity(query, candidate) >= AUTO_ART_MIN_CONFIDENCE
        && number_tokens(query) == number_tokens(candidate)
}

/// The first art in API order.
pub fn first_art(arts: Vec<SgdbArt>) -> Option<SgdbArt> {
    arts.into_iter().next()
}

/// The first art that is an actual static image. Animated WebP is kept only as
/// a last resort, and video is never returned.
pub fn first_static_art(arts: Vec<SgdbArt>) -> Option<SgdbArt> {
    let mut animated_fallback: Option<SgdbArt> = None;
    for art in arts {
        if !art.mime.to_ascii_lowercase().starts_with("image/") {
            continue;
        }
        let animated = art
            .style
            .as_deref()
            .is_some_and(|style| style.eq_ignore_ascii_case("animated"));
        if animated {
            if animated_fallback.is_none() {
                animated_fallback = Some(art);
            }
            continue;
        }
        return Some(art);
    }
    animated_fallback
}

/// File extension for a downloaded asset: the URL's own extension when it has a
/// usable one, else what the API said the bytes are, else png.
pub fn art_extension(url: &str, mime: &str) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let from_url = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match from_url.as_str() {
        "png" => return "png",
        "jpg" | "jpeg" => return "jpg",
        "webp" => return "webp",
        "gif" => return "gif",
        _ => {}
    }
    match mime.to_ascii_lowercase().as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "png",
    }
}

/// The file name an applied artwork gets inside the wallpapers folder. The
/// shape is the desktop application's: `<game id>.<ext>`, or
/// `logo_<game id>.<ext>` for a logo.
pub fn artwork_file_name(game_id: &str, kind: &str, extension: &str) -> String {
    if kind.eq_ignore_ascii_case("logo") || kind.eq_ignore_ascii_case("logos") {
        format!("logo_{game_id}.{extension}")
    } else {
        format!("{game_id}.{extension}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diacritics_do_not_hide_a_match() {
        assert_eq!(
            name_similarity("Pokemon Emerald", "Pokémon Emerald Version"),
            100
        );
        assert_eq!(name_similarity("Pokemon", "Pokemon"), 100);
        assert_eq!(name_similarity("Portal", "Portal 2"), 67);
    }

    #[test]
    fn a_sequel_is_never_a_confident_match() {
        assert!(is_confident_title_match("Hades", "Hades"));
        assert!(!is_confident_title_match("Hades", "Hades II"));
        assert!(is_confident_title_match(
            "Final Fantasy VII",
            "Final Fantasy VII Remake"
        ));
    }

    #[test]
    fn the_typed_title_is_ordered_first_then_by_similarity() {
        let games = vec![
            SgdbGame {
                id: "1".into(),
                name: "Portal 2".into(),
                year: None,
            },
            SgdbGame {
                id: "2".into(),
                name: "Portal".into(),
                year: None,
            },
        ];
        let ordered = order_sgdb_games("Portal", games);
        assert_eq!(ordered[0].name, "Portal");
        assert_eq!(ordered[1].name, "Portal 2");
    }

    #[test]
    fn an_art_entry_uses_native_dimensions_and_an_object_author() {
        let json = serde_json::json!({
            "id": 12,
            "url": "https://cdn/one.png",
            "thumb": "https://cdn/one-thumb.png",
            "width": 1920,
            "height": 620,
            "mime": "image/png",
            "style": "official",
            "author": { "name": "Artist" }
        });
        let art = parse_sgdb_art(&json).unwrap();
        assert_eq!(art.width, 1920);
        assert_eq!(art.height, 620);
        assert_eq!(art.author.as_deref(), Some("Artist"));
        assert!(!art.animated);
        assert!(!art.url.contains("thumb"));
    }

    #[test]
    fn an_entry_without_an_image_is_dropped_instead_of_failing_the_page() {
        let json = serde_json::json!({
            "data": [
                { "id": 1, "url": "https://cdn/a.png", "mime": "image/png" },
                { "id": 2 }
            ],
            "page": 0,
            "limit": 50,
            "total": 2
        });
        let page = parse_sgdb_art_page(&json, 0, 50);
        assert_eq!(page.arts.len(), 1);
    }

    #[test]
    fn artwork_urls_match_the_desktop_application() {
        assert_eq!(
            sgdb_art_url("logos", "42", 1, 10),
            "https://www.steamgriddb.com/api/v2/logos/game/42?page=1&limit=10&types=static,animated"
        );
        assert_eq!(
            sgdb_art_url("heroes", "42", 0, 50),
            "https://www.steamgriddb.com/api/v2/heroes/game/42?page=0&limit=50"
        );
        assert!(sgdb_search_url("Portal 2").ends_with("Portal%202"));
    }

    #[test]
    fn the_extension_follows_the_url_then_the_mime_then_png() {
        assert_eq!(
            art_extension("https://x/a.webp?token=1", "image/png"),
            "webp"
        );
        assert_eq!(art_extension("https://x/download", "image/jpeg"), "jpg");
        assert_eq!(
            art_extension("https://x/download", "application/octet-stream"),
            "png"
        );
    }

    #[test]
    fn artwork_file_names_keep_the_desktop_shape() {
        assert_eq!(artwork_file_name("abc", "logos", "png"), "logo_abc.png");
        assert_eq!(artwork_file_name("abc", "heroes", "jpg"), "abc.jpg");
        assert_eq!(artwork_file_name("abc", "grids", "webp"), "abc.webp");
    }

    #[test]
    fn an_unknown_art_kind_is_refused() {
        assert_eq!(normalize_art_kind("Logos").unwrap(), "logos");
        assert!(normalize_art_kind("banners").is_err());
    }
}
