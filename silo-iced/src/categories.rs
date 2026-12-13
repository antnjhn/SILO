//! The library's categories and the curved rail that selects one.
//!
//! `library.js` derives the menu from the library itself: three fixed entries
//! and then one per tag, sorted. The rail's geometry (position, scale and
//! opacity of every entry) is pure arithmetic on the distance from the focused
//! entry, so it lives here with tests and the view only reads it.

use silo_core::Game;

/// One entry on the category rail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Category {
    AllGames,
    RecentlyPlayed,
    Favorites,
    Tag(String),
}

impl Category {
    /// The label the rail and the dots show.
    pub fn label(&self) -> String {
        match self {
            Category::AllGames => "ALL GAMES".to_string(),
            Category::RecentlyPlayed => "RECENTLY PLAYED".to_string(),
            Category::Favorites => "FAVORITES".to_string(),
            Category::Tag(name) => name.to_uppercase(),
        }
    }

    /// The count beside the label. `RECENTLY PLAYED` counts the four the menu
    /// can show, not every game that was ever played — the reference is
    /// explicit about this.
    pub fn count(&self, games: &[Game]) -> usize {
        match self {
            Category::AllGames => games.len(),
            Category::RecentlyPlayed => games
                .iter()
                .filter(|game| game.last_played.is_some())
                .count()
                .min(4),
            Category::Favorites => games.iter().filter(|game| game.favorite).count(),
            Category::Tag(name) => games
                .iter()
                .filter(|game| game.tags.iter().any(|tag| tag.eq_ignore_ascii_case(name)))
                .count(),
        }
    }

    /// Is this game in the category?
    pub fn matches(&self, game: &Game) -> bool {
        match self {
            Category::AllGames => true,
            Category::RecentlyPlayed => game.last_played.is_some(),
            Category::Favorites => game.favorite,
            Category::Tag(name) => game.tags.iter().any(|tag| tag.eq_ignore_ascii_case(name)),
        }
    }
}

/// Every category the menu offers: the three fixed entries, then the library's
/// own tags, sorted the way the reference sorts them.
pub fn categories(games: &[Game]) -> Vec<Category> {
    let mut tags: Vec<String> = Vec::new();
    for game in games {
        for tag in &game.tags {
            let name = tag.trim();
            if !name.is_empty() && !tags.iter().any(|seen| seen.eq_ignore_ascii_case(name)) {
                tags.push(name.to_string());
            }
        }
    }
    tags.sort_by_key(|tag| tag.to_lowercase());
    let mut list = vec![
        Category::AllGames,
        Category::RecentlyPlayed,
        Category::Favorites,
    ];
    list.extend(tags.into_iter().map(Category::Tag));
    list
}

/// `CATEGORY_CURVE` from `library.js`, unchanged.
pub struct Curve;

impl Curve {
    /// Horizontal position of the focused entry.
    pub const FOCUS_X: f32 = 88.0;
    /// Vertical distance between two entries.
    pub const SPACING: f32 = 78.0;
    /// How far left each step away from the focus moves.
    pub const CURVE_STRENGTH: f32 = 46.0;
    pub const CURVE_EXPONENT: f32 = 1.62;
    pub const DOWNWARD_LEAN: f32 = 2.0;
    pub const FOCUSED_SCALE: f32 = 1.0;
    pub const UNFOCUSED_SCALE: f32 = 0.78;
    pub const DISTANCE_SCALE_RATE: f32 = 0.82;
    pub const MIN_SCALE: f32 = 0.50;
    pub const FOCUSED_OPACITY: f32 = 1.0;
    pub const UNFOCUSED_OPACITY: f32 = 0.74;
    pub const DISTANCE_OPACITY_RATE: f32 = 0.68;
    pub const MIN_OPACITY: f32 = 0.52;
    /// Entries further than this from the focus are not drawn.
    pub const MAX_VISIBLE_DISTANCE: f32 = 4.2;
    /// The label size at scale 1, `--fs` 42 in the reference.
    pub const LABEL_SIZE: f32 = 42.0;

