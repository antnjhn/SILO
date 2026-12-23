//! `siloBackgroundBreathe`: the halo's 24-second alternate loop.
//!
//! The reference paints one navy halo behind everything and scales it from 1 to
//! 1.12 over 24 seconds, then back
//! (`animation: siloBackgroundBreathe 24s cubic-bezier(0.45, 0, 0.55, 1)
//! infinite alternate`). Only the layer's size moves, so a frame never reloads
//! or repaints the wallpaper. Here the phase is time, advanced by a timed
//! subscription, and the size is applied to the halo's own layer.
//!
//! `js/background.js` pauses the loop while the window is hidden or in the
//! background, which is what the subscription in `app.rs` follows.

/// One leg of the loop, in seconds: small frame to grown frame.
pub const PERIOD: f32 = 24.0;
/// How much the halo grows at the end of a leg.
pub const GROWTH: f32 = 0.12;
/// One step of the subscription. Twenty frames a second is enough for a move
/// that takes 24 seconds: each step is under a percent of the leg, and the
/// whole window is redrawn on every step.
pub const STEP: f32 = 1.0 / 20.0;

/// The eased position of the loop at a phase in seconds: 0 is the small frame,
/// 1 is the grown one.
///
/// The reference's `cubic-bezier(0.45, 0, 0.55, 1)` is solved as a CSS
/// timing-function, including its x-axis reparameterisation.
pub fn pulse(phase: f32) -> f32 {
    // `alternate`: the first leg grows, the second shrinks back.
    let leg = phase.rem_euclid(PERIOD * 2.0) / PERIOD;
    let t = if leg <= 1.0 { leg } else { 2.0 - leg };
    crate::rail::cubic_bezier(0.45, 0.0, 0.55, 1.0, t)
}

/// The halo's scale right now: 1.0 to 1.12.
pub fn scale(phase: f32) -> f32 {
    1.0 + GROWTH * pulse(phase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loop_starts_small_and_ends_a_leg_grown() {
        assert_eq!(scale(0.0), 1.0);
        assert!((scale(PERIOD) - (1.0 + GROWTH)).abs() < 1e-5);
        assert!((scale(PERIOD * 2.0) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn the_middle_of_a_leg_is_half_way() {
        assert!((pulse(PERIOD / 2.0) - 0.5).abs() < 1e-5);
        assert!((pulse(PERIOD * 1.5) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn the_loop_never_leaves_its_range() {
        let mut phase = 0.0;
        while phase < PERIOD * 6.0 {
            let scale = scale(phase);
            assert!((1.0..=1.0 + GROWTH).contains(&scale), "{scale} at {phase}");
            phase += 0.37;
        }
    }

    #[test]
    fn one_step_is_a_small_part_of_a_leg() {
        assert!((scale(STEP) - scale(0.0)).abs() < 0.01);
    }
}
