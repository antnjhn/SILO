//! Native controller input.
//!
//! gilrs events are translated into the *same* [`UiAction`] vocabulary the
//! keyboard produces, plus the hold-to-delete phases that have no key
//! equivalent. Nothing here knows about the library, the focus index or the
//! dock: the controller is a source of actions, never a second navigation
//! model.
//!
//! The module has two halves:
//!
//! * [`ControllerModel`] — pure state machine over synthetic [`PadEvent`]s and
//!   explicit timestamps. Every rule (dead zone, repeat, hold) is tested here
//!   without a device.
//! * [`subscription`] — one gilrs polling thread, started once, forwarding its
//!   output through an Iced stream. The thread is created when the subscription
//!   is first built and lives as long as the application, so a UI update never
//!   recreates it.
//!
//! Timing comes from event timestamps and a monotonic clock, never from a frame
//! count, so repeat and hold behave the same at any refresh rate.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gilrs::{Axis, Button, EventType, Gilrs};
use iced::Subscription;
use iced::futures::StreamExt;
use iced::futures::channel::mpsc;
use iced::futures::channel::mpsc::UnboundedSender;
use iced::futures::{SinkExt, Stream};

use crate::action::UiAction;
use crate::app::Message;

/// How often the device queue is drained. 60 Hz is enough for responsive
/// navigation and repeat timing without spinning on a connected pad.
pub const POLL_INTERVAL: Duration = Duration::from_millis(16);

/// How long X (or the Delete key) must be held before the removal options
/// appear. The value is shared by the controller model and the keyboard path so
/// a quick press can never start a destructive flow.
pub const DELETE_HOLD: Duration = Duration::from_millis(900);
/// Tauri's B gesture: a tap backs out, a three-second hold launches the game.
pub const LAUNCH_HOLD: Duration = Duration::from_millis(3000);

/// Tunables for analog navigation and the delete hold.
///
/// The defaults are the values verified in this milestone; [`ControllerModel::new`]
/// accepts different ones so the behaviour stays testable and adjustable.
#[derive(Debug, Clone)]
pub struct ControllerConfig {
    /// A stick axis must reach this magnitude before it moves the focus.
    pub dead_zone: f32,
    /// Fraction of the dead zone that keeps an engaged direction held. Below it
    /// the stick must fall back under `dead_zone` to disengage.
    pub release_ratio: f32,
    /// Controllers that report a d-pad as axes rather than buttons.
    pub dpad_threshold: f32,
    /// Delay before a held direction starts repeating.
    pub repeat_delay: Duration,
    /// Interval between repeats once the delay has passed.
    pub repeat_interval: Duration,
    /// How long X must be held for the delete interaction to complete.
    pub delete_hold: Duration,
    /// Progress granularity reported while holding X.
    pub hold_report_step: f32,
}

impl Default for ControllerConfig {
    fn default() -> Self {
        Self {
            dead_zone: 0.35,
            release_ratio: 0.7,
            dpad_threshold: 0.5,
            repeat_delay: Duration::from_millis(320),
            repeat_interval: Duration::from_millis(140),
            delete_hold: DELETE_HOLD,
            hold_report_step: 0.05,
        }
    }
}

impl ControllerConfig {
    fn repeat_delay_secs(&self) -> f64 {
        self.repeat_delay.as_secs_f64()
    }

    fn repeat_interval_secs(&self) -> f64 {
        self.repeat_interval.as_secs_f64()
    }

    fn delete_hold_secs(&self) -> f64 {
        self.delete_hold.as_secs_f64().max(f64::EPSILON)
    }
}

/// A navigation direction, independent of the input that produced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    pub fn action(self) -> UiAction {
        match self {
            Direction::Up => UiAction::NavigateUp,
            Direction::Down => UiAction::NavigateDown,
            Direction::Left => UiAction::NavigateLeft,
            Direction::Right => UiAction::NavigateRight,
        }
    }
}

/// Which physical input is holding a direction. D-pad buttons, d-pad axes and
/// the stick are tracked separately so one can be released without cancelling
/// the others, and so the same direction from two sources does not navigate
/// twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    DPadButton,
    DPadAxis,
    Stick,
}

/// The d-pad direction a button represents, if it is a d-pad button.
pub fn direction_for_button(button: Button) -> Option<Direction> {
    match button {
        Button::DPadUp => Some(Direction::Up),
        Button::DPadDown => Some(Direction::Down),
        Button::DPadLeft => Some(Direction::Left),
        Button::DPadRight => Some(Direction::Right),
        _ => None,
    }
}