    /// The horizontal offset of an entry `rel` steps from the focus. The focus
    /// sits at [`Curve::FOCUS_X`] and every other entry curves away to the
    /// left, with a small extra lean downwards.
    pub fn x(rel: f32) -> f32 {
        let distance = rel.abs().powf(Self::CURVE_EXPONENT);
        let mut offset = -Self::CURVE_STRENGTH * distance;
        if rel > 0.0 {
            offset -= Self::DOWNWARD_LEAN * rel;
        }
        Self::FOCUS_X + offset
    }

    /// The vertical offset of an entry `rel` steps from the focus, inside a
    /// rail `height` tall.
    pub fn y(rel: f32, height: f32) -> f32 {
        let center = height / 2.0 - Self::SPACING / 2.0;
        center + rel * Self::SPACING
    }

    /// How large the entry is drawn.
    pub fn scale(rel: f32) -> f32 {
        let distance = rel.abs();
        if distance <= 1.0 {
            Self::FOCUSED_SCALE - distance * (Self::FOCUSED_SCALE - Self::UNFOCUSED_SCALE)
        } else {
            (Self::UNFOCUSED_SCALE * Self::DISTANCE_SCALE_RATE.powf(distance - 1.0))
                .max(Self::MIN_SCALE)
        }
    }

    /// How opaque the entry is drawn.
    pub fn opacity(rel: f32) -> f32 {
        let distance = rel.abs();
        if distance <= 1.0 {
            Self::FOCUSED_OPACITY - distance * (Self::FOCUSED_OPACITY - Self::UNFOCUSED_OPACITY)
        } else {
            (Self::UNFOCUSED_OPACITY * Self::DISTANCE_OPACITY_RATE.powf(distance - 1.0))
                .max(Self::MIN_OPACITY)
        }
    }

    /// Is the entry close enough to the focus to be drawn at all?
    pub fn visible(rel: f32) -> bool {
        rel.abs() <= Self::MAX_VISIBLE_DISTANCE
    }

    /// Is this the focused entry, as `renderWheel` defines it?
    pub fn focused(rel: f32) -> bool {
        rel.abs() < 0.45
    }

    /// `wireCountFor`, the count's own typography: 12px, 22px from the label.
    pub const COUNT_SIZE: f32 = 12.0;
    pub const COUNT_GAP: f32 = 22.0;

    /// The rail's own size in the reference: 520 by 380.
    pub const RAIL_WIDTH: f32 = 520.0;
    pub const RAIL_HEIGHT: f32 = 380.0;
}

/// The reference's easing, `easeInOutCubic`, applied to the rail's travel.
pub fn ease_in_out_cubic(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        let shifted = -2.0 * t + 2.0;
        1.0 - shifted * shifted * shifted / 2.0
    }
}

