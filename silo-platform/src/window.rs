//! What the launcher window should do while a game session runs.
//!
//! The two applications own very different windows, so the *mechanism* cannot
//! be shared — but the *decision* can, and must be explicit:
//!
//! * Tauri's window hosts a WebView. Its Gaming Mode can really release that
//!   WebView (when the owner opted in) or hide the window, exactly as before the
//!   extraction. Releasing is a WebView concept and stays in the Tauri adapter.
//! * Iced's window is the application. It can be minimised and restored, but
//!   there is no renderer surface to release, and it must never be destroyed:
//!   the process still has to own a usable window when the game exits.
//!
//! This module therefore returns a [`WindowAction`], never a Win32 call.

/// The kind of window the host application owns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// A window that hosts a WebView and can release it (Tauri).
    WebView,
    /// The application's own native window (Iced).
    Native,
}

/// What the host should do with its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowAction {
    /// Leave the window exactly as it is.
    KeepVisible,
    /// Step the window aside but keep it alive and restorable (minimise).
    Minimize,
    /// Hide the window without destroying anything.
    Hide,
    /// Destroy the renderer surface. Only meaningful for a WebView.
    ReleaseSurface,
    /// Bring the window back after the session.
    Restore,
}

/// The action to take when a session becomes owned by the application.
///
/// A native window is minimised, never hidden and never released: a minimised
/// window is always recoverable from the taskbar, so the launcher cannot be lost
/// even if a session ends unexpectedly.
pub fn enter_session(surface: Surface, release_surface_enabled: bool) -> WindowAction {
    match surface {
        Surface::WebView if release_surface_enabled => WindowAction::ReleaseSurface,
        Surface::WebView => WindowAction::Hide,
        Surface::Native => WindowAction::Minimize,
    }
}

/// The action to take when a session ends, however it ended.
///
/// This is unconditional on purpose: a failed launch, an uncertain identity and
/// a normal exit all have to leave a usable launcher.
pub fn exit_session() -> WindowAction {
    WindowAction::Restore
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tauri_webview_keeps_its_existing_two_behaviours() {
        assert_eq!(
            enter_session(Surface::WebView, true),
            WindowAction::ReleaseSurface
        );
        assert_eq!(enter_session(Surface::WebView, false), WindowAction::Hide);
    }

    #[test]
    fn the_native_window_is_never_released_or_hidden() {
        for release_enabled in [false, true] {
            assert_eq!(
                enter_session(Surface::Native, release_enabled),
                WindowAction::Minimize,
                "the Iced window is the application and stays recoverable"
            );
        }
    }

    #[test]
    fn every_session_leaves_a_restorable_window() {
        assert_eq!(exit_session(), WindowAction::Restore);
    }
}
