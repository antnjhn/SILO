//! The four-step first-run setup.
//!
//! `onboarding.js` shows this once, on the first start with an empty library. It
//! asks the two things SILO cannot guess — where the games live and the
//! SteamGridDB key — offers the store libraries, then runs the first scan and
//! finishes. Nothing is added without an answer, so every step can be skipped.

/// How many steps the setup has.
pub const STEPS_COUNT: usize = 4;

/// The steps, in reference order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Folders,
    Artwork,
    Stores,
    Scan,
}

impl Step {
    pub const ALL: [Step; 4] = [Step::Folders, Step::Artwork, Step::Stores, Step::Scan];

    /// One-based position, for the rail's "1 of 4".
    pub fn number(self) -> usize {
        match self {
            Step::Folders => 1,
            Step::Artwork => 2,
            Step::Stores => 3,
            Step::Scan => 4,
        }
    }

    pub fn from_number(number: usize) -> Step {
        match number {
            2 => Step::Artwork,
            3 => Step::Stores,
            4 => Step::Scan,
            _ => Step::Folders,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Step::Folders => "Where are your games?",
            Step::Artwork => "Artwork, automatically.",
            Step::Stores => "Bring in your libraries.",
            Step::Scan => "Looking for games…",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Step::Folders => {
                "Point SILO at the folder your installed games live in — usually C:\\Games. \
                 Only the folders you list here are scanned, and SILO always asks before \
                 adding anything."
            }
            Step::Artwork => {
                "SILO pulls covers and hero images from SteamGridDB. It needs a free personal \
                 API key to do that — create one on your SteamGridDB profile, then paste it here."
            }
            Step::Stores => {
                "SILO can read the games Steam, Epic and GOG already have installed, and add \
                 them with their artwork. Pick a store. Nothing is imported unless you ask."
            }
            Step::Scan => {
                "The folders you listed are being scanned, in the same way Settings scans them."
            }
        }
    }

    /// The step's two buttons: the quiet one and the primary one.
    pub fn actions(self) -> (&'static str, &'static str) {
        match self {
            Step::Folders => ("Not now", "Continue"),
            Step::Artwork => ("Skip", "Save & continue"),
            Step::Stores => ("Skip", "Continue"),
            Step::Scan => ("", "Finish"),
        }
    }
}

/// The setup while it is on screen.
#[derive(Debug, Clone, Default)]
pub struct OnboardingState {
    pub step: usize,
    /// The key as typed; it reaches the settings on Save & continue.
    pub key: String,
    pub busy: bool,
    /// What the scan found, once it has finished.
    pub found: Option<usize>,
    /// The last line the setup itself produced.
    pub status: Option<String>,
}

impl OnboardingState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current(&self) -> Step {
        Step::from_number(self.step + 1)
    }

    /// Advance one step. The scan step is entered by advancing from Stores, so
    /// the caller knows when to start scanning.
    pub fn advance(&mut self) -> Step {
        self.step = (self.step + 1).min(Step::ALL.len() - 1);
        self.current()
    }

    /// "N new games found." once the scan is done, and nothing before it.
    pub fn scan_line(&self) -> Option<String> {
        let found = self.found?;
        Some(if found == 0 {
            "No new games were found.".to_string()
        } else {
            format!(
                "Found {found} new {}.",
                if found == 1 { "game" } else { "games" }
            )
        })
    }
}

/// The `.ob-title` heading with the reference's `letter-spacing: -0.4px`
/// (style.css:6031 at 74984cf). iced's text widget has no tracking property, so
/// this widget lays the string out once, takes each glyph's shaped position
/// from that paragraph and draws the glyphs one by one, each shifted left by
/// 0.4px times its index. The layout size is the paragraph's own minimum, so
/// the rows and the gap to the description stay where iced's text widget put
/// them.
pub(crate) struct TrackedTitle {
    min_bounds: iced::Size,
    glyphs: Vec<String>,
    shifts: Vec<iced::Point>,
    size: iced::Pixels,
    line_height: f32,
    font: iced::Font,
    color: iced::Color,
}

/// `.ob-title`: `letter-spacing: -0.4px` (style.css:6031 at 74984cf).
const TRACKING: f32 = -0.4;