/// Face and shoulder buttons, mapped by position rather than by vendor.
///
/// South/East are the confirm/back pair on every layout gilrs normalises, and
/// the bumpers walk the library — which is what Tab and Shift+Tab do.
pub fn action_for_button(button: Button) -> Option<UiAction> {
    match button {
        Button::South => Some(UiAction::Select),
        Button::East => Some(UiAction::Back),
        // The reference uses LB contextually: it walks backward through the
        // top bar when that bar owns focus, otherwise it opens categories.
        Button::LeftTrigger => Some(UiAction::FocusPreviousNav),
        // The reference uses the right shoulder for `moveNavFocus(1)`: it
        // walks the bar's four items, it does not change the game.
        Button::RightTrigger => Some(UiAction::FocusNextNav),
        // Start opens Settings, the same destination as F1 and the header button.
        Button::Start => Some(UiAction::OpenSettings),
        _ => None,
    }
}

/// A controller's identity, as an opaque number.
///
/// gilrs' `GamepadId` cannot be constructed outside gilrs, and the model has to
/// be driveable from synthetic events, so the id is narrowed to its numeric
/// value at the boundary. It is valid for the life of the gilrs context, which is
/// exactly the life of the polling thread.
pub type PadId = usize;

/// One normalised device event. The model never looks at gilrs' queue directly,
/// which is what lets the tests drive it deterministically.
#[derive(Debug, Clone)]
pub enum PadEvent {
    Connected { pad: PadId, name: String },
    Disconnected { pad: PadId },
    ButtonPressed { pad: PadId, button: Button },
    ButtonReleased { pad: PadId, button: Button },
    AxisChanged { pad: PadId, axis: Axis, value: f32 },
}

/// What the controller wants the application to do.
#[derive(Debug, Clone, PartialEq)]
pub enum ControllerOutput {
    /// A shared navigation action; identical to what a key produces.
    Action(UiAction),
    /// The active controller changed, or the last one went away.
    Active(Option<String>),
    DeleteHoldStarted,
    /// Hold progress in `0.0..=1.0`, reported while X stays down.
    DeleteHoldProgress(f32),
    DeleteHoldCompleted,
    DeleteHoldCancelled,
    LaunchHoldStarted,
    LaunchHoldProgress(f32),
    LaunchHoldCompleted,
    LaunchHoldCancelled,
}

/// Directions currently being held, in the order they became active.
#[derive(Debug, Default)]
struct NavInput {
    held: Vec<(Direction, Origin)>,
    next_repeat: f64,
}

impl NavInput {
    fn driver(&self) -> Option<Direction> {
        self.held.last().map(|(direction, _)| *direction)
    }

    /// Engage a direction; returns it when it should navigate immediately.
    ///
    /// Re-engaging the direction that is already driving navigation (say, the
    /// stick after the d-pad) returns `None`: the focus must not move twice for
    /// one intent.
    fn engage(
        &mut self,
        direction: Direction,
        origin: Origin,
        now: f64,
        delay: f64,
    ) -> Option<Direction> {
        if self.held.contains(&(direction, origin)) {
            return None;
        }

        let previous = self.driver();
        self.held.push((direction, origin));

        if previous == Some(direction) {
            return None;
        }

        self.next_repeat = now + delay;
        Some(direction)
    }

    /// Release a direction. Releasing the driver hands over to the next held
    /// direction without emitting anything; the repeat delay decides when that
    /// direction starts moving again.
    fn release(&mut self, direction: Direction, origin: Origin, now: f64, delay: f64) {
        let previous = self.driver();
        self.held.retain(|entry| *entry != (direction, origin));
        if previous != self.driver() {
            self.next_repeat = now + delay;
        }
    }

    /// Emit the held direction when its repeat is due.
    fn tick(&mut self, now: f64, interval: f64) -> Option<Direction> {
        let driver = self.driver()?;
        if now < self.next_repeat {
            return None;
        }
        self.next_repeat = now + interval;
        Some(driver)
    }
}

/// Left stick state, with a dead zone and a release threshold so a stick resting
/// near the edge cannot chatter between directions.
#[derive(Debug, Default)]
struct Stick {
    x: f32,
    y: f32,
    /// The direction currently engaged by the stick, if any.
    direction: Option<Direction>,
}

impl Stick {
    fn set(&mut self, axis: Axis, value: f32) {
        match axis {
            Axis::LeftStickX => self.x = value.clamp(-1.0, 1.0),
            Axis::LeftStickY => self.y = value.clamp(-1.0, 1.0),
            _ => {}
        }
    }

    fn resolve(&self, config: &ControllerConfig) -> Option<Direction> {
        // Keeping a direction is easier than starting one: this is the
        // hysteresis that stops a stick hovering at the threshold from flicking
        // back and forth.
        let threshold = if self.direction.is_some() {
            config.dead_zone * config.release_ratio
        } else {
            config.dead_zone
        };

        let (x, y) = (self.x.abs(), self.y.abs());
        let (magnitude, direction) = if x >= y {
            (
                x,
                if self.x > 0.0 {
                    Direction::Right
                } else {
                    Direction::Left
                },
            )
        } else {
            (
                y,
                if self.y > 0.0 {
                    Direction::Up
                } else {
                    Direction::Down
                },
            )
        };

        (magnitude >= threshold).then_some(direction)
    }
}

