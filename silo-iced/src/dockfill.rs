//! `dockfill.js` — the dock's single travelling accent layer.
//!
//! The reference keeps one accent rectangle for the whole bar instead of a fill
//! per button: it is drawn above the bar's glass and below the labels, so it
//! slides from one control to the next instead of switching off and on. The
//! motion is a damped spring with the script's numbers (k = 420, c = 32, m = 1):
//! about 300 ms with a slight overshoot.
//!
//! Geometry follows the reference's real cascade inside `.action-bar`: the parts
//! are `width: auto; height: 44px`, the bar hugs them (`max-content`), and the
//! row scrolls when the window is too narrow while the delete tile stays pinned.
//! Iced cannot report a laid-out child's width back to a sibling, so "auto" is
//! computed here: a label's advance plus the part's own padding, glyph and gap.
//! The view builds every slot from [`parts`] and the accent layer from the same
//! array, so the two cannot disagree.

/// `.action-bar`'s 1px border, counted on both sides by its `border-box` sizing.
pub const BORDER: f32 = 1.0;
/// The bar's inner padding, as `.action-bar` uses `padding: 0 6px`.
pub const PAD: f32 = 6.0;
/// The gap between parts, as `.action-bar` uses `gap: 2px`.
pub const GAP: f32 = 2.0;
/// The delete tile: 56×56.
pub const TILE: f32 = 56.0;
/// `#details-actions .action-bar .dock-fav`: the star is a 44×44 tile.
pub const FAV: f32 = 44.0;
/// `.action-divider`: a 1px rule with 5px either side.
pub const DIVIDER_W: f32 = 11.0;
/// The bar's height: the 44px parts plus the bar's own 6px padding each side.
pub const BAR_H: f32 = 56.0;
/// `#details-actions > .action-bar .action-dock-btn { height: 44px }`.
pub const PART_H: f32 = 44.0;
/// `#details-actions` keeps the bar and the delete tile 22px apart.
pub const GAP_DELETE: f32 = 22.0;
/// `OVERSCALE` in `dockfill.js`: the layer is wider than its control each side.
pub const OVERSCALE: f32 = 4.0;
/// The chevron that stands in for the parts the budget cannot hold.
pub const AFFORDANCE: f32 = 26.0;

/// A part's horizontal padding (`padding: 0 14px`), its glyph and the gap after it.
const PAD_X: f32 = 14.0;
const GLYPH: f32 = 18.0;
const GLYPH_GAP: f32 = 9.0;
/// The starting width of a part before its label is measured.
const DEFAULT_PART: f32 = 84.0;
/// `letter-spacing: 0.01em` at 13.5px, added once per glyph.
const LETTER_SPACING: f32 = 0.135;

/// The UI font's glyph advances at 13.5px semibold, calibrated against the
/// reference capture's dock labels. The reference lets every part size to its
/// own text (`width: auto; min-width: 0`), so a short label like Edit is
/// narrower than a long one instead of sharing one average width.
fn glyph_advance(glyph: char) -> f32 {
    match glyph {
        'L' => 8.0,
        'a' => 8.1,
        'u' => 8.1,
        'n' => 7.6,
        'c' => 6.8,
        'h' => 7.6,
        'E' => 8.4,
        'd' => 8.0,
        'i' => 3.4,
        't' => 4.8,
        'R' => 9.0,
        'e' => 7.6,
        's' => 7.0,
        'o' => 8.2,
        'r' => 6.0,
        'B' => 9.0,
        'k' => 8.0,
        'p' => 8.7,
        _ => 7.3,
    }
}

/// The label's advance: its glyphs plus the letter spacing between them.
fn label_width(label: &str) -> f32 {
    let glyphs = label.chars();
    let count = glyphs.clone().count() as f32;
    glyphs.map(glyph_advance).sum::<f32>() + LETTER_SPACING * count
}

/// One part's width, as `width: auto` settles it: glyph, gap, label, paddings.
pub fn auto_width(label: &str) -> f32 {
    PAD_X * 2.0 + GLYPH + GLYPH_GAP + label_width(label)
}

/// The four labelled parts' widths, in dock order.
pub fn parts<'a>(labels: impl IntoIterator<Item = &'a str>) -> [f32; 4] {
    let mut widths = [0.0; 4];
    for (slot, label) in widths.iter_mut().zip(labels) {
        *slot = auto_width(label);
    }
    widths
}

/// The bar's width: border, padding, the parts, five gaps, the divider and the
/// 44px star.
pub fn bar_width(parts: &[f32; 4]) -> f32 {
    bar_width_for(parts, parts.len(), false)
}

/// The bar's width with `count` parts drawn, and the chevron when `more`.
pub fn bar_width_for(parts: &[f32; 4], count: usize, more: bool) -> f32 {
    let used: f32 = parts.iter().take(count).sum();
    if more {
        BORDER * 2.0 + PAD * 2.0 + used + GAP * count as f32 + AFFORDANCE
    } else {
        BORDER * 2.0 + PAD * 2.0 + used + GAP * 5.0 + DIVIDER_W + FAV
    }
}

