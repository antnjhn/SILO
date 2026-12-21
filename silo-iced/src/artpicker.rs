//! The artwork picker behind the Add game page.
//!
//! Ported from `src/renderer/js/modals.js` (`btn-pick-logo`, `btn-pick-wallpaper-modal`)
//! and the `.asset-picker` block of `src/renderer/index.html`:
//!
//! 1. **The slot is the button.** Each field group's `Change` button opens the
//!    platform's own file browser for its own slot — `pickLogo` for the Logo
//!    group, `pickWallpaper` for the Background wallpaper group. The reference
//!    asks no role question; there is no role dialog.
//! 2. **Animated logos ask a policy.** A `.gif` logo cannot simply play forever
//!    behind a launcher, so the reference stops and asks `Play once` or
//!    `Loop indefinitely`; the wallpaper slot never asks.
//!
//! Artwork is filed by conventional name beside the other artwork
//! (`logo_<game id>.<ext>` and `<game id>.<ext>`), which is exactly how the
//! Tauri adapter stores it, so the library record does not change at all.

use std::path::{Path, PathBuf};

/// Which artwork slot an image is being chosen for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Logo,
    Wallpaper,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Role::Logo => "Logo",
            Role::Wallpaper => "Background wallpaper",
        }
    }

    /// The prefix SILO's artwork folder uses for this slot.
    pub fn prefix(self) -> &'static str {
        match self {
            Role::Logo => "logo_",
            Role::Wallpaper => "",
        }
    }

    /// Only a logo can be animated in place; a wallpaper is a still image.
    pub fn allows_animation(self) -> bool {
        matches!(self, Role::Logo)
    }
}

/// What an animated logo should do, asked before it is accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GifPolicy {
    PlayOnce,
    Loop,
}

impl GifPolicy {
    pub fn label(self) -> &'static str {
        match self {
            GifPolicy::PlayOnce => "Play once",
            GifPolicy::Loop => "Loop indefinitely",
        }
    }
}

/// Where the picker is in its flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Step {
    #[default]
    Closed,
    /// The platform file browser is open for the button's role.
    Browsing,
    /// An animated logo was chosen; the play policy is being asked.
    GifPolicy,
}

/// The artwork picker's state. It owns no window and no file handle: the
/// application opens the OS dialog and hands the chosen path back here.
#[derive(Debug, Clone, Default)]
pub struct ArtPicker {
    pub step: Step,
    pub role: Option<Role>,
    /// The file that was accepted, and which role it belongs to.
    pub chosen: Option<(Role, PathBuf)>,
    /// The animated logo waiting for its play policy.
    pub pending_gif: Option<PathBuf>,
    /// The file the browsed picker ended on, kept so a policy press knows which
    /// role it was for even if the role is cleared.
    pub browsing_role: Option<Role>,
    pub error: Option<String>,
}

impl ArtPicker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_open(&self) -> bool {
        self.step != Step::Closed
    }

    /// Open the file browser for the role the pressed button belongs to. Every
    /// opening starts from scratch, so a cancelled pick can never leak into the
    /// next one.
    pub fn open(&mut self, role: Role) {
        self.step = Step::Browsing;
        self.role = Some(role);
        self.browsing_role = Some(role);
        self.pending_gif = None;
        self.error = None;
    }

    /// The browser closed with a file. An animated logo asks its policy first;
    /// anything else is accepted straight away. A cancelled browser closes the
    /// picker and changes nothing.
    pub fn accept(&mut self, path: Option<PathBuf>) {
        let Some(path) = path else {
            self.cancel();
            return;
        };
        let Some(role) = self.browsing_role.or(self.role) else {
            self.error = Some("No artwork slot for this pick.".to_string());
            self.step = Step::Closed;
            return;
        };
        if role.allows_animation() && is_animated(&path) {
            self.pending_gif = Some(path);
            self.step = Step::GifPolicy;
            return;
        }
        self.chosen = Some((role, path));
        self.finish();
    }

    /// Answer the animated-logo question. The policy itself is not stored in the
    /// library: the reference keeps it in local storage, and this shell has no
    /// equivalent yet, so it is carried by the picker and reported by the page.
    pub fn answer_gif(&mut self, _policy: GifPolicy) {
        let Some(path) = self.pending_gif.take() else {
            return;
        };
        let role = self.role.unwrap_or(Role::Logo);
        self.chosen = Some((role, path));
        self.finish();
    }

    /// Escape, Cancel, or the policy dialog's own Cancel.
    pub fn cancel(&mut self) {
        self.step = Step::Closed;
        self.role = None;
        self.browsing_role = None;
        self.pending_gif = None;
        self.error = None;
    }

    fn finish(&mut self) {
        self.step = Step::Closed;
        self.pending_gif = None;
        self.browsing_role = None;
        self.error = None;
    }

    /// Take the accepted file, clearing it so the same pick cannot be applied
    /// twice.
    pub fn take_chosen(&mut self) -> Option<(Role, PathBuf)> {
        self.chosen.take()
    }
}

/// Is this file an animated GIF? The reference matches on the extension only
/// (`/\.gif(?:$|[?#])/i`), because it asks about GIFs specifically rather than
/// inspecting frame counts.
pub fn is_animated(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gif"))
}

