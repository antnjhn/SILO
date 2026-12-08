//! The hold-to-delete ring.
//!
//! `#uninstall-modal .uninstall-hold-ring` is a 36px SVG with a track circle and
//! a progress circle whose dash offset follows `--hold-progress`. The same two
//! circles are drawn here on a canvas, starting at the top and running
//! clockwise, so the gesture reads the same way it does in the reference.

use std::f32::consts::{FRAC_PI_2, TAU};

use iced::widget::canvas::{Frame, Geometry, Path, Stroke};
use iced::{Color, Rectangle, Renderer, Theme};

use crate::app::Message;

/// How far round the ring has gone, clamped to `0.0..=1.0`. A gesture that is
/// finishing can report a hair over 1.0 or slightly under 0.0 on a slow frame.
pub fn clamped(progress: f32) -> f32 {
    if progress.is_nan() {
        return 0.0;
    }
    progress.clamp(0.0, 1.0)
}

/// The SVG's `rotate(-90deg)` start, in radians: twelve o'clock.
pub const START_ANGLE: f32 = -FRAC_PI_2;

/// The angle the progress arc ends at.
pub fn end_angle(progress: f32) -> f32 {
    START_ANGLE + TAU * clamped(progress)
}

/// The ring, drawn over the label of the control being held.
pub struct HoldRing {
    pub progress: f32,
}

impl<Message> iced::widget::canvas::Program<Message> for HoldRing {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let radius = bounds.width.min(bounds.height) / 2.0 - 1.0;
        let center = iced::Point::new(bounds.width / 2.0, bounds.height / 2.0);

        // The track: `stroke: rgba(255,255,255,0.20); stroke-width: 2`.
        frame.stroke(
            &Path::circle(center, radius),
            Stroke::default()
                .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.20))
                .with_width(2.0),
        );

        let progress = clamped(self.progress);
        if progress > 0.0 {
            let path = Path::new(|builder| {
                builder.arc(iced::widget::canvas::path::Arc {
                    center,
                    radius,
                    start_angle: iced::Radians(START_ANGLE),
                    end_angle: iced::Radians(end_angle(progress)),
                });
            });
            frame.stroke(
                &path,
                Stroke::default()
                    .with_color(Color::WHITE)
                    .with_width(2.0)
                    .with_line_cap(iced::widget::canvas::LineCap::Round),
            );
        }

        vec![frame.into_geometry()]
    }
}

/// A ring widget at the size the reference's footer hint uses.
pub fn hold_ring(progress: f32, size: f32) -> iced::Element<'static, Message> {
    iced::widget::canvas::Canvas::new(HoldRing { progress })
        .width(iced::Length::Fixed(size))
        .height(iced::Length::Fixed(size))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_is_clamped_to_a_full_turn() {
        assert_eq!(clamped(-0.4), 0.0);
        assert_eq!(clamped(0.5), 0.5);
        assert_eq!(clamped(3.0), 1.0);
        assert_eq!(clamped(f32::NAN), 0.0);
    }

    #[test]
    fn the_arc_starts_at_the_top_and_runs_clockwise() {
        assert!((end_angle(0.0) - START_ANGLE).abs() < 0.001);
        // A quarter turn, clockwise from twelve o'clock, is three o'clock.
        assert!((end_angle(0.25) - 0.0).abs() < 0.001);
        // A half turn is six o'clock.
        assert!((end_angle(0.5) - FRAC_PI_2).abs() < 0.001);
        assert!((end_angle(1.0) - (START_ANGLE + TAU)).abs() < 0.001);
    }
}