/// The controller state machine.
///
/// One active controller receives every input. It is the first controller that
/// connected and stays active while it remains connected, so a second pad lying
/// on the desk cannot steal the focus; when it disconnects the next connected pad
/// takes over and all in-flight input is dropped.
pub struct ControllerModel {
    config: ControllerConfig,
    connected: Vec<PadId>,
    names: HashMap<PadId, String>,
    active: Option<PadId>,
    nav: NavInput,
    stick: Stick,
    dpad: (f32, f32),
    dpad_direction: Option<Direction>,
    /// Buttons currently down. A device that repeats a press event, or a focus
    /// change that re-delivers one, must not navigate twice.
    held_buttons: Vec<Button>,
    hold: Option<f64>,
    hold_reported: f32,
    hold_completed: bool,
    launch_hold: Option<f64>,
    launch_hold_reported: f32,
    launch_hold_completed: bool,
}

impl Default for ControllerModel {
    fn default() -> Self {
        Self::new(ControllerConfig::default())
    }
}

impl ControllerModel {
    pub fn new(config: ControllerConfig) -> Self {
        Self {
            config,
            connected: Vec::new(),
            names: HashMap::new(),
            active: None,
            nav: NavInput::default(),
            stick: Stick::default(),
            dpad: (0.0, 0.0),
            dpad_direction: None,
            held_buttons: Vec::new(),
            hold: None,
            hold_reported: 0.0,
            hold_completed: false,
            launch_hold: None,
            launch_hold_reported: 0.0,
            launch_hold_completed: false,
        }
    }

    pub fn config(&self) -> &ControllerConfig {
        &self.config
    }

    /// The controller receiving input, if one is connected.
    pub fn active(&self) -> Option<PadId> {
        self.active
    }

    pub fn active_name(&self) -> Option<&str> {
        self.active
            .and_then(|pad| self.names.get(&pad))
            .map(String::as_str)
    }

    pub fn connected(&self) -> &[PadId] {
        &self.connected
    }

    pub fn handle(&mut self, event: PadEvent, now: f64) -> Vec<ControllerOutput> {
        let mut out = Vec::new();
        match event {
            PadEvent::Connected { pad, name } => self.connect(pad, name, now, &mut out),
            PadEvent::Disconnected { pad } => self.disconnect(pad, now, &mut out),
            PadEvent::ButtonPressed { pad, button } => {
                if self.active == Some(pad) {
                    self.press(button, now, &mut out);
                }
            }
            PadEvent::ButtonReleased { pad, button } => {
                if self.active == Some(pad) {
                    self.release(button, now, &mut out);
                }
            }
            PadEvent::AxisChanged { pad, axis, value } => {
                if self.active == Some(pad) {
                    self.axis(axis, value, now, &mut out);
                }
            }
        }
        out
    }

    fn connect(&mut self, pad: PadId, name: String, now: f64, out: &mut Vec<ControllerOutput>) {
        if self.connected.contains(&pad) {
            return;
        }
        self.connected.push(pad);
        self.names.insert(pad, name);

        if self.active.is_none() {
            self.activate(pad, now, out);
        }
    }

    fn disconnect(&mut self, pad: PadId, now: f64, out: &mut Vec<ControllerOutput>) {
        let was_active = self.active == Some(pad);
        self.connected.retain(|connected| *connected != pad);
        self.names.remove(&pad);

        if !was_active {
            return;
        }

        self.reset_input(now, out);
        self.active = None;

        match self.connected.first().copied() {
            Some(next) => self.activate(next, now, out),
            None => out.push(ControllerOutput::Active(None)),
        }
    }

    fn activate(&mut self, pad: PadId, now: f64, out: &mut Vec<ControllerOutput>) {
        self.active = Some(pad);
        self.reset_input(now, out);
        out.push(ControllerOutput::Active(
            self.names
                .get(&pad)
                .cloned()
                .or(Some("Controller".to_string())),
        ));
    }

    /// Drop every held input. A disconnect must not leave a repeat timer or a
    /// half-finished delete hold behind.
    fn reset_input(&mut self, _now: f64, out: &mut Vec<ControllerOutput>) {
        if self.hold.take().is_some() && !self.hold_completed {
            out.push(ControllerOutput::DeleteHoldCancelled);
        }
        if self.launch_hold.take().is_some() && !self.launch_hold_completed {
            out.push(ControllerOutput::LaunchHoldCancelled);
        }
        self.hold_completed = false;
        self.hold_reported = 0.0;
        self.launch_hold_completed = false;
        self.launch_hold_reported = 0.0;
        self.nav = NavInput::default();
        self.stick = Stick::default();
        self.dpad = (0.0, 0.0);
        self.dpad_direction = None;
        self.held_buttons.clear();
    }