/// Open the platform's own image browser for one role. Blocking: call it from a
/// worker thread, never from `update`.
pub fn browse_for(role: Role) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title(role.label())
        .add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif"])
        .pick_file()
}

/// Open the platform's own file browser for a game executable. Blocking: call
/// it from a worker thread, never from `update`. The filter is the reference's
/// `.exe` one; a folder or another file type is not offered.
pub fn browse_for_exe() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Choose the game executable")
        .add_filter("Windows executable", &["exe"])
        .pick_file()
}

/// The conventional file name SILO files this artwork under, matching what the
/// Tauri adapter writes and what `repository::artwork` probes for.
pub fn artwork_file_name(role: Role, game_id: &str, source: &Path) -> String {
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| "png".to_string());
    format!("{}{}.{}", role.prefix(), game_id, extension)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gif() -> PathBuf {
        PathBuf::from("C:/Pictures/logo.gif")
    }

    #[test]
    fn the_picker_opens_the_browser_for_the_given_role() {
        let mut picker = ArtPicker::new();
        assert_eq!(picker.step, Step::Closed);

        picker.open(Role::Wallpaper);
        assert_eq!(
            picker.step,
            Step::Browsing,
            "the button's slot opens the browser with no question first"
        );
        assert!(picker.is_open());
        assert_eq!(picker.role, Some(Role::Wallpaper));

        picker.cancel();
        picker.open(Role::Logo);
        assert_eq!(picker.role, Some(Role::Logo));
    }

    #[test]
    fn a_still_image_is_accepted_for_the_role_that_was_chosen() {
        let mut picker = ArtPicker::new();
        picker.open(Role::Logo);
        picker.accept(Some(PathBuf::from("C:/Pictures/logo.png")));

        assert_eq!(picker.step, Step::Closed);
        let (role, path) = picker.take_chosen().expect("a chosen file");
        assert_eq!(role, Role::Logo);
        assert_eq!(path, PathBuf::from("C:/Pictures/logo.png"));
        assert!(picker.take_chosen().is_none(), "a pick is applied once");
    }

    #[test]
    fn a_gif_logo_asks_its_play_policy_but_a_gif_wallpaper_does_not() {
        let mut picker = ArtPicker::new();
        picker.open(Role::Logo);
        picker.accept(Some(gif()));
        assert_eq!(picker.step, Step::GifPolicy, "the logo stops to ask");
        assert!(
            picker.chosen.is_none(),
            "nothing is applied before the answer"
        );

        picker.answer_gif(GifPolicy::Loop);
        assert_eq!(picker.step, Step::Closed);
        assert_eq!(picker.take_chosen().map(|(role, _)| role), Some(Role::Logo));

        let mut picker = ArtPicker::new();
        picker.open(Role::Wallpaper);
        picker.accept(Some(gif()));
        assert_eq!(
            picker.step,
            Step::Closed,
            "the wallpaper slot never asks about animation"
        );
        assert_eq!(
            picker.take_chosen().map(|(role, _)| role),
            Some(Role::Wallpaper)
        );
    }

    #[test]
    fn cancelling_the_browser_closes_the_picker_and_leaks_nothing() {
        let mut picker = ArtPicker::new();
        picker.open(Role::Logo);
        picker.accept(None);

        assert_eq!(picker.step, Step::Closed);
        assert!(picker.role.is_none());
        assert!(picker.chosen.is_none());

        picker.open(Role::Wallpaper);
        picker.accept(Some(PathBuf::from("C:/Pictures/bg.png")));
        assert_eq!(
            picker.take_chosen().map(|(role, _)| role),
            Some(Role::Wallpaper),
            "the next pick is for the role chosen after the cancel"
        );
    }

    #[test]
    fn closing_the_picker_clears_every_choice() {
        let mut picker = ArtPicker::new();
        picker.open(Role::Logo);
        picker.accept(Some(gif()));
        assert_eq!(picker.step, Step::GifPolicy);

        picker.cancel();
        assert_eq!(picker.step, Step::Closed);
        assert!(picker.role.is_none());
        assert!(picker.pending_gif.is_none());
        assert!(picker.chosen.is_none());
    }

    #[test]
    fn only_a_gif_is_treated_as_animated() {
        assert!(is_animated(Path::new("C:/a/b/Logo.GIF")));
        assert!(!is_animated(Path::new("C:/a/b/logo.png")));
        assert!(!is_animated(Path::new("C:/a/b/logo")));
    }

    #[test]
    fn artwork_is_filed_under_the_name_the_repository_probes() {
        assert_eq!(
            artwork_file_name(Role::Logo, "abc123", Path::new("C:/Pictures/L.PNG")),
            "logo_abc123.png"
        );
        assert_eq!(
            artwork_file_name(Role::Wallpaper, "abc123", Path::new("C:/Pictures/W.jpeg")),
            "abc123.jpeg"
        );
        assert_eq!(
            artwork_file_name(Role::Logo, "abc123", Path::new("C:/Pictures/noext")),
            "logo_abc123.png",
            "a missing extension falls back to png"
        );
    }
}
