//! SILO's native Slint application.
//!
//! No WebView, no HTML, no CSS and no JavaScript: the window is a Slint scene
//! rendered by a native backend, and the library is read through the same
//! `silo_core` the shipping application uses.
//!
//! Threading, in three parts:
//! * the window and every scene mutation run on the render thread;
//! * one OS thread owns the gamepad and forwards actions over a channel;
//! * a Slint timer drains that channel without blocking a frame.
//!
//! Artwork is decoded only when the selection changes, never per frame.

mod app;
mod controller;
mod input;
mod services;
mod snapshot;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, ModelRc, Timer, TimerMode, VecModel};

slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    // Pin the backend: winit is the native window, with no web renderer in the
    // process. Selecting it explicitly also means a Linux build without a
    // display fails here with a clear error instead of silently choosing a
    // different surface. `SLINT_BACKEND` still wins, because the capture mode
    // needs the software renderer to read its own buffer back.
    // Selecting explicitly also initialises the platform, which the font
    // collection below needs; the environment's choice is honoured when set.
    let mut selector = slint::BackendSelector::new();
    if let Ok(name) = std::env::var("SLINT_BACKEND") {
        selector = selector.backend_name(name);
    } else {
        selector = selector.backend_name("winit".into());
    }
    selector.select()?;

    // Fonts belong to the backend's font collection, so this comes after the
    // selector and before the first component.
    services::register_fonts();

    let library = services::Library::open();
    let (games, warning) = library.load();
    let state = Rc::new(RefCell::new(app::App::new(games, warning)));

    let ui = AppWindow::new()?;

    // Slint has no "frameless" scene property; the winit accessor is the
    // supported escape hatch, and it must be set before the window is shown.
    ui.window()
        .with_winit_window(|window| window.set_decorations(false));

    let view = Rc::new(RefCell::new(View::new(ui.as_weak(), library)));
    view.borrow_mut().sync(&state.borrow());

    // ── Keyboard ─────────────────────────────────────────────────────────────
    {
        let state = Rc::clone(&state);
        let view = Rc::clone(&view);
        ui.on_handle_key(move |text| {
            if let Some(action) = input::action_for_key(text.as_str()) {
                dispatch(&state, &view, action);
            }
        });
    }

    // ── Pointer: clicking a dock action ──────────────────────────────────────
    {
        let state = Rc::clone(&state);
        let view = Rc::clone(&view);
        ui.on_dock_activated(move |index| {
            let effect = state.borrow_mut().activate(index.max(0) as usize);
            if effect != app::Effect::None {
                view.borrow_mut().sync(&state.borrow());
            }
        });
    }

    // ── Controller ───────────────────────────────────────────────────────────
    // The receiver is drained on the render thread; the device queue is never
    // read from it.
    let actions = controller::spawn();
    let timer = Timer::default();
    {
        let state = Rc::clone(&state);
        let view = Rc::clone(&view);
        timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            let mut changed = false;
            while let Ok(action) = actions.try_recv() {
                if state.borrow_mut().apply(action) != app::Effect::None {
                    changed = true;
                }
            }
            if changed {
                view.borrow_mut().sync(&state.borrow());
            }
        });
    }

    // ── Optional capture ─────────────────────────────────────────────────────
    // `SILO_SNAPSHOT=out.png` renders one frame of this exact scene to a PNG and
    // quits, so a layout change can be reviewed without a human at the keyboard.
    if let Some(path) = std::env::var_os("SILO_SNAPSHOT") {
        let path = std::path::PathBuf::from(path);
        if std::env::var_os("SILO_SNAPSHOT_DETAILS").is_some() {
            state.borrow_mut().apply(input::Action::Right);
        }
        // Lets a capture show the shared fill on any dock action, including the
        // separate Remove tile, without a human pressing a key.
        if let Ok(index) = std::env::var("SILO_SNAPSHOT_DOCK") {
            if let Ok(index) = index.parse::<usize>() {
                state.borrow_mut().dock = index.min(app::DOCK_COUNT - 1);
            }
        }
        view.borrow_mut().sync(&state.borrow());

        eprintln!(
            "snapshot state: playtime={:?} sessions={:?} last={:?} games={}",
            ui.get_playtime(),
            ui.get_sessions(),
            ui.get_last_played(),
            state.borrow().games().len()
        );

        ui.window().set_size(slint::LogicalSize::new(1280.0, 720.0));
        ui.show()?;

        let weak = ui.as_weak();
        let capture = Timer::default();
        capture.start(
            TimerMode::SingleShot,
            Duration::from_millis(900),
            move || {
                if let Some(ui) = weak.upgrade() {
                    match ui.window().take_snapshot() {
                        Ok(buffer) => {
                            if let Err(error) = snapshot::write_png(&path, &buffer) {
                                eprintln!("snapshot failed: {error}");
                            }
                        }
                        Err(error) => eprintln!("snapshot failed: {error}"),
                    }
                }
                let _ = slint::quit_event_loop();
            },
        );

        let result = slint::run_event_loop();
        capture.stop();
        timer.stop();
        return result;
    }

    // The shipping window: fullscreen, undecorated, maximised by the OS.
    ui.window().set_fullscreen(true);

    let result = ui.run();
    timer.stop();
    result
}