    fn press(&mut self, button: Button, now: f64, out: &mut Vec<ControllerOutput>) {
        if self.held_buttons.contains(&button) {
            return;
        }
        self.held_buttons.push(button);

        let delay = self.config.repeat_delay_secs();

        if let Some(direction) = direction_for_button(button) {
            if let Some(direction) = self.nav.engage(direction, Origin::DPadButton, now, delay) {
                out.push(ControllerOutput::Action(direction.action()));
            }
            return;
        }

        match button {
            Button::West => self.begin_hold(now, out),
            // B is a delayed gesture in the Tauri renderer: release before the
            // threshold becomes Back, while completion launches the selected
            // game. It also cancels an in-flight delete hold.
            Button::East if self.hold.is_some() => self.cancel_hold(out),
            Button::East => self.begin_launch_hold(now, out),
            _ => {
                if let Some(action) = action_for_button(button) {
                    out.push(ControllerOutput::Action(action));
                }
            }
        }
    }

    fn release(&mut self, button: Button, now: f64, out: &mut Vec<ControllerOutput>) {
        self.held_buttons.retain(|held| *held != button);

        let delay = self.config.repeat_delay_secs();

        if let Some(direction) = direction_for_button(button) {
            self.nav.release(direction, Origin::DPadButton, now, delay);
            return;
        }

        if button == Button::West {
            self.finish_hold(out);
        } else if button == Button::East {
            self.finish_launch_hold(out);
        }
    }

    fn axis(&mut self, axis: Axis, value: f32, now: f64, out: &mut Vec<ControllerOutput>) {
        let delay = self.config.repeat_delay_secs();

        match axis {
            Axis::LeftStickX | Axis::LeftStickY => {
                let previous = self.stick.direction;
                self.stick.set(axis, value);
                let next = self.stick.resolve(&self.config);
                if next == previous {
                    return;
                }
                self.stick.direction = next;

                if let Some(previous) = previous {
                    self.nav.release(previous, Origin::Stick, now, delay);
                }
                if let Some(next) = next
                    && let Some(direction) = self.nav.engage(next, Origin::Stick, now, delay)
                {
                    out.push(ControllerOutput::Action(direction.action()));
                }
            }
            Axis::DPadX | Axis::DPadY => {
                match axis {
                    Axis::DPadX => self.dpad.0 = value.clamp(-1.0, 1.0),
                    _ => self.dpad.1 = value.clamp(-1.0, 1.0),
                }

                let previous = self.dpad_direction;
                let next = self.dpad_axis_direction();
                if next == previous {
                    return;
                }
                self.dpad_direction = next;

                if let Some(previous) = previous {
                    self.nav.release(previous, Origin::DPadAxis, now, delay);
                }
                if let Some(next) = next
                    && let Some(direction) = self.nav.engage(next, Origin::DPadAxis, now, delay)
                {
                    out.push(ControllerOutput::Action(direction.action()));
                }
            }
            _ => {}
        }
    }

    fn dpad_axis_direction(&self) -> Option<Direction> {
        let (x, y) = self.dpad;
        let threshold = self.config.dpad_threshold;
        if x.abs() >= threshold {
            Some(if x > 0.0 {
                Direction::Right
            } else {
                Direction::Left
            })
        } else if y.abs() >= threshold {
            Some(if y > 0.0 {
                Direction::Up
            } else {
                Direction::Down
            })
        } else {
            None
        }
    }

    fn begin_hold(&mut self, now: f64, out: &mut Vec<ControllerOutput>) {
        if self.hold.is_some() {
            return;
        }
        self.hold = Some(now);
        self.hold_completed = false;
        self.hold_reported = 0.0;
        out.push(ControllerOutput::DeleteHoldStarted);
    }

    fn finish_hold(&mut self, out: &mut Vec<ControllerOutput>) {
        let was_holding = self.hold.take().is_some();
        let completed = self.hold_completed;
        self.hold_completed = false;
        self.hold_reported = 0.0;

        if was_holding && !completed {
            out.push(ControllerOutput::DeleteHoldCancelled);
        }
    }

    fn cancel_hold(&mut self, out: &mut Vec<ControllerOutput>) {
        self.hold = None;
        self.hold_completed = false;
        self.hold_reported = 0.0;
        out.push(ControllerOutput::DeleteHoldCancelled);
    }

