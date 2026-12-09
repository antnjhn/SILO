//! The monitor the launcher is drawing on, as `display.js` asks the Tauri layer
//! for it (`getDisplayInfo`).
//!
//! The reference uses this for two things and nothing else: the line above the
//! art gallery (`1920 × 1080`), and the fit label on each wallpaper card. There
//! is no display settings page in the reference, so none is invented here.
//!
//! Only the reading of the monitor lives here. What a given wallpaper *does* on
//! that monitor is a domain rule, and lives in `silo_core::metadata`.

/// The primary monitor's pixel size and scale, as the shell needs it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Display {
    /// The monitor's pixel width (physical pixels).
    pub width: u32,
    /// The monitor's pixel height (physical pixels).
    pub height: u32,
    /// Pixels per logical unit: 1.0 at 96 DPI, 1.25 at 120 DPI.
    pub scale_factor: f32,
}

impl Display {
    /// The size the domain rules compare artworks against.
    pub fn screen(self) -> silo_core::metadata::Screen {
        silo_core::metadata::Screen {
            width: self.width,
            height: self.height,
        }
    }

    /// `1920 × 1080`, the reference's `displaySummary()`.
    pub fn summary(self) -> String {
        format!("{} × {}", self.width, self.height)
    }
}

/// The primary monitor, or `None` when the platform cannot say.
#[cfg(windows)]
pub fn primary() -> Option<Display> {
    use windows::Win32::UI::HiDpi::GetDpiForSystem;
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    // SAFETY: both calls take no pointers and no handles; they read system
    // metrics for the primary display and cannot fail in a way that matters.
    let (width, height) = unsafe {
        (
            GetSystemMetrics(SM_CXSCREEN),
            GetSystemMetrics(SM_CYSCREEN),
        )
    };
    if width <= 0 || height <= 0 {
        return None;
    }
    // SAFETY: as above, no arguments and no state.
    let dpi = unsafe { GetDpiForSystem() };
    let scale_factor = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    Some(Display {
        width: width as u32,
        height: height as u32,
        scale_factor,
    })
}

/// The primary monitor, or `None` when the platform cannot say.
#[cfg(not(windows))]
pub fn primary() -> Option<Display> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_is_the_reference_line() {
        let display = Display {
            width: 1920,
            height: 1080,
            scale_factor: 1.25,
        };
        assert_eq!(display.summary(), "1920 × 1080");
        assert_eq!(display.screen().width, 1920);
    }

    #[cfg(windows)]
    #[test]
    fn this_machine_reports_a_monitor_with_a_sane_scale() {
        if let Some(display) = primary() {
            assert!(display.width >= 640);
            assert!(display.height >= 480);
            assert!(display.scale_factor >= 0.5 && display.scale_factor <= 4.0);
        }
    }
}