/// Apply one action and re-render when it changed something.
fn dispatch(state: &Rc<RefCell<app::App>>, view: &Rc<RefCell<View>>, action: input::Action) {
    let effect = state.borrow_mut().apply(action);
    if effect != app::Effect::None {
        view.borrow_mut().sync(&state.borrow());
    }
}

/// Keeps the scene in step with the application state.
///
/// The selected game's artwork is decoded once per selection change; statistics
/// and status text are cheap and are refreshed every time. `shown` is the
/// identity of the game currently decoded, which is what makes a re-render on a
/// dock move cost nothing.
struct View {
    /// A weak handle, because `run` consumes the strong one; the scene must be
    /// allowed to die when the event loop returns.
    ui: slint::Weak<AppWindow>,
    library: services::Library,
    shown: Option<String>,
}

impl View {
    fn new(ui: slint::Weak<AppWindow>, library: services::Library) -> Self {
        Self {
            ui,
            library,
            shown: None,
        }
    }

    fn sync(&mut self, app: &app::App) {
        let Some(ui) = self.ui.upgrade() else {
            return;
        };
        let ui = &ui;

        match app.game() {
            Some(game) => {
                if self.shown.as_deref() != Some(game.id.as_str()) {
                    self.shown = Some(game.id.clone());
                    let artwork = self.library.artwork(game);
                    ui.set_wallpaper(services::image_for(artwork.wallpaper.as_deref()));
                    ui.set_logo(services::image_for(artwork.logo.as_deref()));
                    ui.set_has_logo(artwork.logo.is_some());
                    let (accent, ink) = services::accent_for(game);
                    ui.set_accent(accent);
                    ui.set_accent_ink(ink);
                    ui.set_game_title(game.name.clone().into());
                }
                ui.set_playtime(services::playtime(game).into());
                ui.set_sessions(game.session_count.to_string().into());
                ui.set_last_played(services::last_played(game).into());
            }
            None => {
                self.shown = None;
                ui.set_wallpaper(Default::default());
                ui.set_logo(Default::default());
                ui.set_has_logo(false);
                ui.set_game_title("No games in the library yet".into());
                ui.set_playtime("—".into());
                ui.set_sessions("—".into());
                ui.set_last_played("—".into());
            }
        }

        ui.set_details(app.details);
        ui.set_dock_index(app.dock as i32);
        ui.set_dock_availability(ModelRc::from(Rc::new(VecModel::from(app.availability()))));
        ui.set_notice(status_line(app).into());
        ui.set_library_line(library_line(app).into());
        ui.set_hint(
            if app.details {
                "← →  Move    Enter / A  Select    Esc / B  Back    Tab / LB · RB  Change game"
            } else {
                ""
            }
            .into(),
        );
    }
}

/// The line under the dock: the last request, or a library problem.
fn status_line(app: &app::App) -> String {
    if !app.notice.is_empty() {
        return app.notice.clone();
    }
    app.warning.clone().unwrap_or_default()
}

fn library_line(app: &app::App) -> String {
    match app.games().len() {
        0 => "Empty library".to_string(),
        1 => "1 game".to_string(),
        count => format!("{count} games"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use silo_core::game::Game;

    #[test]
    fn the_library_line_is_singular_and_plural() {
        assert_eq!(
            library_line(&app::App::new(Vec::new(), None)),
            "Empty library"
        );

        let one: Game = serde_json::from_str(r#"{"id":"a","name":"A"}"#).unwrap();
        assert_eq!(
            library_line(&app::App::new(vec![one.clone()], None)),
            "1 game"
        );
        assert_eq!(
            library_line(&app::App::new(vec![one.clone(), one], None)),
            "2 games"
        );
    }

    #[test]
    fn the_status_line_prefers_the_last_request_over_a_warning() {
        let game: Game = serde_json::from_str(r#"{"id":"a","name":"A"}"#).unwrap();
        let mut state = app::App::new(vec![game], Some("recovered from backup".into()));
        assert_eq!(status_line(&state), "recovered from backup");

        state.activate(0);
        assert!(status_line(&state).contains("Launch"));
    }
}