impl TrackedTitle {
    pub(crate) fn new(
        label: &str,
        size: f32,
        line_height: f32,
        font: iced::Font,
        color: iced::Color,
    ) -> Self {
        use iced::advanced::text::{LineHeight, Paragraph as _, Shaping, Text, Wrapping};

        // A wide, tall box so the title stays on one line, like the text
        // widget's own paragraph inside the 520px card.
        let bounds = iced::Size::new(4096.0, 4096.0);
        fn text(
            content: &str,
            bounds: iced::Size,
            size: f32,
            line_height: f32,
            font: iced::Font,
        ) -> Text<&str, iced::Font> {
            Text {
                content,
                bounds,
                size: iced::Pixels(size),
                line_height: LineHeight::Absolute(iced::Pixels(line_height)),
                font,
                align_x: iced::advanced::text::Alignment::Left,
                align_y: iced::alignment::Vertical::Top,
                shaping: Shaping::default(),
                wrapping: Wrapping::Word,
            }
        }
        type Paragraph = <iced::Renderer as iced::advanced::text::Renderer>::Paragraph;
        let paragraph = Paragraph::with_text(text(label, bounds, size, line_height, font));
        let mut glyphs = Vec::new();
        let mut shifts = Vec::new();
        for (index, ch) in label.chars().enumerate() {
            let mut buffer = [0u8; 4];
            let single = ch.encode_utf8(&mut buffer);
            let one = Paragraph::with_text(text(single, bounds, size, line_height, font));
            let (Some(at), Some(origin)) = (
                paragraph.grapheme_position(0, index),
                one.grapheme_position(0, 0),
            ) else {
                continue;
            };
            glyphs.push(single.to_string());
            shifts.push(iced::Point::new(
                at.x - origin.x + TRACKING * index as f32,
                at.y - origin.y,
            ));
        }
        Self {
            min_bounds: paragraph.min_bounds(),
            glyphs,
            shifts,
            size: iced::Pixels(size),
            line_height,
            font,
            color,
        }
    }
}

impl<Message> iced::advanced::Widget<Message, iced::Theme, iced::Renderer> for TrackedTitle {
    fn size(&self) -> iced::Size<iced::Length> {
        iced::Size::new(iced::Length::Shrink, iced::Length::Shrink)
    }

    fn layout(
        &mut self,
        _tree: &mut iced::advanced::widget::Tree,
        _renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        iced::advanced::layout::sized(limits, iced::Length::Shrink, iced::Length::Shrink, |_| {
            self.min_bounds
        })
    }

    fn draw(
        &self,
        _tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        _cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        use iced::advanced::text::{LineHeight, Renderer as _, Text, Wrapping};

        let bounds = layout.bounds();
        let anchor = bounds.anchor(
            self.min_bounds,
            iced::advanced::text::Alignment::Left,
            iced::alignment::Vertical::Top,
        );
        for (glyph, shift) in self.glyphs.iter().zip(&self.shifts) {
            renderer.fill_text(
                Text {
                    content: glyph.clone(),
                    bounds: self.min_bounds,
                    size: self.size,
                    line_height: LineHeight::Absolute(iced::Pixels(self.line_height)),
                    font: self.font,
                    align_x: iced::advanced::text::Alignment::Left,
                    align_y: iced::alignment::Vertical::Top,
                    shaping: iced::advanced::text::Shaping::default(),
                    wrapping: Wrapping::None,
                },
                iced::Point::new(anchor.x + shift.x, anchor.y + shift.y),
                self.color,
                *viewport,
            );
        }
    }
}

impl<'a, Message> From<TrackedTitle> for iced::Element<'a, Message> {
    fn from(title: TrackedTitle) -> Self {
        iced::Element::new(title)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_four_steps_report_one_based_positions() {
        for step in Step::ALL {
            assert_eq!(Step::from_number(step.number()), step);
        }
        assert_eq!(Step::Folders.title(), "Where are your games?");
        assert_eq!(Step::Scan.number(), 4);
    }

    #[test]
    fn every_step_but_the_last_has_a_quiet_way_out() {
        for step in Step::ALL {
            let (quiet, primary) = step.actions();
            assert!(!primary.is_empty(), "{step:?} needs a way forward");
            if step != Step::Scan {
                assert!(!quiet.is_empty(), "{step:?} needs a skip");
            }
        }
    }

    #[test]
    fn advancing_stops_at_the_last_step() {
        let mut state = OnboardingState::new();
        assert_eq!(state.current(), Step::Folders);
        assert_eq!(state.advance(), Step::Artwork);
        assert_eq!(state.advance(), Step::Stores);
        assert_eq!(state.advance(), Step::Scan);
        assert_eq!(state.advance(), Step::Scan, "the last step is the end");
    }

    #[test]
    fn the_scan_line_speaks_only_after_a_scan() {
        let mut state = OnboardingState::new();
        assert_eq!(state.scan_line(), None);
        state.found = Some(1);
        assert_eq!(state.scan_line().as_deref(), Some("Found 1 new game."));
        state.found = Some(3);
        assert_eq!(state.scan_line().as_deref(), Some("Found 3 new games."));
        state.found = Some(0);
        assert_eq!(
            state.scan_line().as_deref(),
            Some("No new games were found.")
        );
    }
}
