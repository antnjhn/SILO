//! The two-layer wallpaper crossfade.
//!
//! Ported from `crossfadeWallpaper` in `src/renderer/js/library.js`: two layers
//! share the window, the incoming image fades in while the outgoing one fades
//! out, both over 600ms, and the swap is made when the fade finishes. The
//! reference also guards the fade with a generation counter so a stale image
//! load can never land on screen; here the layer bookkeeping does the same job —
//! an image is only ever placed on the layer that is not the one on screen.

use std::time::Duration;

use iced::widget::image::Handle;

/// The reference's `transition: opacity 0.6s`.
pub const CROSSFADE: Duration = Duration::from_millis(600);

/// The two wallpaper layers and where the fade between them has got to.
#[derive(Debug, Default)]
pub struct Wallpaper {
    layers: [Option<Handle>; 2],
    /// The layer the background is resting on.
    front: usize,
    /// The layer receiving the incoming image, while a fade is running.
    incoming: Option<usize>,
    /// Fade progress toward `incoming`, 0 to 1.
    progress: f32,
}

impl Wallpaper {
    pub fn new() -> Self {
        Self::default()
    }

    /// The image the background rests on. During a fade this is still the
    /// outgoing image, which is what keeps the background from blinking.
    pub fn current(&self) -> Option<&Handle> {
        self.layers[self.front].as_ref()
    }

    /// Whether the frame clock is still needed.
    pub fn is_animating(&self) -> bool {
        self.incoming.is_some()
    }

    /// Put an image on screen, fading to it from whatever is there.
    ///
    /// The new image always goes on the layer that is not the front, so the
    /// outgoing image keeps its own layer for the length of the fade. Asking for
    /// the image that is already on screen does nothing.
    pub fn show(&mut self, handle: Handle) {
        if self.layers[self.front].as_ref() == Some(&handle) {
            return;
        }
        let next = 1 - self.front;
        self.layers[next] = Some(handle);
        self.incoming = Some(next);
        self.progress = 0.0;
    }

    /// No artwork for this record: fade both layers out, the way the reference
    /// clears both and drops `has-wallpaper`, rather than cutting to empty.
    pub fn clear(&mut self) {
        if self.layers[self.front].is_none() && self.incoming.is_none() {
            return;
        }
        let next = 1 - self.front;
        self.layers[next] = None;
        self.incoming = Some(next);
        self.progress = 0.0;
    }

    /// Advance the fade by `delta` seconds. Returns whether the frame clock is
    /// still needed.
    pub fn tick(&mut self, delta: f32) -> bool {
        let Some(next) = self.incoming else {
            return false;
        };
        self.progress += (delta / CROSSFADE.as_secs_f32()).clamp(0.0, 1.0);
        if self.progress < 1.0 {
            return true;
        }
        // The fade is over: the incoming layer becomes the front and the layer
        // it came from is released.
        self.front = next;
        self.incoming = None;
        self.progress = 0.0;
        self.layers[1 - next] = None;
        false
    }