    /// Advance timers. Called on every poll, so hold and repeat are driven by
    /// elapsed time rather than by the number of events received.
    pub fn tick(&mut self, now: f64) -> Vec<ControllerOutput> {
        let mut out = Vec::new();

        if let Some(direction) = self.nav.tick(now, self.config.repeat_interval_secs()) {
            out.push(ControllerOutput::Action(direction.action()));
        }

        if let Some(start) = self.hold
            && !self.hold_completed
        {
            let progress = ((now - start) / self.config.delete_hold_secs()).clamp(0.0, 1.0) as f32;
            if progress >= 1.0 {
                self.hold_completed = true;
                self.hold_reported = 1.0;
                out.push(ControllerOutput::DeleteHoldCompleted);
            } else if progress - self.hold_reported >= self.config.hold_report_step {
                self.hold_reported = progress;
                out.push(ControllerOutput::DeleteHoldProgress(progress));
            }
        }

        if let Some(start) = self.launch_hold
            && !self.launch_hold_completed
        {
            let progress = ((now - start) / LAUNCH_HOLD.as_secs_f64()).clamp(0.0, 1.0) as f32;
            if progress >= 1.0 {
                self.launch_hold_completed = true;
                self.launch_hold_reported = 1.0;
                out.push(ControllerOutput::LaunchHoldCompleted);
            } else if progress - self.launch_hold_reported >= self.config.hold_report_step {
                self.launch_hold_reported = progress;
                out.push(ControllerOutput::LaunchHoldProgress(progress));
            }
        }

        out
    }

    fn begin_launch_hold(&mut self, now: f64, out: &mut Vec<ControllerOutput>) {
        if self.launch_hold.is_some() {
            return;
        }
        self.launch_hold = Some(now);
        self.launch_hold_completed = false;
        self.launch_hold_reported = 0.0;
        out.push(ControllerOutput::LaunchHoldStarted);
    }

    fn finish_launch_hold(&mut self, out: &mut Vec<ControllerOutput>) {
        let was_holding = self.launch_hold.take().is_some();
        let completed = self.launch_hold_completed;
        self.launch_hold_completed = false;
        self.launch_hold_reported = 0.0;
        if was_holding && !completed {
            // Tauri treats a B release before the threshold as a tap, so the
            // back action is emitted on release rather than on press.
            out.push(ControllerOutput::Action(UiAction::Back));
        }
    }
}

/// The controller subscription. Built from a function pointer, so Iced keeps one
/// instance for the life of the application instead of restarting the thread on
/// every update.
pub fn subscription() -> Subscription<Message> {
    Subscription::run(stream)
}

fn stream() -> impl Stream<Item = Message> {
    iced::stream::channel(64, async |mut output| {
        let (sender, mut receiver) = mpsc::unbounded();

        // A dedicated thread owns `Gilrs`: polling it is blocking, and Iced's
        // executor threads must not be parked on a device queue. The thread ends
        // when the application drops the receiver.
        let spawned = std::thread::Builder::new()
            .name("silo-controller".to_string())
            .spawn(move || poll_devices(sender));
        if spawned.is_err() {
            return;
        }

        while let Some(message) = receiver.next().await {
            if output.send(message).await.is_err() {
                break;
            }
        }
    })
}

fn poll_devices(sender: UnboundedSender<Message>) {
    // A machine with no usable input backend is a machine without a controller,
    // not an error worth showing.
    let Ok(mut gilrs) = Gilrs::new() else {
        return;
    };

    let mut model = ControllerModel::default();
    let start = Instant::now();

    let publish =
        |output: ControllerOutput| sender.unbounded_send(Message::Controller(output)).is_ok();

    // gilrs reports already-connected pads as `Connected` events, but seeding
    // from the current list makes discovery independent of that detail. The
    // model ignores duplicates.
    let mut seeds = gilrs
        .gamepads()
        .map(|(id, pad)| (PadId::from(id), pad.name().to_string()))
        .collect::<Vec<_>>();
    seeds.sort_by_key(|(pad, _)| *pad);
    for (pad, name) in seeds {
        for output in model.handle(PadEvent::Connected { pad, name }, elapsed(start)) {
            if !publish(output) {
                return;
            }
        }
    }

    loop {
        let mut outputs = Vec::new();

        while let Some(event) = gilrs.next_event() {
            let id = event.id;
            let pad = PadId::from(id);
            let pad_event = match event.event {
                EventType::Connected => PadEvent::Connected {
                    pad,
                    name: gilrs.gamepad(id).name().to_string(),
                },
                EventType::Disconnected => PadEvent::Disconnected { pad },
                EventType::ButtonPressed(button, _) => PadEvent::ButtonPressed { pad, button },
                EventType::ButtonReleased(button, _) => PadEvent::ButtonReleased { pad, button },
                EventType::AxisChanged(axis, value, _) => {
                    PadEvent::AxisChanged { pad, axis, value }
                }
                // Repeated buttons, dropped events and force-feedback
                // completions: navigation has its own repeat, so gilrs' must not
                // be layered on top of it.
                _ => continue,
            };
            outputs.extend(model.handle(pad_event, elapsed(start)));
        }

        outputs.extend(model.tick(elapsed(start)));

        for output in outputs {
            if !publish(output) {
                return;
            }
        }

        std::thread::sleep(POLL_INTERVAL);
    }
}