/// One animation step of the rail: move `pos` towards `target`, finishing
/// exactly on it. `step` is the fraction of the remaining distance to close.
pub fn travel(pos: f32, target: f32, step: f32) -> f32 {
    let remaining = target - pos;
    if remaining.abs() < 0.004 {
        return target;
    }
    pos + remaining * step.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: &str, name: &str, tags: &[&str], favorite: bool, last: Option<&str>) -> Game {
        let mut value = serde_json::json!({ "id": id, "name": name, "tags": tags });
        value["favorite"] = serde_json::from_str(&favorite.to_string()).unwrap();
        if let Some(last) = last {
            value["lastPlayed"] = serde_json::json!(last);
        }
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn the_menu_is_the_three_fixed_entries_then_the_tags_sorted() {
        let games = vec![
            game("1", "Hades", &["Roguelike", "Action"], true, None),
            game(
                "2",
                "Celeste",
                &["platformer", "action"],
                false,
                Some("2026-01-01"),
            ),
        ];
        let list = categories(&games);
        assert_eq!(list[0], Category::AllGames);
        assert_eq!(list[1], Category::RecentlyPlayed);
        assert_eq!(list[2], Category::Favorites);
        assert_eq!(
            list[3..],
            [
                Category::Tag("Action".into()),
                Category::Tag("platformer".into()),
                Category::Tag("Roguelike".into())
            ],
            "tags appear once, sorted without case"
        );
    }

    #[test]
    fn counts_follow_the_reference() {
        let games = vec![
            game("1", "Hades", &["Action"], true, None),
            game("2", "Celeste", &["platformer"], false, Some("2026-01-01")),
        ];
        assert_eq!(Category::AllGames.count(&games), 2);
        assert_eq!(Category::Favorites.count(&games), 1);
        assert_eq!(Category::Tag("action".into()).count(&games), 1);
        assert_eq!(Category::RecentlyPlayed.count(&games), 1);
    }

    #[test]
    fn recently_played_counts_at_most_four() {
        let games: Vec<Game> = (0..7)
            .map(|index| game(&index.to_string(), "Game", &[], false, Some("2026-01-01")))
            .collect();
        assert_eq!(Category::RecentlyPlayed.count(&games), 4);
    }

    #[test]
    fn tags_match_without_case_and_filter_the_library() {
        let hades = game("1", "Hades", &["Action"], false, None);
        assert!(Category::Tag("action".into()).matches(&hades));
        assert!(!Category::Tag("puzzle".into()).matches(&hades));
        assert!(Category::AllGames.matches(&hades));
    }

    #[test]
    fn the_rail_puts_the_focus_at_the_right_and_curves_left() {
        assert!((Curve::x(0.0) - 88.0).abs() < 0.01);
        assert!(Curve::x(1.0) < Curve::x(0.0));
        assert!(Curve::x(2.0) < Curve::x(1.0));
        assert!(Curve::x(-1.0) < Curve::x(0.0), "either side curves left");
        assert!(
            Curve::x(1.0) < Curve::x(-1.0),
            "downward entries lean further left"
        );
    }

    #[test]
    fn the_rail_shrinks_and_fades_with_distance() {
        assert!((Curve::scale(0.0) - 1.0).abs() < 0.001);
        assert!((Curve::scale(1.0) - 0.78).abs() < 0.001);
        assert!(Curve::scale(2.0) < Curve::scale(1.0));
        assert!(Curve::scale(9.0) >= Curve::MIN_SCALE);
        assert!((Curve::opacity(0.0) - 1.0).abs() < 0.001);
        assert!(Curve::opacity(3.0) >= Curve::MIN_OPACITY);
        assert!(Curve::visible(4.0));
        assert!(!Curve::visible(4.5));
        assert!(Curve::focused(0.2));
        assert!(!Curve::focused(0.6));
    }

    #[test]
    fn the_rail_is_centred_on_the_height_it_is_given() {
        // `centerY = H / 2 - verticalSpacing / 2`, then `rel * spacing`. The
        // reference passes the viewport height, not the rail's own 380.
        assert!((Curve::y(0.0, 864.0) - 393.0).abs() < 0.01);
        assert!((Curve::y(1.0, 864.0) - 471.0).abs() < 0.01);
        assert!((Curve::y(0.0, 380.0) - 151.0).abs() < 0.01);
    }

    #[test]
    fn a_travel_step_lands_exactly_on_its_target() {
        let mut pos = 0.0;
        for _ in 0..400 {
            pos = travel(pos, 3.0, 0.35);
        }
        assert_eq!(pos, 3.0);
        assert_eq!(travel(3.0, 3.0, 0.5), 3.0);
        assert!((ease_in_out_cubic(0.5) - 0.5).abs() < 0.001);
        assert!(ease_in_out_cubic(0.1) < 0.1);
    }
}
