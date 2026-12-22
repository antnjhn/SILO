//! SILO's native Iced frontend.
//!
//! This crate is the replacement for the WebView layer, not for SILO's logic. It
//! reads the real library through `silo_core` — the same domain model, JSON
//! parsing and `SILO_DATA_DIR` override the Tauri application uses — and renders
//! it with Iced.
//!
//! Library and session writes go through `silo_core`'s shared persistence
//! services, exactly like the Tauri application: one locked, atomic write path
//! for both frontends. Every write runs off the UI thread.

pub mod accent;
pub mod action;
pub mod app;
pub mod app_paths;
pub mod artpicker;
pub mod artwork;
pub mod breathe;
pub mod categories;
pub mod controller;
pub mod dockfill;
pub mod filter;
pub mod format;
pub mod game_actions;
pub mod holdring;
pub mod launch;
pub mod migrate;
pub mod navigation;
pub mod onboarding;
pub mod onlineart;
pub mod osk;
pub mod persistence;
pub mod prompt;
pub mod rail;
pub mod removal;
pub mod scrollto;
pub mod settings;
pub mod stats;
pub mod storeimport;
pub mod topnav;
pub mod view;
pub mod wallpaper;

pub use action::{LibraryMode, UiAction};
pub use app::{
    DeleteReportView, DockAction, EditDraft, EditField, LaunchStatus, LaunchTargetChoice,
    LibraryStatus, Message, RemovalOutcome, RemovalPlanView, RemovalState, Silo, TransferMode,
    TransferOutcome, TransferState, UninstallReportView, UninstallerView,
};
pub use controller::{ControllerConfig, ControllerModel, ControllerOutput};
pub use game_actions::{Availability, GameIntent};
pub use navigation::{FocusOrigin, FocusTarget, Modal, ModalChoice, ModalState, Navigation, Route};
pub use stats::{StatsMessage, StatsRange, StatsState, StatsView};
pub use topnav::{LibrarySort, TopNav};

/// Window title and the dimensions the Tauri window is configured with
/// (`tauri.conf.json`: 1280×720). The native window uses the same logical size
/// so the composition is measured against the reference's own viewport.
pub const APP_TITLE: &str = "SILO";
pub const WINDOW_WIDTH: f32 = 1280.0;
pub const WINDOW_HEIGHT: f32 = 720.0;

/// The interface face the renderer uses (`--font-ui: 'Inter'`). The bundled
/// WOFF2 files are converted to TTF for the font stack; the design values,
/// weights and metrics are Inter's, not a system fallback.
pub fn ui_font(weight: iced::font::Weight) -> iced::Font {
    iced::Font {
        family: iced::font::Family::Name("Inter"),
        weight,
        ..iced::Font::DEFAULT
    }
}

/// `--font-mono`: small uppercase labels and figures.
pub fn mono_font() -> iced::Font {
    iced::Font {
        family: iced::font::Family::Name("JetBrains Mono"),
        weight: iced::font::Weight::Medium,
        ..iced::Font::DEFAULT
    }
}
/// Below this the dock and the statistics cannot keep their proportions.
pub const MIN_WINDOW_WIDTH: f32 = 880.0;
pub const MIN_WINDOW_HEIGHT: f32 = 520.0;

/// SILO is dark regardless of the system theme.
fn theme(_state: &Silo) -> iced::Theme {
    iced::Theme::Dark
}

/// Run the native application until the window closes.
pub fn run() -> iced::Result {
    // The reference (`tauri.conf.json` at 74984cf) runs true fullscreen:
    // `fullscreen: true`, `maximized: true`, no decorations. The window covers
    // the taskbar and the in-window titlebar is the shell's own. As in the
    // reference, the drag bar and the maximise button have no window to act on
    // while fullscreen, and the reference adds no other way out; minimise and
    // close keep working, and the OS still leaves the window with Alt+Tab.
    let window = iced::window::Settings {
        size: iced::Size::new(WINDOW_WIDTH, WINDOW_HEIGHT),
        min_size: Some(iced::Size::new(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)),
        fullscreen: true,
        maximized: true,
        decorations: false,
        ..iced::window::Settings::default()
    };

    iced::application(Silo::boot, Silo::update, view::view)
        // The reference lays out at the window's own CSS size: the headless
        // renderer at a 1536×864 viewport puts the statistics panel at x=168,
        // 1200 wide, and the Tauri window at 1536×864 physical shows the same
        // box. A 1.25 scale would make it 1200×1.25 wide and move it to y=177,
        // which the Tauri capture does not show. So the shell stays 1:1 and no
        // display scale is applied.
        .title(APP_TITLE)
        // Inter 300 is the onboarding title's weight (`.ob-title`,
        // style.css:6030 at 74984cf). It is made from the reference's own
        // src/renderer/assets/fonts/inter-300.woff2, so the metrics match.
        .font(include_bytes!("../assets/fonts/inter-300.ttf").as_slice())
        .font(include_bytes!("../assets/fonts/inter-400.ttf").as_slice())
        .font(include_bytes!("../assets/fonts/inter-500.ttf").as_slice())
        .font(include_bytes!("../assets/fonts/inter-600.ttf").as_slice())
        // The page titles and stat figures are weight 700; without the file
        // they would silently fall back to the system face and run larger.
        .font(include_bytes!("../assets/fonts/inter-700.ttf").as_slice())
        .font(include_bytes!("../assets/fonts/jetbrains-mono-500.ttf").as_slice())
        .default_font(ui_font(iced::font::Weight::Normal))
        .theme(theme)
        .subscription(Silo::subscription)
        .window(window)
        .resizable(true)
        .antialiasing(true)
        // The close request is intercepted so the stored close behaviour can be
        // honoured; without this the window would exit before the policy ran.
        .exit_on_close_request(false)
        .run()
}
