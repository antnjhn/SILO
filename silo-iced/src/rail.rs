//! The library rail's geometry.
//!
//! Ported from `RAIL`, `railGeo`, `railState` and `centerActiveItem` in
//! `src/renderer/js/library.js`. The rail is a vertical stack of logos that share
//! one alignment line; every logo's scale, sideways offset, opacity, brightness
//! and blur come from its distance to the focused index, and the stack is
//! scrolled so the focused logo sits on the vertical centre.
//!
//! Everything here is arithmetic: no window, no device, no clock.

/// `ITEM_SIZE`: the square each logo lives in.
pub const ITEM_SIZE: f32 = 140.0;
/// `ITEM_GAP`: the air between two logos' squares.
pub const ITEM_GAP: f32 = 14.0;
/// `ITEM_STEP`: one logo's full slot, used for the scroll position.
pub const ITEM_STEP: f32 = ITEM_SIZE + ITEM_GAP;

/// `RAIL.LINE_X`: distance from the panel's left edge to the alignment line.
pub const LINE_X: f32 = 64.0;
/// `RAIL.GAP`: gap between the line and a resting logo.
pub const GAP: f32 = 16.0;
/// `RAIL.PAD`: breathing room right of the focused logo.
pub const PAD: f32 = 18.0;
/// `RAIL.MIN_W` / `RAIL.MAX_W`: the rail never shrinks past this, nor grows past
/// that.
pub const MIN_WIDTH: f32 = 236.0;
pub const MAX_WIDTH: f32 = 440.0;
/// `RAIL.WIDTH_RATIO`: …nor past this share of the window.
pub const WIDTH_RATIO: f32 = 0.36;
/// `RAIL.FOCUS_SCALE` / `RAIL.FOCUS_OFFSET`: how much larger the focused logo
/// gets and how far it slides off the line.
pub const FOCUS_SCALE_MAX: f32 = 2.0;
pub const FOCUS_OFFSET_MAX: f32 = 44.0;
/// The focused logo never grows smaller than this, however narrow the window.
pub const FOCUS_SCALE_MIN: f32 = 1.15;

/// `RAIL.SCALE`: scale by distance 0…3+; distance 0 uses the computed focus
/// scale instead.
const SCALE: [f32; 4] = [1.00, 0.66, 0.48, 0.38];
/// `RAIL.OPACITY`.
const OPACITY: [f32; 4] = [1.00, 0.42, 0.20, 0.07];
/// `RAIL.BRIGHT`.
const BRIGHT: [f32; 4] = [1.00, 0.72, 0.50, 0.34];
/// `RAIL.BLUR`, in pixels.
const BLUR: [f32; 4] = [0.00, 0.60, 1.60, 2.80];
/// `RAIL.Z`.
const Z: [u8; 4] = [40, 20, 10, 5];

/// How much larger the focused logo gets once the details panel opens.
pub const DETAILS_SCALE: f32 = 1.04;

/// The room the focused logo needs, derived from the window rather than
/// hard-coded: line + gap + offset + logo × scale + padding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RailGeometry {
    /// `--rail-w`: the panel's width, and the clip edge for the focused logo.
    pub width: f32,
    /// `railGeo.scale`: the focused logo's scale.
    pub scale: f32,
    /// `railGeo.offset`: how far the focused logo slides off the line.
    pub offset: f32,
}

impl RailGeometry {
    /// `layoutRail()`. The offset is reserved first and the scale takes what is
    /// left, so the carousel stays consistent across window sizes.
    pub fn for_viewport_width(viewport_width: f32) -> Self {
        let max_width = (viewport_width * WIDTH_RATIO).clamp(MIN_WIDTH, MAX_WIDTH);
        let budget = (max_width - LINE_X - GAP - PAD).max(0.0);
        let offset = (budget * 0.22).min(FOCUS_OFFSET_MAX).round();
        let scale = ((budget - offset) / ITEM_SIZE).clamp(FOCUS_SCALE_MIN, FOCUS_SCALE_MAX);
        Self {
            width: LINE_X + GAP + offset + ITEM_SIZE * scale + PAD,
            scale,
            offset,
        }
    }

    /// Where the alignment line sits inside the panel.
    pub fn line_x(&self) -> f32 {
        LINE_X
    }

    /// Where a resting logo's square starts, left to right.
    pub fn resting_left(&self) -> f32 {
        LINE_X + GAP
    }
}

/// One logo's look, from its distance to the focused index.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RailItem {
    pub scale: f32,
    /// `--rail-x`: the sideways slide, in px, applied before the scale.
    pub x: f32,
    pub opacity: f32,
    pub brightness: f32,
    pub blur: f32,
    pub z: u8,
}

impl RailItem {
    /// `railState(distance)`: the single place scale, offset, fade, blur and
    /// stacking order come from. Distances past the last entry reuse it, and a
    /// negative distance is as far out as a positive one.
    pub fn at(geometry: RailGeometry, distance: i32) -> Self {
        let step = distance.unsigned_abs().min(3) as usize;
        if distance == 0 {
            return Self {
                scale: geometry.scale,
                x: geometry.offset,
                opacity: OPACITY[0],
                brightness: BRIGHT[0],
                blur: BLUR[0],
                z: Z[0],
            };
        }
        Self {
            scale: SCALE[step],
            x: 0.0,
            opacity: OPACITY[step],
            brightness: BRIGHT[step],
            blur: BLUR[step],
            z: Z[step],
        }
    }

