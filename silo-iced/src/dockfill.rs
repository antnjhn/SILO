//! `dockfill.js` — the dock's single travelling accent layer.
//!
//! The reference keeps one accent rectangle for the whole bar instead of a fill
//! per button: it is drawn above the bar's glass and below the labels, so it
//! slides from one control to the next instead of switching off and on. The
//! motion is a damped spring with the script's numbers (k = 420, c = 32, m = 1):
//! about 300 ms with a slight overshoot.
//!
//! The bar's geometry is built from the constants below and every part is
//! wrapped in a fixed-size container, so the bar's real width is exactly
//! [`bar_width`]. The accent layer and the tile offsets are derived from that
//! one number, which is why they cannot disagree.
//!
//! Iced cannot draw outside a container, so the layer is 4px wider than its
//! control at each side and the bar's 6px padding keeps it inside the glass.

/// The bar's inner padding, as `.action-bar` uses `padding: 0 6px`.
pub const PAD: f32 = 6.0;
/// The gap between parts, as `.action-bar` uses `gap: 2px`.
pub const GAP: f32 = 2.0;
/// A labelled part. The design's 130px does not fit beside the details text at
/// the shell's 1280×720 layout once the 22px gap and the delete tile are added,
/// so the parts are 100px: enough for an 18px glyph and a short label, and the
/// delete tile still ends inside the window.
pub const LABEL_W: f32 = 100.0;
/// The star and the delete tile: 56×56.
pub const TILE: f32 = 56.0;
/// `.action-divider`: a 1px rule with 5px either side.
pub const DIVIDER_W: f32 = 11.0;
/// `OVERSCALE` in `dockfill.js`, horizontal only: the layer may not be taller
/// than the bar in Iced, because a container clips its child.
pub const OVERSCALE: f32 = 4.0;
/// The bar's height: the design's 58px part.
pub const BAR_H: f32 = 58.0;
/// `#details-actions` keeps the bar and the delete tile 22px apart.
pub const GAP_DELETE: f32 = 22.0;

/// The bar's total width. Built from the same constants the parts use.
pub fn bar_width() -> f32 {
    // Six parts (four labelled, the divider, the star) put five gaps between
    // them, plus the padding on both ends.
    PAD * 2.0 + LABEL_W * 4.0 + GAP * 5.0 + DIVIDER_W + TILE
}

/// The whole dock, bar and delete tile with its gap.
pub fn dock_width() -> f32 {
    bar_width() + GAP_DELETE + TILE
}

/// Where focus `index` (the position in `DockAction::ALL`) puts the accent
/// layer, as `(left, width)`. The delete tile sits outside the bar and never
/// takes the layer, like `.dock-delete` in the reference.
pub fn geometry(index: usize) -> Option<(f32, f32)> {
    let step = LABEL_W + GAP;
    match index {
        0..=3 => Some((
            PAD + index as f32 * step - OVERSCALE,
            LABEL_W + OVERSCALE * 2.0,
        )),
        // The star is the fifth focusable control, after the divider.
        4 => Some((
            PAD + 4.0 * step + DIVIDER_W + GAP - OVERSCALE,
            TILE + OVERSCALE * 2.0,
        )),
        _ => None,
    }
}

/// The spring constants, from `dockfill.js`.
const STIFFNESS: f32 = 420.0;
const DAMPING: f32 = 32.0;
const REST_DISTANCE: f32 = 0.35;
const REST_VELOCITY: f32 = 4.0;
const MAX_STEP: f32 = 1.0 / 30.0;

/// The travelling accent: its current box, its goal box and its velocity.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Fill {
    left: f32,
    width: f32,
    velocity_left: f32,
    velocity_width: f32,
    goal_left: f32,
    goal_width: f32,
    visible: bool,
    last: Option<std::time::Instant>,
}

impl Fill {
    pub fn new() -> Self {
        Self::default()
    }

    /// Point the layer at a control. When it was not visible it appears on the
    /// control rather than sliding in from the left edge.
    pub fn retarget(&mut self, index: usize) {
        match geometry(index) {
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

    #[test]
    fn every_part_box_sits_inside_the_bar_it_belongs_to() {
        let bar = bar_width();
        for index in 0..=4 {
            let (left, width) = geometry(index).expect("the five bar controls");
            assert!(left >= 0.0, "part {index} starts inside the glass");
            assert!(
                left + width <= bar,
                "part {index} ends at {} inside the {bar}px bar",
                left + width
            );
        }
        assert_eq!(geometry(5), None, "the delete tile is outside the bar");
        // The whole dock fits the shell's 1280×720 layout beside the rail.
        assert!(dock_width() + 200.0 <= 1280.0, "dock is {}px", dock_width());
    }

    #[test]
    fn the_parts_do_not_overlap_and_the_star_follows_the_divider() {
        let (left3, width3) = geometry(3).unwrap();
        let (left4, _) = geometry(4).unwrap();
        let divider_left = PAD + 4.0 * (LABEL_W + GAP);
        // The layer is 4px larger than its control each side, so on the last
        // labelled part it overdraws the 2px gap: the accent is one continuous
        // shape, not a set of tiles. The control itself ends before the divider.
        assert!(
            left3 + width3 - OVERSCALE <= divider_left,
            "the fourth part ends before the divider"
        );
        assert_eq!(left4, divider_left + DIVIDER_W + GAP - OVERSCALE);
    }

    #[test]
    fn a_first_target_appears_in_place_and_later_ones_travel() {
        let mut fill = Fill::new();
        fill.retarget(0);
        assert!(fill.visible());
        assert_eq!(fill.left(), geometry(0).unwrap().0);
        fill.retarget(2);
        assert_eq!(fill.left(), geometry(0).unwrap().0, "it slides, not jumps");
        assert!(fill.is_animating());
    }

    #[test]
    fn the_spring_settles_on_its_goal_and_stops_asking_for_frames() {
        let mut fill = Fill::new();
        fill.retarget(0);
        fill.retarget(3);
        let mut now = Instant::now();
        let mut frames = 0;
        while fill.advance(now) && frames < 240 {
            now += Duration::from_millis(16);
            frames += 1;
        }
        assert!(frames < 60, "it settles inside a second: {frames} frames");
        let (left, width) = geometry(3).unwrap();
        assert_eq!(fill.left(), left);
        assert_eq!(fill.width(), width);
        assert!(!fill.is_animating());
    }

    #[test]
    fn the_delete_tile_hides_the_layer() {
        let mut fill = Fill::new();
        fill.retarget(1);
        assert!(fill.visible());
        fill.retarget(5);
        assert!(!fill.visible(), "the layer never spans the 22px gap");
        fill.retarget(0);
        assert_eq!(fill.left(), geometry(0).unwrap().0);
    }
}
