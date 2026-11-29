//! Native gamepad input.
//!
//! One OS thread owns `Gilrs` and forwards button presses as [`Action`]s over a
//! channel; the UI drains that channel from a Slint timer on the render thread.
//! No draw call waits on a device queue, and no view knows where an action came
//! from.
//!
//! Windows uses gilrs' default Windows.Gaming.Input backend (which enumerates
//! pads XInput does not); Linux uses its evdev backend. Face buttons are mapped
//! by position, not by vendor label, so the same code is correct on both.
//!
//! Repeat is driven by elapsed time, never by frame count, so holding a
//! direction behaves identically at any refresh rate.

use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use gilrs::{Button, EventType, Gilrs};

use crate::input::Action;

/// How often the device queue is drained.
const POLL_INTERVAL: Duration = Duration::from_millis(16);
/// Hold a direction this long before it starts repeating.
const REPEAT_DELAY: Duration = Duration::from_millis(320);
/// Interval between repeats once the delay has passed.
const REPEAT_INTERVAL: Duration = Duration::from_millis(140);

/// The action a physical button produces, if it has one.
///
/// B (East) is back, A (South) selects, the shoulders walk the library. X, Y and
/// Start are unbound in this milestone: the delete hold and the top navigation
/// belong to the modal and settings work, and binding them early would invent a
/// behaviour that does not exist yet.
pub fn action_for_button(button: Button) -> Option<Action> {
    match button {
        Button::DPadUp => Some(Action::Up),
        Button::DPadDown => Some(Action::Down),
        Button::DPadLeft => Some(Action::Left),
        Button::DPadRight => Some(Action::Right),
        Button::South => Some(Action::Select),
        Button::East => Some(Action::Back),
        Button::LeftTrigger => Some(Action::PreviousGame),
        Button::RightTrigger => Some(Action::NextGame),
        _ => None,
    }
}

/// Start the polling thread and return the actions it produces.
///
/// A machine with no usable input backend simply produces no actions: a missing
/// controller is not an error worth reporting.
pub fn spawn() -> Receiver<Action> {
    let (sender, receiver) = channel();

    let _ = std::thread::Builder::new()
        .name("silo-controller".into())
        .spawn(move || {
            let Ok(mut gilrs) = Gilrs::new() else {
                return;
            };

            // Buttons currently held and the instant their next repeat is due.
            let mut held: Vec<(Button, Instant)> = Vec::new();

            loop {
                while let Some(event) = gilrs.next_event() {
                    match event.event {
                        EventType::ButtonPressed(button, _) => {
                            let Some(action) = action_for_button(button) else {
                                continue;
                            };
                            if sender.send(action).is_err() {
                                return; // the window is gone
                            }
                            held.retain(|(other, _)| *other != button);
                            held.push((button, Instant::now() + REPEAT_DELAY));
                        }
                        EventType::ButtonReleased(button, _) => {
                            held.retain(|(other, _)| *other != button);
                        }
                        // Repeated buttons, disconnects and force feedback:
                        // navigation owns its own repeat, so gilrs' is ignored.
                        _ => {}
                    }
                }

                let now = Instant::now();
                for (button, next) in held.iter_mut() {
                    if now < *next {
                        continue;
                    }
                    match action_for_button(*button) {
                        Some(action) => {
                            if sender.send(action).is_err() {
                                return;
                            }
                            *next = now + REPEAT_INTERVAL;
                        }
                        None => {
                            // Cannot happen for a button that got here, but a
                            // dropped entry is better than a busy loop.
                            *next = now + REPEAT_INTERVAL;
                        }
                    }
                }

                std::thread::sleep(POLL_INTERVAL);
            }
        });

    receiver
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dpad_and_face_buttons_use_the_shared_vocabulary() {
        assert_eq!(action_for_button(Button::DPadUp), Some(Action::Up));
        assert_eq!(action_for_button(Button::DPadDown), Some(Action::Down));
        assert_eq!(action_for_button(Button::DPadLeft), Some(Action::Left));
        assert_eq!(action_for_button(Button::DPadRight), Some(Action::Right));
        assert_eq!(action_for_button(Button::South), Some(Action::Select));
        assert_eq!(action_for_button(Button::East), Some(Action::Back));
    }

    #[test]
    fn the_shoulders_walk_the_library() {
        assert_eq!(
            action_for_button(Button::LeftTrigger),
            Some(Action::PreviousGame)
        );
        assert_eq!(
            action_for_button(Button::RightTrigger),
            Some(Action::NextGame)
        );
    }

    #[test]
    fn unbound_buttons_stay_unbound() {
        for button in [Button::West, Button::North, Button::Start, Button::Select] {
            assert_eq!(
                action_for_button(button),
                None,
                "{button:?} must stay unbound"
            );
        }
    }
}
