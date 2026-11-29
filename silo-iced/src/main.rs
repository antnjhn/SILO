//! The native SILO executable.
//!
//! It shares the workspace with the Tauri application but loads no WebView, no
//! HTML and no JavaScript. Both targets remain buildable while the migration
//! proceeds.

fn main() -> iced::Result {
    silo_iced::run()
}