    /// Both layers and their opacity, back to front, ready to draw.
    pub fn layers(&self) -> [(Option<&Handle>, f32); 2] {
        // `transition: opacity 0.6s cubic-bezier(0.4, 0, 0.2, 1)`: use the
        // browser's actual material curve instead of a smoothstep substitute.
        let eased = |t: f32| crate::rail::cubic_bezier(0.4, 0.0, 0.2, 1.0, t);
        let progress = eased(self.progress);
        let alpha = |index: usize| {
            // An empty layer paints nothing, whatever the fade says.
            if self.layers[index].is_none() {
                return 0.0;
            }
            match self.incoming {
                Some(next) if next == index => progress,
                Some(_) if index == self.front => 1.0 - progress,
                Some(_) => 0.0,
                None if index == self.front => 1.0,
                None => 0.0,
            }
        };
        [
            (self.layers[0].as_ref(), alpha(0)),
            (self.layers[1].as_ref(), alpha(1)),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handle(tag: u8) -> Handle {
        Handle::from_bytes(vec![tag, tag, tag, 255])
    }

    fn run(wallpaper: &mut Wallpaper, seconds: f32) {
        // 60 ticks a second, the frame clock's cadence.
        let step = 1.0 / 60.0;
        let ticks = (seconds / step).round() as usize;
        for _ in 0..ticks {
            wallpaper.tick(step);
        }
    }

    #[test]
    fn the_first_image_fades_in_on_the_layer_that_is_not_in_front() {
        let mut wallpaper = Wallpaper::new();
        let first = handle(1);
        wallpaper.show(first.clone());
        assert_eq!(wallpaper.current(), None, "nothing is on screen yet");

        let layers = wallpaper.layers();
        // The image is on the second layer, at the start of its fade.
        assert_eq!(layers[1].0, Some(&first));
        assert_eq!(layers[1].1, 0.0);
        assert!(wallpaper.is_animating());

        run(&mut wallpaper, 0.6);
        assert_eq!(wallpaper.current(), Some(&first));
        assert!(!wallpaper.is_animating());
        assert_eq!(wallpaper.layers()[0].0, None, "the empty layer is released");
        assert_eq!(wallpaper.layers()[1].1, 1.0);
    }

    #[test]
    fn the_outgoing_image_keeps_its_layer_for_the_whole_fade() {
        let mut wallpaper = Wallpaper::new();
        let first = handle(1);
        let second = handle(2);
        wallpaper.show(first.clone());
        run(&mut wallpaper, 0.6);

        wallpaper.show(second.clone());
        // Halfway: the old image is still fully present on its layer, fading,
        // and the new one is half in. Neither layer is empty.
        run(&mut wallpaper, 0.3);
        let layers = wallpaper.layers();
        assert_eq!(layers[1].0, Some(&first));
        assert_eq!(layers[0].0, Some(&second));
        assert!(
            layers[0].1 > 0.70,
            "incoming layer should lead: {}",
            layers[0].1
        );
        assert!(
            layers[1].1 < 0.30,
            "outgoing layer should recede: {}",
            layers[1].1
        );
        assert!((layers[0].1 + layers[1].1 - 1.0).abs() < 0.02);
        assert_eq!(
            wallpaper.current(),
            Some(&first),
            "the outgoing image is still what the background rests on"
        );

        run(&mut wallpaper, 0.3);
        assert_eq!(wallpaper.current(), Some(&second));
        assert_eq!(wallpaper.layers()[1].0, None, "the stale layer is cleared");
    }

    #[test]
    fn a_second_change_mid_fade_lands_on_the_newest_image_without_a_blank_frame() {
        let mut wallpaper = Wallpaper::new();
        let first = handle(1);
        let second = handle(2);
        let third = handle(3);
        wallpaper.show(first.clone());
        run(&mut wallpaper, 0.6);

        wallpaper.show(second.clone());
        run(&mut wallpaper, 0.25);
        // A third record is focused while the second is still fading in.
        wallpaper.show(third.clone());
        run(&mut wallpaper, 0.2);

        // The newest image is on the layer that is not in front, and the layer in
        // front still holds the image that was on screen before either change.
        let layers = wallpaper.layers();
        assert_eq!(layers[1].0, Some(&first));
        assert_eq!(layers[0].0, Some(&third));
        assert!(layers[1].1 > 0.0, "the background never goes empty");

        run(&mut wallpaper, 0.6);
        assert_eq!(wallpaper.current(), Some(&third));
        assert_eq!(wallpaper.layers()[1].0, None);
    }

    #[test]
    fn the_fade_takes_six_hundred_milliseconds() {
        let mut wallpaper = Wallpaper::new();
        wallpaper.show(handle(1));
        run(&mut wallpaper, 0.55);
        assert!(wallpaper.is_animating(), "still fading at 550ms");
        run(&mut wallpaper, 0.04);
        assert!(wallpaper.is_animating(), "still fading at 590ms");
        run(&mut wallpaper, 0.02);
        assert!(!wallpaper.is_animating(), "done by 610ms");
    }

    #[test]
    fn asking_for_the_image_already_shown_changes_nothing() {
        let mut wallpaper = Wallpaper::new();
        let first = handle(1);
        wallpaper.show(first.clone());
        run(&mut wallpaper, 0.6);
        wallpaper.show(first);
        assert!(!wallpaper.is_animating());
        assert_eq!(wallpaper.layers()[1].1, 1.0);
    }

    #[test]
    fn a_record_without_artwork_fades_the_background_out() {
        let mut wallpaper = Wallpaper::new();
        let first = handle(1);
        wallpaper.show(first);
        run(&mut wallpaper, 0.6);
        assert!(wallpaper.current().is_some());

        wallpaper.clear();
        run(&mut wallpaper, 0.3);
        let layers = wallpaper.layers();
        assert!(layers[1].1 > 0.0, "the old image is still fading, not cut");
        assert_eq!(layers[0].0, None);

        run(&mut wallpaper, 0.4);
        assert_eq!(wallpaper.current(), None);
        assert!(!wallpaper.is_animating());
        assert_eq!(wallpaper.layers(), [(None, 0.0), (None, 0.0)]);
    }
}

/// Move `current` towards `target` by `step`, landing exactly on the target.
///
/// `body::before` cross-fades its opacity over 400ms; at 60 frames a second that
/// is one twenty-fourth of the distance per frame, with the last step snapping so
/// the value does not creep towards the target forever.
pub fn approach(current: f32, target: f32, step: f32) -> f32 {
    if (target - current).abs() <= step {
        target
    } else if current < target {
        current + step
    } else {
        current - step
    }
}

#[cfg(test)]
mod halo_tests {
    use super::approach;

    #[test]
    fn one_twenty_fourth_per_frame_reaches_the_target_in_four_hundred_ms() {
        let mut value = 1.0f32;
        let mut frames = 0;
        while value != 0.0 && frames < 120 {
            value = approach(value, 0.0, 1.0 / 24.0);
            frames += 1;
        }
        assert_eq!(value, 0.0);
        assert_eq!(frames, 24, "400ms at 60 frames a second");
    }

    #[test]
    fn the_value_never_passes_its_target() {
        assert_eq!(approach(0.0, 1.0, 0.5), 0.5);
        assert_eq!(approach(0.9, 1.0, 0.5), 1.0);
        assert_eq!(approach(0.2, 0.0, 0.5), 0.0);
    }
}