fn elapsed(start: Instant) -> f64 {
    start.elapsed().as_secs_f64()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(index: usize) -> PadId {
        index
    }

    const ONE: usize = 0;
    const TWO: usize = 1;

    fn model() -> ControllerModel {
        let mut model = ControllerModel::default();
        model.handle(
            PadEvent::Connected {
                pad: pad(ONE),
                name: "Test Pad".to_string(),
            },
            0.0,
        );
        model
    }

    fn press(model: &mut ControllerModel, button: Button, now: f64) -> Vec<ControllerOutput> {
        model.handle(
            PadEvent::ButtonPressed {
                pad: pad(ONE),
                button,
            },
            now,
        )
    }

    fn release(model: &mut ControllerModel, button: Button, now: f64) -> Vec<ControllerOutput> {
        model.handle(
            PadEvent::ButtonReleased {
                pad: pad(ONE),
                button,
            },
            now,
        )
    }

    fn axis(
        model: &mut ControllerModel,
        axis: Axis,
        value: f32,
        now: f64,
    ) -> Vec<ControllerOutput> {
        model.handle(
            PadEvent::AxisChanged {
                pad: pad(ONE),
                axis,
                value,
            },
            now,
        )
    }

    fn actions(outputs: &[ControllerOutput]) -> Vec<UiAction> {
        outputs
            .iter()
            .filter_map(|output| match output {
                ControllerOutput::Action(action) => Some(*action),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn face_and_shoulder_buttons_map_to_the_shared_actions() {
        assert_eq!(action_for_button(Button::South), Some(UiAction::Select));
        assert_eq!(action_for_button(Button::East), Some(UiAction::Back));
        assert_eq!(
            action_for_button(Button::LeftTrigger),
            Some(UiAction::FocusPreviousNav)
        );
        assert_eq!(
            action_for_button(Button::RightTrigger),
            Some(UiAction::FocusNextNav)
        );

        assert_eq!(action_for_button(Button::North), None);
        assert_eq!(
            action_for_button(Button::Start),
            Some(UiAction::OpenSettings)
        );
    }

    #[test]
    fn d_pad_buttons_map_to_the_shared_navigation_actions() {
        let cases = [
            (Button::DPadUp, Direction::Up, UiAction::NavigateUp),
            (Button::DPadDown, Direction::Down, UiAction::NavigateDown),
            (Button::DPadLeft, Direction::Left, UiAction::NavigateLeft),
            (Button::DPadRight, Direction::Right, UiAction::NavigateRight),
        ];
        for (button, direction, action) in cases {
            assert_eq!(direction_for_button(button), Some(direction));
            assert_eq!(direction.action(), action);
        }
        assert_eq!(direction_for_button(Button::South), None);
    }

    #[test]
    fn a_pressed_button_emits_its_action_once() {
        let mut model = model();
        assert_eq!(
            actions(&press(&mut model, Button::South, 0.0)),
            [UiAction::Select]
        );
        assert!(
            press(&mut model, Button::South, 0.1).is_empty(),
            "a held button must not repeat"
        );
        assert_eq!(
            actions(&press(&mut model, Button::RightTrigger, 0.2)),
            [UiAction::FocusNextNav]
        );
    }

    #[test]
    fn the_d_pad_navigates_immediately_then_repeats_on_a_timer() {
        let mut model = model();
        let delay = ControllerConfig::default().repeat_delay_secs();
        let interval = ControllerConfig::default().repeat_interval_secs();

        assert_eq!(
            actions(&press(&mut model, Button::DPadRight, 0.0)),
            [UiAction::NavigateRight]
        );
        assert!(model.tick(0.1).is_empty(), "no repeat before the delay");
        assert_eq!(
            actions(&model.tick(delay + 0.01)),
            [UiAction::NavigateRight]
        );
        assert!(
            model.tick(delay + 0.01 + interval / 2.0).is_empty(),
            "no repeat before the interval"
        );
        assert_eq!(
            actions(&model.tick(delay + 0.01 + interval)),
            [UiAction::NavigateRight],
            "a held direction keeps stepping"
        );

        release(&mut model, Button::DPadRight, delay + 0.5);
        assert!(model.tick(delay + 10.0).is_empty(), "released, so silent");
    }

    #[test]
    fn a_direction_change_is_immediate_and_restarts_the_repeat() {
        let mut model = model();
        press(&mut model, Button::DPadDown, 0.0);
        // Same repeat delay would be due at 0.32.
        assert_eq!(
            actions(&press(&mut model, Button::DPadRight, 0.2)),
            [UiAction::NavigateRight]
        );
        assert!(
            model.tick(0.4).is_empty(),
            "the new direction's delay is measured from its own press"
        );
        assert_eq!(
            actions(&model.tick(0.6)),
            [UiAction::NavigateRight],
            "0.2 + 0.32 + 0.14"
        );
    }

    #[test]
    fn releasing_the_direction_hands_over_without_navigating() {
        let mut model = model();
        press(&mut model, Button::DPadRight, 0.0);
        press(&mut model, Button::DPadDown, 0.05);

        // Releasing Down returns the driver to Right, with a fresh delay.
        assert!(release(&mut model, Button::DPadDown, 0.1).is_empty());
        assert!(model.tick(0.3).is_empty());
        assert_eq!(actions(&model.tick(0.5)), [UiAction::NavigateRight]);
    }

    #[test]
    fn the_stick_respects_the_dead_zone() {
        let mut model = model();
        let dead_zone = ControllerConfig::default().dead_zone;

        assert!(
            axis(&mut model, Axis::LeftStickX, dead_zone / 2.0, 0.0).is_empty(),
            "a resting stick must not navigate"
        );
        assert_eq!(
            actions(&axis(&mut model, Axis::LeftStickX, 0.9, 0.1)),
            [UiAction::NavigateRight]
        );
        assert!(
            axis(&mut model, Axis::LeftStickX, 0.0, 0.15).is_empty(),
            "returning to centre disengages without navigating"
        );
        assert_eq!(
            actions(&axis(&mut model, Axis::LeftStickY, -0.9, 0.2)),
            [UiAction::NavigateDown],
            "down is the negative Y axis"
        );
    }

    #[test]
    fn the_dead_zone_is_configurable() {
        let mut model = ControllerModel::new(ControllerConfig {
            dead_zone: 0.8,
            ..ControllerConfig::default()
        });
        model.handle(
            PadEvent::Connected {
                pad: pad(ONE),
                name: "Test Pad".to_string(),
            },
            0.0,
        );

        assert!(
            axis(&mut model, Axis::LeftStickX, 0.5, 0.0).is_empty(),
            "0.5 is inside a 0.8 dead zone"
        );
        assert_eq!(
            actions(&axis(&mut model, Axis::LeftStickX, 0.85, 0.1)),
            [UiAction::NavigateRight]
        );
    }

    #[test]
    fn the_stick_repeats_but_does_not_stream_every_axis_value() {
        let mut model = model();
        let delay = ControllerConfig::default().repeat_delay_secs();

        assert_eq!(
            actions(&axis(&mut model, Axis::LeftStickX, 0.9, 0.0)),
            [UiAction::NavigateRight]
        );
        // jitter above the release threshold changes nothing
        assert!(axis(&mut model, Axis::LeftStickX, 0.95, 0.05).is_empty());
        assert!(axis(&mut model, Axis::LeftStickX, 0.85, 0.1).is_empty());
        assert_eq!(
            actions(&model.tick(delay + 0.01)),
            [UiAction::NavigateRight]
        );

        // releasing the stick ends navigation
        assert!(axis(&mut model, Axis::LeftStickX, 0.0, 0.5).is_empty());
        assert!(model.tick(5.0).is_empty());
    }

    #[test]
    fn d_pad_axes_work_for_controllers_that_report_them() {
        let mut model = model();
        assert!(axis(&mut model, Axis::DPadX, 0.2, 0.0).is_empty());
        assert_eq!(
            actions(&axis(&mut model, Axis::DPadX, -1.0, 0.1)),
            [UiAction::NavigateLeft]
        );
        assert!(axis(&mut model, Axis::DPadX, 0.0, 0.15).is_empty());
        assert_eq!(
            actions(&axis(&mut model, Axis::DPadY, 1.0, 0.2)),
            [UiAction::NavigateUp]
        );
        assert!(axis(&mut model, Axis::DPadY, 0.0, 0.25).is_empty());
    }

    #[test]
    fn the_same_direction_from_d_pad_and_stick_navigates_once() {
        let mut model = model();
        assert_eq!(
            actions(&press(&mut model, Button::DPadRight, 0.0)),
            [UiAction::NavigateRight]
        );
        assert!(
            axis(&mut model, Axis::LeftStickX, 0.9, 0.05).is_empty(),
            "the focus is already moving right"
        );
        assert!(release(&mut model, Button::DPadRight, 0.1).is_empty());
        assert!(
            model.tick(0.2).is_empty(),
            "the stick takes over silently, then repeats on its own timer"
        );
        assert_eq!(actions(&model.tick(0.5)), [UiAction::NavigateRight]);
    }

    #[test]
    fn x_starts_a_hold_and_completes_it_after_nine_hundred_milliseconds() {
        let mut model = model();
        let outputs = press(&mut model, Button::West, 0.0);
        assert_eq!(outputs, [ControllerOutput::DeleteHoldStarted]);

        let mid = model.tick(0.5);
        assert!(
            matches!(mid.as_slice(), [ControllerOutput::DeleteHoldProgress(progress)] if *progress > 0.5 && *progress < 0.6),
            "{mid:?}"
        );
        assert!(
            !mid.contains(&ControllerOutput::DeleteHoldCompleted),
            "not before the hold time"
        );

        let done = model.tick(0.9);
        assert_eq!(done, [ControllerOutput::DeleteHoldCompleted]);
        assert!(
            model.tick(2.0).is_empty(),
            "completion is reported once, not on every frame"
        );
    }

    #[test]
    fn b_taps_back_but_a_three_second_hold_launches() {
        let mut model = model();
        assert_eq!(
            press(&mut model, Button::East, 0.0),
            [ControllerOutput::LaunchHoldStarted]
        );
        assert_eq!(
            release(&mut model, Button::East, 0.4),
            [ControllerOutput::Action(UiAction::Back)]
        );

        assert_eq!(
            press(&mut model, Button::East, 1.0),
            [ControllerOutput::LaunchHoldStarted]
        );
        assert!(matches!(
            model.tick(2.5).as_slice(),
            [ControllerOutput::LaunchHoldProgress(progress)] if *progress > 0.49 && *progress < 0.51
        ));
        assert_eq!(model.tick(4.0), [ControllerOutput::LaunchHoldCompleted]);
        assert!(release(&mut model, Button::East, 4.1).is_empty());
    }

    #[test]
    fn releasing_x_early_cancels_the_hold() {
        let mut model = model();
        press(&mut model, Button::West, 0.0);
        model.tick(0.4);

        assert_eq!(
            release(&mut model, Button::West, 0.45),
            [ControllerOutput::DeleteHoldCancelled]
        );
        assert!(model.tick(1.0).is_empty(), "no completion after a cancel");
    }

    #[test]
    fn b_cancels_a_hold_before_it_backs_out() {
        let mut model = model();
        press(&mut model, Button::West, 0.0);
        assert_eq!(
            press(&mut model, Button::East, 0.3),
            [ControllerOutput::DeleteHoldCancelled],
            "B cancels the hold without also leaving details"
        );
        release(&mut model, Button::East, 0.35);
        assert_eq!(
            press(&mut model, Button::East, 0.4),
            [ControllerOutput::LaunchHoldStarted]
        );
        assert_eq!(
            actions(&release(&mut model, Button::East, 0.4)),
            [UiAction::Back],
            "a B release before the threshold is a plain back"
        );
    }

    #[test]
    fn a_disconnect_cancels_the_hold_and_promotes_the_next_pad() {
        let mut model = model();
        model.handle(
            PadEvent::Connected {
                pad: pad(TWO),
                name: "Second Pad".to_string(),
            },
            0.0,
        );
        assert_eq!(model.active(), Some(pad(ONE)));

        press(&mut model, Button::West, 0.1);
        press(&mut model, Button::DPadRight, 0.1);

        let outputs = model.handle(PadEvent::Disconnected { pad: pad(ONE) }, 0.2);
        assert_eq!(
            outputs,
            [
                ControllerOutput::DeleteHoldCancelled,
                ControllerOutput::Active(Some("Second Pad".to_string()))
            ]
        );
        assert_eq!(model.active(), Some(pad(TWO)));
        assert!(
            model.tick(1.0).is_empty(),
            "the disconnected pad's held direction must not keep repeating"
        );
    }

    #[test]
    fn only_the_active_pad_drives_the_ui() {
        let mut model = model();
        model.handle(
            PadEvent::Connected {
                pad: pad(TWO),
                name: "Second Pad".to_string(),
            },
            0.0,
        );

        let outputs = model.handle(
            PadEvent::ButtonPressed {
                pad: pad(TWO),
                button: Button::South,
            },
            0.1,
        );
        assert!(outputs.is_empty(), "the second pad is not active");
    }

    #[test]
    fn the_active_pad_is_reported_and_cleared() {
        let mut model = ControllerModel::default();
        let connected = model.handle(
            PadEvent::Connected {
                pad: pad(ONE),
                name: "Test Pad".to_string(),
            },
            0.0,
        );
        assert_eq!(
            connected,
            [ControllerOutput::Active(Some("Test Pad".to_string()))]
        );

        let disconnected = model.handle(PadEvent::Disconnected { pad: pad(ONE) }, 0.1);
        assert_eq!(disconnected, [ControllerOutput::Active(None)]);
        assert_eq!(model.active(), None);
        assert!(model.connected().is_empty());
    }

    #[test]
    fn unbound_buttons_and_axes_are_ignored() {
        let mut model = model();
        assert!(press(&mut model, Button::North, 0.0).is_empty());
        assert!(press(&mut model, Button::Select, 0.0).is_empty());
        assert!(axis(&mut model, Axis::RightStickX, -1.0, 0.0).is_empty());
        assert!(model.tick(1.0).is_empty());
    }
}