/// How many labelled parts fit in `budget`, and whether the rest are hidden.
///
/// The bar is laid out left to right against the budget. A part that would
/// cross the right edge is not drawn at all: the chevron takes its place, so
/// nothing is ever cut in half.
pub fn fit(parts: &[f32; 4], budget: f32) -> (usize, bool) {
    if bar_width(parts) <= budget {
        return (parts.len(), false);
    }
    for count in (0..parts.len()).rev() {
        if bar_width_for(parts, count, true) <= budget {
            return (count, true);
        }
    }
    (0, true)
}

/// The whole dock: the bar, the 22px gap and the delete tile.
pub fn dock_width(parts: &[f32; 4]) -> f32 {
    bar_width(parts) + GAP_DELETE + TILE
}

/// Where focus `index` puts the accent layer, as `(left, width)`. The delete
/// tile sits outside the bar and never takes the layer, like `.dock-delete`.
pub fn geometry(index: usize, parts: &[f32; 4]) -> Option<(f32, f32)> {
    let mut left = BORDER + PAD;
    for (slot, width) in parts.iter().enumerate() {
        if slot == index {
            return Some((left - OVERSCALE, width + OVERSCALE * 2.0));
        }
        left += width + GAP;
    }
    let star = BORDER + PAD + parts.iter().sum::<f32>() + GAP * 4.0 + DIVIDER_W + GAP;
    (index == 4).then_some((star - OVERSCALE, FAV + OVERSCALE * 2.0))
}

const STIFFNESS: f32 = 420.0;
const DAMPING: f32 = 32.0;
const REST_DISTANCE: f32 = 0.35;
const REST_VELOCITY: f32 = 4.0;
const MAX_STEP: f32 = 1.0 / 30.0;

/// The travelling accent: its current box, its goal box and its velocity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fill {
    left: f32,
    width: f32,
    velocity_left: f32,
    velocity_width: f32,
    goal_left: f32,
    goal_width: f32,
    visible: bool,
    parts: [f32; 4],
    last: Option<std::time::Instant>,
}

impl Default for Fill {
    fn default() -> Self {
        Self {
            left: 0.0,
            width: 0.0,
            velocity_left: 0.0,
            velocity_width: 0.0,
            goal_left: 0.0,
            goal_width: 0.0,
            visible: false,
            parts: [DEFAULT_PART; 4],
            last: None,
        }
    }
}

impl Fill {
    pub fn new() -> Self {
        Self::default()
    }

    /// The part widths the bar is laid out with. A change re-points the layer
    /// without animating, because the bar itself has already moved.
    pub fn layout(&mut self, parts: [f32; 4]) {
        if self.parts == parts {
            return;
        }
        let index = self.focused_index();
        self.parts = parts;
        if let Some((left, width)) = geometry(index, &parts) {
            self.left = left;
            self.width = width;
            self.goal_left = left;
            self.goal_width = width;
            self.velocity_left = 0.0;
            self.velocity_width = 0.0;
        }
    }

    /// Which control the goal box belongs to.
    fn focused_index(&self) -> usize {
        (0..=4)
            .find(|index| {
                geometry(*index, &self.parts).is_some_and(|(left, width)| {
                    (left - self.goal_left).abs() < 0.01 && (width - self.goal_width).abs() < 0.01
                })
            })
            .unwrap_or(0)
    }

    /// Point the layer at a control. When it was not visible it appears on the
    /// control rather than sliding in from the left edge.
    pub fn retarget(&mut self, index: usize) {
        match geometry(index, &self.parts) {
            Some((left, width)) => {
                self.goal_left = left;
                self.goal_width = width;
                if !self.visible {
                    self.left = left;
                    self.width = width;
                    self.velocity_left = 0.0;
                    self.velocity_width = 0.0;
                    self.visible = true;
                }
            }
            None => self.visible = false,
        }
    }