    /// `.focused .game-item img`: stepping into a game grows the focused logo a
    /// hair more, so entering reads as a step forward.
    pub fn entered(mut self) -> Self {
        self.scale *= DETAILS_SCALE;
        self
    }
}

/// `centerActiveItem()`: the list's translateY, i.e. how far the stack is
/// scrolled for the focused index to land on the vertical centre.
pub fn scroll_offset(viewport_height: f32, index: usize) -> f32 {
    viewport_height / 2.0 - (index as f32 * ITEM_STEP + ITEM_SIZE / 2.0)
}

/// The top of one logo's slot once the stack is scrolled for `focused`.
pub fn slot_top(viewport_height: f32, focused: usize, index: usize) -> f32 {
    scroll_offset(viewport_height, focused) + index as f32 * ITEM_STEP
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(left: f32, right: f32) -> bool {
        (left - right).abs() < 0.01
    }

    #[test]
    fn the_reference_window_gets_the_reference_width() {
        // 1280 CSS px: 0.36 × 1280 is past MAX_W, so the rail takes its cap.
        let geo = RailGeometry::for_viewport_width(1280.0);
        assert!(close(geo.width, 422.0), "width was {}", geo.width);
        assert!(close(geo.scale, 2.0), "scale was {}", geo.scale);
        assert!(close(geo.offset, 44.0), "offset was {}", geo.offset);
    }

    #[test]
    fn a_narrow_window_shrinks_the_focus_but_never_below_the_floor() {
        // 1024 CSS px: the budget is enough for a 1.619 focus scale.
        let medium = RailGeometry::for_viewport_width(1024.0);
        assert!(close(medium.scale, (270.64 - 44.0) / 140.0));
        assert!(medium.width <= 440.0 && medium.width >= MIN_WIDTH);

        // 700 CSS px: the budget runs out and the floor holds the scale.
        let narrow = RailGeometry::for_viewport_width(700.0);
        assert!(close(narrow.scale, FOCUS_SCALE_MIN));
        assert!(narrow.width >= MIN_WIDTH, "width was {}", narrow.width);
    }

    #[test]
    fn the_panel_is_wide_enough_for_the_focused_logo() {
        for width in [600.0, 800.0, 1024.0, 1280.0, 1920.0, 2560.0] {
            let geo = RailGeometry::for_viewport_width(width);
            let expected = LINE_X + GAP + geo.offset + ITEM_SIZE * geo.scale + PAD;
            assert!(close(geo.width, expected), "{width}: {}", geo.width);
            assert!(
                geo.width >= LINE_X + GAP + geo.offset + ITEM_SIZE * geo.scale,
                "{width}: the focused logo would be clipped"
            );
        }
    }

    #[test]
    fn distance_drives_scale_fade_and_blur() {
        let geo = RailGeometry::for_viewport_width(1280.0);
        let focused = RailItem::at(geo, 0);
        assert!(close(focused.scale, 2.0));
        assert!(
            close(focused.x, 44.0),
            "only the focused logo leaves the line"
        );
        assert!(close(focused.opacity, 1.0));
        assert!(close(focused.blur, 0.0));
        assert_eq!(focused.z, 40);

        let next = RailItem::at(geo, 1);
        assert!(close(next.scale, 0.66));
        assert!(close(next.x, 0.0));
        assert!(close(next.brightness, 0.72));
        assert!(close(next.blur, 0.6));

        let far = RailItem::at(geo, 2);
        assert!(close(far.opacity, 0.20));
        assert!(close(far.blur, 1.6));

        // Past the last entry the far state is reused, in both directions.
        let beyond = RailItem::at(geo, 9);
        let behind = RailItem::at(geo, -9);
        assert_eq!(beyond, RailItem::at(geo, 3));
        assert_eq!(behind, beyond);
        assert!(close(beyond.scale, 0.38));
    }

    #[test]
    fn the_focus_scale_comes_from_the_window_and_entering_grows_it() {
        let narrow = RailGeometry::for_viewport_width(700.0);
        let item = RailItem::at(narrow, 0);
        assert!(close(item.scale, FOCUS_SCALE_MIN));
        assert!(close(item.entered().scale, FOCUS_SCALE_MIN * DETAILS_SCALE));
        assert!(close(item.entered().x, item.x), "entering does not move it");
    }

    #[test]
    fn the_active_logo_is_centred_and_neighbours_sit_one_step_away() {
        let height = 720.0;
        for index in [0usize, 1, 3, 12] {
            let offset = scroll_offset(height, index);
            let centre = offset + index as f32 * ITEM_STEP + ITEM_SIZE / 2.0;
            assert!(close(centre, height / 2.0), "index {index}: {}", centre);
        }

        // Neighbours keep the reference's 154px step, so the stack scrolls by
        // exactly one slot when the selection moves one game.
        let at_one = scroll_offset(height, 1);
        let at_two = scroll_offset(height, 2);
        assert!(close(at_one - at_two, ITEM_STEP));
        assert!(close(
            slot_top(height, 2, 2),
            height / 2.0 - ITEM_SIZE / 2.0
        ));
    }
}