    pub fn hide(&mut self) {
        self.visible = false;
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn left(&self) -> f32 {
        self.left
    }

    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn goal(&self) -> (f32, f32) {
        (self.goal_left, self.goal_width)
    }

    pub fn is_animating(&self) -> bool {
        self.visible
            && ((self.goal_left - self.left).abs() > REST_DISTANCE
                || (self.goal_width - self.width).abs() > REST_DISTANCE
                || self.velocity_left.abs() > REST_VELOCITY
                || self.velocity_width.abs() > REST_VELOCITY)
    }

    /// Advance the spring to `now`. Returns whether the layer is still moving.
    pub fn advance(&mut self, now: std::time::Instant) -> bool {
        let Some(last) = self.last.replace(now) else {
            return self.is_animating();
        };
        let dt = now
            .saturating_duration_since(last)
            .as_secs_f32()
            .min(MAX_STEP);
        if dt <= 0.0 || !self.is_animating() {
            return self.is_animating();
        }
        for (value, velocity, goal) in [
            (&mut self.left, &mut self.velocity_left, self.goal_left),
            (&mut self.width, &mut self.velocity_width, self.goal_width),
        ] {
            let acceleration = (goal - *value) * STIFFNESS - *velocity * DAMPING;
            *velocity += acceleration * dt;
            *value += *velocity * dt;
        }
        if !self.is_animating() {
            self.left = self.goal_left;
            self.width = self.goal_width;
            self.velocity_left = 0.0;
            self.velocity_width = 0.0;
        }
        self.is_animating()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn labels() -> [f32; 4] {
        parts(["Launch", "Edit", "Restore", "Backup"])
    }

    #[test]
    fn a_wide_budget_keeps_every_part() {
        let widths = labels();
        assert_eq!(fit(&widths, 558.0), (4, false));
        assert_eq!(bar_width_for(&widths, 4, false), bar_width(&widths));
    }

    #[test]
    fn a_narrow_budget_hides_the_tail_and_shows_the_chevron() {
        let widths = labels();
        let (visible, more) = fit(&widths, 378.0);
        assert!(more);
        assert!(visible < 4);
        assert!(bar_width_for(&widths, visible, true) <= 378.0);
        // The next part would not fit, so it is not drawn at all.
        assert!(bar_width_for(&widths, visible + 1, true) > 378.0);
    }

    #[test]
    fn the_dock_adds_the_gap_and_the_tile() {
        let widths = labels();
        assert_eq!(dock_width(&widths), bar_width(&widths) + GAP_DELETE + TILE);
    }

    #[test]
    fn auto_width_follows_the_label() {
        // Measured part widths in the reference capture: Edit 80, Launch 102,
        // Backup 104, Restore 106.
        assert!(auto_width("Edit") < 81.0, "Edit is {}", auto_width("Edit"));
        assert!(auto_width("Restore") > auto_width("Backup"));
        assert!(auto_width("Backup") > auto_width("Launch"));
        assert!((bar_width(&labels()) - 471.8).abs() < 0.6);
        // The reference places the 44px star tile 22px left of the 56px delete
        // tile at x=976, which puts the dock's right edge at 1031.
        let right = 482.0 + dock_width(&labels());
        assert!((1031.0..1032.0).contains(&right), "dock ends at {right}");
    }

    #[test]
    fn the_accent_layer_uses_the_same_widths_the_tiles_get() {
        let widths = labels();
        let mut left = BORDER + PAD;
        for (index, width) in widths.iter().enumerate() {
            let (layer_left, layer_width) = geometry(index, &widths).expect("a part box");
            assert_eq!(layer_left, left - OVERSCALE);
            assert_eq!(layer_width, width + OVERSCALE * 2.0);
            left += width + GAP;
        }
        assert_eq!(geometry(4, &widths).map(|box_| box_.1), Some(FAV + 8.0));
        assert_eq!(geometry(5, &widths), None, "the delete tile has no box");
        // The delete tile sits outside the clipped bar: the bar, the 22px gap,
        // then the tile.
        assert_eq!(dock_width(&widths), bar_width(&widths) + GAP_DELETE + TILE);
        // The star is the bar's last box, so it ends inside the clip.
        assert!(
            geometry(4, &widths).expect("the star box").0 + FAV + OVERSCALE
                <= bar_width(&widths) - PAD - BORDER + 0.001
        );
    }

    #[test]
    fn the_layer_settles_on_the_tiles_own_box() {
        let widths = labels();
        let mut fill = Fill::new();
        fill.layout(widths);
        fill.retarget(0);
        fill.retarget(3);
        let mut now = Instant::now();
        let mut frames = 0;
        while fill.advance(now) && frames < 240 {
            now += Duration::from_millis(16);
            frames += 1;
        }
        assert!(frames < 60, "it settles inside a second: {frames} frames");
        let (left, width) = geometry(3, &widths).expect("the fourth part box");
        assert_eq!(fill.goal(), (left, width), "the goal is the tile's box");
        assert_eq!(fill.left(), left, "the layer lands on it");
        assert_eq!(fill.width(), width);
        assert!(!fill.is_animating());
    }

    #[test]
    fn a_relayout_moves_the_layer_without_animating() {
        let mut fill = Fill::new();
        fill.layout(labels());
        fill.retarget(2);
        let narrow = [DEFAULT_PART; 4];
        fill.layout(narrow);
        assert_eq!(
            (fill.left(), fill.width()),
            geometry(2, &narrow).expect("the third part box")
        );
        assert!(!fill.is_animating(), "a resize is not a travel");
    }

    #[test]
    fn the_delete_tile_hides_the_layer() {
        let widths = labels();
        let mut fill = Fill::new();
        fill.layout(widths);
        fill.retarget(1);
        assert!(fill.visible());
        fill.retarget(5);
        assert!(!fill.visible(), "the layer never spans the 22px gap");
    }
}
