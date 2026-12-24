//! Rendering for the native library.
//!
//! Layout and colour follow the shipping interface: full-bleed background
//! artwork under a heavy scrim, the game logo held left of centre, and — only in
//! details — a row of statistics and the action dock immediately to its right.
//! Colours come from `src/renderer/tokens.css`.
//!
//! Every dimension is computed from the window's content size rather than left to
//! `Fill`. A chain of `Fill` heights inside a `Stack` measured against more space
//! than the window has, which pushed the interface below the bottom edge; fixed
//! offsets from the viewport keep it in place and adapt when the window resizes.

use iced::widget::{Space, Stack, button, container, image, row, text};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Gradient, Length, Padding, Radians,
    Shadow, Theme,
};
use silo_core::Game;
use silo_core::saveguard::BackupSnapshot;
use std::sync::OnceLock;

use crate::action::{LibraryMode, UiAction};
use crate::app::{
    DockAction, EditDraft, EditField, LaunchTargetChoice, LibraryStatus, Message, Silo,
};
use crate::artpicker::{ArtPicker, GifPolicy, Role, Step};
use crate::filter::Installation;
use crate::format;
use crate::navigation::{Modal, ModalChoice, ModalState, Route};
use crate::rail::{self, RailGeometry, RailItem};
use crate::settings::{Row, SettingsMessage};
use crate::stats::{ChartKind, StatsMessage, StatsRange, StatsView};
use crate::topnav::LibrarySort;

/// `--surface-1`: the raised surface the action bar sits on.
const DOCK_SURFACE: Color = Color::from_rgb(0.039, 0.039, 0.039);
/// `--surface-3`: hover.
const DOCK_HOVER: Color = Color::from_rgb(0.098, 0.098, 0.098);
/// `--hairline`.
const HAIRLINE: Color = Color::from_rgba(1.0, 1.0, 1.0, 0.10);
/// `--text`.
const TEXT: Color = Color::from_rgb(0.929, 0.929, 0.929);
/// `--text-muted`: `rgba(255, 255, 255, 0.55)` (tokens.css:100). iced blends
/// alpha in linear light, which drew the token near (200, 200, 200) where
/// the reference reads (139, 139, 139). Drawn solid instead, as the token
/// resolves in sRGB over the reference's `#000` surface: 0.55 * 255 = 140.
/// iced's glyph rasteriser peaks 2 to 4 above the nominal colour, so 138
/// lands the captured ink at 140 to 142.
const MUTED: Color = Color::from_rgb8(138, 138, 138);
/// `--warn`: `#fbbf24`, the `#online-art-notice` line.
const WARN: Color = Color::from_rgb(251.0 / 255.0, 191.0 / 255.0, 36.0 / 255.0);
/// `--text-faint`: `rgba(255, 255, 255, 0.42)` (tokens.css:101). iced blends
/// alpha in linear light, which drew the token near (175, 175, 175) where
/// the reference's faint captions read (105 to 110). Drawn solid instead,
/// as the token resolves in sRGB: 0.42 * 255 = 107 over the black overlay
/// and 113 over the page fill; 108 centres the captured ink on the
/// reference's 105 to 110.
const FAINT: Color = Color::from_rgb8(108, 108, 108);
/// `#8A8A99`: the onboarding captions `.ob-step-count` (style.css:6013-6017),
/// `.ob-empty` (style.css:6097-6102) and `.ob-hint` (style.css:6151-6156) at
/// 74984cf. A flat hex colour, not an alpha token.
const ONBOARD_MUTED: Color = Color::from_rgb8(138, 138, 153);
/// `#C9C9D3`: the onboarding description `.ob-desc` (style.css:6035-6041 at
/// 74984cf), the same rule on all four steps. A flat hex colour with no alpha.
/// iced's 14px paragraph path draws above the nominal value: the old muted
/// 138, 138, 138 captured at (145, 145, 145) on its top 12 pixels, and the
/// reference reads (201, 201, 211) on every line. At nominal 190, 190, 200 the
/// step-2 capture reads (201, 201, 211), (204, 204, 214) and (198, 198, 208)
/// on the three lines, inside 3 of the reference; the paragraph's single
/// brightest 12 pixels read (205, 205, 216).
const ONBOARD_DESC: Color = Color::from_rgb8(190, 190, 200);
/// `#C9C9D3`: the onboarding field label `.ob-field-label` (style.css:6113-6119
/// at 74984cf): 12px, weight 500, the same hex as `.ob-desc`. iced draws text
/// above its nominal value, so the nominal sits below the reference's
/// (201, 201, 211).
const ONBOARD_LABEL: Color = Color::from_rgb8(190, 190, 200);
/// `#A58BFF`: the onboarding key link `.ob-link` (style.css:6139-6148 at
/// 74984cf), 13px weight 400, underlined (`text-underline-offset: 3px`,
/// `text-decoration-thickness: 1px`). iced draws text above its nominal value,
/// so the nominal is 159, 135, 248: captured (165, 139, 253) against the
/// reference (165, 139, 255). The hover colour `#C9BFFF` (6149) is not drawn.
const ONBOARD_LINK: Color = Color::from_rgb8(159, 135, 248);
/// `#F2F2F5`: the onboarding title `.ob-title` (style.css:6026-6034 at
/// 74984cf). A flat hex colour with no alpha. iced's glyph rasteriser at
/// 28px draws about 30 above the nominal value: 242 captured at (255, 255,
/// 255). Measured on the title: 205 -> 233, 212 -> 242, 218 -> 248 on R and
/// G, with B 3 higher at every step. The title draws glyph by glyph through
/// the cached-text path (`.ob-title`'s tracking), which peaks 4 lower than
/// the paragraph path: 212 -> 238, 216 -> 243. 215, 215, 218 captures at
/// the reference's (242, 242, 245).
const ONBOARD_TITLE: Color = Color::from_rgb8(215, 215, 218);
/// `--accent`'s neutral fallback, `#e8e8ee`, as RGB bits. `view` publishes the
/// frame's live accent here from [`Silo::accent_color`] so widget styles,
/// which cannot see the state, draw the wallpaper-derived accent.
static LIVE_ACCENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0xE8E8EE);

fn publish_accent(color: Color) {
    let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    LIVE_ACCENT.store(
        (byte(color.r) << 16) | (byte(color.g) << 8) | byte(color.b),
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// `--accent`: the focused game's wallpaper colour, or the neutral ivory
/// fallback (`crate::accent`).
fn live_accent() -> Color {
    let bits = LIVE_ACCENT.load(std::sync::atomic::Ordering::Relaxed);
    Color::from_rgb8(
        ((bits >> 16) & 0xFF) as u8,
        ((bits >> 8) & 0xFF) as u8,
        (bits & 0xFF) as u8,
    )
}

/// `--accent-ink`: black or white, whichever reads better on the accent.
fn accent_ink() -> Color {
    let color = live_accent();
    if crate::accent::prefers_black_ink(color.r, color.g, color.b) {
        Color::BLACK
    } else {
        Color::WHITE
    }
}
/// `#f6254d`: the filter panel's edge and its selected chip.
const FILTER_RED: Color = Color::from_rgb(246.0 / 255.0, 37.0 / 255.0, 77.0 / 255.0);
/// The reference's `#ff5555`, used for anything destructive.
const DANGER: Color = Color::from_rgb(1.0, 0.3333, 0.3333);

const PADDING: f32 = 40.0;

/// `--titlebar-h`: the in-window drag bar the reference draws itself, because
/// the window has no system decoration (`decorations: false`).
const TITLEBAR_HEIGHT: f32 = 36.0;
const HEADER_HEIGHT: f32 = 18.0;
const FOOTER_HEIGHT: f32 = 16.0;
/// The reference logo box measured at 1536×864 is 326×168, so the slot is that
/// size and the art keeps its own aspect inside it.
// The parked rail logo is the `130px` sidebar item: `object-fit: contain`
// draws the 6790x3213 asset 130px tall, and the reference capture's ink box is
// 129..399 x 385..514.
const LOGO_WIDTH: f32 = 272.0;
const LOGO_HEIGHT: f32 = 130.0;
/// `#details-actions .action-bar .action-dock-btn` height.
/// The bar the buttons sit in (`#details-actions > .action-bar`).
/// `#details-stats` gap.
/// `--ink-shadow: 0 1px 12px rgba(0, 0, 0, 0.60)`. Iced has no text shadow, so
/// the glyphs are drawn twice: one `rgba(0,0,0,0.60)` copy `INK_SHADOW_OFFSET`
/// down, then the real text on top. The reference's 12px blur is approximated
/// separately by [`details_scrim`].
const INK_SHADOW: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.60);
const INK_SHADOW_OFFSET: f32 = 1.0;
// `#details-inner`'s 40px gap, plus the space the reference leaves between the
// panel's 60px padding and the logo: the logo's ink starts at 129 and the
// content column at 482 in the capture.
const LOGO_INSET: f32 = 89.0;
/// Keeps the content column at the measured x=482: 40 (padding) + 89 + 272
/// (logo) + 81 = 482.
const ROW_GAP: f32 = 81.0;
/// Kept free at the right edge so a long value cannot touch the window border.
/// Upper bound for the details column: statistics, dock and hints.
const ROW_HEIGHT_ESTIMATE: f32 = 190.0;
/// Reference `#details-panel` at 1536×864: the statistics ink begins at y=449,
/// the dock bar spans y=523..578, the hint ink sits at y=593..601 and the BACK
/// control at y=646..653. 324 put the statistics ink at 431, so 342 lands on
/// 449 and the paddings below put each block on its measured row.
const DETAILS_ROW_TOP: f32 = 342.0;
/// The rail logo sits at y=385..514 in the reference. Measured from the
/// capture, a 141.5px lift with the 130px box puts the ink on 385..514.
const LOGO_LIFT: f32 = 141.5;
/// Bottom inset, measured from the window edge, for the hint line.
const BOTTOM_RESERVE: f32 = 44.0;

/// Sizes derived from the window, so the same code works at 1280×720 and at a
/// smaller resized window.
#[derive(Debug, Clone, Copy)]
struct Metrics {
    /// Distance from the header to the now-playing row.
    row_top: f32,
    logo_height: f32,
    /// Width left for the details column beside the logo. Without it the column
    /// measured against unbounded space and the fourth statistic was drawn past
    /// the right edge of the window.
    details_width: f32,
}

impl Metrics {
    fn for_viewport(size: iced::Size) -> Self {
        let usable_height = (size.height - PADDING * 2.0).max(240.0);

        // The row plus the hint line beneath it, and the inset that keeps them off
        // the window edge. The offset can never be larger than the space left.
        let group_height = ROW_HEIGHT_ESTIMATE + 20.0 + FOOTER_HEIGHT;
        let row_top =
            (usable_height * 0.5).min((usable_height - group_height - BOTTOM_RESERVE).max(0.0));

        // `#details-inner`: the logo, a 40px gap, then the content column.
        let details_width =
            (size.width - PADDING * 2.0 - LOGO_INSET - LOGO_WIDTH - ROW_GAP).max(360.0);

        Self {
            row_top,
            logo_height: LOGO_HEIGHT.min(usable_height * 0.32),
            details_width,
        }
    }
}

/// `#titlebar`: the 36px in-window drag bar. The window is undecorated, so the
/// shell draws the bar, its wordmark and the three window controls itself.
///
/// Measurements are the reference's own: 36px tall, 12px side padding, the
/// wordmark centred on the window at 9px/900 with 6px letter spacing, a hairline
/// leaving each side of it, and 28x24 controls in a 2px-spaced row 12px from the
/// right edge. The reference's hairlines are gradients; they are drawn solid
/// here, because a gradient this thin reads as a line at these sizes anyway.
fn titlebar(viewport: iced::Size) -> Element<'static, Message> {
    let centre = viewport.width / 2.0;
    let left_rule = (centre - 64.0 - 12.0).max(0.0);
    let right_rule = (viewport.width - 108.0 - (centre + 64.0)).max(0.0);

    // The drag surface sits under everything else, so a press anywhere on the bar
    // that is not a control moves the window. It has to be a `mouse_area`: the OS
    // starts a window drag while the button is still held, and a `button` reports
    // its press only on release, which is too late.
    let surface = iced::widget::mouse_area(
        container(Space::new())
            .width(Length::Fixed(viewport.width))
            .height(Length::Fixed(TITLEBAR_HEIGHT)),
    )
    .on_press(Message::TitlebarDrag);

    // `#app-title`: 9px, weight 900, 6px of letter spacing. Iced has no letter
    // spacing, so the letters carry it as a row instead.
    let app_title = |glyph: &'static str| {
        text(glyph)
            .size(9.0)
            .font(crate::ui_font(iced::font::Weight::Bold))
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.40))
    };
    let label = container(
        row![
            app_title("S"),
            app_title("I"),
            app_title("L"),
            app_title("O"),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center),
    )
    .width(Length::Fixed(128.0))
    .align_x(Alignment::Center);

    let row = row![
        Space::new().width(Length::Fixed(12.0)),
        titlebar_rule(left_rule, true),
        label,
        titlebar_rule(right_rule, false),
        Space::new().width(Length::Fixed(8.0)),
        row![
            titlebar_control("─", false, Message::TitlebarMinimise),
            titlebar_control("⛶", false, Message::TitlebarMaximise),
            titlebar_control("✕", true, Message::TitlebarClose),
        ]
        .spacing(2.0),
        Space::new().width(Length::Fixed(12.0)),
    ]
    .height(Length::Fixed(TITLEBAR_HEIGHT))
    .align_y(Alignment::Center);

    container(
        Stack::new()
            .push(surface)
            .push(container(row).width(Length::Fixed(viewport.width)))
            .width(Length::Fixed(viewport.width))
            .height(Length::Fixed(TITLEBAR_HEIGHT)),
    )
    .width(Length::Fixed(viewport.width))
    .height(Length::Fixed(TITLEBAR_HEIGHT))
    .into()
}

/// One of the reference's titlebar hairlines: 1px, 25% white, faded out at the
/// window edge. Iced has no line gradient, so the rule is drawn as a row of
/// short segments whose alpha steps from 0 to 25% (or the other way).
fn titlebar_rule(width: f32, fade_from_left: bool) -> Element<'static, Message> {
    const SEGMENTS: usize = 16;
    let segment = (width / SEGMENTS as f32).max(1.0);
    let mut rule = row![].spacing(0);
    for index in 0..SEGMENTS {
        let t = index as f32 / (SEGMENTS - 1) as f32;
        let alpha = if fade_from_left { t } else { 1.0 - t } * 0.25;
        rule = rule.push(
            container(
                Space::new()
                    .width(Length::Fixed(segment))
                    .height(Length::Fixed(1.0)),
            )
            .width(Length::Fixed(segment))
            .height(Length::Fixed(1.0))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, alpha))),
                ..container::Style::default()
            }),
        );
    }
    rule.width(Length::Fixed(width))
        .height(Length::Fixed(1.0))
        .into()
}

/// `#titlebar-controls button`: 28x24, 6px radius, the faint surface fill and a
/// 15% white border. The close control reddens on hover, as the reference does.
fn titlebar_control(
    glyph: &'static str,
    close: bool,
    message: Message,
) -> Element<'static, Message> {
    button(
        text(glyph)
            .size(10.0)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.50)),
    )
    .width(Length::Fixed(28.0))
    .height(Length::Fixed(24.0))
    .padding(0)
    .on_press(message)
    .style(move |_theme: &Theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if hovered && close {
                Color::from_rgba(1.0, 70.0 / 255.0, 70.0 / 255.0, 0.5)
            } else if hovered {
                Color::from_rgba(1.0, 1.0, 1.0, 0.12)
            } else {
                // `--surface-1`, the opaque plate the reference's controls sit on.
                Color::from_rgb(10.0 / 255.0, 10.0 / 255.0, 10.0 / 255.0)
            })),
            text_color: if hovered {
                Color::WHITE
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.50)
            },
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.15),
                width: 1.0,
                radius: 6.0.into(),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    })
    .into()
}

pub fn view(state: &Silo) -> Element<'_, Message> {
    publish_accent(state.accent_color());
    let viewport = state.viewport();
    let metrics = Metrics::for_viewport(viewport);
    if std::env::var("SILO_PROBE").as_deref() == Ok("frame") {
        use std::sync::atomic::Ordering;
        PROBE_W.store(viewport.width.to_bits(), Ordering::Relaxed);
        PROBE_H.store(viewport.height.to_bits(), Ordering::Relaxed);
    }

    // Every layer is pinned to the exact viewport. A `Fill` child of a `Stack`
    // measures against unbounded space, which made `Cover` scale the wallpaper
    // far past the window and left the overlay larger than the visible area.
    //
    // `siloBackgroundBreathe` moves the halo's bands outward and back over 24
    // seconds. The wallpaper above it keeps its own size, so a frame never
    // re-fits or reloads the artwork.
    let mut base = Stack::new().push(
        container(backdrop(state))
            .width(Length::Fixed(viewport.width))
            .height(Length::Fixed(viewport.height))
            .style(|_: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgb(
                    5.0 / 255.0,
                    6.0 / 255.0,
                    10.0 / 255.0,
                ))),
                ..container::Style::default()
            }),
    );
    // `body::before`: the one radial glow. Iced has no radial gradient, so the
    // reference's own stops are baked into a PNG (`backdrop-glow.png`, made by
    // `.verify/ui-parity/glow.py`) and drawn at the window size. The breathe
    // scales that image about the reference's 50% 20% origin, so the glow
    // moves the way the painted layer does.
    base = base.push(
        container(backdrop_glow_layer(
            viewport,
            state.halo(),
            state.breathe_scale(),
        ))
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .clip(true),
    );

    // The details layer's text takes `--ink-shadow`, whose 12px blur also
    // darkens the artwork immediately behind the column. The browsing layer has
    // no statistics, so the wash exists only here.
    if state.mode() == LibraryMode::Details {
        let width = (metrics.details_width + 80.0).min(viewport.width);
        base = base.push(
            container(details_scrim(width))
                .width(Length::Fixed(viewport.width))
                .height(Length::Fixed(viewport.height)),
        );
    }

    // A `Stack` lays its children out with unbounded space, so `Fill` inside
    // it resolves against infinity and the interface drew past the window's
    // right and bottom edges. The content is therefore given the viewport's
    // exact size.
    // While the category rail is up the library steps out of the foreground,
    // as `body.categories-open` does in the reference: nothing of the previous
    // screen is read through the category labels.
    if state.wheel().is_none() {
        base = base.push(
            container(content(state, metrics))
                .width(Length::Fixed(viewport.width))
                .height(Length::Fixed(viewport.height)),
        );
    }

    // The navigation sits above the content but below a dialog: it is an
    // overlay, so revealing it never reflows the artwork. Fully hidden it is left
    // out of the tree entirely, otherwise its buttons would still take clicks.
    // A page route owns the window (`body.page-open`), so the bar is not drawn
    // over Settings, Statistics or the Add game page; it returns with the
    // library.
    if state.nav_fade() > 0.0 && state.route() == Route::Library {
        base = base.push(topnav(state, viewport));
    }

    // `#categories-panel`: the compact strip that reports the filter and is the
    // pointer's way to change it. It belongs to the library page only.
    if state.route() == Route::Library && !state.games().is_empty() {
        base = base.push(category_strip(state, viewport));
    }

    // `#category-wheel-overlay` sits under the titlebar, like every other
    // overlay: the window controls stay reachable while the rail is up.
    if state.wheel().is_some() {
        base = base.push(wheel_overlay(state, viewport));
    }

    // `#onboarding-overlay`: the first-run setup is the topmost card after the
    // window controls, and nothing behind it takes input.
    if state.onboarding().is_some() {
        base = base.push(onboarding_overlay(state, viewport));
    }

    // `#discovery-overlay`: the "new game found" card.
    if state.prompt().is_some() {
        base = base.push(prompt_overlay(state, viewport));
    }

    // `#stat-popover`: the preview floats over the details page, above the
    // statistics it belongs to, and never over a dialog.
    if state.mode() == LibraryMode::Details
        && state.modal().is_none()
        && let Some(card) = stat_popover(state, metrics)
    {
        base = base.push(card);
    }

    // `#titlebar` is the topmost layer of the shell: a 36px drag surface with the
    // wordmark and the three window controls over it.
    base = base.push(titlebar(viewport));

    let mut base: Element<'_, Message> = base.width(Length::Fill).height(Length::Fill).into();

    // A dialog is drawn over the whole interface, never instead of it: the
    // library stays visible behind the scrim, and every dimension of the card is
    // derived from the same viewport the rest of the layout uses.
    // `#osk-overlay` is z-index 560: above the dialogs, below nothing.
    if state.osk().is_some() {
        base = Stack::new()
            .push(base)
            .push(osk_layer(state, viewport))
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
    }

    match state.modal() {
        None => base,
        Some(modal) => Stack::new()
            .push(base)
            // A stack measures children against unbounded space, so the overlay
            // is pinned to the viewport exactly like the content underneath it.
            // Without this the card is centred inside an infinite area and a
            // taller dialog (the three-button removal options) is pushed past the
            // bottom edge.
            .push(
                container(modal_layer(state, modal))
                    .width(Length::Fixed(viewport.width))
                    .height(Length::Fixed(viewport.height)),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
    }
}

/// `#onboarding-overlay`: one flat card with the four-step rail, the step's own
/// content and its two buttons.
fn onboarding_overlay<'a>(state: &'a Silo, viewport: iced::Size) -> Element<'a, Message> {
    use crate::onboarding::{STEPS_COUNT, Step};

    let Some(setup) = state.onboarding() else {
        return Space::new().width(Length::Fill).height(Length::Fill).into();
    };
    let step = setup.current();
    let (quiet, primary) = step.actions();

    // The four pills, then the count spelled out beside them.
    let mut pills: Vec<Element<'a, Message>> = Vec::new();
    for number in 1..=STEPS_COUNT {
        let current = number == step.number();
        let done = number < step.number();
        let (background, border) = if current {
            (Color::WHITE, Color::WHITE)
        } else if done {
            (
                Color::from_rgba(0.42, 0.36, 0.72, 1.0),
                Color::from_rgba(0.42, 0.36, 0.72, 1.0),
            )
        } else {
            (
                Color::from_rgba(1.0, 1.0, 1.0, 0.18),
                Color::from_rgba(1.0, 1.0, 1.0, 0.18),
            )
        };
        pills.push(
            container(
                Space::new()
                    .width(Length::Fixed(26.0))
                    .height(Length::Fixed(4.0)),
            )
            .style(move |_: &Theme| container::Style {
                background: Some(Background::Color(background)),
                border: Border {
                    color: border,
                    width: 0.0,
                    radius: 2.0.into(),
                },
                ..container::Style::default()
            })
            .into(),
        );
    }
    let rail = iced::widget::row(pills)
        .spacing(6)
        .push(
            text(format!("{} of {STEPS_COUNT}", step.number()))
                .size(12)
                .color(ONBOARD_MUTED),
        )
        .align_y(Alignment::Center);

    let mut content: Vec<Element<'a, Message>> = Vec::new();
    match step {
        Step::Folders => {
            let folders = state.discovery_folders();
            if folders.is_empty() {
                content.push(
                    text("No folders yet. Add the one your games are installed in.")
                        .size(13)
                        .color(ONBOARD_MUTED)
                        .into(),
                );
            } else {
                for (index, folder) in folders.iter().enumerate() {
                    content.push(
                        iced::widget::row![
                            text(folder.clone())
                                .size(11)
                                .color(TEXT)
                                .width(Length::Fill),
                            onboarding_button(
                                "Remove",
                                Message::Onboarding(crate::app::OnboardingMessage::RemoveFolder(
                                    index
                                )),
                            ),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .into(),
                    );
                }
            }
            // `#ob-add-folder` is `class="ob-btn ob-btn--ghost"` (index.html:709 at
            // 74984cf): ghost colours, weight 500, `.ob-btn--ghost` padding 0 22px.
            // iced's button draws its 1px border inside the padding box and does
            // not add it to the layout, so 22 + 1 = 23px lands the box on the
            // reference columns 545..667, as on the action buttons.
            content.push(onboarding_button_padded(
                "+ Add folder",
                Message::Onboarding(crate::app::OnboardingMessage::AddFolder),
                23.0,
                iced::font::Weight::Medium,
                ONBOARD_BTN_GHOST,
            ));
        }
        Step::Artwork => {
            // `#ob-get-key` is `a.ob-link` (index.html:725-727 at 74984cf): a
            // 13px weight 400 violet underlined text link, not a button
            // (style.css:6139-6148). iced has no underlined text, so the bare
            // text is clickable through a `mouse_area` and [`LinkLabel`] draws
            // the 1px underline below it. The container is 17px tall like the
            // reference link box (DOM 411.9..428.9), so the link + 16px +
            // label 15px + 8px budget is 56px, the space the link took before
            // the label existed; input, hint, action and card rows stay put.
            content.push(
                container(LinkLabel::new(
                    iced::widget::mouse_area(
                        text("Open steamgriddb.com → profile → API → Get a key ↗")
                            .size(13)
                            .font(crate::ui_font(iced::font::Weight::Normal))
                            .color(ONBOARD_LINK),
                    )
                    .on_press(Message::Onboarding(
                        crate::app::OnboardingMessage::OpenKeyPage,
                    )),
                    ONBOARD_LINK,
                ))
                .height(Length::Fixed(17.0))
                .into(),
            );
            // `#ob-sgdb-key` sits in `label.ob-field` with its span
            // `.ob-field-label` "SteamGridDB API key" (index.html:728-732 at
            // 74984cf): 12px weight 500 `#C9C9D3`, `margin-bottom: 8px`, and
            // `margin-top: 16px` on the field (style.css:6112-6119), which the
            // content column's 16px spacing gives here. The label and the
            // input share an 8px column so the input rows stay at 474..502.
            content.push(
                iced::widget::column![
                    text("SteamGridDB API key")
                        .size(12)
                        .font(crate::ui_font(iced::font::Weight::Medium))
                        .color(ONBOARD_LABEL)
                        // `.ob-field-label` has no `line-height`, so its box
                        // is 15px tall (DOM 444.9..459.9); iced's default
                        // 1.3em would be 15.6 and grow the card by 0.5px.
                        .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(15.0))),
                    iced::widget::text_input("Paste your key", &setup.key)
                        .id(iced::widget::Id::new("onboarding-key"))
                        .secure(true)
                        .size(12)
                        .padding(6)
                        .on_input(|value| {
                            Message::Onboarding(crate::app::OnboardingMessage::KeyChanged(value))
                        })
                        .on_submit(Message::Onboarding(crate::app::OnboardingMessage::SaveKey))
                        .style(page_input_style),
                ]
                .spacing(8)
                .into(),
            );
            content.push(
                // 12px like `.ob-hint` (style.css:6151-6156 at 74984cf). No
                // capture covers step 2 yet, so this size is code-only.
                text("You can add or change this later in Settings. Without a key, games are added without artwork.")
                    .size(12)
                    .color(ONBOARD_MUTED)
                    .into(),
            );
        }
        Step::Stores => {
            for store in [
                silo_platform::stores::Store::Steam,
                silo_platform::stores::Store::Epic,
                silo_platform::stores::Store::Gog,
            ] {
                content.push(onboarding_button(
                    match store {
                        silo_platform::stores::Store::Steam => "Steam",
                        silo_platform::stores::Store::Epic => "Epic",
                        silo_platform::stores::Store::Gog => "GOG",
                    },
                    Message::Onboarding(crate::app::OnboardingMessage::Import(store)),
                ));
            }
            if let Some(status) = &state.settings().status {
                content.push(text(status.clone()).size(11).color(MUTED).into());
            }
        }
        Step::Scan => {
            content.push(
                text(
                    setup
                        .scan_line()
                        .unwrap_or_else(|| "Scanning the registered folders…".to_string()),
                )
                .size(12)
                .color(TEXT)
                .into(),
            );
        }
    }
    if let Some(status) = &setup.status {
        content.push(text(status.clone()).size(11).color(live_accent()).into());
    }

    // `.ob-actions`: `justify-content: flex-end`, `gap: 10px` (style.css:6202-6207
    // at 74984cf). `.ob-btn--ghost` is weight 500 with `padding: 0 22px`
    // (6230-6236); `.ob-btn--primary` is weight 600 with `padding: 0 26px`
    // (6221-6228). CSS `box-sizing: border-box` counts the 1px border in the
    // button width; iced's button draws its border inside the padding box and
    // does not add it to the layout, so each side needs 1px more: 23 and 27.
    let mut actions: Vec<Element<'a, Message>> = Vec::new();
    if !quiet.is_empty() {
        actions.push(onboarding_button_padded(
            quiet,
            Message::Onboarding(crate::app::OnboardingMessage::Skip),
            23.0,
            iced::font::Weight::Medium,
            ONBOARD_BTN_GHOST,
        ));
    }
    actions.push(onboarding_button_padded(
        primary,
        if step == Step::Scan {
            Message::Onboarding(crate::app::OnboardingMessage::Close)
        } else if step == Step::Artwork {
            Message::Onboarding(crate::app::OnboardingMessage::SaveKey)
        } else {
            Message::Onboarding(crate::app::OnboardingMessage::Next)
        },
        27.0,
        iced::font::Weight::Semibold,
        ONBOARD_BTN_PRIMARY,
    ));

    // The reference rows and their gaps (style.css at 74984cf): `.ob-title`
    // margin-top 24, 28px, line-height 1.2 (6026-6034); `.ob-desc`
    // margin-top 12, 14px, line-height 1.6 (6035-6041); `.ob-content`
    // margin-top 24 (6051); `#ob-add-folder` margin-top 16 (6106-6110);
    // `.ob-actions` margin-top 32, gap 10 (6202-6207); `.ob-btn` height 40,
    // 13px (6209-6220).
    let top = |gap: f32| Padding {
        top: gap,
        ..Padding::ZERO
    };
    let card = container(
        iced::widget::column![
            rail,
            container(crate::onboarding::TrackedTitle::new(
                step.title(),
                28.0,
                33.6,
                // `.ob-title`: font-weight 300 (style.css:6030 at 74984cf).
                crate::ui_font(iced::font::Weight::Light),
                ONBOARD_TITLE,
            ))
            .padding(top(24.0)),
            container(
                text(step.description())
                    .size(14)
                    .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(22.4)))
                    .color(ONBOARD_DESC)
                    // `.ob-shell` is 520px with `box-sizing: border-box`, a 1px
                    // border and `padding: 36px` (style.css:5958-5972 at
                    // 74984cf), so `.ob-desc` is 446px wide (DOM 545..991).
                    // iced keeps the border out of the layout, so its text box
                    // would be 448px and let "SteamGridDB" (the first word of
                    // the reference's third line) fit at the end of line 2.
                    // 446px breaks the step-2 description at the reference's
                    // words: line ends 973, 899 and 806.
                    .width(Length::Fixed(446.0))
            )
            .padding(top(12.0)),
            container(iced::widget::column(content).spacing(16)).padding(top(24.0)),
            container(iced::widget::row(actions).spacing(10))
                .width(Length::Fill)
                .align_x(Alignment::End)
                .padding(top(32.0)),
        ]
        .spacing(0),
    )
    .width(Length::Fixed(520.0))
    // `.ob-shell`: 520px wide, `padding: 36px` (style.css:5958-5972 at
    // 74984cf). The card height now comes from the content.
    .padding(36)
    .style(|_: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgb(0.055, 0.055, 0.065))),
        border: Border {
            color: HAIRLINE,
            width: 1.0,
            radius: 16.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.6),
            offset: iced::Vector::new(0.0, 18.0),
            blur_radius: 48.0,
        },
        ..container::Style::default()
    });

    Stack::new()
        .push(
            container(Space::new().width(Length::Fill).height(Length::Fill))
                .width(Length::Fixed(viewport.width))
                .height(Length::Fixed(viewport.height))
                .style(|_: &Theme| container::Style {
                    background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.72))),
                    ..container::Style::default()
                }),
        )
        .push(
            container(card)
                .width(Length::Fixed(viewport.width))
                .height(Length::Fixed(viewport.height))
                .align_x(Alignment::Center)
                .align_y(Alignment::Center),
        )
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .into()
}

/// One of the setup's two buttons, the reference's `.ob-btn`.
fn onboarding_button(label: &'static str, message: Message) -> Element<'static, Message> {
    onboarding_button_padded(
        label,
        message,
        12.0,
        iced::font::Weight::Normal,
        ONBOARD_BTN_PLAIN,
    )
}

/// A setup button's resting colours. `.ob-btn--ghost` is transparent with a
/// `#2E2F38` border and `#C9C9D3` text (style.css:6230-6236 at 74984cf);
/// `.ob-btn--primary` is `#7C5CE6` with white text (6221-6228).
#[derive(Clone, Copy)]
struct OnboardButtonLook {
    fill: Option<Color>,
    border: Color,
    text: Color,
}

/// The other setup buttons' look (add-folder, key, prompt): the shell's own.
const ONBOARD_BTN_PLAIN: OnboardButtonLook = OnboardButtonLook {
    fill: Some(Color::from_rgba(1.0, 1.0, 1.0, 0.06)),
    border: HAIRLINE,
    text: TEXT,
};

/// `.ob-btn--ghost`: transparent fill, `#2E2F38` border, `#C9C9D3` text.
/// iced's 13px glyphs peak above their nominal colour (TEXT 237 reads 245),
/// so the text is 191, 191, 201 to capture at the reference's (200, 200, 210).
/// The border is the reference value 46, 47, 56 itself. An earlier nominal of
/// 52, 53, 63 came from reading the 1536x864 capture, which scales the 1920
/// screen down and spreads a 1.25px stroke (peaks about 0.8 of the colour).
/// At native 1920x1080 the stroke's full pixels read the nominal exactly: the
/// reference at Chrome scale 1.25 reads (46, 47, 56) there and the shell read
/// (52, 53, 63), 6 too bright.
const ONBOARD_BTN_GHOST: OnboardButtonLook = OnboardButtonLook {
    fill: None,
    border: Color::from_rgb8(46, 47, 56),
    text: Color::from_rgb8(191, 191, 201),
};

/// `.ob-btn--primary`: `#7C5CE6` fill and border, `#FFFFFF` text.
const ONBOARD_BTN_PRIMARY: OnboardButtonLook = OnboardButtonLook {
    fill: Some(Color::from_rgb8(124, 92, 230)),
    border: Color::from_rgb8(124, 92, 230),
    text: Color::from_rgb8(255, 255, 255),
};

/// A setup button with its own horizontal padding, label weight and colours:
/// the action row's ghost button is weight 500 with 22px padding and its
/// primary button weight 600 with 26px padding (`.ob-btn--ghost`,
/// `.ob-btn--primary`; style.css:6221-6236 at 74984cf).
fn onboarding_button_padded(
    label: &'static str,
    message: Message,
    horizontal: f32,
    weight: iced::font::Weight,
    look: OnboardButtonLook,
) -> Element<'static, Message> {
    // `.ob-btn`: height 40px, 13px, `align-items: center` (style.css:6209-6220
    // at 74984cf). iced's button places its content at the top of the padded
    // box, so the vertical padding centres the 13px line (default line height
    // 1.3 = 16.9px) inside the 40px box, minus its 1px border.
    let inset = (40.0 - 2.0 - 13.0 * 1.3) / 2.0;
    button(
        text(label)
            .size(13)
            .font(crate::ui_font(weight))
            .color(look.text),
    )
    .padding(Padding {
        top: inset,
        bottom: inset,
        left: horizontal,
        right: horizontal,
    })
    .height(Length::Fixed(40.0))
    .on_press(message)
    .style(move |_theme: &Theme, status| button::Style {
        background: match status {
            button::Status::Hovered | button::Status::Pressed => {
                Some(Background::Color(DOCK_HOVER))
            }
            _ => look.fill.map(Background::Color),
        },
        text_color: look.text,
        border: Border {
            color: look.border,
            width: 1.0,
            radius: 8.0.into(),
        },
        ..button::Style::default()
    })
    .into()
}

/// `.ob-link`'s underline: iced `text` cannot draw one, so this wrapper lets
/// the child (a `mouse_area` over the bare label) draw the text and paints a
/// 1px line the width of the label, 1px below the text ink, as the reference
/// does (`text-underline-offset: 3px`, off row 429 under ink rows 416..428).
struct LinkLabel<'a, Message> {
    child: Element<'a, Message>,
    color: Color,
}

impl<'a, Message> LinkLabel<'a, Message> {
    fn new(child: impl Into<Element<'a, Message>>, color: Color) -> Self {
        Self {
            child: child.into(),
            color,
        }
    }
}

impl<Message> iced::advanced::Widget<Message, Theme, iced::Renderer> for LinkLabel<'_, Message> {
    fn size(&self) -> iced::Size<iced::Length> {
        self.child.as_widget().size()
    }

    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.child)]
    }

    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        tree.diff_children(std::slice::from_ref(&self.child));
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.child
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.child
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &iced::Rectangle,
    ) {
        self.child.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> iced::advanced::mouse::Interaction {
        self.child.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        self.child.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let bounds = layout.bounds();
        let left = bounds.x.round();
        let right = (bounds.x + bounds.width).round();
        let row = (bounds.y + 16.0).round();
        let line = iced::advanced::renderer::Quad {
            bounds: iced::Rectangle::new(
                iced::Point::new(left, row),
                iced::Size::new(right - left, 1.0),
            ),
            ..iced::advanced::renderer::Quad::default()
        };
        renderer.fill_quad(line, Background::Color(self.color));
    }
}

impl<'a, Message: 'a> From<LinkLabel<'a, Message>> for Element<'a, Message> {
    fn from(label: LinkLabel<'a, Message>) -> Self {
        Element::new(label)
    }
}

/// `#stat-popover`: a small card above the statistics with the metric's trend,
/// its total and a way into the full statistics page.
fn stat_popover<'a>(state: &'a Silo, metrics: Metrics) -> Option<Element<'a, Message>> {
    use crate::stats::{StatsRange, compact_time};

    let popover = state.popover()?;
    let game = state.selected()?;
    let range = if popover.days == 30 {
        StatsRange::Month
    } else {
        StatsRange::Week
    };
    let buckets = state.stats().buckets(Some(&game.id), range);
    let peak = buckets
        .iter()
        .map(|bucket| bucket.minutes)
        .max()
        .unwrap_or(0)
        .max(1);
    let bar_width = ((POPOVER_WIDTH - 48.0) / buckets.len().max(1) as f32 - 2.0).max(1.0);

    let bars = buckets
        .iter()
        .map(|bucket| {
            let height = (bucket.minutes as f32 / peak as f32 * 46.0).max(1.0);
            container(
                Space::new()
                    .width(Length::Fixed(bar_width))
                    .height(Length::Fixed(height)),
            )
            .style(|_: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.55))),
                border: Border {
                    radius: 1.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            })
            .into()
        })
        .collect::<Vec<Element<'a, Message>>>();
    let chart = container(iced::widget::row(bars).spacing(2.0).align_y(Alignment::End))
        .height(Length::Fixed(48.0))
        .align_y(Alignment::End);

    let total = match popover.metric {
        crate::app::StatMetric::Playtime => format::playtime(game.playtime_minutes),
        crate::app::StatMetric::Sessions => game.session_count.to_string(),
    };
    let minutes: u32 = buckets.iter().map(|bucket| bucket.minutes).sum();
    let count: u32 = buckets.iter().map(|bucket| bucket.count).sum();
    let summary = match popover.metric {
        crate::app::StatMetric::Playtime => format!(
            "Last {}d · {} · {count} session{}",
            popover.days,
            compact_time(minutes),
            if count == 1 { "" } else { "s" }
        ),
        crate::app::StatMetric::Sessions => format!(
            "Last {}d · {count} session{} · {}",
            popover.days,
            if count == 1 { "" } else { "s" },
            compact_time(minutes)
        ),
    };

    let range_button = |label: &'static str, days: u32| -> Element<'a, Message> {
        let active = popover.days == days;
        button(
            text(label)
                .size(9)
                .color(if active { accent_ink() } else { MUTED }),
        )
        .padding([3, 7])
        .on_press(Message::StatRange(days))
        .style(move |_theme: &Theme, _status| button::Style {
            background: Some(Background::Color(if active {
                Color::WHITE
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.08)
            })),
            border: Border {
                radius: 4.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        })
        .into()
    };

    let card = container(
        iced::widget::column![
            iced::widget::row![
                text(format!("{} · {}", popover.metric.label(), game.name))
                    .size(10)
                    .font(crate::mono_font())
                    .color(Color::from_rgba(1.0, 1.0, 1.0, 0.55))
                    .width(Length::Fill),
                text(total).size(12).color(TEXT),
            ]
            .align_y(Alignment::Center),
            iced::widget::row![range_button("WEEK", 7), range_button("MONTH", 30)].spacing(6),
            chart,
            iced::widget::row![
                text(summary).size(10).color(FAINT).width(Length::Fill),
                button(text("FULL STATS →").size(9).color(MUTED))
                    .padding([3, 4])
                    .on_press(Message::OpenFullStats)
                    .style(|_theme: &Theme, _status| button::Style {
                        background: None,
                        ..button::Style::default()
                    }),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(10),
    )
    .width(Length::Fixed(POPOVER_WIDTH))
    .padding(14)
    .style(|_: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgb(0.055, 0.055, 0.065))),
        border: Border {
            color: HAIRLINE,
            width: 1.0,
            radius: 12.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.55),
            offset: iced::Vector::new(0.0, 12.0),
            blur_radius: 32.0,
        },
        ..container::Style::default()
    });

    // The block sits under the logo, at the top of the details column on the
    // right; the card is pinned above it and never leaves the window.
    // `positionStatPopover`: centred on the block, always above it, and never
    // off the window. The block starts at the left edge of the details column,
    // which the layout puts at 36% of the width.
    let viewport = state.viewport();
    let width = viewport.width;
    let block_center = viewport.width * 0.36;
    let left = (block_center - POPOVER_WIDTH / 2.0)
        .clamp(12.0, (viewport.width - POPOVER_WIDTH - 12.0).max(12.0));
    let top = (viewport.height * 0.50 - 200.0).clamp(12.0, viewport.height - 220.0);
    let _ = metrics;
    Some(
        container(
            container(card)
                .width(Length::Fixed(viewport.width))
                .height(Length::Fixed(viewport.height))
                .padding(Padding {
                    top,
                    left,
                    ..Padding::ZERO
                })
                .align_x(Alignment::Start)
                .align_y(Alignment::Start),
        )
        .width(Length::Fixed(width))
        .height(Length::Fixed(viewport.height))
        .into(),
    )
}

/// `#statement-popover`'s own width in the reference (`offsetWidth || 302`).
const POPOVER_WIDTH: f32 = 302.0;

/// `#discovery-overlay`: one scan candidate, with Add, Don't Add and Not Now.
fn prompt_overlay<'a>(state: &'a Silo, viewport: iced::Size) -> Element<'a, Message> {
    let Some(prompt) = state.prompt() else {
        return Space::new().width(Length::Fill).height(Length::Fill).into();
    };
    let Some(candidate) = prompt.current() else {
        return Space::new().width(Length::Fill).height(Length::Fill).into();
    };
    use crate::app::Message as M;

    let initial = candidate
        .name
        .trim()
        .chars()
        .next()
        .map(|first| first.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string());
    let art = container(
        text(initial)
            .size(40)
            .font(crate::ui_font(iced::font::Weight::Black))
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.35)),
    )
    .width(Length::Fixed(92.0))
    .height(Length::Fixed(92.0))
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(|_: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.35))),
        border: Border {
            radius: 10.0.into(),
            ..Border::default()
        },
        ..container::Style::default()
    });

    let mut copy: Vec<Element<'a, Message>> = vec![
        text("New game found")
            .size(10)
            .font(crate::mono_font())
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.45))
            .into(),
        text(candidate.name.clone())
            .size(24)
            .font(crate::ui_font(iced::font::Weight::Bold))
            .color(TEXT)
            .into(),
        text(candidate.exe_path.clone())
            .size(11)
            .color(FAINT)
            .into(),
    ];
    if let Some(folder) = prompt.folder_line() {
        copy.push(text(folder).size(11).color(FAINT).into());
    }
    if let Some(progress) = prompt.progress_line() {
        copy.push(
            text(progress)
                .size(10)
                .font(crate::mono_font())
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.45))
                .into(),
        );
    }
    copy.push(
        text("Add this game to your SILO library?")
            .size(12)
            .color(MUTED)
            .into(),
    );

    let actions = iced::widget::row![
        onboarding_button("Add", M::PromptAdd),
        onboarding_button("Don't Add", M::PromptIgnore),
        onboarding_button("Not Now", M::PromptLater),
    ]
    .spacing(8);

    let card = container(
        iced::widget::column![
            iced::widget::row![
                art,
                iced::widget::column(copy).spacing(8).width(Length::Fill),
            ]
            .spacing(16)
            .align_y(Alignment::Start),
            actions,
        ]
        .spacing(16),
    )
    .width(Length::Fixed(560.0))
    .padding(24)
    .style(|_: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgb(0.055, 0.055, 0.065))),
        border: Border {
            color: HAIRLINE,
            width: 1.0,
            radius: 16.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.6),
            offset: iced::Vector::new(0.0, 18.0),
            blur_radius: 48.0,
        },
        ..container::Style::default()
    });

    Stack::new()
        .push(
            container(Space::new().width(Length::Fill).height(Length::Fill))
                .width(Length::Fixed(viewport.width))
                .height(Length::Fixed(viewport.height))
                .style(|_: &Theme| container::Style {
                    background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.55))),
                    ..container::Style::default()
                }),
        )
        .push(
            container(card)
                .width(Length::Fixed(viewport.width))
                .height(Length::Fixed(viewport.height))
                .align_x(Alignment::Center)
                .align_y(Alignment::Center),
        )
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .into()
}

/// `.wheel-backdrop`, approximated.
///
/// The reference paints one radial gradient: `radial-gradient(120% 130% at 4%
/// 50%, rgba(0,0,0,0.80) 0%, 0.60 24%, 0.34 44%, 0.13 62%, 0 84%)`. Iced 0.14
/// renders linear gradients only, so the falloff is split into two passes that
/// are stacked on each other:
///
/// * horizontal, left to right, the reference's own five stops at the same
///   percentages (0/24/44/62/84%);
/// * vertical, top to bottom, 0 at 0%, 0.55 at 30%, 0.55 at 70%, 0 at 100%, to
///   take the wash away above and below the rail's band the way the radial's
///   130% vertical radius does.
///
/// The two alphas composite, so the darkest point is at the left, level with the
/// rail, and the wash dissolves towards the right, the top and the bottom.
fn wheel_wash(viewport: iced::Size, enter: f32) -> Element<'static, Message> {
    let a = enter.clamp(0.0, 1.0);
    let horizontal = iced::gradient::Linear::new(Radians(std::f32::consts::FRAC_PI_2))
        .add_stop(0.00, Color::from_rgba(0.0, 0.0, 0.0, 0.80 * a))
        .add_stop(0.24, Color::from_rgba(0.0, 0.0, 0.0, 0.60 * a))
        .add_stop(0.44, Color::from_rgba(0.0, 0.0, 0.0, 0.34 * a))
        .add_stop(0.62, Color::from_rgba(0.0, 0.0, 0.0, 0.13 * a))
        .add_stop(0.84, Color::from_rgba(0.0, 0.0, 0.0, 0.0));
    let vertical = iced::gradient::Linear::new(Radians(std::f32::consts::PI))
        .add_stop(0.00, Color::from_rgba(0.0, 0.0, 0.0, 0.0))
        .add_stop(0.30, Color::from_rgba(0.0, 0.0, 0.0, 0.55 * a))
        .add_stop(0.70, Color::from_rgba(0.0, 0.0, 0.0, 0.55 * a))
        .add_stop(1.00, Color::from_rgba(0.0, 0.0, 0.0, 0.0));

    let pass = |gradient: Gradient| -> Element<'static, Message> {
        container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fixed(viewport.width))
            .height(Length::Fixed(viewport.height))
            .style(move |_: &Theme| container::Style {
                background: Some(Background::Gradient(gradient)),
                ..container::Style::default()
            })
            .into()
    };

    Stack::new()
        .push(pass(Gradient::Linear(horizontal)))
        .push(pass(Gradient::Linear(vertical)))
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .into()
}

/// `#categories-panel`: one 14px dot per category, the active one filled with
/// the accent, vertically centred down the left edge.
fn category_strip(state: &Silo, viewport: iced::Size) -> Element<'_, Message> {
    // The reference builds the dots only when the categories panel opens
    // (`rebuildCategoryDots`), so a fresh window shows an empty panel. The
    // shell drew them from the first frame; they wait for a category now.
    if *state.category() == crate::categories::Category::AllGames {
        return container(Space::new())
            .width(Length::Fixed(viewport.width))
            .height(Length::Fixed(viewport.height))
            .into();
    }
    let categories = state.categories();
    // `.categories-open .category-dot::after { opacity: 1 }`: the labels show
    // while the category view is up.
    let open = state.wheel().is_some();
    // `.category-dot.active` has a two-layer `box-shadow` glow. A 22px soft
    // accent disc behind the dot stands in for it; Iced has no shadow, so this
    // is a drawn halo, not a blur.
    let halo = Color::from_rgba(live_accent().r, live_accent().g, live_accent().b, 0.14);
    let dots = categories
        .iter()
        .enumerate()
        .map(|(index, category)| {
            let active = category == state.category();
            let fill = if active {
                live_accent()
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.15)
            };
            let line = if active {
                live_accent()
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.25)
            };
            let dot: Element<'_, Message> = button(
                Space::new()
                    .width(Length::Fixed(14.0))
                    .height(Length::Fixed(14.0)),
            )
            .padding(0)
            .on_press(Message::CategoryPicked(index))
            .style(move |_theme: &Theme, status| button::Style {
                background: Some(Background::Color(match status {
                    button::Status::Hovered | button::Status::Pressed if !active => {
                        Color::from_rgba(1.0, 1.0, 1.0, 0.35)
                    }
                    _ => fill,
                })),
                border: Border {
                    color: match status {
                        button::Status::Hovered | button::Status::Pressed if !active => {
                            Color::from_rgba(1.0, 1.0, 1.0, 0.5)
                        }
                        _ => line,
                    },
                    width: 2.0,
                    radius: 7.0.into(),
                },
                ..button::Style::default()
            })
            .into();
            // A 22px slot keeps the 28px pitch the reference has, and puts the
            // dot's centre back on `left: 10px + 7px`.
            let mut slot = Stack::new().push(
                container(
                    Space::new()
                        .width(Length::Fixed(22.0))
                        .height(Length::Fixed(22.0)),
                )
                .style(move |_theme: &Theme| container::Style {
                    background: active.then_some(Background::Color(halo)),
                    border: Border {
                        radius: 11.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                }),
            );
            slot = slot.push(
                container(dot)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .center_x(Length::Fill)
                    .center_y(Length::Fill),
            );
            let mut item = row![slot.width(Length::Fixed(22.0)).height(Length::Fixed(22.0))]
                .align_y(Alignment::Center);
            if open {
                item = item.push(
                    text(category.label())
                        .size(9.0)
                        .font(crate::ui_font(iced::font::Weight::Bold))
                        .color(Color::from_rgba(1.0, 1.0, 1.0, 0.7)),
                );
            }
            item.into()
        })
        .collect::<Vec<Element<'_, Message>>>();

    // 22px slots with a 6px gap: the reference's 28px pitch and 14px dots.
    container(iced::widget::column(dots).spacing(6))
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .padding(Padding {
            top: (viewport.height - (categories.len() as f32 * 28.0)).max(0.0) / 2.0,
            left: 6.0,
            ..Padding::ZERO
        })
        .align_y(Alignment::Start)
        .into()
}

/// `#category-wheel-overlay`: the curved rail of category labels.
///
/// The reference positions every entry from its distance to the focus with one
/// formula ([`Curve`]); the same formula decides the offset here, and the entry
/// is drawn at that offset inside a full-window container.
fn wheel_overlay<'a>(state: &'a Silo, viewport: iced::Size) -> Element<'a, Message> {
    use crate::categories::Curve;

    let Some(wheel) = state.wheel() else {
        return Space::new().width(Length::Fill).height(Length::Fill).into();
    };
    let categories = state.categories();
    let height = Curve::RAIL_HEIGHT;
    // `#category-wheel-overlay.open { opacity: 1; transform: none }` from
    // `scale(0.97)`, over 280ms. Iced cannot scale a layer, so the labels grow
    // from 97% (text size) and every colour follows the same entrance;
    // closing is the instant tree removal, which is a labelled approximation.
    let enter = ease_out_cubic(state.motion());
    let mut rail = Stack::new();

    // `.wheel-backdrop`: a wide wash that is strongest under the rail and
    // dissolves into the artwork, so the labels are never read over a bright
    // image and the picture is never cut into a black rectangle. The reference
    // paints it as a radial gradient; Iced paints linear ones, so the same stops
    // are laid out left to right, which is where its asymmetry already points.
    rail = rail.push(wheel_wash(viewport, enter));

    // `.wheel-heading` / `#category-wheel-overlay`: padding-left is
    // clamp(48px, 6vw, 84px) and the focused entry sits at focusX inside it.
    let rail_left = (viewport.width * 0.06).clamp(48.0, 84.0);

    for (index, category) in categories.iter().enumerate() {
        let rel = index as f32 - wheel.pos;
        if !Curve::visible(rel) {
            continue;
        }
        let scale = Curve::scale(rel);
        let opacity = Curve::opacity(rel);
        let focused = Curve::focused(rel);
        let x = Curve::x(rel);
        let y = Curve::y(rel, viewport.height);
        let entries = iced::widget::row![
            text(category.label())
                .size(Curve::LABEL_SIZE * scale * (0.97 + 0.03 * enter))
                .font(crate::ui_font(iced::font::Weight::Black))
                // The rail fades with distance; the colour carries the opacity
                // because a layout does not have one of its own.
                .color(if focused {
                    Color {
                        a: enter,
                        ..Color::WHITE
                    }
                } else {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.86 * opacity * enter)
                }),
            iced::widget::container(
                text(category.count(state.games()).to_string())
                    .size(Curve::COUNT_SIZE)
                    .font(crate::ui_font(iced::font::Weight::Bold))
                    .color(if focused {
                        Color {
                            a: enter,
                            ..Color::WHITE
                        }
                    } else {
                        Color::from_rgba(1.0, 1.0, 1.0, 0.72 * opacity * enter)
                    }),
            )
            .padding(Padding {
                left: Curve::COUNT_GAP,
                top: 2.0,
                ..Padding::ZERO
            }),
        ]
        .align_y(Alignment::Center);

        let entry = button(entries)
            .padding(0)
            .on_press(Message::WheelStep(
                (index as isize) - wheel.index() as isize,
            ))
            .style(|_theme: &Theme, _status| button::Style {
                background: None,
                ..button::Style::default()
            });

        // One full-window container per entry: the padding is the absolute
        // offset the curve gives it, and the click stays on the words.
        rail = rail.push(
            container(entry)
                .width(Length::Fixed(viewport.width))
                .height(Length::Fixed(viewport.height))
                .padding(Padding {
                    // The label carries its own leading; the reference's item
                    // boxes put their ink 14px under this offset.
                    top: (y - 14.0).max(0.0),
                    left: rail_left + x.max(0.0),
                    ..Padding::ZERO
                })
                .align_x(Alignment::Start)
                .align_y(Alignment::Start),
        );
    }

    // `CATEGORY` above the rail and the key hints beneath it.
    rail = rail.push(
        container(
            text("CATEGORY")
                .size(11)
                .font(crate::ui_font(iced::font::Weight::Bold))
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.55)),
        )
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .padding(Padding {
            // `#category-wheel-overlay`'s own top padding.
            top: 69.0,
            left: rail_left,
            ..Padding::ZERO
        })
        .align_y(Alignment::Start),
    );
    rail = rail.push(
        container(
            text("↑↓ NAVIGATE   ·   ENTER SELECT   ·   ESC CANCEL")
                .size(10)
                .font(crate::ui_font(iced::font::Weight::Bold))
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.45)),
        )
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .padding(Padding {
            top: viewport.height / 2.0 + height / 2.0 + 16.0,
            left: rail_left + 12.0,
            ..Padding::ZERO
        })
        .align_y(Alignment::Start),
    );

    rail.width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .into()
}

/// `#bg-wallpaper-1` / `#bg-wallpaper-2`: both layers, back to front, each at
/// the opacity the crossfade has reached. The outgoing image keeps its layer for
/// the whole fade, so there is never a frame with an empty background.
/// `body::before`: the navy glow that shows whenever no artwork is on screen —
/// the state a record without a wallpaper falls back to.
///
/// The reference paints it as a radial gradient; Iced 0.14 only draws linear
/// ones, so its colour ramp (dark, navy, indigo, dark) is laid out vertically and
/// labelled as an approximation.
fn backdrop_glow_handle() -> image::Handle {
    static ICON: OnceLock<image::Handle> = OnceLock::new();
    icon(&ICON, include_bytes!("../assets/backdrop-glow.png"))
}

/// The glow image, scaled by the breathe about its 50% 20% origin. The layer is
/// clipped to the window, so the larger image never paints past the edge.
fn backdrop_glow_layer(
    viewport: iced::Size,
    alpha: f32,
    breathe: f32,
) -> Element<'static, Message> {
    let scale = breathe.max(1.0);
    let image = image(backdrop_glow_handle())
        .width(Length::Fixed(viewport.width * scale))
        .height(Length::Fixed(viewport.height * scale))
        .content_fit(ContentFit::Fill)
        .opacity(alpha.clamp(0.0, 1.0));
    // The image is centred in a clipped window-sized box, so the breathe grows
    // it about the window centre. The reference's origin is 50% 20%; Iced's
    // `float` widget paints above every sibling, which hid the interface, so
    // the 30% difference in origin is accepted and labelled here.
    container(image)
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
}

fn backdrop(state: &Silo) -> Element<'_, Message> {
    let viewport = state.viewport();
    let mut layers = Stack::new();
    let mut painted = false;
    for (handle, alpha) in state.wallpaper_layers() {
        let Some(handle) = handle else { continue };
        if alpha <= 0.0 {
            continue;
        }
        painted = true;
        // `crossfadeWallpaper` sets the layer to `opacity: 0.35`, not 1; the
        // decode bakes that into the pixels (see `dim_wallpaper`), so only the
        // crossfade's own opacity is left for the widget.
        layers = layers.push(
            image(handle.clone())
                .width(Length::Fixed(viewport.width))
                .height(Length::Fixed(viewport.height))
                .content_fit(ContentFit::Cover)
                .opacity(alpha),
        );
    }
    if !painted {
        return Space::new().width(Length::Fill).height(Length::Fill).into();
    }
    // Keep the source artwork untouched in the cache. The shipping renderer
    // applies the wallpaper opacity and both fixed washes after the image has
    // been fitted to the window; doing the same here means cache hits and the
    // two crossfade layers receive identical treatment.
    layers
        .push(backdrop_wash(viewport))
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .into()
}

/// The Tauri background stack, kept as compositor layers instead of baked
/// pixels so the wash is stable when a wallpaper is reused from the LRU cache.
/// The first plate reproduces `opacity: .35` over `#05060A`; the two gradients
/// are the horizontal `#bg-overlay` and its bottom `::after` falloff.
fn backdrop_wash(viewport: iced::Size) -> Element<'static, Message> {
    let base = container(Space::new().width(Length::Fill).height(Length::Fill))
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .style(|_: &Theme| container::Style {
            // CSS blends the wallpaper in sRGB. Iced's renderer blends in
            // linear light, so 0.35 sRGB brightness needs about 0.90 opacity.
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.90))),
            ..container::Style::default()
        });

    let horizontal = iced::gradient::Linear::new(Radians(std::f32::consts::FRAC_PI_2))
        .add_stop(
            0.0,
            Color::from_rgba(6.0 / 255.0, 6.0 / 255.0, 12.0 / 255.0, 0.30),
        )
        .add_stop(
            0.40,
            Color::from_rgba(6.0 / 255.0, 6.0 / 255.0, 12.0 / 255.0, 0.05),
        )
        .add_stop(
            0.70,
            Color::from_rgba(6.0 / 255.0, 6.0 / 255.0, 12.0 / 255.0, 0.02),
        )
        .add_stop(
            1.0,
            Color::from_rgba(6.0 / 255.0, 6.0 / 255.0, 12.0 / 255.0, 0.10),
        );
    let horizontal = container(Space::new().width(Length::Fill).height(Length::Fill))
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .style(move |_: &Theme| container::Style {
            background: Some(Background::Gradient(Gradient::Linear(horizontal))),
            ..container::Style::default()
        });

    let vertical = iced::gradient::Linear::new(Radians(0.0))
        .add_stop(
            0.0,
            Color::from_rgba(6.0 / 255.0, 6.0 / 255.0, 12.0 / 255.0, 0.55),
        )
        .add_stop(
            0.25,
            Color::from_rgba(6.0 / 255.0, 6.0 / 255.0, 12.0 / 255.0, 0.10),
        )
        .add_stop(0.50, Color::TRANSPARENT)
        .add_stop(1.0, Color::TRANSPARENT);
    let vertical = container(Space::new().width(Length::Fill).height(Length::Fill))
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .style(move |_: &Theme| container::Style {
            background: Some(Background::Gradient(Gradient::Linear(vertical))),
            ..container::Style::default()
        });

    Stack::new()
        .push(base)
        .push(horizontal)
        .push(vertical)
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .into()
}

/// Card metrics. Every number is derived from the window: the card never asks
/// for more room than the interface has, so it cannot clip or overflow.
const MODAL_MAX_WIDTH: f32 = 560.0;
const MODAL_MIN_WIDTH: f32 = 300.0;
// The card stays clear of the window edge even when Windows scales the window
// and part of it sits near the screen bottom: the body is scrollable, so a
// shorter card never hides a button.
const MODAL_MAX_HEIGHT: f32 = 560.0;
const MODAL_MIN_HEIGHT: f32 = 240.0;
const MODAL_PADDING: f32 = 24.0;
const MODAL_BUTTON_HEIGHT: f32 = 38.0;
const MODAL_BUTTON_GAP: f32 = 8.0;
/// Title, description, status line and hints around the scrollable body.
const MODAL_CHROME: f32 = 210.0;
/// The migration body holds two steps, the status line, and one Steam report.
const MIGRATION_BODY_HEIGHT: f32 = 300.0;
/// The part of the card above and below the body that `MODAL_CHROME` leaves out
/// once the three-line description, the status, the button and the hints count.
const MIGRATION_CHROME_EXTRA: f32 = 67.0;

/// `#osk-overlay`: the pad's keyboard, anchored to the bottom edge over a heavy
/// scrim. Ten square keys per row, a short last row of wide keys, and the
/// reference's own hint under them.
fn osk_layer<'a>(state: &'a Silo, viewport: iced::Size) -> Element<'a, Message> {
    let Some(session) = state.osk() else {
        return Space::new().width(Length::Fill).height(Length::Fill).into();
    };
    // The reference's panel is `min(760px, 100%)` inside a 24px frame.
    let panel_width = 760.0_f32.min(viewport.width - 48.0);

    let mut rows: Vec<Element<'a, Message>> = Vec::new();
    let mut index = 0usize;
    for keys in crate::osk::ROWS.iter() {
        let mut cells: Vec<Element<'a, Message>> = Vec::new();
        for key in keys.iter() {
            let position = index;
            index += 1;
            // 44px keys: the same height as `.osk-key`, and wide enough that a
            // single letter reads at 15px.
            cells.push(osk_key(crate::osk::label(key), position, session.index));
        }
        rows.push(row(cells).spacing(8).into());
    }
    rows.push(
        text("D-pad moves, A types, B closes.")
            .size(11)
            .color(FAINT)
            .width(Length::Fill)
            .align_x(Alignment::Center)
            .into(),
    );

    // Five 44px rows, five 8px gaps, the 16px hint and the 14px frame: the panel
    // is given its exact height so the hint under the last row cannot be
    // squeezed out of it.
    let panel = container(iced::widget::column(rows).spacing(8))
        .width(Length::Fixed(panel_width))
        .height(Length::Fixed(5.0 * 44.0 + 5.0 * 8.0 + 16.0 + 2.0 * 14.0))
        .padding(14)
        .style(|_: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgb(0.098, 0.098, 0.098))),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.12),
                width: 1.0,
                radius: 12.0.into(),
            },
            ..container::Style::default()
        });

    Stack::new()
        .push(
            container(Space::new().width(Length::Fill).height(Length::Fill)).style(|_: &Theme| {
                container::Style {
                    background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.6))),
                    ..container::Style::default()
                }
            }),
        )
        .push(
            container(panel)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(24)
                .align_x(Alignment::Center)
                .align_y(Alignment::End),
        )
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .into()
}

/// One `.osk-key`: focused keys get the white outline, the rest a hairline.
fn osk_key<'a>(label: &'a str, position: usize, focused_index: usize) -> Element<'a, Message> {
    let focused = position == focused_index;
    let wide = crate::osk::is_wide(label) || label.chars().count() > 1;
    button(
        text(label)
            .size(if wide { 11.0 } else { 15.0 })
            .color(if focused { Color::WHITE } else { TEXT })
            .width(Length::Fill)
            .align_x(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(44.0))
    .padding([0, 0])
    .on_press(Message::OskKey(position))
    .style(move |_theme: &Theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let background = if focused {
            0.12
        } else if hovered {
            0.09
        } else {
            0.04
        };
        button::Style {
            background: Some(Background::Color(Color::from_rgba(
                1.0, 1.0, 1.0, background,
            ))),
            text_color: Color::WHITE,
            border: Border {
                color: if focused {
                    Color::WHITE
                } else {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.1)
                },
                width: if focused { 2.0 } else { 1.0 },
                radius: 8.0.into(),
            },
            ..button::Style::default()
        }
    })
    .into()
}

/// The small button that opens the keyboard for one field. The reference opens
/// it with A on a focused input; a focused Iced input is an `Id`, so the field
/// carries a button instead (see `osk.rs`).
fn keyboard_button<'a>(target: crate::osk::OskTarget, scale: f32) -> Element<'a, Message> {
    button(text("Keyboard").size(10.0 * scale).color(MUTED))
        .padding(Padding {
            top: 6.0 * scale,
            right: 10.0 * scale,
            bottom: 6.0 * scale,
            left: 10.0 * scale,
        })
        .on_press(Message::OskOpen(target))
        .style(|_theme: &Theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(Color::from_rgba(
                    1.0,
                    1.0,
                    1.0,
                    if hovered { 0.10 } else { 0.04 },
                ))),
                text_color: MUTED,
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.12),
                    width: 1.0,
                    radius: 6.0.into(),
                },
                ..button::Style::default()
            }
        })
        .into()
}

fn modal_layer<'a>(state: &'a Silo, modal: &'a ModalState) -> Element<'a, Message> {
    // `#online-art-modal` has its own fixed 560x400 card: min-height 400px,
    // 24px padding and 1px hairline, with the search row, stage line and
    // footer on the reference's rows. Only its results region scrolls.
    if modal.modal() == Modal::OnlineArt {
        return online_art_layer(state, modal);
    }
    let size = state.viewport();
    // `#backup-name-modal` is its own narrow panel: 350px, never wider than the
    // window allows.
    let card_width = if modal.modal() == Modal::BackupName {
        (size.width - 32.0).clamp(MODAL_MIN_WIDTH, 350.0)
    } else if modal.modal() == Modal::Migration {
        // `#migrate-modal` is 560px wide, the same as the other library dialogs.
        (size.width - 32.0).clamp(MODAL_MIN_WIDTH, 560.0)
    } else if modal.modal() == Modal::BackupManager {
        // `#backup-manager-modal` is 540px wide.
        (size.width - 32.0).clamp(MODAL_MIN_WIDTH, 540.0)
    } else if modal.modal() == Modal::ScanResults {
        // `#scan-results-modal` is 450px wide.
        (size.width - 32.0).clamp(MODAL_MIN_WIDTH, 450.0)
    } else {
        (size.width - 96.0).clamp(MODAL_MIN_WIDTH, MODAL_MAX_WIDTH)
    };
    let max_height = (size.height - 96.0).clamp(MODAL_MIN_HEIGHT, MODAL_MAX_HEIGHT);

    let choices = modal.modal().choices();
    // The reference lays the choices in one row under the body, so they cost one
    // button's height however many there are.
    let buttons = if choices.is_empty() {
        0.0
    } else {
        MODAL_BUTTON_HEIGHT + MODAL_BUTTON_GAP
    };
    let mut body = (max_height - MODAL_CHROME - buttons).max(40.0);
    // The Backup Manager is as tall as its list: its panel is not one of the
    // fixed-size dialogs, so an empty library does not leave a tall empty card.
    if modal.modal() == Modal::BackupManager {
        body = manager_list_height(state).min(body);
    }
    // The name dialog holds one field and one hint, so it is as short as that:
    // the reference's panel is 350px wide and ends under the input.
    if modal.modal() == Modal::BackupName {
        body = 68.0;
    }
    // The migration dialog ends with the Steam report, so it takes every pixel
    // the card allows: a fixed 168px body cut the report off below its fold.
    // The checklist is as tall as its rows, capped at the reference's 300px list.
    if modal.modal() == Modal::ScanResults {
        let rows = state.settings().discovery.candidates.len() as f32;
        body = (24.0 + rows * 56.0).min(300.0);
    }
    // The migration dialog ends with the Steam report, so its body needs room for
    // two steps, the status, and one found game (line plus detail). A 168px body
    // cut that report off below its own fold; more found games scroll.
    let migration = modal.modal() == Modal::Migration;
    if migration {
        body = MIGRATION_BODY_HEIGHT;
    }
    let card_height = MODAL_CHROME + buttons + body;
    // The card's real chrome (title, three-line description, gaps, padding) is
    // taller than `MODAL_CHROME`; the migration card is the one that must also
    // show its last row, so it carries that difference.
    let card_height = if migration {
        card_height + MIGRATION_CHROME_EXTRA
    } else {
        card_height
    };

    let details = modal_details(state, modal);
    let body: Element<'a, Message> = viewport_scroll(details, body);
    let card: Element<'a, Message> = container(
        iced::widget::column![
            text(modal.modal().title()).size(20).color(TEXT),
            text(modal.modal().description())
                .size(12)
                .color(MUTED)
                .width(Length::Fill)
                // Wrapped text defaults to centred lines; the reference's card
                // reads left to right from one margin.
                .align_x(Alignment::Start),
            body,
            modal_status(state),
            modal_buttons(state, modal),
        ]
        .spacing(12)
        // The reference's card is left aligned: a centred column floats the
        // title and every wrapped line into the middle.
        .align_x(Alignment::Start),
    )
    .width(Length::Fixed(card_width))
    .height(Length::Fixed(card_height))
    .padding(MODAL_PADDING)
    .style(modal_card_style)
    .into();

    modal_scrim(card)
}

/// The flat modal card: `--surface-0` fill under a 1px hairline.
fn modal_card_style(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgb(0.055, 0.055, 0.065))),
        border: Border {
            color: HAIRLINE,
            width: 1.0,
            radius: 14.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.55),
            offset: iced::Vector::new(0.0, 18.0),
            blur_radius: 48.0,
        },
        ..container::Style::default()
    }
}

/// The modal dimmer with the card centred on it.
fn modal_scrim<'a>(card: Element<'a, Message>) -> Element<'a, Message> {
    Stack::new()
        .push(
            container(Space::new().width(Length::Fill).height(Length::Fill))
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_: &Theme| container::Style {
                    // Heavier than the browsing scrim: the library is visibly
                    // inert while a dialog owns input.
                    background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.72))),
                    ..container::Style::default()
                }),
        )
        .push(
            container(card)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// A scrollable body with an exact height. `Fill` inside a `Stack` measures
/// against infinity, so the height is passed in rather than left to layout.
fn viewport_scroll<'a>(content: Element<'a, Message>, height: f32) -> Element<'a, Message> {
    iced::widget::scrollable(content)
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .into()
}

fn field<'a>(label: &'static str, value: Option<String>) -> Element<'a, Message> {
    let value = value.unwrap_or_else(|| "Not set".to_string());
    iced::widget::column![
        text(label).size(10).color(FAINT),
        text(value).size(12).color(TEXT)
    ]
    .spacing(3)
    .into()
}

/// One editable text row. Enter saves the dialog; the field itself only reports
/// the new text, so validation and the write stay in one place.
fn edit_input<'a>(
    id: &'static str,
    label: &'static str,
    value: &'a str,
    to_message: impl Fn(String) -> Message + 'a,
) -> Element<'a, Message> {
    form_input(id, label, value, Message::EditCommit, to_message)
}

/// The same row with its own submit action, so the Add game page can reuse the
/// Edit dialog's fields without reusing its commit.
fn form_input<'a>(
    id: &'static str,
    label: &'static str,
    value: &'a str,
    submit: Message,
    to_message: impl Fn(String) -> Message + 'a,
) -> Element<'a, Message> {
    iced::widget::column![
        text(label).size(10).color(FAINT),
        iced::widget::text_input("", value)
            .id(iced::widget::Id::new(id))
            .size(12)
            .padding(6)
            .on_input(to_message)
            .on_submit(submit)
            .style(page_input_style)
    ]
    .spacing(3)
    .into()
}

/// The page screens' text field: `--page-field-h` on `#141418` with one
/// `#2A2B33` hairline, and the accent ring only while it holds focus.
fn page_input_style(
    _theme: &Theme,
    status: iced::widget::text_input::Status,
) -> iced::widget::text_input::Style {
    let focused = matches!(
        status,
        iced::widget::text_input::Status::Focused { .. }
            | iced::widget::text_input::Status::Hovered
    );
    iced::widget::text_input::Style {
        background: Background::Color(Color::from_rgb(0.0784, 0.0784, 0.0941)),
        border: Border {
            color: if focused {
                live_accent()
            } else {
                PAGE_GHOST_LINE
            },
            width: 1.0,
            radius: 9.0.into(),
        },
        icon: PAGE_MUTED,
        placeholder: PAGE_MUTED,
        value: PAGE_GHOST,
        selection: Color::from_rgba(live_accent().r, live_accent().g, live_accent().b, 0.35),
    }
}

/// The Edit dialog: the fields the Tauri modal edits, with the same stored
/// names and the same launch-target choices. Fonts, colours and artwork stay in
/// the desktop application because choosing them needs its file pickers.
fn edit_form<'a>(state: &'a Silo) -> Element<'a, Message> {
    let Some(draft) = state.edit_draft() else {
        return text("No game is selected.").size(12).color(MUTED).into();
    };

    let targets = LaunchTargetChoice::ALL
        .iter()
        .map(|choice| {
            let selected = draft.launch_target == *choice;
            button(text(choice.label()).size(12))
                .padding([6, 14])
                .on_press(Message::EditLaunchTarget(*choice))
                .style(move |_theme: &Theme, status| dock_style(selected, status, TEXT))
                .into()
        })
        .collect::<Vec<Element<'a, Message>>>();

    iced::widget::column![
        edit_input(
            "edit-name",
            "GAME",
            &draft.name,
            |value| Message::EditField(EditField::Name, value)
        ),
        edit_input("edit-exe", "EXECUTABLE", &draft.exe_path, |value| {
            Message::EditField(EditField::Executable, value)
        }),
        edit_input("edit-save", "SAVE FOLDER", &draft.save_path, |value| {
            Message::EditField(EditField::SaveFolder, value)
        }),
        edit_input(
            "edit-tags",
            "TAGS (COMMA SEPARATED)",
            &draft.tags,
            |value| Message::EditField(EditField::Tags, value),
        ),
        edit_input(
            "edit-backups",
            "BACKUPS (1-50)",
            &draft.backup_count,
            |value| { Message::EditField(EditField::Backups, value) }
        ),
        iced::widget::column![
            text("LAUNCH TARGET").size(10).color(FAINT),
            row(targets).spacing(8),
        ]
        .spacing(3),
        text(if draft.saving {
            "Saving…"
        } else {
            "Type in a field, then press Enter or Save changes. Esc cancels."
        })
        .size(11)
        .color(FAINT),
    ]
    .spacing(10)
    .into()
}

/// The whole-library Export and Import dialogs. Both are driven by the same
/// state; only the rows below the path field differ.
fn transfer_body<'a>(state: &'a Silo) -> Element<'a, Message> {
    let Some(transfer) = state.transfer() else {
        return text("Preparing the library dialog…")
            .size(12)
            .color(MUTED)
            .into();
    };

    let label = match transfer.mode {
        crate::app::TransferMode::Export => "DESTINATION",
        crate::app::TransferMode::Import => "ARCHIVE",
    };
    // Enter in the path field does the next useful thing: validate an archive
    // first, then import the validated one. That keeps the whole flow usable
    // without a mouse while the field retains keyboard focus.
    let submit = match transfer.mode {
        crate::app::TransferMode::Export => Message::TransferCommit,
        crate::app::TransferMode::Import if transfer.import.is_some() => Message::TransferCommit,
        crate::app::TransferMode::Import => Message::TransferInspect,
    };
    let path_field = iced::widget::column![
        text(label).size(10).color(FAINT),
        iced::widget::text_input("", &transfer.path)
            .id(iced::widget::Id::new("transfer-path"))
            .size(12)
            .padding(6)
            .on_input(Message::TransferPath)
            .on_submit(submit),
    ]
    .spacing(3);

    let mut rows: Vec<Element<'a, Message>> = vec![path_field.into()];

    if let Some(problem) = &transfer.problem {
        rows.push(
            text(problem.clone())
                .size(12)
                .color(live_accent())
                .width(Length::Fill)
                .into(),
        );
    }

    match transfer.mode {
        crate::app::TransferMode::Export => {
            if transfer.loading {
                rows.push(
                    text("Reading what would be exported…")
                        .size(12)
                        .color(MUTED)
                        .into(),
                );
            } else if let Some(preview) = &transfer.export {
                rows.push(field(
                    "INCLUDED",
                    Some(format!(
                        "{} game(s) · {} backup archive(s) · {} file(s)",
                        preview.games, preview.backups, preview.files
                    )),
                ));
                rows.push(field(
                    "ESTIMATED SIZE",
                    Some(format!(
                        "{} total, {} of backups{}",
                        format::bytes(preview.bytes),
                        format::bytes(preview.backup_bytes),
                        if preview.skipped > 0 {
                            format!(" · {} runtime file(s) excluded", preview.skipped)
                        } else {
                            String::new()
                        }
                    )),
                ));
                rows.push(field(
                    "CONTENTS",
                    Some(
                        "games.json, saved settings without the API key, sessions, artwork and \
                         every SaveGuard backup ZIP."
                            .to_string(),
                    ),
                ));
            }
        }
        crate::app::TransferMode::Import => {
            if transfer.loading {
                rows.push(text("Inspecting the archive…").size(12).color(MUTED).into());
            } else if let Some(preview) = &transfer.import {
                rows.push(field(
                    "ARCHIVE CONTENTS",
                    Some(format!(
                        "{} game(s) · {} backup archive(s) · {} file(s) · {}{}",
                        preview.games.len(),
                        preview.backups,
                        preview.files,
                        format::bytes(preview.bytes),
                        if preview.legacy {
                            " · legacy archive (no manifest)"
                        } else {
                            " · verified manifest"
                        }
                    )),
                ));
                rows.push(field(
                    "CONFLICTS",
                    Some(if preview.conflicts() == 0 {
                        "No game in the archive is already in this library.".to_string()
                    } else {
                        format!(
                            "{} game(s) already exist. Choose whether to keep the live metadata \
                             or replace it.",
                            preview.conflicts()
                        )
                    }),
                ));

                for game in &preview.games {
                    let action = if game.existing {
                        if transfer.replace_existing {
                            "REPLACE"
                        } else {
                            "EXISTS · KEEP"
                        }
                    } else {
                        "NEW"
                    };
                    rows.push(
                        row![
                            text(action).size(9).color(FAINT).width(Length::Fixed(84.0)),
                            text(game.name.clone())
                                .size(12)
                                .color(TEXT)
                                .width(Length::Fill),
                            text(format!("{} backup(s)", game.backups))
                                .size(10)
                                .color(MUTED),
                            // The scrollbar is drawn over the content edge; keep
                            // the count clear of it instead of clipping.
                            Space::new().width(Length::Fixed(14.0)),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center)
                        .width(Length::Fill)
                        .into(),
                    );
                }

                rows.push(
                    iced::widget::checkbox(transfer.replace_existing)
                        .label("Replace metadata of games that already exist")
                        .size(14)
                        .text_size(12)
                        .on_toggle(Message::TransferReplaceExisting)
                        .into(),
                );
                if preview.settings_present {
                    rows.push(
                        iced::widget::checkbox(transfer.import_settings)
                            .label("Import settings (the API key is never imported)")
                            .size(14)
                            .text_size(12)
                            .on_toggle(Message::TransferImportSettings)
                            .into(),
                    );
                }
                rows.push(
                    text(format!(
                        "Backups are added, never overwritten; a duplicate name gains a suffix. \
                         {} artwork file(s) are included. Session history is not merged.",
                        preview.wallpapers
                    ))
                    .size(10)
                    .color(FAINT)
                    .width(Length::Fill)
                    .into(),
                );
            } else {
                rows.push(
                    text("Type the path to a SILO library ZIP, then choose Inspect archive.")
                        .size(12)
                        .color(MUTED)
                        .into(),
                );
            }
        }
    }

    if let Some(result) = &transfer.result {
        rows.push(
            text(result.clone())
                .size(12)
                .color(TEXT)
                .width(Length::Fill)
                .into(),
        );
    }

    iced::widget::column(rows).spacing(10).into()
}

fn describe_backup(snapshot: &BackupSnapshot) -> String {
    let label = snapshot
        .custom_name
        .clone()
        .unwrap_or_else(|| snapshot.timestamp.clone());
    format!(
        "{} · {} · {}",
        label,
        snapshot.timestamp,
        format::bytes(snapshot.size_bytes)
    )
}

fn backup_file_count(state: &Silo) -> usize {
    state
        .backup()
        .map(|backup| backup.existing_files)
        .unwrap_or(0)
}

/// The SaveGuard dialog: a list of real archives with the selected one marked.
/// Rows are clickable and left/right selects them from the keyboard or pad; no
/// path is read here.
fn saveguard_body<'a>(state: &'a Silo, game: &'a Game) -> Element<'a, Message> {
    let Some(backup) = state.backup() else {
        return text("Loading SaveGuard…").size(12).color(MUTED).into();
    };

    // The archive list comes first: it is the dialog's primary content, and the
    // fixed-height body puts anything below it out of sight on a small window.
    let mut rows: Vec<Element<'a, Message>> = Vec::new();

    if let Some(problem) = &backup.problem {
        rows.push(
            text(problem.clone())
                .size(12)
                .color(live_accent())
                .width(Length::Fill)
                .into(),
        );
    }

    if backup.loading {
        rows.push(text("Reading backups…").size(12).color(MUTED).into());
    } else if backup.snapshots.is_empty() {
        rows.push(
            text("No backups yet. Create one to capture the current save folder.")
                .size(12)
                .color(MUTED)
                .into(),
        );
    } else {
        rows.push(
            text(format!(
                "{} backup(s) — selected {}/{}",
                backup.snapshots.len(),
                backup.selected + 1,
                backup.snapshots.len()
            ))
            .size(10)
            .color(FAINT)
            .into(),
        );
        for (index, snapshot) in backup.snapshots.iter().enumerate() {
            rows.push(backup_row(snapshot, index == backup.selected, index));
        }
    }

    rows.push(field("GAME", Some(game.name.clone())));
    rows.push(field("SAVE FOLDER", game.save_path.clone()));
    rows.push(field(
        "LIVE FILES",
        Some(format!(
            "{} file(s) in the save folder",
            backup.existing_files
        )),
    ));

    iced::widget::column(rows).spacing(8).into()
}

fn backup_row<'a>(snapshot: &BackupSnapshot, selected: bool, index: usize) -> Element<'a, Message> {
    let label = snapshot
        .custom_name
        .clone()
        .unwrap_or_else(|| snapshot.timestamp.clone());
    let kind = if snapshot.is_auto { "AUTO" } else { "MANUAL" };
    // The selected row is filled with the accent, so its text has to use the
    // accent ink; the button style alone cannot reach the child text widgets.
    let ink = if selected { accent_ink() } else { TEXT };
    let soft = if selected { accent_ink() } else { MUTED };
    let faint = if selected { accent_ink() } else { FAINT };
    button(
        row![
            text(kind).size(9).color(faint).width(Length::Fixed(50.0)),
            text(label).size(12).color(ink).width(Length::Fill),
            text(format::bytes(snapshot.size_bytes))
                .size(11)
                .color(soft),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([7, 10])
    .on_press(Message::BackupSelected(index))
    .style(move |_theme: &Theme, status| dock_style(selected, status, TEXT))
    .into()
}

/// The body of a dialog. Read-only dialogs only read the loaded `Game`; no path
/// is touched, resolved or checked here.
fn modal_details<'a>(state: &'a Silo, modal: &'a ModalState) -> Element<'a, Message> {
    // The library transfer dialogs belong to the whole library, not to the
    // selected game, so they are rendered before the game lookup.
    if matches!(modal.modal(), Modal::ExportLibrary | Modal::ImportLibrary) {
        return transfer_body(state);
    }
    if modal.modal() == Modal::SnapshotRestore {
        return snapshot_body(state);
    }
    if modal.modal() == Modal::BackupManager {
        return manager_body(state);
    }
    if modal.modal() == Modal::UpdateAvailable {
        return match state.settings().update.as_ref() {
            Some(update) => iced::widget::column![
                field("NEW VERSION", Some(update.latest.clone())),
                field(
                    "THIS BUILD",
                    Some(silo_platform::update::APP_VERSION.to_string())
                ),
            ]
            .spacing(10)
            .into(),
            None => text("The release details are unavailable.")
                .size(12)
                .color(MUTED)
                .into(),
        };
    }
    if modal.modal() == Modal::ScanResults {
        // `#scan-results-overlay`: every candidate in one checklist, ticked to
        // start with, and a count of what is ticked now.
        let discovery = &state.settings().discovery;
        // The count sits in the footer, left of the choices, like
        // `#scan-selected-count`.
        let mut rows: Vec<Element<'a, Message>> = Vec::new();
        for (index, candidate) in discovery.candidates.iter().enumerate() {
            let on = discovery.selected.contains(&candidate.key);
            let file_name = candidate
                .exe_path
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(&candidate.exe_path)
                .to_string();
            rows.push(
                iced::widget::mouse_area(
                    container(
                        row![
                            // The 18px box: accent when ticked, a hairline when
                            // not, like the reference's checkbox.
                            container(Space::new())
                                .width(Length::Fixed(18.0))
                                .height(Length::Fixed(18.0))
                                .style(move |_: &Theme| container::Style {
                                    background: if on {
                                        Some(Background::Color(live_accent()))
                                    } else {
                                        Some(Background::Color(Color::TRANSPARENT))
                                    },
                                    border: Border {
                                        color: Color::from_rgba(1.0, 1.0, 1.0, 0.35),
                                        width: 1.0,
                                        radius: 4.0.into(),
                                    },
                                    ..container::Style::default()
                                }),
                            iced::widget::column![
                                text(candidate.name.clone()).size(14).color(Color::WHITE),
                                text(file_name)
                                    .size(11)
                                    .color(Color::from_rgba(1.0, 1.0, 1.0, 0.4)),
                            ]
                            .spacing(2)
                            .width(Length::Fill),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding(10)
                    .style(|_: &Theme| container::Style {
                        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.2))),
                        border: Border {
                            color: Color::TRANSPARENT,
                            width: 0.0,
                            radius: 8.0.into(),
                        },
                        ..container::Style::default()
                    }),
                )
                .on_press(Message::ScanToggle(index))
                .into(),
            );
        }
        return iced::widget::column(rows).spacing(8).into();
    }
    if modal.modal() == Modal::Migration {
        // `#migrate-overlay`: one numbered row per step, the status line under
        // them, then the reminder that anything left over is set by hand.
        let state = state.migration();
        let step = |number: &'static str,
                    title: &'static str,
                    detail: &'static str,
                    action: &'static str,
                    message: Message|
         -> Element<'a, Message> {
            row![
                iced::widget::column![
                    text(format!("{number}. {title}"))
                        .size(13)
                        .color(Color::WHITE),
                    text(detail).size(11).color(MUTED),
                ]
                .spacing(2)
                .width(Length::Fill),
                button(text(action).size(11).color(Color::WHITE))
                    .padding(Padding {
                        top: 8.0,
                        right: 14.0,
                        bottom: 8.0,
                        left: 14.0,
                    })
                    .on_press(message)
                    .style(|_theme: &Theme, status| {
                        let hovered =
                            matches!(status, button::Status::Hovered | button::Status::Pressed);
                        button::Style {
                            background: Some(Background::Color(Color::from_rgba(
                                1.0,
                                1.0,
                                1.0,
                                if hovered { 0.10 } else { 0.04 },
                            ))),
                            text_color: Color::WHITE,
                            border: Border {
                                color: Color::from_rgba(1.0, 1.0, 1.0, 0.16),
                                width: 1.0,
                                radius: 8.0.into(),
                            },
                            ..button::Style::default()
                        }
                    }),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into()
        };

        let mut rows: Vec<Element<'a, Message>> = vec![
            step(
                "1",
                "Relink save folders",
                "Finds each game's save folder on this machine. Games SILO cannot place are \
             named, not guessed.",
                "Relink",
                Message::MigrationRelink,
            ),
            step(
                "2",
                "Bring saves across",
                "Copies save folders in for games with nowhere here to point — from that \
             game's own SILO backup.",
                "Bring across",
                Message::MigrationBring,
            ),
        ];
        if let Some(state) = state {
            if !state.status.is_empty() {
                rows.push(
                    text(state.status.clone())
                        .size(11)
                        .color(Color::from_rgba(1.0, 1.0, 1.0, 0.55))
                        .into(),
                );
            }
            if !state.found.is_empty() {
                rows.push(
                    text("Found through Steam:")
                        .size(11)
                        .color(Color::from_rgba(1.0, 1.0, 1.0, 0.6))
                        .into(),
                );
                for line in state.found_rows() {
                    rows.push(
                        text(line)
                            .size(10.5)
                            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.6))
                            .width(Length::Fill)
                            .into(),
                    );
                }
            }
            if !state.unresolved.is_empty() {
                rows.push(
                    text(crate::migrate::report(
                        &state.unresolved,
                        "Still to set by hand in Edit:",
                    ))
                    .size(10.5)
                    .color(FAINT)
                    .into(),
                );
            }
        }
        rows.push(
            text(
                "Anything still left over can be linked by hand: open a game, choose Edit, then \
             set Save Folder.",
            )
            .size(11)
            .color(FAINT)
            .into(),
        );
        return iced::widget::column(rows).spacing(14).into();
    }
    if modal.modal() == Modal::BackupName {
        // `#backup-name-modal`: one optional field. The timestamp is used when
        // it is left blank, so nothing here can fail.
        return iced::widget::column![
            row![
                iced::widget::text_input("e.g. Before Boss Fight", state.backup_name())
                    .id(iced::widget::Id::new("backup-name"))
                    .size(12)
                    .padding(8)
                    .width(Length::Fill)
                    .on_input(Message::BackupNameChanged)
                    // Enter is the dialog's highlighted button, as it is in the
                    // reference's form.
                    .on_submit(Message::ModalButton(0))
                    .style(page_input_style),
                keyboard_button(crate::osk::OskTarget::BackupName, 1.0),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            text("The name is added to the archive's file name.")
                .size(11)
                .color(FAINT),
        ]
        .spacing(8)
        .into();
    }
    if modal.modal() == Modal::CloseConfirmation {
        return iced::widget::column![
            field("CLOSE BEHAVIOUR", Some("Ask every time".to_string())),
            text("Change this in Settings → Window.")
                .size(11)
                .color(FAINT),
        ]
        .spacing(10)
        .into();
    }
    if modal.modal() == Modal::PowerMenu {
        return iced::widget::column![
            text("Sleep puts this PC to sleep, Shut down turns it off immediately, and Quit SILO returns to the desktop.")
                .size(11)
                .color(FAINT),
        ]
        .spacing(10)
        .into();
    }
    let Some(game) = state.selected() else {
        return text("No game is selected.").size(12).color(MUTED).into();
    };

    let mut rows: Vec<Element<'a, Message>> = Vec::new();
    match modal.modal() {
        Modal::Edit => return edit_form(state),
        Modal::Restore | Modal::Backup => return saveguard_body(state, game),
        Modal::ExportLibrary | Modal::ImportLibrary => return transfer_body(state),
        Modal::RestoreConfirmation => {
            rows.push(field("GAME", Some(game.name.clone())));
            rows.push(field("SAVE FOLDER", game.save_path.clone()));
            match state.backup().and_then(|backup| backup.selected_snapshot()) {
                Some(snapshot) => {
                    rows.push(field("BACKUP", Some(describe_backup(snapshot))));
                    rows.push(field(
                        "CURRENT FILES",
                        Some(format!(
                            "{} in the live save folder",
                            backup_file_count(state)
                        )),
                    ));
                }
                None => rows.push(field("BACKUP", Some("None selected".to_string()))),
            }
            rows.push(field(
                "SAFETY SNAPSHOT",
                Some(
                    "The current save folder is archived before anything is replaced. Its \
                     files can be restored from that snapshot."
                        .to_string(),
                ),
            ));
        }
        Modal::DeleteOptions
        | Modal::Uninstall
        | Modal::RemoveConfirmation
        | Modal::UninstallConfirmation
        | Modal::DeleteConfirmation => return removal_body(state, game, modal.modal()),
        // Handled above, before the game lookup: neither dialog has a game
        // context.
        Modal::CloseConfirmation
        | Modal::PowerMenu
        | Modal::SnapshotRestore
        | Modal::UpdateAvailable
        | Modal::BackupManager
        | Modal::BackupName
        | Modal::ScanResults
        | Modal::Migration
        | Modal::OnlineArt => {}
    }

    iced::widget::column(rows).spacing(10).into()
}

/// The removal dialogs: options, uninstaller review, and the three separate
/// confirmations.
///
/// Only values the services already produced are shown. The view never resolves
/// a path, lists a folder or checks whether a target is safe.
fn removal_body<'a>(state: &'a Silo, game: &'a Game, modal: Modal) -> Element<'a, Message> {
    let removal = state.removal();
    let mut rows: Vec<Element<'a, Message>> = Vec::new();
    rows.push(field("GAME", Some(game.name.clone())));

    match modal {
        Modal::DeleteOptions => {
            rows.push(field("EXECUTABLE", game.exe_path.clone()));
            rows.push(field(
                "BACKUPS",
                game.backup_count
                    .map(|count| format!("{count} stored in SILO")),
            ));
            rows.push(removal_note(
                "Choose one option below. Each opens its own confirmation; choosing here does nothing on its own.",
            ));
        }
        Modal::Uninstall => {
            match removal {
                Some(state) if state.discovering => {
                    rows.push(removal_note("Searching the game folder…"))
                }
                Some(state) if state.offers.is_empty() => rows.push(removal_note(
                    "No uninstaller was found directly inside this game's folder.",
                )),
                Some(state) => {
                    rows.push(removal_note(format!(
                        "{} uninstaller(s) found — selected {}/{}",
                        state.offers.len(),
                        state.selected_offer + 1,
                        state.offers.len()
                    )));
                    for (index, offer) in state.offers.iter().enumerate() {
                        let label = if offer.relative_path.is_empty()
                            || offer.relative_path == offer.file_name
                        {
                            offer.file_name.clone()
                        } else {
                            format!("{} — {}", offer.file_name, offer.relative_path)
                        };
                        rows.push(uninstaller_row(
                            &label,
                            index,
                            index == state.selected_offer,
                        ));
                    }
                }
                None => {}
            }
            rows.push(removal_note(
                "SILO starts the selected file directly, with no arguments and no shell.",
            ));
        }
        Modal::RemoveConfirmation => {
            rows.push(field("INSTALLATION", Some("Left untouched".to_string())));
            rows.push(field("SAVEGUARD BACKUPS", Some("Kept".to_string())));
            rows.push(field("ARTWORK", Some("Kept".to_string())));
            rows.push(removal_note(
                "Only the library entry is removed. The game stays installed.",
            ));
        }
        Modal::UninstallConfirmation => {
            let uninstaller = removal
                .and_then(|state| state.selected_offer())
                .map(|offer| offer.file_name.clone())
                .unwrap_or_else(|| "None selected".to_string());
            rows.push(field("UNINSTALLER", Some(uninstaller)));
            rows.push(field("EXECUTABLE", game.exe_path.clone()));
            rows.push(field("SAVEGUARD BACKUPS", Some("Kept".to_string())));
            rows.push(removal_note(
                "The uninstaller decides what it removes. SILO reports its exit code and re-checks the installation before anything else changes.",
            ));
        }
        Modal::DeleteConfirmation => {
            rows.push(field(
                "TARGET FOLDER",
                removal.and_then(|state| state.plan.as_ref()).map(|plan| {
                    // The platform validates the canonical form; the display drops
                    // the `\\?\` prefix so the path stays readable.
                    silo_core::removal::comparable(&plan.target)
                        .display()
                        .to_string()
                }),
            ));
            if let Some(plan) = removal.and_then(|state| state.plan.as_ref()) {
                rows.push(field(
                    "CONTENTS",
                    Some(format!(
                        "{} file(s) · {}",
                        plan.files,
                        format::bytes(plan.bytes)
                    )),
                ));
                if !plan.links.is_empty() {
                    rows.push(field(
                        "LINKS",
                        Some(format!(
                            "{} link(s) inside will be removed as links, never followed",
                            plan.links.len()
                        )),
                    ));
                }
            }
            if removal.is_some_and(|state| state.validating) {
                rows.push(removal_note("Validating the target…"));
            }
            rows.push(field(
                "SAVEGUARD BACKUPS",
                Some("Kept outside the folder".to_string()),
            ));
            rows.push(removal_note(
                "Permanently deletes the folder above. Nothing outside it is touched.",
            ));
        }
        _ => {}
    }

    if let Some(removal) = removal {
        if let Some(progress) = &removal.progress {
            rows.push(text(progress.clone()).size(11).color(live_accent()).into());
        }
        if let Some(problem) = &removal.problem {
            rows.push(
                text(problem.clone())
                    .size(11)
                    .color(live_accent())
                    .width(Length::Fill)
                    .into(),
            );
        }
        if let Some(result) = &removal.result {
            rows.push(
                text(result.clone())
                    .size(11)
                    .color(TEXT)
                    .width(Length::Fill)
                    .into(),
            );
        }
    }

    iced::widget::column(rows).spacing(8).into()
}

fn removal_note(message: impl Into<String>) -> Element<'static, Message> {
    text(message.into())
        .size(11)
        .color(MUTED)
        .width(Length::Fill)
        .into()
}

/// Advanced → Library snapshots: the hourly copies, newest first, with the one
/// that will be put back marked. Nothing is restored until the dialog's own
/// button is pressed.
fn snapshot_body<'a>(state: &'a Silo) -> Element<'a, Message> {
    let settings = state.settings();
    if !settings.snapshots_loaded {
        return text("Reading the snapshot folder…")
            .size(11)
            .color(FAINT)
            .into();
    }
    if settings.snapshots.is_empty() {
        return iced::widget::column![
            text("No snapshots yet").size(12).color(MUTED),
            text("A copy is taken before the library changes, at most once an hour.")
                .size(11)
                .color(FAINT),
        ]
        .spacing(8)
        .into();
    }
    let rows = settings
        .snapshots
        .iter()
        .enumerate()
        .map(|(index, snapshot)| {
            let games = if snapshot.games == 1 {
                "1 game".to_string()
            } else {
                format!("{} games", snapshot.games)
            };
            snapshot_row(
                &format!("{} · {games}", snapshot.saved_at),
                index,
                index == settings.snapshot,
            )
        })
        .collect::<Vec<_>>();
    iced::widget::column(rows).spacing(4).into()
}

/// How tall the Backup Manager's list wants to be: one header per game, one row
/// per archive, capped at the reference's `max-height: 380px`.
fn manager_list_height(state: &Silo) -> f32 {
    let Some(manager) = state.manager() else {
        return 0.0;
    };
    let rows: usize = manager.groups().iter().map(|(_, _, list)| list.len()).sum();
    (manager.groups().len() as f32 * 40.0 + rows as f32 * 52.0).min(380.0)
}

/// A small bordered button, the reference's `.glass-btn.small`.
fn manager_button(label: &'static str, ink: Color, message: Message) -> Element<'static, Message> {
    button(text(label).size(11).color(ink))
        .height(Length::Fixed(32.0))
        .padding([0, 12])
        .on_press(message)
        .style(move |_theme: &Theme, status| {
            let background = match status {
                button::Status::Hovered | button::Status::Pressed => DOCK_HOVER,
                _ => DOCK_SURFACE,
            };
            button::Style {
                background: Some(Background::Color(background)),
                text_color: ink,
                border: Border {
                    color: HAIRLINE,
                    width: 1.0,
                    radius: 6.0.into(),
                },
                ..button::Style::default()
            }
        })
        .into()
}

/// One archive in the Backup Manager: its kind, name, when it was taken, and
/// the two things that can be done to it.
fn manager_row(backup: &silo_platform::backup_manager::BackupSummary) -> Element<'_, Message> {
    let tag = if backup.is_auto { "AUTO" } else { "MANUAL" };
    let (tag_ink, tag_line) = if backup.is_auto {
        (
            Color::from_rgb(0.627, 0.627, 0.627),
            Color::from_rgb(0.333, 0.333, 0.333),
        )
    } else {
        (
            Color::from_rgb(0.4, 0.8, 1.0),
            Color::from_rgb(0.2, 0.533, 0.667),
        )
    };
    let tag: Element<'_, Message> = iced::widget::container(text(tag).size(10).color(tag_ink))
        .padding([2, 4])
        .style(move |_theme: &Theme| iced::widget::container::Style {
            border: Border {
                color: tag_line,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..iced::widget::container::Style::default()
        })
        .into();
    let name_ink = if backup.custom_name.is_some() {
        TEXT
    } else {
        FAINT
    };
    let game_id = backup.game_id.clone();
    let name = backup.name.clone();
    let other_id = game_id.clone();
    let other_name = name.clone();
    iced::widget::container(
        iced::widget::row![
            tag,
            iced::widget::column![
                text(backup.label().to_string()).size(12).color(name_ink),
                text(format!("{} · {}", backup.timestamp, backup.size_label()))
                    .size(10)
                    .color(FAINT),
            ]
            .spacing(3)
            .width(Length::Fill),
            manager_button("Restore", TEXT, Message::ManagerRestore { game_id, name }),
            manager_button(
                "Delete",
                DANGER,
                Message::ManagerDelete {
                    game_id: other_id,
                    name: other_name
                }
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([7, 10])
    .width(Length::Fill)
    .style(|_theme: &Theme| iced::widget::container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.35))),
        border: Border {
            radius: 8.0.into(),
            ..Border::default()
        },
        ..iced::widget::container::Style::default()
    })
    .into()
}

/// The whole-library Backup Manager body.
fn manager_body<'a>(state: &'a Silo) -> Element<'a, Message> {
    let Some(manager) = state.manager() else {
        return text("Reading the backup folders…")
            .size(11)
            .color(FAINT)
            .into();
    };
    if !manager.loaded {
        return text("Reading the backup folders…")
            .size(11)
            .color(FAINT)
            .into();
    }
    if manager.backups.is_empty() {
        return text("No backups yet. Launch a game to start saving backups.")
            .size(13)
            .color(FAINT)
            .into();
    }

    let mut groups: Vec<Element<'a, Message>> = Vec::new();
    for (game_id, game_name, backups) in manager.groups() {
        let rows: Vec<Element<'a, Message>> =
            backups.iter().map(|backup| manager_row(backup)).collect();
        groups.push(
            iced::widget::column![
                iced::widget::row![
                    text(game_name.to_string())
                        .size(14)
                        .color(TEXT)
                        .width(Length::Fill),
                    manager_button(
                        "Delete All",
                        DANGER,
                        Message::ManagerDeleteAll {
                            game_id: game_id.to_string()
                        },
                    ),
                ]
                .align_y(Alignment::Center),
                iced::widget::column(rows).spacing(6),
            ]
            .spacing(8)
            .into(),
        );
    }

    // The reference caps the list at 380px rather than giving it that height, so
    // a short library has no scrollbar at all.
    let wanted = manager_list_height(state);
    let list = iced::widget::scrollable(
        iced::widget::column(groups)
            .spacing(12)
            .padding([0.0, 12.0]),
    )
    .height(Length::Fixed(wanted.min(380.0)));
    let mut body = iced::widget::column![list].spacing(12);
    if let Some(status) = &manager.status {
        body = body.push(text(status.clone()).size(11).color(if manager.verifying {
            MUTED
        } else {
            live_accent()
        }));
    }
    body.into()
}

fn snapshot_row(label: &str, index: usize, selected: bool) -> Element<'static, Message> {
    let ink = if selected { accent_ink() } else { TEXT };
    button(text(label.to_string()).size(12).color(ink))
        .width(Length::Fill)
        .padding([7, 10])
        .on_press(Message::SnapshotSelected(index))
        .style(move |_theme: &Theme, status| dock_style(selected, status, TEXT))
        .into()
}

fn uninstaller_row(file_name: &str, index: usize, selected: bool) -> Element<'static, Message> {
    let ink = if selected { accent_ink() } else { TEXT };
    button(text(file_name.to_string()).size(13).color(ink))
        .width(Length::Fill)
        .padding([7, 10])
        .on_press(Message::RemovalOffer(index))
        .style(move |_theme: &Theme, status| dock_style(selected, status, TEXT))
        .into()
}

/// One status line: the reason the focused action cannot run, a write in
/// progress, or the result of one.
fn modal_status<'a>(state: &'a Silo) -> Element<'a, Message> {
    // The art browser writes nothing to the library, so the shared status line
    // has nothing to say over it.
    if state.modal().map(ModalState::modal) == Some(Modal::OnlineArt) {
        return Space::new().height(Length::Fixed(0.0)).into();
    }
    if let Some(progress) = state
        .transfer()
        .and_then(|transfer| transfer.progress.clone())
    {
        return text(progress).size(11).color(live_accent()).into();
    }
    if state.notice().is_empty() {
        let hint = match state.modal().map(ModalState::modal) {
            Some(Modal::Backup | Modal::Restore) => {
                "Archives stay inside SILO's backup folder. Restoring snapshots the live \
                 saves first."
            }
            Some(Modal::RestoreConfirmation) => {
                "The archive is verified while it is extracted into a staging folder, before \
                 the live saves are touched."
            }
            Some(Modal::ExportLibrary) => {
                "The archive is written to a temporary file, verified, then renamed into place."
            }
            Some(Modal::ImportLibrary) => {
                "Validation and extraction happen in a staging folder; the live library changes \
                 only when you choose Import library."
            }
            Some(Modal::DeleteOptions) => {
                "Remove from SILO keeps the files. The uninstaller and permanent deletion each \
                 ask for a separate confirmation."
            }
            Some(Modal::Uninstall) => "Only files already inside the game's folder are offered.",
            Some(Modal::RemoveConfirmation) => {
                "The installed game and its SaveGuard backups are left untouched."
            }
            Some(Modal::UninstallConfirmation) => {
                "The uninstaller runs outside SILO; its own progress window is authoritative."
            }
            Some(Modal::DeleteConfirmation) => {
                "The target was canonicalised and checked against the library; it is checked \
                 again immediately before deletion."
            }
            Some(Modal::CloseConfirmation) => {
                "Minimising keeps the launcher and any running session alive."
            }
            Some(Modal::PowerMenu) => "Choose Sleep, Shut down, or Quit SILO.",
            Some(Modal::SnapshotRestore) => {
                "The library you have now is saved first, so this can be undone."
            }
            Some(Modal::UpdateAvailable) => {
                "The download page opens in your browser; nothing is installed from here."
            }
            // The reference's manager carries its own status line inside the
            // dialog, so the footer says nothing extra.
            Some(Modal::BackupManager) => "",
            _ => "Changes are written through the shared library store.",
        };
        text(hint).size(11).color(FAINT)
    } else {
        text(state.notice().to_string())
            .size(11)
            .color(live_accent())
    }
    .into()
}

/// `.modal-actions`: the choices in one row, right aligned, each as wide as its
/// label needs.
fn modal_buttons<'a>(state: &'a Silo, modal: &'a ModalState) -> Element<'a, Message> {
    let mut buttons: Vec<Element<'a, Message>> = Vec::new();
    if modal.modal() == Modal::ScanResults {
        let discovery = &state.settings().discovery;
        buttons.push(
            text(format!(
                "{} of {} selected",
                discovery.selected.len(),
                discovery.candidates.len()
            ))
            .size(12)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.5))
            .into(),
        );
    }
    buttons.push(Space::new().width(Length::Fill).into());
    buttons.extend(
        modal
            .modal()
            .choices()
            .iter()
            .enumerate()
            .map(|(index, choice)| {
                // `#btn-art-apply` reads for the slot the overlay was opened
                // for: "Use this logo" or "Use this wallpaper".
                let label = match choice {
                    ModalChoice::UseThisLogo => state
                        .online_art()
                        .map(|picker| picker.kind())
                        .unwrap_or(crate::onlineart::Kind::Wallpaper)
                        .apply_label(),
                    _ => choice.label(),
                };
                modal_button(*choice, index, modal.focus() == index, label)
            }),
    );

    iced::widget::row(buttons)
        .spacing(MODAL_BUTTON_GAP)
        .align_y(Alignment::Center)
        .into()
}

fn modal_button(
    choice: ModalChoice,
    index: usize,
    focused: bool,
    label: &'static str,
) -> Element<'static, Message> {
    // `.glass-btn:focus-visible` is `outline: 2px solid var(--accent)` with
    // `outline-offset: 2px`: the ring sits 2px outside the button's own box and
    // takes no room in the layout. Iced has no outline, so a wrapper with 2px
    // of padding and a 2px border draws the same mark, and the button inside is
    // 8px shorter so the row keeps `MODAL_BUTTON_HEIGHT`.
    let inner = button(text(label).size(13).color(availability_color(choice)))
        .height(Length::Fixed(MODAL_BUTTON_HEIGHT - 8.0))
        .padding([0, 14])
        .on_press(Message::ModalButton(index))
        .style(move |_theme: &Theme, status| {
            dialog_button_style(status, availability_color(choice))
        });

    container(inner)
        .padding(2)
        .style(move |_: &Theme| container::Style {
            border: Border {
                color: if focused {
                    live_accent()
                } else {
                    Color::TRANSPARENT
                },
                width: 2.0,
                radius: 10.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// `.glass-btn`: a 1px hairline, a hover fill, and no fill for focus — the ring
/// outside the button is what marks the focused choice.
fn dialog_button_style(status: button::Status, idle: Color) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(Background::Color(if hovered {
            DOCK_HOVER
        } else {
            Color::TRANSPARENT
        })),
        text_color: idle,
        border: Border {
            color: HAIRLINE,
            width: 1.0,
            radius: 8.0.into(),
        },
        shadow: Shadow::default(),
        snap: false,
    }
}

/// How a dialog choice is coloured when it is not focused. Every choice is
/// reachable — pressing one explains why it cannot act — but they never look
/// like a working primary action.
fn availability_color(choice: ModalChoice) -> Color {
    if choice.is_cancel() { TEXT } else { MUTED }
}

fn content(state: &Silo, metrics: Metrics) -> Element<'_, Message> {
    // The three page screens share one shell, so they are laid out the same way
    // and only the panel's contents differ.
    if state.route() != Route::Library {
        let viewport = state.viewport();
        let scale = ui_scale(viewport);
        return match state.route() {
            Route::Statistics => stats_page(state, viewport, scale),
            Route::Settings => settings_page(state, viewport, scale),
            Route::AddGame => add_page(state, viewport, scale),
            Route::Library => unreachable!("handled above"),
        };
    }

    // The rail is measured against the window itself — its geometry centres the
    // focused logo on the window's vertical middle — so browsing is not wrapped
    // in the window padding the other library states and the details screen use.
    if matches!(state.status(), LibraryStatus::Loaded) && state.mode() == LibraryMode::Browsing {
        return library(state, metrics);
    }

    let body = match state.status() {
        LibraryStatus::Loading => notice_block(state, "Loading library…", ""),
        LibraryStatus::Missing => notice_block(
            state,
            "No library found",
            "Add a game in SILO, or point SILO_DATA_DIR at an existing library.",
        ),
        LibraryStatus::Failed(reason) => {
            notice_block(state, "The library could not be read", reason)
        }
        LibraryStatus::Empty => notice_block(
            state,
            "The library is empty",
            "Add a game in SILO to see it here.",
        ),
        LibraryStatus::Loaded => library(state, metrics),
    };

    iced::widget::column![body]
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: PADDING + 60.0,
            right: PADDING,
            bottom: PADDING,
            left: PADDING,
        })
        .into()
}

/// The renderer's icon assets, registered once and reused by every frame. They
/// are the shipping PNGs from `src/renderer/assets/icons` (nav icons repainted
/// white from their alpha mask, dock icons rasterised from the inline SVGs).
fn icon(cell: &'static OnceLock<image::Handle>, bytes: &'static [u8]) -> image::Handle {
    cell.get_or_init(|| image::Handle::from_bytes(bytes.to_vec()))
        .clone()
}

fn nav_home_icon() -> image::Handle {
    static ICON: OnceLock<image::Handle> = OnceLock::new();
    icon(&ICON, include_bytes!("../assets/icons/nav-home.png"))
}
fn nav_import_icon() -> image::Handle {
    static ICON: OnceLock<image::Handle> = OnceLock::new();
    icon(&ICON, include_bytes!("../assets/icons/nav-import.png"))
}
fn nav_settings_icon() -> image::Handle {
    static ICON: OnceLock<image::Handle> = OnceLock::new();
    icon(&ICON, include_bytes!("../assets/icons/nav-settings.png"))
}
fn nav_stats_icon() -> image::Handle {
    static ICON: OnceLock<image::Handle> = OnceLock::new();
    icon(&ICON, include_bytes!("../assets/icons/nav-stats.png"))
}

/// The same icons, baked in the accent colour from their alpha
/// (`assets/icons/*-accent.png`, made by `.verify/ui-parity/tint.py`). The
/// accent set is closed, so the copies are made once and drawn when the item
/// is the page on screen or holds the focus.
fn nav_home_icon_live_accent() -> image::Handle {
    static ICON: OnceLock<image::Handle> = OnceLock::new();
    icon(&ICON, include_bytes!("../assets/icons/nav-home-accent.png"))
}
fn nav_stats_icon_live_accent() -> image::Handle {
    static ICON: OnceLock<image::Handle> = OnceLock::new();
    icon(
        &ICON,
        include_bytes!("../assets/icons/nav-stats-accent.png"),
    )
}
fn nav_import_icon_live_accent() -> image::Handle {
    static ICON: OnceLock<image::Handle> = OnceLock::new();
    icon(
        &ICON,
        include_bytes!("../assets/icons/nav-import-accent.png"),
    )
}
fn nav_settings_icon_live_accent() -> image::Handle {
    static ICON: OnceLock<image::Handle> = OnceLock::new();
    icon(
        &ICON,
        include_bytes!("../assets/icons/nav-settings-accent.png"),
    )
}
fn dock_icon(action: DockAction) -> Option<image::Handle> {
    static LAUNCH: OnceLock<image::Handle> = OnceLock::new();
    static EDIT: OnceLock<image::Handle> = OnceLock::new();
    static RESTORE: OnceLock<image::Handle> = OnceLock::new();
    static BACKUP: OnceLock<image::Handle> = OnceLock::new();
    static FAVOURITE: OnceLock<image::Handle> = OnceLock::new();
    static DELETE: OnceLock<image::Handle> = OnceLock::new();
    match action {
        DockAction::Launch => Some(icon(&LAUNCH, include_bytes!("../assets/icons/launch.png"))),
        DockAction::Edit => Some(icon(&EDIT, include_bytes!("../assets/icons/edit.png"))),
        DockAction::Restore => Some(icon(
            &RESTORE,
            include_bytes!("../assets/icons/restore.png"),
        )),
        DockAction::Backup => Some(icon(&BACKUP, include_bytes!("../assets/icons/backup.png"))),
        DockAction::Favourite => Some(icon(
            &FAVOURITE,
            include_bytes!("../assets/icons/favourite.png"),
        )),
        DockAction::Delete => Some(icon(&DELETE, include_bytes!("../assets/icons/delete.png"))),
    }
}

fn dock_icon_ink(action: DockAction) -> Option<image::Handle> {
    static LAUNCH: OnceLock<image::Handle> = OnceLock::new();
    static EDIT: OnceLock<image::Handle> = OnceLock::new();
    static RESTORE: OnceLock<image::Handle> = OnceLock::new();
    static BACKUP: OnceLock<image::Handle> = OnceLock::new();
    static FAVOURITE: OnceLock<image::Handle> = OnceLock::new();
    static DELETE: OnceLock<image::Handle> = OnceLock::new();
    match action {
        DockAction::Launch => Some(icon(
            &LAUNCH,
            include_bytes!("../assets/icons/launch-ink.png"),
        )),
        DockAction::Edit => Some(icon(&EDIT, include_bytes!("../assets/icons/edit-ink.png"))),
        DockAction::Restore => Some(icon(
            &RESTORE,
            include_bytes!("../assets/icons/restore-ink.png"),
        )),
        DockAction::Backup => Some(icon(
            &BACKUP,
            include_bytes!("../assets/icons/backup-ink.png"),
        )),
        DockAction::Favourite => Some(icon(
            &FAVOURITE,
            include_bytes!("../assets/icons/favourite-ink.png"),
        )),
        DockAction::Delete => Some(icon(&DELETE, include_bytes!("../assets/icons/delete.png"))),
    }
}

fn dock_message(action: DockAction) -> Message {
    let index = DockAction::ALL
        .iter()
        .position(|candidate| *candidate == action)
        .unwrap_or(0);
    Message::Dock(index)
}

/// `.topnav-item`: a 60px hit area around a 30px icon. The item that matches the
/// page on screen carries the accent underline, 26px wide and 2px tall at the
/// bottom of the hit area.
struct NavLook {
    current: bool,
    focused: bool,
    hovered: bool,
}

fn nav_power_item(
    index: usize,
    message: Message,
    look: NavLook,
    fade: f32,
) -> Element<'static, Message> {
    const POWER_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2v10"/><path d="M18.36 6.64a9 9 0 1 1-12.73 0"/></svg>"#;
    let NavLook {
        current,
        focused,
        hovered,
    } = look;
    let side = if focused { 26.0 * 1.06 } else { 26.0 };
    let color = if current || focused || hovered {
        Color {
            a: fade,
            ..live_accent()
        }
    } else {
        Color::from_rgba(1.0, 1.0, 1.0, 0.9 * fade)
    };
    let icon = button(
        iced::widget::svg(iced::widget::svg::Handle::from_memory(POWER_SVG))
            .width(Length::Fixed(side))
            .height(Length::Fixed(side))
            .style(move |_theme: &Theme, _status| iced::widget::svg::Style { color: Some(color) }),
    )
    .width(Length::Fixed(60.0))
    .height(Length::Fixed(60.0))
    .padding(0)
    .on_press(message)
    .style(move |_theme: &Theme, _status| button::Style {
        background: None,
        text_color: color,
        border: Border::default(),
        shadow: Shadow::default(),
        snap: false,
    });

    let marked = current || focused;
    let strip_opacity = if current { 1.0 } else { 0.55 } * fade;
    let strip = container(Space::new())
        .width(Length::Fixed(if marked { 26.0 } else { 0.0 }))
        .height(Length::Fixed(2.0))
        .style(move |_: &Theme| container::Style {
            background: Some(Background::Color(Color {
                a: strip_opacity,
                ..live_accent()
            })),
            ..container::Style::default()
        });
    let bar = container(strip)
        .width(Length::Fixed(60.0))
        .height(Length::Fixed(60.0))
        .align_x(Alignment::Center)
        .align_y(Alignment::End)
        .padding(Padding {
            bottom: 2.0,
            ..Padding::ZERO
        });
    let item = Stack::new()
        .push(icon)
        .push(bar)
        .width(Length::Fixed(60.0))
        .height(Length::Fixed(60.0));
    iced::widget::mouse_area(item)
        .on_enter(Message::NavHover(Some(index)))
        .on_exit(Message::NavHover(None))
        .into()
}

fn nav_item(
    index: usize,
    handle: image::Handle,
    accent: image::Handle,
    message: Message,
    look: NavLook,
    fade: f32,
) -> Element<'static, Message> {
    let NavLook {
        current,
        focused,
        hovered,
    } = look;
    // `.topnav-item:focus-visible .topnav-icon { opacity: 1; transform: scale(1.06) }`:
    // focus lifts the icon a little instead of ringing it. A 24->25px image is
    // the nearest Iced has to a 1.06 scale on a 30px box.
    let side = if focused { 30.0 * 1.06 } else { 30.0 };
    // The page's own item and the focused item carry the accent, as the
    // reference's `color` on `.active` does. The colour is baked into the icon,
    // so the alpha edge stays as crisp as the white one.
    // `.topnav-item:hover { color: var(--accent) }` and
    // `.topnav-item:hover .topnav-icon { opacity: 1 }`.
    let handle = if current || focused || hovered {
        accent
    } else {
        handle
    };
    let icon = button(
        image(handle)
            .width(Length::Fixed(side))
            .height(Length::Fixed(side))
            .content_fit(ContentFit::Contain)
            .opacity(if focused || hovered { fade } else { 0.9 * fade }),
    )
    .width(Length::Fixed(60.0))
    .height(Length::Fixed(60.0))
    .padding(0)
    .on_press(message)
    .style(move |_theme: &Theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            // The shoulder's focus is a ring, like a pad cursor: the bar has
            // no fill of its own to light up.
            background: None,
            text_color: if hovered { live_accent() } else { MUTED },
            // `.topnav-item:focus-visible { outline: none }`: the reference gives the
            // bar item no ring at all, only the brighter icon and the underline.
            border: Border::default(),
            shadow: Shadow::default(),
            snap: false,
        }
    });

    // `.topnav-item::after`: a 26px, 2px bar at the item's bottom edge, two
    // pixels above it. It is absolutely placed in the reference, so it sits on
    // the 60px box instead of making it 62px tall.
    // Only the 26×2 strip is painted: the box that places it stays transparent,
    // or the accent would fill the whole 60×60 hit area.
    // `.topnav-item:focus-visible::after { width: 26px; opacity: 0.55 }` and
    // `.active::after { opacity: 1 }`: focus shows the underline too, dimmer.
    let marked = current || focused;
    let strip_opacity = if current { 1.0 } else { 0.55 } * fade;
    let strip = container(Space::new())
        .width(Length::Fixed(if marked { 26.0 } else { 0.0 }))
        .height(Length::Fixed(2.0))
        .style(move |_: &Theme| container::Style {
            background: Some(Background::Color(Color {
                a: strip_opacity,
                ..live_accent()
            })),
            ..container::Style::default()
        });
    let bar = container(strip)
        .width(Length::Fixed(60.0))
        .height(Length::Fixed(60.0))
        .align_x(Alignment::Center)
        .align_y(Alignment::End)
        .padding(Padding {
            bottom: 2.0,
            ..Padding::ZERO
        });

    let item = Stack::new()
        .push(icon)
        .push(bar)
        .width(Length::Fixed(60.0))
        .height(Length::Fixed(60.0));
    iced::widget::mouse_area(item)
        .on_enter(Message::NavHover(Some(index)))
        .on_exit(Message::NavHover(None))
        .into()
}

/// `ease`: the CSS default `ease` curve used by the Tauri transitions.
fn smoothstep(t: f32) -> f32 {
    crate::rail::cubic_bezier(0.25, 0.10, 0.25, 1.0, t)
}

/// `cubic-bezier(0.22, 1, 0.36, 1)`: the reference's page/hero entrance curve.
fn ease_out_cubic(t: f32) -> f32 {
    crate::rail::cubic_bezier(0.22, 1.0, 0.36, 1.0, t)
}

fn nav_divider(fade: f32) -> Element<'static, Message> {
    container(Space::new())
        .width(Length::Fixed(1.0))
        .height(Length::Fixed(20.0))
        .style(move |_: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(
                1.0,
                1.0,
                1.0,
                0.13 * fade,
            ))),
            ..container::Style::default()
        })
        .into()
}

/// `#topnav`: the auto-hiding navigation, drawn as an overlay so revealing it
/// never moves the artwork underneath.
///
/// The bar starts hidden; the app fades it in when the pointer reaches the top
/// edge or an upward input arrives, and out again after its idle window. The
/// row is 76px tall under the title bar, the four icons are centred, and the
/// library tools (section, count, sort) hold to the right edge.
fn topnav(state: &Silo, viewport: iced::Size) -> Element<'_, Message> {
    let active = match state.route() {
        Route::Library => NavItem::Home,
        Route::Statistics => NavItem::Stats,
        Route::AddGame => NavItem::Import,
        Route::Settings => NavItem::Settings,
    };
    let edge = (viewport.width * 0.024).clamp(14.0, 34.0);
    let with_controller = state.controller().is_some();
    // Iced has no layer opacity, so the reveal is carried by every colour's
    // alpha and every icon's own opacity. `transition: opacity 240ms ease`:
    // the raw progress is eased with a smoothstep, the nearest shape.
    let fade = smoothstep(state.nav_fade());
    // `transform: translateY(-10px)` on the row over 260ms with
    // cubic-bezier(0.22, 1, 0.36, 1). A float widget moves the painted row;
    // its 60px buttons keep their hit boxes in place.
    let slide = ease_out_cubic(state.nav_slide());

    let mut items: Vec<Element<'_, Message>> = Vec::new();
    if with_controller {
        items.push(shoulder('l', fade));
    }
    items.push(nav_item(
        0,
        nav_home_icon(),
        nav_home_icon_live_accent(),
        Message::Action(crate::action::UiAction::Back),
        NavLook {
            current: active == NavItem::Home,
            focused: state.nav_focus() == Some(0),
            hovered: state.nav_hover() == Some(0),
        },
        fade,
    ));
    items.push(nav_divider(fade));
    items.push(nav_item(
        1,
        nav_stats_icon(),
        nav_stats_icon_live_accent(),
        Message::OpenStats,
        NavLook {
            current: active == NavItem::Stats,
            focused: state.nav_focus() == Some(1),
            hovered: state.nav_hover() == Some(1),
        },
        fade,
    ));
    items.push(nav_divider(fade));
    items.push(nav_item(
        2,
        nav_import_icon(),
        nav_import_icon_live_accent(),
        Message::OpenImport,
        NavLook {
            current: active == NavItem::Import,
            focused: state.nav_focus() == Some(2),
            hovered: state.nav_hover() == Some(2),
        },
        fade,
    ));
    items.push(nav_divider(fade));
    items.push(nav_item(
        3,
        nav_settings_icon(),
        nav_settings_icon_live_accent(),
        Message::OpenSettings,
        NavLook {
            current: active == NavItem::Settings,
            focused: state.nav_focus() == Some(3),
            hovered: state.nav_hover() == Some(3),
        },
        fade,
    ));
    items.push(nav_divider(fade));
    items.push(nav_power_item(
        4,
        Message::OpenPowerMenu,
        NavLook {
            current: false,
            focused: state.nav_focus() == Some(4),
            hovered: state.nav_hover() == Some(4),
        },
        fade,
    ));
    if with_controller {
        items.push(shoulder('r', fade));
    }

    // The reference counts what is on screen, so a search reads "1 GAME".
    let count = state.order().len();
    let tools = row![
        text("ALL GAMES")
            .size(9.0)
            .font(crate::mono_font())
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.50 * fade)),
        text(format!(
            "{count} {}",
            if count == 1 { "GAME" } else { "GAMES" }
        ))
        .size(9.0)
        .font(crate::mono_font())
        .color(Color::from_rgba(1.0, 1.0, 1.0, 0.42 * fade)),
        iced::widget::pick_list(LibrarySort::ALL, Some(state.sort()), Message::SortChanged)
            .text_size(9.0)
            .font(crate::mono_font())
            .padding([4, 9])
            .style(move |theme: &Theme, status| sort_style(theme, status, fade))
            .menu_style(sort_menu_style),
        filter_tool(state, fade),
        iced::widget::text_input("Search your library", state.filter().search.as_str())
            .id(iced::widget::Id::new("library-search"))
            .size(12.0)
            .padding(Padding {
                top: 4.0,
                right: 10.0,
                bottom: 4.0,
                left: 10.0
            })
            .width(Length::Fixed(140.0))
            .on_input(Message::SearchChanged)
            .style(move |_: &Theme, _status| search_style(fade)),
    ]
    .spacing(12.0)
    .align_y(Alignment::Center);

    // `.topnav-gradient`: the wash that fades from the top edge into the art.
    // It is the first layer, so the row sits on top of it.
    let wash = container(Space::new().width(Length::Fill).height(Length::Fill))
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .style(move |_: &Theme| container::Style {
            background: Some(Background::Gradient(topnav_wash(fade, viewport.height))),
            ..container::Style::default()
        });

    // `Stack` measures its children against unbounded space, so every layer here
    // is given the exact row width instead of `Fill`; otherwise the tools
    // resolve to the far side of infinity and never appear.
    let inner = (viewport.width - edge * 2.0).max(0.0);
    let row = Stack::new()
        .push(
            container(
                row(items)
                    // `.topnav-items`: clamp(26px, 3.4vw, 58px) between items;
                    // the row's own 18px gap only separates this group from the
                    // shoulders, which are absolutely placed in the reference.
                    .spacing((viewport.width * 0.034).clamp(26.0, 58.0))
                    .align_y(Alignment::Center),
            )
            .width(Length::Fixed(inner))
            .height(Length::Fixed(76.0))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
        )
        // The tools sit 11px further right than the centred row: at 1536 the
        // reference's search field's ink ends at x=1489, ours at 1478.
        .push(
            iced::widget::float(
                container(tools)
                    .width(Length::Fixed(inner))
                    .height(Length::Fixed(76.0))
                    .align_x(Alignment::End)
                    .align_y(Alignment::Center),
            )
            .translate(move |_bounds, _viewport| iced::Vector::new(11.0, 0.0)),
        )
        .width(Length::Fixed(inner))
        .height(Length::Fixed(76.0));

    let bar = Stack::new().push(wash);
    // `#filter-panel`: 320px, 66px under the title bar, aligned to the same right
    // edge as the tools. Drawn only while it is open, so it cannot eat clicks.
    let bar = if state.filter_open() {
        bar.push(filter_panel(state, viewport, edge))
    } else {
        bar
    };
    let row = iced::widget::float(row)
        .translate(move |_bounds, _viewport| iced::Vector::new(0.0, -10.0 * (1.0 - slide)));
    let bar = bar
        .push(
            container(row)
                .width(Length::Fixed(viewport.width))
                .padding(Padding {
                    // `#app` carries `padding-top: var(--titlebar-h)`, so the nav
                    // row starts below the titlebar in the reference.
                    top: TITLEBAR_HEIGHT,
                    right: edge,
                    left: edge,
                    ..Padding::ZERO
                }),
        )
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height));

    container(bar)
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .into()
}

/// `#btn-filter-toggle`: the FILTER tool, with the badge that counts the active
/// controls.
fn filter_tool(state: &Silo, fade: f32) -> Element<'static, Message> {
    let active = state.filter().active();
    let mut label = row![
        text("FILTER")
            .size(9.0)
            .font(crate::mono_font())
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.66 * fade))
    ]
    .spacing(6.0)
    .align_y(Alignment::Center);
    if active > 0 {
        label = label.push(
            container(
                text(active.to_string())
                    .size(9.0)
                    .font(crate::mono_font())
                    .color(Color::WHITE),
            )
            .padding(Padding {
                top: 1.0,
                right: 4.0,
                bottom: 1.0,
                left: 4.0,
            })
            .style(|_: &Theme| container::Style {
                background: Some(Background::Color(live_accent())),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 7.0.into(),
                },
                ..container::Style::default()
            }),
        );
    }
    button(label)
        .height(Length::Fixed(26.0))
        .padding(Padding {
            top: 0.0,
            right: 9.0,
            bottom: 0.0,
            left: 9.0,
        })
        .on_press(Message::ToggleFilterPanel)
        .style(move |_theme: &Theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(Color::from_rgba(
                    1.0,
                    1.0,
                    1.0,
                    if hovered { 0.10 } else { 0.05 } * fade,
                ))),
                text_color: Color::WHITE,
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.16 * fade),
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..button::Style::default()
            }
        })
        .into()
}

/// `.topnav-search`: a plain 26px field on 7% white with a 20% hairline.
fn search_style(fade: f32) -> iced::widget::text_input::Style {
    iced::widget::text_input::Style {
        background: Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.07 * fade)),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.20 * fade),
            width: 1.0,
            radius: 4.0.into(),
        },
        icon: Color::from_rgba(1.0, 1.0, 1.0, 0.66 * fade),
        placeholder: Color::from_rgba(1.0, 1.0, 1.0, 0.40 * fade),
        value: Color::from_rgb(0.93, 0.93, 0.93),
        selection: Color::from_rgba(live_accent().r, live_accent().g, live_accent().b, 0.35),
    }
}

/// One chip in the panel: `.persona-segments button, .tag-filter`.
fn filter_chip(label: String, active: bool, message: Message) -> Element<'static, Message> {
    button(
        text(label)
            .size(9.0)
            .font(crate::ui_font(iced::font::Weight::Bold))
            .color(if active { accent_ink() } else { Color::WHITE }),
    )
    .padding(Padding {
        top: 4.0,
        right: 8.0,
        bottom: 4.0,
        left: 8.0,
    })
    .on_press(message)
    .style(move |_theme: &Theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        // `.filter-chip`: a red-tinted plate at rest, solid red and black ink
        // when it is the chosen one.
        let background = if active {
            FILTER_RED
        } else if hovered {
            Color::from_rgba(FILTER_RED.r, FILTER_RED.g, FILTER_RED.b, 0.9)
        } else {
            Color::from_rgba(FILTER_RED.r, FILTER_RED.g, FILTER_RED.b, 0.12)
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: if active { accent_ink() } else { Color::WHITE },
            border: Border {
                color: Color::from_rgba(FILTER_RED.r, FILTER_RED.g, FILTER_RED.b, 0.6),
                width: 1.0,
                radius: 5.0.into(),
            },
            ..button::Style::default()
        }
    })
    .into()
}

fn filter_panel(state: &Silo, viewport: iced::Size, edge: f32) -> Element<'_, Message> {
    let filter = state.filter();
    let group_label = |value: &'static str, count: Option<usize>| -> Element<'static, Message> {
        let mut line = row![
            text(value)
                .size(9.0)
                .font(crate::mono_font())
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.42))
        ];
        if let Some(count) = count {
            line = line.push(
                text(format!(" {count}"))
                    .size(9.0)
                    .font(crate::mono_font())
                    .color(live_accent()),
            );
        }
        line.spacing(4.0).into()
    };

    let segments = row(Installation::ALL
        .iter()
        .map(|choice| {
            filter_chip(
                choice.label().to_string(),
                filter.installation == *choice,
                Message::FilterInstallation(*choice),
            )
        })
        .collect::<Vec<_>>())
    .spacing(3.0);

    let tags: Vec<String> = state
        .categories()
        .into_iter()
        .filter_map(|category| match category {
            crate::categories::Category::Tag(name) => Some(name),
            _ => None,
        })
        .collect();
    let mut chip_rows: Vec<Element<'_, Message>> = Vec::new();
    if tags.is_empty() {
        chip_rows.push(
            text("NO TAGS IN YOUR LIBRARY")
                .size(9.0)
                .font(crate::mono_font())
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.35))
                .into(),
        );
    } else {
        // Three chips to a line: Iced does not wrap a row, so the lines are
        // built here with the reference's 6px gaps.
        for line in tags.chunks(3) {
            chip_rows.push(
                row(line
                    .iter()
                    .map(|tag| {
                        let active = filter.tags.contains(&tag.to_lowercase());
                        filter_chip(tag.clone(), active, Message::FilterTag(tag.clone()))
                    })
                    .collect::<Vec<_>>())
                .spacing(6.0)
                .into(),
            );
        }
    }

    let all_games = *state.category() == crate::categories::Category::AllGames;
    let hint = if all_games {
        "Multiple tags match ANY selected tag."
    } else {
        "Filters apply to ALL GAMES."
    };

    let header = row![
        text("FILTER")
            .size(10.0)
            .font(crate::mono_font())
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.70)),
        button(
            text("CLEAR ALL")
                .size(9.0)
                .font(crate::mono_font())
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.70)),
        )
        .padding(Padding {
            top: 4.0,
            right: 8.0,
            bottom: 4.0,
            left: 8.0,
        })
        .on_press(Message::ClearFilters)
        .style(|_theme: &Theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(Color::TRANSPARENT)),
                text_color: Color::WHITE,
                border: Border {
                    color: if hovered {
                        live_accent()
                    } else {
                        Color::from_rgba(1.0, 1.0, 1.0, 0.24)
                    },
                    width: 1.0,
                    radius: 2.0.into(),
                },
                ..button::Style::default()
            }
        }),
    ]
    .width(Length::Fill)
    .align_y(Alignment::Center)
    .spacing(8.0);

    // The reference's rhythm: 14px under the header, 8px under a group label
    // and 16px between groups. Iced does not collapse margins, so the gaps are
    // explicit spacers.
    let gap = |height: f32| -> Element<'static, Message> {
        Space::new()
            .width(Length::Fixed(0.0))
            .height(Length::Fixed(height))
            .into()
    };
    let content = container(
        iced::widget::column![
            header,
            gap(14.0),
            group_label("INSTALLATION", None),
            gap(8.0),
            segments,
            gap(16.0),
            group_label("TAGS", Some(filter.tags.len())),
            gap(8.0),
            iced::widget::column(chip_rows).spacing(6.0),
            gap(8.0),
            text(hint)
                .size(9.5)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.35)),
        ]
        .spacing(0.0),
    )
    .padding(Padding {
        top: 14.0,
        right: 16.0,
        bottom: 16.0,
        left: 13.0,
    });

    let panel = container(row![
        // The 3px accent edge the reference paints on the panel's left side.
        container(Space::new())
            .width(Length::Fixed(3.0))
            .height(Length::Fill)
            .style(|_: &Theme| container::Style {
                background: Some(Background::Color(FILTER_RED)),
                ..container::Style::default()
            }),
        content,
    ])
    .width(Length::Fixed(320.0))
    .height(Length::Shrink)
    .style(|_: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(
            0.039, 0.039, 0.047, 0.96,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.16),
            width: 1.0,
            radius: 6.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.7),
            offset: iced::Vector::new(0.0, 16.0),
            blur_radius: 44.0,
        },
        ..container::Style::default()
    });

    container(panel)
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .padding(Padding {
            top: TITLEBAR_HEIGHT + 66.0,
            right: edge,
            ..Padding::ZERO
        })
        .align_x(Alignment::End)
        .align_y(Alignment::Start)
        .into()
}

/// Which navigation item is the page on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavItem {
    Home,
    Stats,
    Import,
    Settings,
}

/// `.topnav-gradient`: `to bottom`, darkest at the very top, gone by 30vh,
/// under the reference's `mask-image` (full to 42% of the band, gone at 96%).
/// The two alpha ramps multiply, so the stops below are the product at each
/// break of either one. `Linear` holds only eight stops, so the 30vh band is
/// written as a fraction of the viewport, which the wash box spans.
fn topnav_wash(fade: f32, viewport_height: f32) -> Gradient {
    let to_linear = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    // Iced blends the quad in linear light and the reference blends its
    // gradient in sRGB, so the same alpha reads lighter here. Raise it to the
    // value that gives the reference's result on the bright art under the bar
    // (sRGB 88 over the wash colour 7): 0.52 becomes 0.74.
    let blended = |alpha: f32| {
        let bg = to_linear(88.0 / 255.0);
        let fg = to_linear(7.0 / 255.0);
        let out = to_linear((88.0 * (1.0 - alpha) + 7.0 * alpha) / 255.0);
        (bg - out) / (bg - fg)
    };
    let stop =
        |alpha: f32| Color::from_rgba(6.0 / 255.0, 7.0 / 255.0, 9.0 / 255.0, blended(alpha) * fade);
    let band = (viewport_height * 0.30).max(1.0) / viewport_height.max(1.0);
    // (band fraction, gradient alpha, mask alpha): CSS stops 0/26/52/74/88/100%
    // times the mask's 0..42% full, then linear to zero at 96%.
    let profile = [
        (0.0, 0.82, 1.0),
        (0.26, 0.52, 1.0),
        (0.42, 0.36, 1.0),
        (0.52, 0.26, (0.96 - 0.52) / 0.54),
        (0.74, 0.10, (0.96 - 0.74) / 0.54),
        // The CSS stop is 0.03; the tail is raised a little so its last
        // visible level (rounding) lands on the reference's edge row.
        (0.88, 0.05, (0.96 - 0.88) / 0.54),
        (0.96, 0.01, 0.0),
    ];
    let mut linear = iced::gradient::Linear::new(Radians(std::f32::consts::PI));
    for (t, gradient, mask) in profile {
        linear = linear.add_stop(band * t, stop(gradient * mask));
    }
    let linear = linear.add_stop(1.0, stop(0.0));
    Gradient::Linear(linear)
}

/// `.topnav-shoulder`: the supplied shoulder art, 34px, 16px clear of the icon
/// row. It exists only while a controller is connected.
fn shoulder(side: char, fade: f32) -> Element<'static, Message> {
    static LEFT: OnceLock<image::Handle> = OnceLock::new();
    static RIGHT: OnceLock<image::Handle> = OnceLock::new();
    let (cell, bytes) = if side == 'l' {
        (&LEFT, include_bytes!("../assets/icons/lb.png").as_slice())
    } else {
        (&RIGHT, include_bytes!("../assets/icons/rb.png").as_slice())
    };
    container(
        image(icon(cell, bytes))
            .width(Length::Fixed(34.0))
            .height(Length::Fixed(34.0))
            .opacity(fade),
    )
    .width(Length::Fixed(34.0))
    .height(Length::Fixed(34.0))
    .padding(if side == 'l' {
        Padding {
            right: 16.0,
            ..Padding::ZERO
        }
    } else {
        Padding {
            left: 16.0,
            ..Padding::ZERO
        }
    })
    .into()
}

/// `.topnav-tool`: the quiet 26px sort control.
fn sort_style(
    _theme: &Theme,
    status: iced::widget::pick_list::Status,
    fade: f32,
) -> iced::widget::pick_list::Style {
    let hovered = matches!(
        status,
        iced::widget::pick_list::Status::Hovered | iced::widget::pick_list::Status::Opened { .. }
    );
    iced::widget::pick_list::Style {
        text_color: if hovered {
            Color::from_rgba(1.0, 1.0, 1.0, fade)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.66 * fade)
        },
        placeholder_color: Color::from_rgba(1.0, 1.0, 1.0, 0.66 * fade),
        handle_color: Color::from_rgba(1.0, 1.0, 1.0, 0.66 * fade),
        background: Background::Color(if hovered {
            Color::from_rgba(1.0, 1.0, 1.0, 0.10 * fade)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.05 * fade)
        }),
        border: Border {
            color: if hovered {
                Color::from_rgba(1.0, 1.0, 1.0, 0.34 * fade)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.16 * fade)
            },
            width: 1.0,
            radius: 4.0.into(),
        },
    }
}

fn sort_menu_style(_theme: &Theme) -> iced::overlay::menu::Style {
    iced::overlay::menu::Style {
        shadow: Shadow::default(),
        text_color: Color::from_rgb(0.929, 0.929, 0.929),
        background: Background::Color(Color::from_rgb(0.0627, 0.0627, 0.0706)),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.16),
            width: 1.0,
            radius: 4.0.into(),
        },
        selected_text_color: Color::WHITE,
        selected_background: Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.10)),
    }
}

// ── Page screens ──────────────────────────────────────────────────────────────
// Ported from `#page-host .page-screen` in `src/renderer/style.css`: one flat
// panel per screen, with a fixed header (title, subtitle and any trailing
// control), exactly one scrolling body, and a footer bar. The panel sits below
// the navigation, is centred at no more than 1200px, and every size is the
// reference's 1080p value multiplied by `--ui-scale`.

/// `--page-surface`.
const PAGE_SURFACE: Color = Color::from_rgb(0.0392, 0.0392, 0.0431);
/// `--page-line`.
const PAGE_LINE: Color = Color::from_rgb(0.1176, 0.1216, 0.1490);
/// `--page-muted`.
/// `--text-muted` over the page surfaces: neutral white at 55% opacity
/// (tokens.css:100), as solid sRGB. It was opaque (138, 138, 156), which
/// put a blue bias on page text. 0.55 * 255 = 140; page text is drawn at
/// the page scale (0.86 to 1.0), where iced's glyph peaks run 4 below to
/// 4 above the nominal colour, so 141 centres the add-page lines on 140.
const PAGE_MUTED: Color = Color::from_rgb8(141, 141, 141);
/// The header's rule, a shade darker than the panel border.
const PAGE_HEAD_LINE: Color = Color::from_rgb(0.0902, 0.0941, 0.1137);
/// `.page-btn-ghost` text and border.
const PAGE_GHOST: Color = Color::from_rgb(0.9098, 0.9098, 0.9333);
const PAGE_GHOST_LINE: Color = Color::from_rgb(0.1647, 0.1686, 0.2);
/// `.page-seg` well, its hairline, the selected pill and its unselected text.
const PAGE_WELL: Color = Color::from_rgb(0.0627, 0.0627, 0.0745);
const PAGE_SEG_LINE: Color = Color::from_rgb(0.1373, 0.1412, 0.1725);
const PAGE_SEG_ACTIVE: Color = Color::from_rgb(0.1490, 0.1490, 0.1725);
const PAGE_SEG_TEXT: Color = Color::from_rgb(0.6118, 0.6118, 0.6431);
/// `.page-title` / `.page-close` colours.
const PAGE_TITLE_INK: Color = Color::from_rgb(0.9569, 0.9569, 0.9647);
/// `.add-game-panel .field-group label`: #EDEDF0.
const PAGE_LABEL_INK: Color = Color::from_rgb(0.9294, 0.9294, 0.9412);
const PAGE_CLOSE_INK: Color = Color::from_rgb(0.7882, 0.7882, 0.8118);

const PAGE_MAX_WIDTH: f32 = 1200.0;

/// `uiScale()` in `src/renderer/js/pagescroll.js`: one number scales every page
/// screen, clamped so a short or very tall window still reads.
fn ui_scale(_viewport: iced::Size) -> f32 {
    // `tokens.css` pins `--ui-scale: 1` at every window size, so page type and
    // control heights are the reference's own pixels.
    1.0
}

/// Everything one page screen needs: the title block, the optional trailing
/// control, the single scroll region, and the footer's two ends.
struct PageFrame<'a> {
    scale: f32,
    width: f32,
    title: &'a str,
    sub: &'a str,
    trailing: Option<Element<'a, Message>>,
    close: Option<Message>,
    body: Element<'a, Message>,
    footer_left: Element<'a, Message>,
    footer_right: Element<'a, Message>,
}

/// The viewport as the probe sees it, so a `PageFrame` can print the sizes
/// without carrying the window size through every page function.
static PROBE_W: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static PROBE_H: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A zero-size widget that prints the layout it is offered and the rectangle it
/// is drawn into. `SILO_PROBE=frame` gates the printing, so the tree is
/// unchanged in a normal run.
struct BoundsProbe(&'static str);

impl<Message, Theme, Renderer> iced::advanced::Widget<Message, Theme, Renderer> for BoundsProbe
where
    Renderer: iced::advanced::Renderer,
{
    fn size(&self) -> iced::Size<iced::Length> {
        iced::Size::new(iced::Length::Shrink, iced::Length::Shrink)
    }

    fn layout(
        &mut self,
        _tree: &mut iced::advanced::widget::Tree,
        _renderer: &Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        if std::env::var("SILO_PROBE").as_deref() == Ok("frame") {
            eprintln!("probe[{}] limits={:?}", self.0, limits.max());
        }
        // A 1×1 node: a zero-size widget is laid out but never drawn, and the
        // draw line is where the real bounds come from.
        iced::advanced::layout::Node::new(iced::Size::new(1.0, 1.0))
    }

    fn draw(
        &self,
        _tree: &iced::advanced::widget::Tree,
        _renderer: &mut Renderer,
        _theme: &Theme,
        _style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        _cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        if std::env::var("SILO_PROBE").as_deref() == Ok("frame") {
            eprintln!(
                "probe[{}] bounds={:?} position={:?} clip={:?}",
                self.0,
                layout.bounds(),
                layout.position(),
                viewport
            );
        }
    }
}

/// `SILO_PROBE=frame`: print the widths every page layout uses. Iced has no
/// post-layout hook, so the measured size comes from the capture; these are
/// the numbers the view hands to the layout.
fn frame_probe(title: &str, scale: f32, width: f32, pad: f32, viewport: iced::Size) {
    if std::env::var("SILO_PROBE").as_deref() != Ok("frame") {
        return;
    }
    let side = (viewport.width * 0.02).clamp(16.0, 32.0);
    eprintln!(
        "frame title={title:?} viewport={:?} ui_scale={scale} page_width={} area_inner={} panel_width={} pad={} body_width={}",
        viewport,
        (viewport.width - side * 2.0).min(PAGE_MAX_WIDTH),
        viewport.width - side * 2.0,
        width,
        pad,
        (width - pad * 2.0).max(0.0),
    );
}

impl<'a> PageFrame<'a> {
    fn into_element(self) -> Element<'a, Message> {
        let scale = self.scale;
        let viewport = iced::Size::new(
            f32::from_bits(PROBE_W.load(std::sync::atomic::Ordering::Relaxed)),
            f32::from_bits(PROBE_H.load(std::sync::atomic::Ordering::Relaxed)),
        );
        // `.page-head` and `.page-body` sizes are written at their 1080p
        // values and multiplied by `--ui-scale`, which reads 0.86 at 1536x864.
        // The Add game page draws at that scale so its heading lands on the
        // reference's ink box; the other pages still draw at 1.
        let add_frame = self.title == "Add game";
        let page_scale = if add_frame {
            (viewport.height / 1080.0)
                .min(viewport.width / 1920.0)
                .clamp(0.86, 1.2)
        } else {
            scale
        };
        let pad = 40.0 * page_scale;
        frame_probe(self.title, scale, self.width, pad, viewport);

        let mut head_line: Vec<Element<'a, Message>> = vec![
            iced::widget::column![
                text(self.title)
                    .size(30.0 * page_scale)
                    .font(crate::ui_font(iced::font::Weight::Bold))
                    .color(PAGE_TITLE_INK),
                text(self.sub).size(14.0 * page_scale).color(PAGE_MUTED),
            ]
            .spacing(4.0 * page_scale)
            .width(Length::Fill)
            .into(),
        ];
        if let Some(element) = self.trailing {
            head_line.push(element);
        }
        if let Some(message) = self.close {
            head_line.push(page_close(message, scale));
        }

        let head = container(
            row(head_line)
                .spacing(20.0 * page_scale)
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(Padding {
            // `.page-head`: 22px top, 14px bottom at the page's UI scale.
            // Iced's line box adds 5px of leading above the bold title, so
            // the Add game head starts 5px higher to put the title ink on
            // the reference's rows 163..187.
            top: if add_frame {
                22.0 * page_scale - 5.0
            } else {
                16.0 * scale
            },
            right: pad,
            bottom: if add_frame {
                14.0 * page_scale
            } else {
                8.0 * scale
            },
            left: pad,
        });

        // The scrollable takes the panel's inner width, so its rail sits on
        // the panel's right edge and not on the window's.
        let body = container(page_scroll(self.body, (self.width - pad * 2.0).max(0.0)))
            .width(Length::Fixed(self.width))
            .height(Length::Fill)
            .padding(Padding {
                // The settings body starts 13px under the rule (`.settings-body`
                // padding 6px plus the first row's own 10px), so its first title
                // lands at y=113 like the reference's.
                top: if self.title == "Settings" {
                    13.0 * scale
                } else if add_frame {
                    // `.page-body`: 16px top, 22px bottom at the page's UI scale.
                    // The left column opens with the reference's source pills,
                    // so the body starts at the reference's row 236.
                    16.0 * page_scale
                } else {
                    9.0 * scale
                },
                right: pad,
                bottom: if add_frame {
                    22.0 * page_scale
                } else {
                    4.0 * scale
                },
                left: pad,
            });

        let radius = 17.0 * scale;
        // `.settings-footer` overrides the shared `.page-foot` padding with
        // 16px 32px 32px 32px in reference pixels. The panel's lower edge cuts
        // the last 16px of that bottom padding, so the rule reads at row 761
        // and the buttons at 778..815. The statistics footer reads the same
        // rows, so it gets the same padding.
        let settings_foot = matches!(self.title, "Settings" | "Statistics" | "Add game");
        let foot = container(
            row![
                self.footer_left,
                Space::new().width(Length::Fill),
                self.footer_right
            ]
            .spacing(16.0 * scale)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(Padding {
            top: if settings_foot { 17.0 } else { 18.0 * scale },
            right: if settings_foot { 34.0 } else { pad },
            bottom: if settings_foot { 16.0 } else { 18.0 * scale },
            left: if settings_foot { 35.0 } else { pad },
        })
        .style(move |_: &Theme| container::Style {
            background: Some(Background::Color(Color::BLACK)),
            border: Border {
                color: PAGE_LINE,
                width: 1.0,
                radius: iced::border::Radius {
                    top_left: 0.0,
                    top_right: 0.0,
                    bottom_right: radius,
                    bottom_left: radius,
                },
            },
            ..container::Style::default()
        });

        container(
            iced::widget::column![
                iced::Element::new(BoundsProbe("panel")),
                head,
                page_rule(PAGE_HEAD_LINE),
                body,
                foot
            ]
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .width(Length::Fixed(self.width))
        .height(Length::Fill)
        .clip(true)
        .style(move |_: &Theme| container::Style {
            background: Some(Background::Color(PAGE_SURFACE)),
            border: Border {
                color: PAGE_LINE,
                width: 1.0,
                radius: (18.0 * scale).into(),
            },
            ..container::Style::default()
        })
        .into()
    }
}

/// The page body's scroll region. The reference hides the native bar and draws
/// its own 4px thumb (`js/pagescroll.js`); Iced's bar cannot be hidden, so the
/// rail is transparent and only the 4px scroller is drawn.
fn page_scroll<'a>(content: Element<'a, Message>, width: f32) -> Element<'a, Message> {
    let rail = iced::widget::scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: iced::widget::scrollable::Scroller {
            // The reference fades its thumb in while scrolling and shows nothing
            // at rest; Iced's bar cannot be hidden conditionally, so it stays
            // invisible rather than sitting over the content.
            background: Background::Color(Color::TRANSPARENT),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 2.0.into(),
            },
        },
    };

    iced::widget::scrollable(content)
        .id(iced::widget::Id::new(crate::scrollto::PAGE_SCROLL))
        .width(Length::Fixed(width))
        .height(Length::Fill)
        .style(
            move |_theme: &Theme, _status| iced::widget::scrollable::Style {
                container: container::Style::default(),
                vertical_rail: rail,
                horizontal_rail: rail,
                gap: None,
                auto_scroll: iced::widget::scrollable::AutoScroll {
                    background: Background::Color(Color::TRANSPARENT),
                    border: Border::default(),
                    shadow: Shadow::default(),
                    icon: Color::TRANSPARENT,
                },
            },
        )
        .into()
}

/// The executables a folder scan found: name over path, one button per row, so
/// picking one fills the draft.
fn scan_list(results: &[(String, String)], scale: f32) -> Element<'_, Message> {
    if results.is_empty() {
        return Space::new()
            .width(Length::Fill)
            .height(Length::Shrink)
            .into();
    }
    let mut rows = iced::widget::column![].spacing(4.0 * scale);
    for (index, (name, path)) in results.iter().enumerate() {
        rows = rows.push(
            iced::widget::button(
                iced::widget::column![
                    text(name.clone()).size(12.0 * scale).color(TEXT),
                    text(path.clone()).size(10.0 * scale).color(FAINT),
                ]
                .spacing(1.0),
            )
            .width(Length::Fill)
            .padding(Padding {
                top: 6.0 * scale,
                right: 10.0 * scale,
                bottom: 6.0 * scale,
                left: 10.0 * scale,
            })
            .on_press(Message::ScanPick(index))
            .style(|_theme: &Theme, status| {
                let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: Some(Background::Color(Color::from_rgb(0.055, 0.055, 0.062))),
                    text_color: TEXT,
                    border: Border {
                        color: Color::from_rgba(1.0, 1.0, 1.0, if hovered { 0.16 } else { 0.08 }),
                        width: 1.0,
                        radius: 6.0.into(),
                    },
                    ..button::Style::default()
                }
            }),
        );
    }
    iced::widget::scrollable(rows)
        .height(Length::Fixed(150.0 * scale))
        .width(Length::Fill)
        .into()
}

/// The save folders "Find on this PC" returned. Picking one fills the save
/// folder field; Clear empties the list and the button goes quiet with it.
fn save_list(found: &[(String, String)], scale: f32) -> Element<'_, Message> {
    if found.is_empty() {
        return Space::new()
            .width(Length::Fill)
            .height(Length::Shrink)
            .into();
    }
    let mut rows = iced::widget::column![].spacing(4.0 * scale);
    for (index, (name, path)) in found.iter().enumerate() {
        rows = rows.push(
            iced::widget::button(
                iced::widget::column![
                    text(name.clone()).size(12.0 * scale).color(TEXT),
                    text(path.clone()).size(10.0 * scale).color(FAINT),
                ]
                .spacing(1.0),
            )
            .width(Length::Fill)
            .padding(Padding {
                top: 6.0 * scale,
                right: 10.0 * scale,
                bottom: 6.0 * scale,
                left: 10.0 * scale,
            })
            .on_press(Message::FindPick(index))
            .style(|_theme: &Theme, status| {
                let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: Some(Background::Color(Color::from_rgb(0.055, 0.055, 0.062))),
                    text_color: TEXT,
                    border: Border {
                        color: Color::from_rgba(1.0, 1.0, 1.0, if hovered { 0.16 } else { 0.08 }),
                        width: 1.0,
                        radius: 6.0.into(),
                    },
                    ..button::Style::default()
                }
            }),
        );
    }
    iced::widget::scrollable(rows)
        .height(Length::Fixed(150.0 * scale))
        .width(Length::Fill)
        .into()
}

/// A one-pixel horizontal rule, for the seams the reference draws with a
/// `border-bottom` on one element only.
fn page_rule(color: Color) -> Element<'static, Message> {
    container(Space::new().width(Length::Fill).height(Length::Fixed(1.0)))
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(move |_: &Theme| container::Style {
            background: Some(Background::Color(color)),
            ..container::Style::default()
        })
        .into()
}

/// The page area around a panel: the navigation on top, then the panel in the
/// rest of the window, centred, with the gutter the reference uses
/// (`clamp(16px, 2vw, 32px)` at the sides and 32px at the bottom).
fn page_area<'a>(
    panel: Element<'a, Message>,
    viewport: iced::Size,
    scale: f32,
    width: f32,
) -> Element<'a, Message> {
    iced::widget::column![
        // The navigation is an overlay, so its row plus the window padding is
        // held here as empty space; the panel never moves under it. The extra
        // 17px makes the panel's top edge land on the measured y=141.
        Space::new()
            .width(Length::Fill)
            .height(Length::Fixed(141.0)),
        // The reference leaves 28px between the navigation's bottom edge and
        // the panel.
        // The panel is its own width and centred. As `Fill` it sat at the side
        // gutter, 137px left of the reference's edge.
        container(panel)
            .width(Length::Fixed(width))
            .height(Length::Fixed(
                (viewport.height - 141.0 * scale - 32.0).max(240.0),
            )),
    ]
    .padding(Padding {
        bottom: 32.0,
        ..Padding::ZERO
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Alignment::Center)
    .into()
}

/// `.page-btn`: 44px tall, 18px of side padding, a 10px radius and 13px semibold.
/// `primary` is the accent fill; otherwise the ghost outline.
fn page_button(
    scale: f32,
    label: &str,
    primary: bool,
    message: Message,
) -> Element<'static, Message> {
    page_button_opt(scale, label, primary, Some(message))
}

/// The width a page panel gets: the window less its gutter, capped at 1200px.
fn page_width(viewport: iced::Size) -> f32 {
    let side = (viewport.width * 0.02).clamp(16.0, 32.0);
    (viewport.width - side * 2.0).min(PAGE_MAX_WIDTH)
}

/// A page button that can also be drawn inert, for an action that is not
/// currently available.
fn page_button_opt(
    scale: f32,
    label: &str,
    primary: bool,
    message: Option<Message>,
) -> Element<'static, Message> {
    let label = label.to_string();
    let button = button(
        text(label)
            .size(13.0 * scale)
            .font(crate::ui_font(iced::font::Weight::Semibold))
            .color(if primary { accent_ink() } else { PAGE_GHOST }),
    )
    .height(Length::Fixed(44.0 * scale))
    .padding(Padding {
        right: 18.0 * scale,
        left: 18.0 * scale,
        ..Padding::ZERO
    });
    let button = match message {
        Some(message) => button.on_press(message),
        None => button,
    };
    button
        .style(move |_theme: &Theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(if primary {
                    live_accent()
                } else if hovered {
                    Color::from_rgb(0.0627, 0.0627, 0.0784)
                } else {
                    Color::TRANSPARENT
                })),
                text_color: if primary { accent_ink() } else { PAGE_GHOST },
                border: Border {
                    color: if primary {
                        live_accent()
                    } else {
                        PAGE_GHOST_LINE
                    },
                    width: 1.0,
                    radius: (10.0 * scale).into(),
                },
                shadow: Shadow::default(),
                snap: false,
            }
        })
        .into()
}

/// `.page-btn` at the page's own UI scale, for the Settings footer: the
/// reference's `uiScale()` reads 0.86 at 1536x864, so its Back and Save changes
/// buttons are 38px tall with a 82px minimum width. `fixed_width` carries that
/// minimum for Back; Save changes takes the width its label needs.
fn settings_footer_button(
    scale: f32,
    label: &str,
    primary: bool,
    message: Option<Message>,
    fixed_width: Option<f32>,
    chevron: bool,
) -> Element<'static, Message> {
    let label = text(label.to_string())
        .size(13.0 * scale)
        .font(crate::ui_font(iced::font::Weight::Semibold))
        .color(if primary { accent_ink() } else { PAGE_GHOST });
    let content: Element<'static, Message> = if chevron {
        row![back_chevron(scale), label]
            .spacing(8.0 * scale)
            .align_y(Alignment::Center)
            .into()
    } else {
        label.into()
    };
    // Iced lays a button's child at the top of its padded box; the reference
    // centres the label and chevron in the 38px height.
    let button = button(
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
    )
    .height(Length::Fixed(44.0 * scale))
    .padding(Padding {
        // The label runs 4px wider in Iced's face than in the reference's, so
        // two pixels a side take Save changes from 105 to its 109px box.
        right: 18.0 * scale + 2.0,
        left: 18.0 * scale + 2.0,
        ..Padding::ZERO
    });
    let button = match fixed_width {
        Some(width) => button.width(Length::Fixed(width)),
        None => button,
    };
    let button = match message {
        Some(message) => button.on_press(message),
        None => button,
    };
    button
        .style(move |_theme: &Theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(if primary {
                    live_accent()
                } else if hovered {
                    Color::from_rgb(0.0627, 0.0627, 0.0784)
                } else {
                    Color::TRANSPARENT
                })),
                text_color: if primary { accent_ink() } else { PAGE_GHOST },
                border: Border {
                    color: if primary {
                        live_accent()
                    } else {
                        PAGE_GHOST_LINE
                    },
                    width: 1.0,
                    radius: (10.0 * scale).into(),
                },
                shadow: Shadow::default(),
                snap: false,
            }
        })
        .into()
}

/// The reference draws its Back control as a 16px SVG chevron
/// (`<path d="M10 3 5 8l5 5" />`, 1.6px round stroke) beside the word, not as a
/// text glyph, so the angle and weight hold at every scale. This draws the same
/// three points on the same 16-unit grid.
fn back_chevron(scale: f32) -> Element<'static, Message> {
    iced::widget::canvas::Canvas::new(BackChevron { scale })
        .width(Length::Fixed(16.0 * scale))
        .height(Length::Fixed(16.0 * scale))
        .into()
}

struct BackChevron {
    scale: f32,
}

impl<Message> iced::widget::canvas::Program<Message> for BackChevron {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: iced::Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        let mut frame = iced::widget::canvas::Frame::new(renderer, bounds.size());
        let [start, elbow, end] = chevron_points(bounds.width, bounds.height);
        let path = iced::widget::canvas::Path::new(|builder| {
            builder.move_to(start);
            builder.line_to(elbow);
            builder.line_to(end);
        });
        frame.stroke(
            &path,
            iced::widget::canvas::Stroke {
                width: 1.6 * self.scale,
                ..iced::widget::canvas::Stroke::default().with_color(PAGE_GHOST)
            },
        );
        vec![frame.into_geometry()]
    }
}

/// The reference's chevron on a 16-unit grid: `M10 3 L5 8 L10 13`, scaled to the
/// given box. Kept separate from the drawing so the geometry can be tested
/// without a window.
fn chevron_points(width: f32, height: f32) -> [iced::Point; 3] {
    let x = |unit: f32| width * unit / 16.0;
    let y = |unit: f32| height * unit / 16.0;
    [
        iced::Point::new(x(10.0), y(3.0)),
        iced::Point::new(x(5.0), y(8.0)),
        iced::Point::new(x(10.0), y(13.0)),
    ]
}

/// `.page-seg`: one segmented control. Each item is a label, whether it is the
/// selected one, and the message it sends.
fn seg_control(scale: f32, items: Vec<(&str, bool, Message)>) -> Element<'static, Message> {
    let buttons = items
        .into_iter()
        .map(|(label, active, message)| {
            let label = label.to_string();
            button(
                text(label)
                    .size(13.0 * scale)
                    .font(crate::ui_font(iced::font::Weight::Semibold))
                    .color(if active {
                        Color::from_rgb(0.9686, 0.9686, 0.9725)
                    } else {
                        PAGE_SEG_TEXT
                    }),
            )
            .height(Length::Fill)
            .padding(Padding {
                right: 14.0 * scale,
                left: 14.0 * scale,
                ..Padding::ZERO
            })
            .on_press(message)
            .style(move |_theme: &Theme, status| {
                let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: Some(Background::Color(if active {
                        PAGE_SEG_ACTIVE
                    } else if hovered {
                        Color::from_rgba(1.0, 1.0, 1.0, 0.04)
                    } else {
                        Color::TRANSPARENT
                    })),
                    text_color: if active {
                        Color::from_rgb(0.9686, 0.9686, 0.9725)
                    } else {
                        PAGE_SEG_TEXT
                    },
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: (7.0 * scale).into(),
                    },
                    shadow: Shadow::default(),
                    snap: false,
                }
            })
            .into()
        })
        .collect::<Vec<Element<'static, Message>>>();

    container(row(buttons).spacing(2.0).height(Length::Fill))
        .height(Length::Fixed(36.0 * scale))
        .padding(3.0)
        .style(move |_: &Theme| container::Style {
            background: Some(Background::Color(PAGE_WELL)),
            border: Border {
                color: PAGE_SEG_LINE,
                width: 1.0,
                radius: (9.0 * scale).into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// `.page-close`: a 32px circle in the header's right corner.
fn page_close(message: Message, scale: f32) -> Element<'static, Message> {
    button(text("✕").size(13.0 * scale).color(PAGE_CLOSE_INK))
        .width(Length::Fixed(32.0 * scale))
        .height(Length::Fixed(32.0 * scale))
        .padding(0)
        .on_press(message)
        .style(move |_theme: &Theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(if hovered {
                    Color::from_rgb(0.1176, 0.1176, 0.1333)
                } else {
                    Color::from_rgb(0.0784, 0.0784, 0.0902)
                })),
                text_color: PAGE_CLOSE_INK,
                border: Border {
                    color: PAGE_GHOST_LINE,
                    width: 1.0,
                    radius: (16.0 * scale).into(),
                },
                shadow: Shadow::default(),
                snap: false,
            }
        })
        .into()
}

/// `.page-pad-hint`: a keyboard chip and its verb, shown only while a controller
/// is connected.
fn pad_hint(scale: f32, key: &'static str, verb: &'static str) -> Element<'static, Message> {
    let chip = container(
        text(key)
            .size(9.0 * scale)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.72)),
    )
    .height(Length::Fixed(16.0 * scale))
    .padding(Padding {
        right: 4.0 * scale,
        left: 4.0 * scale,
        ..Padding::ZERO
    })
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(move |_: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.09))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: (4.0 * scale).into(),
        },
        ..container::Style::default()
    });

    row![
        chip,
        text(verb)
            .size(12.0 * scale)
            .font(crate::ui_font(iced::font::Weight::Medium))
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.46))
    ]
    .spacing(6.0 * scale)
    .align_y(Alignment::Center)
    .into()
}

/// A one-line status in the page's footer or body.
fn page_status<'a>(line: String, color: Color, scale: f32) -> Element<'a, Message> {
    text(line).size(12.0 * scale).color(color).into()
}

// ── Statistics ────────────────────────────────────────────────────────────────
// Ported from `src/renderer/js/stats.js` and the `.stats-*` rules in
// `src/renderer/style.css`: four summary cards, a playtime chart, a sessions
// chart, the most-played ranking, and the per-game list/detail view with the
// recent sessions.

/// The reference's plotted height inside the statistics panel's viewport. Its
/// stylesheet asks for 170px, but the measured drawing in the reference capture
/// is 150px tall (baseline 465 under a plot top of 315); 170 leaves the second
/// chart's axis under the footer at 1536x864, so the drawn height is used.
/// One height for every range, so a week and a month lay out identically.
const PLOT_HEIGHT: f32 = 140.0;

// ── Add game ────────────────────────────────────────────────────────
// The reference's `page-import` screen and `.add-game-panel`: the same shell as
// Statistics and Settings, with its `.ag-grid` split — the fields the library
// stores on the left, and the `Logo` / `Background wallpaper` asset slots on the
// right, each opening the artwork picker (`src/renderer/js/modals.js`).

fn add_page(state: &Silo, viewport: iced::Size, scale: f32) -> Element<'_, Message> {
    let Some(draft) = state.add_draft() else {
        return page_area(no_panel_body(scale), viewport, scale, page_width(viewport));
    };

    // `pagescroll.js` `uiScale()`: the page screens scale with the window,
    // 0.86 at 1536x864.
    let foot = (viewport.height / 1080.0)
        .min(viewport.width / 1920.0)
        .clamp(0.86, 1.2);

    // `.ag-sources`: the two source pills above the grid. The grid sits 15px
    // under them so the side column keeps the rows the previous pass set.
    let sources = row![
        add_pill(
            "Browse for .exe",
            PillIcon::Browse,
            Message::AddBrowseExe,
            foot
        ),
        add_pill(
            "Scan folder",
            PillIcon::Folder,
            Message::AddScanFolder,
            foot
        ),
    ]
    .spacing(10.0 * foot + 2.0)
    .align_y(Alignment::Center);

    // `.ag-col`: the reference's fields in their order, each `.field-group`
    // with its label 6px * scale above the control and 16px * scale before the
    // next group. The label line inset and the shorter label gap put the label
    // ink 6px * scale over the control.
    let label_gap = 6.0 * foot - 2.0;
    let group_gap = 16.0 * foot - 0.6;

    let game_name = iced::widget::column![
        left_label("Game name", None, foot),
        add_input(
            "add-name",
            "e.g. Red Dead Redemption 2",
            &draft.name,
            Message::AddCommit,
            |value| Message::EditField(EditField::Name, value),
            foot,
        ),
    ]
    .spacing(label_gap);

    let executable = iced::widget::column![
        left_label("Executable", None, foot),
        row![
            add_input(
                "add-exe",
                "Path to .exe",
                &draft.exe_path,
                Message::AddCommit,
                |value| Message::EditField(EditField::Executable, value),
                foot,
            ),
            side_action_button("Browse", Message::AddBrowseExe, foot),
        ]
        .spacing(10.0 * foot + 2.0)
        .align_y(Alignment::Center),
    ]
    .spacing(label_gap);

    let launch_target = iced::widget::column![
        left_label("Launch target", None, foot),
        iced::widget::column![
            add_segmented(draft.launch_target, foot),
            // `.page-hint`: 12px * scale muted, 6px * scale under the control.
            text("when the exe is a launcher")
                .size(12.0 * foot)
                .color(PAGE_MUTED),
        ]
        .spacing(6.0 * foot + 2.0),
    ]
    .spacing(label_gap);

    let save_folder = iced::widget::column![
        left_label("Save folder", Some("optional"), foot),
        row![
            add_input(
                "add-save",
                "Path to save files",
                &draft.save_path,
                Message::AddCommit,
                |value| Message::EditField(EditField::SaveFolder, value),
                foot,
            ),
            // The reference browses for the save folder here; the shell has no
            // save-folder browser yet, so the button is drawn inert.
            side_action_button("Browse", None::<Message>, foot),
        ]
        .spacing(10.0 * foot + 2.0)
        .align_y(Alignment::Center),
        container(
            iced::widget::column![
                text(
                    "An auto-detected save path shows here once the game is launched. \
                     If the library came from another PC, use Find on this PC."
                )
                .size(12.0 * foot)
                .color(PAGE_MUTED),
                // `.ag-hint-actions`: 10px * scale under the hint, 8px * scale
                // apart; the hint block starts 6px * scale + 3px under the input.
                container(
                    row![
                        add_small_button("Find on this PC", Some(Message::AddFindPc), false, foot),
                        add_small_button(
                            "Clear",
                            (!state.find_results().is_empty()).then_some(Message::FindClear),
                            true,
                            foot,
                        ),
                    ]
                    .spacing(8.0 * foot + 1.0)
                    .align_y(Alignment::Center),
                )
                .padding(Padding {
                    top: 10.0 * foot - 4.0,
                    ..Padding::ZERO
                }),
            ]
            .spacing(6.0 * foot + 1.0),
        )
        .padding(Padding {
            top: 5.0,
            ..Padding::ZERO
        }),
    ]
    .spacing(label_gap);

    let tags = iced::widget::column![
        left_label("Tags", Some("comma-separated"), foot),
        add_input(
            "add-tags",
            "e.g. RPG, Indie, Favorites",
            &draft.tags,
            Message::AddCommit,
            |value| Message::EditField(EditField::Tags, value),
            foot,
        ),
    ]
    .spacing(label_gap);

    // The scan and save lists only take a row when they hold results.
    let mut fields = iced::widget::column![game_name, executable].spacing(group_gap);
    if !state.scan_results().is_empty() {
        fields = fields.push(scan_list(state.scan_results(), scale));
    }
    fields = fields.push(launch_target).push(save_folder);
    if !state.find_results().is_empty() {
        fields = fields.push(save_list(state.find_results(), scale));
    }
    fields = fields.push(tags);
    let left: Element<'_, Message> = fields.width(Length::Fill).into();

    // `.ag-grid`: the fields on the left and the reference's 320px * scale
    // side column on the right, 36px * scale away.
    let side = add_side_column(draft, foot);

    // The picker takes the body while it is open: the reference's Change button
    // opens the platform's own file browser for its slot, then asks the GIF
    // question when an animated logo comes back.
    let body: Element<'_, Message> = if state.art_picker().is_open() {
        artwork_picker(state.art_picker(), scale)
    } else {
        iced::widget::column![
            sources,
            row![left, side]
                // `.ag-grid` gap 36px * scale, plus 0.4px so the left column
                // ends on x 1026 and the divider reads on x 1057.
                .spacing(36.0 * foot + 0.4)
                .align_y(Alignment::Start),
        ]
        .spacing(14.9)
        .width(Length::Fill)
        .into()
    };

    let panel = PageFrame {
        scale,
        width: page_width(viewport),
        title: "Add game",
        sub: "Add it by hand, or let SILO find it.",
        trailing: None,
        close: Some(Message::AddCancel),
        body,
        footer_left: Space::new()
            .width(Length::Shrink)
            .height(Length::Shrink)
            .into(),
        footer_right: {
            // `.page-foot-actions`: the 0.86-scaled ghost Cancel and primary
            // Save, both at the 82px minimum width, rows 778..815.
            row![
                settings_footer_button(
                    foot,
                    "Cancel",
                    false,
                    Some(Message::AddCancel),
                    Some(96.0 * foot),
                    false
                ),
                settings_footer_button(
                    foot,
                    "Save",
                    true,
                    (!draft.saving).then_some(Message::AddCommit),
                    Some(96.0 * foot),
                    false
                ),
            ]
            .spacing(10.0 * foot)
            .align_y(Alignment::Center)
            .into()
        },
    };

    page_area(panel.into_element(), viewport, scale, page_width(viewport))
}

/// `.ag-pill`: the source buttons above the form: 36px * scale tall, a pill
/// radius, 14px * scale of side padding, a 14px * scale line icon 8px * scale
/// before the label, 13px * scale semibold #F0F0F2 on a #2A2B33 line.
fn add_pill(label: &str, icon: PillIcon, message: Message, foot: f32) -> Element<'static, Message> {
    button(
        container(
            row![
                pill_icon(icon, foot),
                text(label.to_string())
                    .size(13.0 * foot)
                    .font(crate::ui_font(iced::font::Weight::Semibold))
                    .color(Color::from_rgb(240.0 / 255.0, 240.0 / 255.0, 242.0 / 255.0)),
            ]
            .spacing(8.0 * foot)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(36.0 * foot))
    .padding(Padding {
        left: 14.0 * foot,
        right: 14.0 * foot,
        ..Padding::ZERO
    })
    .on_press(message)
    .style(move |_theme: &Theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if hovered {
                Color::from_rgb(16.0 / 255.0, 16.0 / 255.0, 20.0 / 255.0)
            } else {
                Color::TRANSPARENT
            })),
            text_color: Color::from_rgb(240.0 / 255.0, 240.0 / 255.0, 242.0 / 255.0),
            border: Border {
                color: if hovered {
                    Color::from_rgb(59.0 / 255.0, 60.0 / 255.0, 70.0 / 255.0)
                } else {
                    Color::from_rgb(42.0 / 255.0, 43.0 / 255.0, 51.0 / 255.0)
                },
                width: 1.0,
                radius: (18.0 * foot).into(),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    })
    .into()
}

/// The two source icons, drawn on the reference's 24-unit grid
/// (`<path d="M4 4h16v16H4z" /><path d="M9 9h6v6H9z" />` and
/// `<path d="M3 7h6l2 2h10v10H3z" />`, 1.6 stroke).
#[derive(Debug, Clone, Copy)]
enum PillIcon {
    Browse,
    Folder,
}

fn pill_icon(icon: PillIcon, foot: f32) -> Element<'static, Message> {
    iced::widget::canvas::Canvas::new(PillGlyph { icon })
        .width(Length::Fixed(14.0 * foot))
        .height(Length::Fixed(14.0 * foot))
        .into()
}

struct PillGlyph {
    icon: PillIcon,
}

impl<Message> iced::widget::canvas::Program<Message> for PillGlyph {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: iced::Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        let mut frame = iced::widget::canvas::Frame::new(renderer, bounds.size());
        let u = bounds.width / 24.0;
        let pt = |x: f32, y: f32| iced::Point::new(x * u, y * u);
        let path = iced::widget::canvas::Path::new(|builder| match self.icon {
            PillIcon::Browse => {
                let outer = [pt(4.0, 4.0), pt(20.0, 4.0), pt(20.0, 20.0), pt(4.0, 20.0)];
                builder.move_to(outer[0]);
                for point in outer.iter().skip(1) {
                    builder.line_to(*point);
                }
                builder.line_to(outer[0]);
                let inner = [pt(9.0, 9.0), pt(15.0, 9.0), pt(15.0, 15.0), pt(9.0, 15.0)];
                builder.move_to(inner[0]);
                for point in inner.iter().skip(1) {
                    builder.line_to(*point);
                }
                builder.line_to(inner[0]);
            }
            PillIcon::Folder => {
                let folder = [
                    pt(3.0, 7.0),
                    pt(9.0, 7.0),
                    pt(11.0, 9.0),
                    pt(21.0, 9.0),
                    pt(21.0, 19.0),
                    pt(3.0, 19.0),
                ];
                builder.move_to(folder[0]);
                for point in folder.iter().skip(1) {
                    builder.line_to(*point);
                }
                builder.line_to(folder[0]);
            }
        });
        frame.stroke(
            &path,
            iced::widget::canvas::Stroke {
                width: 1.6 * u,
                ..iced::widget::canvas::Stroke::default().with_color(Color::from_rgb(
                    240.0 / 255.0,
                    240.0 / 255.0,
                    242.0 / 255.0,
                ))
            },
        );
        vec![frame.into_geometry()]
    }
}

/// `.add-game-panel input[type="text"]`: 42px * scale tall, #050507 fill, a
/// 1px #23242C line, 10px * scale radius, 14px * scale text, 12px * scale of
/// side padding; while focused the line turns accent and a 2px 28% accent halo
/// sits outside the box (`src/renderer/style.css` 7988-7993). The fill, the
/// line and the halo are drawn by `FieldRing`; the input draws only its text.
fn add_input<'a>(
    id: &'static str,
    placeholder: &'a str,
    value: &'a str,
    submit: Message,
    to_message: impl Fn(String) -> Message + 'a,
    foot: f32,
) -> Element<'a, Message> {
    let input: Element<'a, Message> = iced::widget::text_input(placeholder, value)
        .id(iced::widget::Id::new(id))
        .size(14.0 * foot)
        .padding(Padding {
            top: 11.0,
            bottom: 9.0,
            // 12px * scale, plus 2px so the text starts on the reference's x.
            left: 12.0 * foot + 2.0,
            right: 12.0 * foot + 2.0,
        })
        .on_input(to_message)
        .on_submit(submit)
        .style(add_input_style(foot))
        .into();
    iced::Element::new(FieldRing {
        child: input,
        look: FieldLook {
            body: true,
            fill: FIELD_FILL,
            line: FIELD_LINE,
            radius: 10.0 * foot,
            halo_alpha: FIELD_HALO_ALPHA,
        },
    })
}

/// The reference's field ring. The field keeps its #050507 fill under a 1px
/// line: #23242C at rest, accent with a 2px 28% accent halo outside it while
/// focused. iced's own `text_input` line is an anti-aliased stroke on the
/// fractional layout box, which mixes the line and the halo on the same rows,
/// so this wrapper paints the fill, the line and the halo as quads on the
/// snapped logical pixel box (the reference browser snaps the same way) and
/// lets the input draw only its text on top.
struct FieldRing<'a, Message> {
    child: Element<'a, Message>,
    look: FieldLook,
}

/// What a [`FieldRing`] paints around its input.
struct FieldLook {
    /// Whether the wrapper paints the fill and the 1px line behind the child.
    /// `add_input` needs it because its input is transparent; the online-art
    /// search input draws its own (`page_input_style`).
    body: bool,
    fill: Color,
    line: Color,
    radius: f32,
    halo_alpha: f32,
}

/// `#online-art-search:focus` (style.css:5442): `color-mix(in srgb, var(--accent)
/// 45%, transparent)` over the card body. iced blends alpha in linear light,
/// so 45% reads true at about 0.2.
const SEARCH_HALO_ALPHA: f32 = 0.2;

/// `#050507`, the field fill.
const FIELD_FILL: Color = Color::from_rgb(5.0 / 255.0, 5.0 / 255.0, 7.0 / 255.0);
/// `#23242C`, the resting line.
const FIELD_LINE: Color = Color::from_rgb(35.0 / 255.0, 36.0 / 255.0, 44.0 / 255.0);
/// `color-mix(in srgb, var(--accent) 28%, transparent)` over the panel reads
/// (25,60,74) for the reference accent (66,191,240). iced blends alpha in
/// linear light, where 28% reads too strong, so the halo uses 0.12: the outer
/// halo row then reads (21,63,79) in the 1536x864 capture.
const FIELD_HALO_ALPHA: f32 = 0.12;
/// The paragraph type the text input's focus state is stored with.
type FieldParagraph = <iced::Renderer as iced::advanced::text::Renderer>::Paragraph;

impl<Message> iced::advanced::Widget<Message, Theme, iced::Renderer> for FieldRing<'_, Message> {
    fn size(&self) -> iced::Size<iced::Length> {
        self.child.as_widget().size()
    }

    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.child)]
    }

    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        tree.diff_children(std::slice::from_ref(&self.child));
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.child
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.child
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &iced::Rectangle,
    ) {
        self.child.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> iced::advanced::mouse::Interaction {
        self.child.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let bounds = layout.bounds();
        let left = bounds.x.round();
        let top = bounds.y.round();
        let right = (bounds.x + bounds.width).round();
        let bottom = (bounds.y + bounds.height).round();
        let focused = tree.children.first().is_some_and(|child| {
            child
                .state
                .downcast_ref::<iced::widget::text_input::State<FieldParagraph>>()
                .is_focused()
        });
        let radius = self.look.radius;
        let accent = live_accent();
        if focused {
            let halo = iced::advanced::renderer::Quad {
                bounds: iced::Rectangle::new(
                    iced::Point::new(left - 2.0, top - 2.0),
                    iced::Size::new(right - left + 4.0, bottom - top + 4.0),
                ),
                border: Border {
                    radius: (radius + 2.0).into(),
                    ..Border::default()
                },
                ..iced::advanced::renderer::Quad::default()
            };
            renderer.fill_quad(
                halo,
                Background::Color(Color::from_rgba(
                    accent.r,
                    accent.g,
                    accent.b,
                    self.look.halo_alpha,
                )),
            );
        }
        if self.look.body {
            let field = iced::advanced::renderer::Quad {
                bounds: iced::Rectangle::new(
                    iced::Point::new(left, top),
                    iced::Size::new(right - left, bottom - top),
                ),
                border: Border {
                    color: if focused { accent } else { self.look.line },
                    width: 1.0,
                    radius: radius.into(),
                },
                ..iced::advanced::renderer::Quad::default()
            };
            renderer.fill_quad(field, Background::Color(self.look.fill));
        }
        self.child.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
}

fn add_input_style(
    foot: f32,
) -> impl Fn(&Theme, iced::widget::text_input::Status) -> iced::widget::text_input::Style {
    move |_theme: &Theme, _status| iced::widget::text_input::Style {
        // `FieldRing` paints the fill and the line behind the input.
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: (10.0 * foot).into(),
        },
        icon: PAGE_MUTED,
        placeholder: Color::from_rgb(110.0 / 255.0, 110.0 / 255.0, 120.0 / 255.0),
        value: PAGE_LABEL_INK,
        selection: Color::from_rgba(live_accent().r, live_accent().g, live_accent().b, 0.35),
    }
}

/// `.segmented`: the 36px * scale launch-target control: 3px pad, 2px gaps,
/// #101013 on a #23242C line, 9px * scale radius; the active button is
/// #26262C with #F7F7F8 text, the idle ones #9C9CA4.
fn add_segmented(selected: LaunchTargetChoice, foot: f32) -> Element<'static, Message> {
    let buttons: Vec<Element<'static, Message>> = LaunchTargetChoice::ALL
        .iter()
        .map(|choice| {
            let active = *choice == selected;
            let ink = if active {
                Color::from_rgb(247.0 / 255.0, 247.0 / 255.0, 248.0 / 255.0)
            } else {
                Color::from_rgb(156.0 / 255.0, 156.0 / 255.0, 164.0 / 255.0)
            };
            button(
                container(
                    text(choice.label().to_string())
                        .size(13.0 * foot)
                        .font(crate::ui_font(iced::font::Weight::Semibold))
                        .color(ink),
                )
                .height(Length::Fill)
                .align_y(Alignment::Center),
            )
            .height(Length::Fill)
            .padding(Padding {
                left: 16.0 * foot,
                right: 16.0 * foot,
                ..Padding::ZERO
            })
            .on_press(Message::AddLaunchTarget(*choice))
            .style(move |_theme: &Theme, _status| button::Style {
                background: if active {
                    Some(Background::Color(Color::from_rgb(
                        38.0 / 255.0,
                        38.0 / 255.0,
                        44.0 / 255.0,
                    )))
                } else {
                    None
                },
                text_color: ink,
                border: Border {
                    radius: (7.0 * foot).into(),
                    ..Border::default()
                },
                shadow: Shadow::default(),
                snap: false,
            })
            .into()
        })
        .collect();
    container(row(buttons).spacing(2.0).align_y(Alignment::Center))
        .height(Length::Fixed(36.0 * foot))
        .padding(4)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgb(
                16.0 / 255.0,
                16.0 / 255.0,
                19.0 / 255.0,
            ))),
            border: Border {
                color: Color::from_rgb(35.0 / 255.0, 36.0 / 255.0, 44.0 / 255.0),
                width: 1.0,
                radius: (9.0 * foot).into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// `.ag-hint-actions button`: 34px * scale tall, 14px * scale of side padding,
/// a 9px * scale radius, #101013 on a #23242C line, 13px * scale semibold, with
/// the reference's #F87171 ink for Clear.
fn add_small_button(
    label: &str,
    message: Option<Message>,
    danger: bool,
    foot: f32,
) -> Element<'static, Message> {
    let ink = if danger {
        Color::from_rgb(248.0 / 255.0, 113.0 / 255.0, 113.0 / 255.0)
    } else {
        PAGE_LABEL_INK
    };
    let button = button(
        container(
            text(label.to_string())
                .size(13.0 * foot)
                .font(crate::ui_font(iced::font::Weight::Semibold))
                .color(ink),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(34.0 * foot - 0.8))
    .padding(Padding {
        // 14px * scale, plus 1px a side so Find on this PC keeps its 106px box.
        left: 14.0 * foot + 1.0,
        right: 14.0 * foot + 1.0,
        ..Padding::ZERO
    });
    let button = match message {
        Some(message) => button.on_press(message),
        None => button,
    };
    button
        .style(move |_theme: &Theme, _status| button::Style {
            background: Some(Background::Color(Color::from_rgb(
                16.0 / 255.0,
                16.0 / 255.0,
                19.0 / 255.0,
            ))),
            text_color: ink,
            border: Border {
                color: Color::from_rgb(35.0 / 255.0, 36.0 / 255.0, 44.0 / 255.0),
                width: 1.0,
                radius: (9.0 * foot).into(),
            },
            shadow: Shadow::default(),
            snap: false,
        })
        .into()
}

/// `.title-preview` at the page's UI scale: the card is 169px * scale tall and
/// fills the side column, with a #23242C border, a 10px * scale radius and a
/// #121216 fill. The title sits at the bottom left, 18px in and 14px up at that
/// scale, or the chosen logo fills the card.
fn add_preview(draft: &EditDraft, foot: f32) -> Element<'_, Message> {
    let title = if draft.name.trim().is_empty() {
        "Game Title".to_string()
    } else {
        draft.name.clone()
    };
    let face: Element<'_, Message> = match draft.logo_pick.as_deref() {
        Some(path) => iced::widget::image(iced::widget::image::Handle::from_path(path))
            .width(Length::Fill)
            .height(Length::Fill)
            .content_fit(ContentFit::Contain)
            .into(),
        None => container(
            text(title)
                .size(24.0 * foot)
                .font(crate::ui_font(iced::font::Weight::Bold))
                .color(Color::from_rgb(0.957, 0.957, 0.965)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Start)
        .align_y(Alignment::End)
        .padding(Padding {
            right: 18.0 * foot,
            // 14px * scale, less 2px because Iced's line box sits the bold
            // base line that much higher than the reference's.
            bottom: 14.0 * foot - 2.0,
            left: 18.0 * foot,
            ..Padding::ZERO
        })
        .into(),
    };

    container(face)
        .width(Length::Fill)
        .height(Length::Fixed(169.0 * foot))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgb(
                18.0 / 255.0,
                18.0 / 255.0,
                22.0 / 255.0,
            ))),
            border: Border {
                color: Color::from_rgb(35.0 / 255.0, 36.0 / 255.0, 44.0 / 255.0),
                width: 1.0,
                radius: (10.0 * foot).into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// `.ag-col-side`: the reference's 320px * scale side column with its 1px
/// `--page-line` divider, 36px * scale of left padding, and the Preview card,
/// Title style row and Logo / Background wallpaper pickers stacked 16px * scale
/// apart.
fn add_side_column(draft: &EditDraft, foot: f32) -> Element<'_, Message> {
    // `.field-group`: the label sits 6px * scale above its control, and the
    // next group follows 16px * scale below. Iced's label line box runs about
    // 1px taller than the reference's, so the Preview gap is 1px tighter and
    // the group carries that 1px back below the card; every later row then
    // lands on the reference's rows and the card keeps its 301..446 box.
    let preview = container(
        iced::widget::column![field_label("Preview", None, foot), add_preview(draft, foot),]
            .spacing(6.0 * foot - 1.0),
    )
    .padding(Padding {
        bottom: 1.0,
        ..Padding::ZERO
    });
    let title = iced::widget::column![
        field_label("Title style", Some("optional"), foot),
        side_title_row(foot),
    ]
    .spacing(6.0 * foot);
    let logo = iced::widget::column![
        field_label("Logo", Some("transparent PNG"), foot),
        side_asset_picker(Role::Logo, draft.logo_pick.as_deref(), foot),
    ]
    .spacing(6.0 * foot);
    let wallpaper = iced::widget::column![
        field_label("Background wallpaper", Some("optional"), foot),
        side_asset_picker(Role::Wallpaper, draft.wallpaper_pick.as_deref(), foot),
    ]
    .spacing(6.0 * foot);

    let line = container(Space::new().width(Length::Fill).height(Length::Fill))
        .width(Length::Fixed(1.0))
        .height(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(PAGE_LINE)),
            ..container::Style::default()
        });

    // The reference at 0.86: divider x 1057 rows 282..705, Preview label ink
    // 284..294, card 302..446, Title style label 463..475, its row 481..516,
    // Logo label 534..545, its picker 551..591, Background wallpaper label
    // 609..620, its picker 626..667.
    container(
        row![
            line,
            container(
                // `.field-group` margin 16px * scale, 0.6px less per gap for
                // Iced's taller label line box.
                iced::widget::column![preview, title, logo, wallpaper].spacing(16.0 * foot - 0.6),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                // 36px * scale, plus the 1.4px the divider moves left so its
                // anti-aliased 1px line reads on the reference's x 1057.
                left: 36.0 * foot + 1.4,
                ..Padding::ZERO
            })
        ]
        .width(Length::Fixed(320.0 * foot + 1.4))
        .height(Length::Fixed(424.0)),
    )
    .into()
}

/// The left column's `.field-group label`: the shared label, 2px lower in its
/// line box so its ink sits on the reference row.
fn left_label(main: &str, optional: Option<&str>, foot: f32) -> Element<'static, Message> {
    container(field_label(main, optional, foot))
        .padding(Padding {
            top: 2.0,
            ..Padding::ZERO
        })
        .into()
}

/// `.field-group label`: 14px * scale semibold #EDEDF0, with an optional
/// 12px * scale muted suffix.
fn field_label(main: &str, optional: Option<&str>, foot: f32) -> Element<'static, Message> {
    let main = text(main.to_string())
        .size(14.0 * foot)
        .font(crate::ui_font(iced::font::Weight::Semibold))
        .color(PAGE_LABEL_INK);
    match optional {
        Some(optional) => row![
            main,
            text(optional.to_string())
                .size(12.0 * foot)
                .color(PAGE_MUTED)
        ]
        .spacing(6.0 * foot + 3.0)
        .align_y(Alignment::Center)
        .into(),
        None => main.into(),
    }
}

/// The side column's fields: `#050507` with a 1px `#23242C` line and a
/// 10px * scale radius.
fn side_field_style(foot: f32) -> impl Fn(&Theme) -> container::Style {
    move |_theme: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgb(
            5.0 / 255.0,
            5.0 / 255.0,
            7.0 / 255.0,
        ))),
        border: Border {
            color: Color::from_rgb(35.0 / 255.0, 36.0 / 255.0, 44.0 / 255.0),
            width: 1.0,
            radius: (10.0 * foot).into(),
        },
        ..container::Style::default()
    }
}

/// `.ag-title-row`: the Default font select, the 42px * scale white colour
/// swatch and the mono hex box on one row, in the reference's default state.
fn side_title_row(foot: f32) -> Element<'static, Message> {
    let height = 42.0 * foot;
    let font = container(text("Default font").size(14.0 * foot).color(PAGE_LABEL_INK))
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .align_y(Alignment::Center)
        .padding(Padding {
            left: 12.0 * foot,
            right: 12.0 * foot,
            ..Padding::ZERO
        })
        .style(side_field_style(foot));

    let swatch = container(
        container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::WHITE)),
                border: Border {
                    radius: (7.0 * foot).into(),
                    ..Border::default()
                },
                ..container::Style::default()
            }),
    )
    .width(Length::Fixed(42.0 * foot))
    .height(Length::Fixed(height))
    .padding(3)
    .style(side_field_style(foot));

    let hex = container(
        text("#ffffff")
            .size(12.0 * foot)
            .font(crate::mono_font())
            .color(PAGE_LABEL_INK),
    )
    .width(Length::Fixed(92.0 * foot))
    .height(Length::Fixed(height))
    .align_y(Alignment::Center)
    .padding(Padding {
        left: 10.0 * foot,
        right: 10.0 * foot,
        ..Padding::ZERO
    })
    .style(side_field_style(foot));

    row![font, swatch, hex]
        .spacing(8.0 * foot)
        .align_y(Alignment::Center)
        .into()
}

/// `.asset-picker`: the 48px * scale tile for the role and its Search online
/// and Change buttons, 10px * scale and 8px * scale apart. Both buttons carry
/// the field group's own slot, as the reference's four buttons do.
fn side_asset_picker(
    role: Role,
    pick: Option<&std::path::Path>,
    foot: f32,
) -> Element<'_, Message> {
    let size = 48.0 * foot;
    let tile: Element<'_, Message> = match pick {
        Some(path) => container(
            iced::widget::image(iced::widget::image::Handle::from_path(path))
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(ContentFit::Contain),
        )
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .padding(6)
        .style(side_field_style(foot))
        .into(),
        None => Stack::new()
            .push(
                container(Space::new().width(Length::Fill).height(Length::Fill))
                    .width(Length::Fixed(size))
                    .height(Length::Fixed(size))
                    .style(move |_theme: &Theme| container::Style {
                        background: Some(Background::Color(Color::from_rgb(
                            5.0 / 255.0,
                            5.0 / 255.0,
                            7.0 / 255.0,
                        ))),
                        border: Border {
                            radius: (10.0 * foot).into(),
                            ..Border::default()
                        },
                        ..container::Style::default()
                    }),
            )
            .push(dashed_tile(size, 10.0 * foot))
            .push(
                container(text("+").size(20.0 * foot).color(PAGE_MUTED))
                    .width(Length::Fixed(size))
                    .height(Length::Fixed(size))
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Center),
            )
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .into(),
    };

    row![
        tile,
        row![
            side_action_button("Search online", Message::OpenOnlineArt(role), foot),
            side_action_button("Change", Message::OpenArtPicker(role), foot),
        ]
        .spacing(8.0 * foot),
    ]
    .spacing(10.0 * foot)
    .align_y(Alignment::Center)
    .into()
}

/// `.asset-actions button`: 36px * scale tall, 14px * scale of side padding,
/// a 9px * scale radius, `#101013` on a `#23242C` line, 13px * scale semibold.
fn side_action_button(
    label: &str,
    message: impl Into<Option<Message>>,
    foot: f32,
) -> Element<'static, Message> {
    let button = button(
        container(
            text(label.to_string())
                .size(13.0 * foot)
                .font(crate::ui_font(iced::font::Weight::Semibold))
                .color(PAGE_LABEL_INK),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(36.0 * foot))
    .padding(Padding {
        // 14px * scale, plus 0.75px a side so Search online and Change keep
        // the reference's 100px and 68px boxes.
        left: 14.0 * foot + 0.75,
        right: 14.0 * foot + 0.75,
        ..Padding::ZERO
    });
    let button = match message.into() {
        Some(message) => button.on_press(message),
        None => button,
    };
    button
        .style(move |_theme: &Theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(if hovered {
                    Color::from_rgb(21.0 / 255.0, 21.0 / 255.0, 26.0 / 255.0)
                } else {
                    Color::from_rgb(16.0 / 255.0, 16.0 / 255.0, 19.0 / 255.0)
                })),
                text_color: PAGE_LABEL_INK,
                border: Border {
                    color: if hovered {
                        Color::from_rgb(59.0 / 255.0, 60.0 / 255.0, 70.0 / 255.0)
                    } else {
                        Color::from_rgb(35.0 / 255.0, 36.0 / 255.0, 44.0 / 255.0)
                    },
                    width: 1.0,
                    radius: (9.0 * foot).into(),
                },
                shadow: Shadow::default(),
                snap: false,
            }
        })
        .into()
}

/// The dashed `#3A3A40` outline of an empty asset tile: a 1px border with 3px
/// dashes, like the reference's `border: 1px dashed`, following the rounded
/// corners.
fn dashed_tile(size: f32, radius: f32) -> Element<'static, Message> {
    iced::widget::canvas::Canvas::new(DashedTile { size, radius })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

struct DashedTile {
    size: f32,
    radius: f32,
}

impl<Message> iced::widget::canvas::Program<Message> for DashedTile {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: iced::Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        let mut frame = iced::widget::canvas::Frame::new(renderer, bounds.size());
        let r = self.radius.min((self.size - 1.0) / 2.0);
        let far = self.size - 0.5;
        let near = 0.5;
        let quarter = std::f32::consts::FRAC_PI_2;
        let mut outline: Vec<iced::Point> = Vec::new();
        let arc = |outline: &mut Vec<iced::Point>, cx: f32, cy: f32, from: f32, to: f32| {
            let steps = 6;
            for i in 0..=steps {
                let a = from + (to - from) * i as f32 / steps as f32;
                outline.push(iced::Point::new(cx + r * a.cos(), cy + r * a.sin()));
            }
        };
        outline.push(iced::Point::new(near + r, near));
        outline.push(iced::Point::new(far - r, near));
        arc(&mut outline, far - r, near + r, -quarter, 0.0);
        outline.push(iced::Point::new(far, far - r));
        arc(&mut outline, far - r, far - r, 0.0, quarter);
        outline.push(iced::Point::new(near + r, far));
        arc(&mut outline, near + r, far - r, quarter, 2.0 * quarter);
        outline.push(iced::Point::new(near, near + r));
        arc(
            &mut outline,
            near + r,
            near + r,
            2.0 * quarter,
            3.0 * quarter,
        );

        // Walk the outline and draw a 3px dash every 6px, like CSS `dashed`.
        let dash = 3.0;
        let period = 6.0;
        let mut dashes: Vec<(iced::Point, iced::Point)> = Vec::new();
        let mut travelled = 0.0;
        let mut open: Option<iced::Point> = None;
        for pair in outline.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let len = ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
            if len <= f32::EPSILON {
                continue;
            }
            let at =
                |t: f32| iced::Point::new(a.x + (b.x - a.x) * t / len, a.y + (b.y - a.y) * t / len);
            let mut t = 0.0;
            while t < len {
                let phase = (travelled + t) % period;
                if phase < dash {
                    let start = open.take().unwrap_or_else(|| at(t));
                    let step = (dash - phase).min(len - t);
                    if t + step >= len {
                        open = Some(start);
                    } else {
                        dashes.push((start, at(t + step)));
                    }
                    t += step;
                } else {
                    t += (period - phase).min(len - t);
                }
            }
            travelled += len;
        }
        if let (Some(start), Some(last)) = (open, outline.last()) {
            dashes.push((start, *last));
        }
        let path = iced::widget::canvas::Path::new(|builder| {
            for (a, b) in &dashes {
                builder.move_to(*a);
                builder.line_to(*b);
            }
        });
        frame.stroke(
            &path,
            iced::widget::canvas::Stroke {
                width: 1.0,
                ..iced::widget::canvas::Stroke::default().with_color(Color::from_rgb(
                    58.0 / 255.0,
                    58.0 / 255.0,
                    64.0 / 255.0,
                ))
            },
        );
        vec![frame.into_geometry()]
    }
}

/// The open picker: the platform file browser is open for the button's slot,
/// and an animated logo asks its play policy. The reference has no role
/// dialog before the browser.
fn artwork_picker(picker: &ArtPicker, scale: f32) -> Element<'_, Message> {
    match picker.step {
        Step::GifPolicy => iced::widget::column![
            text("Animated logo").size(14.0 * scale).color(TEXT),
            text("This logo is a GIF. Should it play once or keep looping?")
                .size(11.0 * scale)
                .color(FAINT),
            row![
                button(text("Play once").size(12.0 * scale).color(accent_ink()))
                    .padding([6, 14])
                    .on_press(Message::ArtGifPolicy(GifPolicy::PlayOnce))
                    .style(move |_theme: &Theme, status| dock_style(true, status, accent_ink())),
                button(
                    text("Loop indefinitely")
                        .size(12.0 * scale)
                        .color(accent_ink())
                )
                .padding([6, 14])
                .on_press(Message::ArtGifPolicy(GifPolicy::Loop))
                .style(move |_theme: &Theme, status| dock_style(true, status, accent_ink())),
                button(text("Cancel").size(11.0 * scale).color(TEXT))
                    .padding([6, 10])
                    .on_press(Message::ArtPickerCancel)
                    .style(move |_theme: &Theme, status| dock_style(false, status, TEXT)),
            ]
            .spacing(8.0 * scale),
        ]
        .spacing(8.0 * scale)
        .into(),
        Step::Browsing => iced::widget::column![
            text("Choosing a file…").size(14.0 * scale).color(TEXT),
            button(text("Cancel").size(11.0 * scale).color(TEXT))
                .padding([4, 10])
                .on_press(Message::ArtPickerCancel)
                .style(move |_theme: &Theme, status| dock_style(false, status, TEXT)),
        ]
        .spacing(8.0 * scale)
        .into(),
        Step::Closed => Space::new()
            .width(Length::Shrink)
            .height(Length::Shrink)
            .into(),
    }
}

/// The Add game panel when its draft is missing, so the shell still draws.
fn no_panel_body(scale: f32) -> Element<'static, Message> {
    let panel = PageFrame {
        scale,
        width: 640.0,
        title: "Add game",
        sub: "Add it by hand, or let SILO find it.",
        trailing: None,
        close: Some(Message::AddCancel),
        body: text("No game is being added.")
            .size(12.0 * scale)
            .color(MUTED)
            .into(),
        footer_left: Space::new()
            .width(Length::Shrink)
            .height(Length::Shrink)
            .into(),
        footer_right: page_button(scale, "Cancel", false, Message::AddCancel),
    };
    panel.into_element()
}

fn stats_page(state: &Silo, viewport: iced::Size, scale: f32) -> Element<'_, Message> {
    let stats = state.stats();

    // `#stats-view-toggle`: the two views are one segmented control in the
    // header, not a tab strip inside the body.
    let segmented = seg_control(
        scale,
        vec![
            (
                StatsView::Overall.label(),
                stats.view == StatsView::Overall,
                Message::Stats(StatsMessage::View(StatsView::Overall)),
            ),
            (
                StatsView::Games.label(),
                stats.view == StatsView::Games,
                Message::Stats(StatsMessage::View(StatsView::Games)),
            ),
        ],
    );

    let mut body_rows: Vec<Element<'_, Message>> = Vec::new();
    if stats.loading {
        body_rows.push(page_status(
            "Reading session history…".to_string(),
            MUTED,
            scale,
        ));
    }
    if let Some(error) = &stats.error {
        body_rows.push(page_status(error.clone(), live_accent(), scale));
    }
    body_rows.push(match stats.view {
        StatsView::Overall => stats_overall(state, scale),
        StatsView::Games => stats_games(state, scale),
    });

    // `.page-pad-hint` exists only while a controller is connected.
    let hint: Element<'_, Message> = if state.controller().is_some() {
        pad_hint(scale, "R-stick", "Scroll")
    } else {
        Space::new()
            .width(Length::Shrink)
            .height(Length::Shrink)
            .into()
    };

    // `.page-foot` is `justify-content: space-between`, so with only the pad
    // hint and Back in it: no controller hides the hint and Back sits at the
    // left edge; with a controller the hint takes the left and Back the right.
    // Back is the 0.86-scaled ghost button, 82x38 with its chevron.
    let foot = (viewport.height / 1080.0)
        .min(viewport.width / 1920.0)
        .clamp(0.86, 1.2);
    let back = settings_footer_button(
        foot,
        "Back",
        false,
        Some(Message::Action(crate::action::UiAction::Back)),
        Some(96.0 * foot),
        true,
    );
    let empty: Element<'_, Message> = Space::new()
        .width(Length::Shrink)
        .height(Length::Shrink)
        .into();
    let (footer_left, footer_right): (Element<'_, Message>, Element<'_, Message>) =
        if state.controller().is_some() {
            (hint, back)
        } else {
            (back, empty)
        };
    let panel = PageFrame {
        scale,
        width: page_width(viewport),
        title: "Statistics",
        sub: "Session history and playtime, tracked locally. History begins from this \
              version onward.",
        trailing: Some(segmented),
        close: None,
        body: iced::widget::column(body_rows)
            .spacing(14.0 * scale)
            .width(Length::Fill)
            .into(),
        footer_left,
        footer_right,
    };

    page_area(panel.into_element(), viewport, scale, page_width(viewport))
}

/// `.stats-cards`: equal columns, no boxes and no fills, separated by one
/// `--page-line` rule. `--page-stat` 30px at weight 700 over a sentence-case
/// `--page-stat-label`.
fn stat_cards(cards: Vec<(&'static str, String)>, scale: f32) -> Element<'static, Message> {
    let mut items: Vec<Element<'static, Message>> = Vec::new();
    for (index, (label, value)) in cards.into_iter().enumerate() {
        if index > 0 {
            items.push(page_rule_vertical(PAGE_LINE));
        }
        items.push(
            container(
                iced::widget::column![
                    text(value)
                        .size(30.0 * scale)
                        .font(crate::ui_font(iced::font::Weight::Bold))
                        .color(PAGE_TITLE_INK),
                    text(label)
                        .size(13.0 * scale)
                        .font(crate::ui_font(iced::font::Weight::Medium))
                        .color(PAGE_MUTED),
                ]
                .spacing(4.0 * scale),
            )
            .width(Length::FillPortion(1))
            .padding(Padding {
                right: 22.0 * scale,
                left: if index == 0 { 0.0 } else { 22.0 * scale },
                ..Padding::ZERO
            })
            .into(),
        );
    }

    row(items)
        .width(Length::Fill)
        .align_y(Alignment::Start)
        .into()
}

/// A one-pixel vertical rule, for the columns the reference separates with a
/// `border-left`.
fn page_rule_vertical(color: Color) -> Element<'static, Message> {
    container(Space::new().width(Length::Fixed(1.0)).height(Length::Fill))
        .width(Length::Fixed(1.0))
        .height(Length::Fill)
        .style(move |_: &Theme| container::Style {
            background: Some(Background::Color(color)),
            ..container::Style::default()
        })
        .into()
}

fn stats_overall(state: &Silo, scale: f32) -> Element<'_, Message> {
    let games = state.games();
    let stats = state.stats();

    let total_minutes = games.iter().map(|game| game.playtime_minutes).sum::<u32>();
    let total_sessions = games.iter().map(|game| game.session_count).sum::<u32>();
    let played = games.iter().filter(|game| game.session_count > 0).count();

    let cards = stat_cards(
        vec![
            ("Total playtime", crate::stats::compact_time(total_minutes)),
            ("Total sessions", total_sessions.to_string()),
            ("Games played", played.to_string()),
            ("Days active", stats.active_days().to_string()),
        ],
        scale,
    );

    iced::widget::column![
        cards,
        stats_chart(state, ChartKind::Playtime, None, scale),
        stats_chart(state, ChartKind::Sessions, None, scale),
        stats_ranked(state),
    ]
    .spacing(12)
    .width(Length::Fill)
    .into()
}

/// One chart section: its title, the WEEK/MONTH toggle, and the reference's
/// trend line over the chosen range (`renderTrendLine`).
fn stats_chart<'a>(
    state: &'a Silo,
    kind: ChartKind,
    game_id: Option<&str>,
    scale: f32,
) -> Element<'a, Message> {
    let stats = state.stats();
    let range = match kind {
        ChartKind::Playtime => stats.playtime_range,
        ChartKind::Sessions => stats.sessions_range,
    };
    let buckets = stats.buckets(game_id, range);
    let sessions_metric = kind == ChartKind::Sessions;

    let title = if sessions_metric {
        "Sessions per day"
    } else {
        "Playtime per day"
    };

    let range_button = |label: &'static str, value: StatsRange| {
        let active = range == value;
        button(
            text(label)
                .size(12.0 * scale)
                .font(crate::ui_font(iced::font::Weight::Semibold))
                .color(if active {
                    Color::from_rgb(0.9686, 0.9686, 0.9725)
                } else {
                    Color::from_rgb(0.6118, 0.6118, 0.6431)
                }),
        )
        .height(Length::Fill)
        .padding(Padding {
            right: 10.0 * scale,
            left: 10.0 * scale,
            ..Padding::ZERO
        })
        .on_press(Message::Stats(StatsMessage::Range(kind, value)))
        .style(move |_theme: &Theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            // The reference keeps the active pill and only brightens the other
            // button's text on hover.
            button::Style {
                background: Some(Background::Color(if active {
                    Color::from_rgb(0.1490, 0.1490, 0.1725)
                } else {
                    Color::TRANSPARENT
                })),
                text_color: if active || hovered {
                    Color::from_rgb(0.9686, 0.9686, 0.9725)
                } else {
                    Color::from_rgb(0.6118, 0.6118, 0.6431)
                },
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: (6.0 * scale).into(),
                },
                shadow: Shadow::default(),
                snap: false,
            }
        })
    };

    // `#page-host #stats-modal .stats-chart-head .sp-range`: a 30px well.
    let toggle = container(
        row![
            range_button(StatsRange::Week.label(), StatsRange::Week),
            range_button(StatsRange::Month.label(), StatsRange::Month),
        ]
        .spacing(2.0)
        .height(Length::Fill),
    )
    .height(Length::Fixed(30.0 * scale))
    .padding(2.0)
    .style(move |_: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgb(0.0627, 0.0627, 0.0745))),
        border: Border {
            color: Color::from_rgb(0.1373, 0.1412, 0.1725),
            width: 1.0,
            radius: (8.0 * scale).into(),
        },
        ..container::Style::default()
    });

    let head = row![
        text(title)
            .size(17.0 * scale)
            .font(crate::ui_font(iced::font::Weight::Semibold))
            .color(Color::from_rgb(0.9294, 0.9294, 0.9412)),
        Space::new().width(Length::Fill),
        toggle,
    ]
    .spacing(16.0 * scale)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let values: Vec<f32> = buckets
        .iter()
        .map(|bucket| {
            if sessions_metric {
                bucket.count as f32
            } else {
                bucket.minutes as f32
            }
        })
        .collect();
    // `hasAny` is about the whole history, not this range: a game that has
    // played before but not this week gets the range hint instead.
    let has_any = stats
        .sessions
        .iter()
        .any(|row| game_id.is_none_or(|id| row.game_id == id));

    let plot: Element<'a, Message> = if !values.iter().any(|value| *value > 0.0) {
        let hint = if has_any {
            if sessions_metric {
                "No sessions in this range yet."
            } else {
                "No playtime in this range yet."
            }
        } else if sessions_metric {
            "No sessions tracked yet."
        } else {
            "No playtime tracked yet."
        };
        container(
            iced::widget::column![
                text(hint)
                    .size(12.0 * scale)
                    .color(Color::from_rgba(1.0, 1.0, 1.0, 0.45)),
                text("Launch a game - history appears after your first session.")
                    .size(10.0 * scale)
                    .color(Color::from_rgba(1.0, 1.0, 1.0, 0.28)),
            ]
            .spacing(6.0)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(PLOT_HEIGHT * scale))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
    } else {
        let first = buckets.first().map(|bucket| axis_day_title(bucket.day));
        let last = buckets.last().map(|bucket| axis_day_title(bucket.day));
        let label = |value: Option<String>| {
            text(value.unwrap_or_default())
                .size(11.0 * scale)
                .font(crate::mono_font())
                .color(Color::from_rgb(0.5451, 0.5451, 0.5765))
        };
        iced::widget::column![
            iced::widget::canvas::Canvas::new(TrendLine { values, scale })
                .width(Length::Fill)
                .height(Length::Fixed(PLOT_HEIGHT * scale)),
            row![label(first), Space::new().width(Length::Fill), label(last),]
                .width(Length::Fill)
                .height(Length::Fixed(13.0 * scale)),
        ]
        .spacing(6.0 * scale)
        .width(Length::Fill)
        .into()
    };

    iced::widget::column![head, plot]
        .spacing(8.0 * scale)
        .width(Length::Fill)
        .into()
}

/// The reference's list rows are one line with `text-overflow: ellipsis`; Iced
/// wraps instead, so the name is cut to the same shape here.
fn ellipsize(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    let mut cut: String = value.chars().take(max_chars.saturating_sub(1)).collect();
    cut.push('\u{2026}');
    cut
}

/// `fmtDayTitle` as the axis prints it: "MON 7 DEC".
fn axis_day_title(day: chrono::NaiveDate) -> String {
    crate::stats::day_title(day).replace(',', "").to_uppercase()
}

/// The reference's `.sp-trend`: a baseline, an area fading from the line to the
/// baseline, a 2.4px line and the end dot.
struct TrendLine {
    values: Vec<f32>,
    scale: f32,
}

/// `renderTrendLine`'s plot maths: 8px of side padding, 18px of headroom, a
/// baseline 16px above the box and a domain 12% above the peak so a busy day
/// does not flatten the rest.
fn trend_points(values: &[f32], width: f32, height: f32, scale: f32) -> (Vec<iced::Point>, f32) {
    if values.is_empty() {
        return (Vec::new(), 0.0);
    }
    let pad_x = 8.0 * scale;
    let top = 18.0 * scale;
    let bottom = (height - 16.0 * scale).max(top);
    let span = (width - pad_x * 2.0).max(1.0);
    let peak = values.iter().copied().fold(0.0f32, f32::max);
    let max_val = if peak > 0.0 { peak * 1.12 } else { 1.0 };
    let count = values.len();
    let x = |index: usize| {
        if count == 1 {
            pad_x + span / 2.0
        } else {
            pad_x + span * index as f32 / (count - 1) as f32
        }
    };
    let y = |value: f32| {
        if value > 0.0 {
            top + (1.0 - (value / max_val).min(1.0)) * (bottom - top)
        } else {
            bottom
        }
    };
    let points = values
        .iter()
        .enumerate()
        .map(|(index, value)| iced::Point::new(x(index), y(*value)))
        .collect();
    (points, bottom)
}

impl<Message> iced::widget::canvas::Program<Message> for TrendLine {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: iced::Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        let mut frame = iced::widget::canvas::Frame::new(renderer, bounds.size());
        let (points, baseline) =
            trend_points(&self.values, bounds.width, bounds.height, self.scale);
        let Some(last) = points.last().copied() else {
            return vec![frame.into_geometry()];
        };
        let pad_x = 8.0 * self.scale;

        // The area under the line, fading out towards the baseline.
        let area = iced::widget::canvas::Path::new(|builder| {
            builder.move_to(iced::Point::new(points[0].x, baseline));
            for point in &points {
                builder.line_to(*point);
            }
            builder.line_to(iced::Point::new(last.x, baseline));
            builder.close();
        });
        // Top to bottom: opaque near the line, gone at the baseline.
        // `.sp-area`: the accent at 10% under the line, gone at the baseline.
        // Canvas gradients take absolute points.
        let gradient = iced::widget::canvas::gradient::Linear::new(
            iced::Point::new(0.0, 0.0),
            iced::Point::new(0.0, bounds.height),
        )
        .add_stop(
            0.0,
            Color::from_rgba(live_accent().r, live_accent().g, live_accent().b, 0.10),
        )
        .add_stop(
            1.0,
            Color::from_rgba(live_accent().r, live_accent().g, live_accent().b, 0.0),
        );
        frame.fill(&area, gradient);

        // `.sp-base`.
        frame.fill_rectangle(
            iced::Point::new(pad_x, baseline - 0.5 * self.scale),
            iced::Size::new((bounds.width - pad_x * 2.0).max(0.0), self.scale),
            Color::from_rgba(1.0, 1.0, 1.0, 0.30),
        );

        // `.sp-line`: 2.4px, round caps and joins.
        let line = iced::widget::canvas::Path::new(|builder| {
            builder.move_to(points[0]);
            for point in points.iter().skip(1) {
                builder.line_to(*point);
            }
        });
        frame.stroke(
            &line,
            iced::widget::canvas::Stroke {
                width: 2.4 * self.scale,
                ..iced::widget::canvas::Stroke::default()
                    .with_color(live_accent())
                    .with_line_cap(iced::widget::canvas::LineCap::Round)
                    .with_line_join(iced::widget::canvas::LineJoin::Round)
            },
        );

        // `.sp-end-dot`: #f4fff8 with a #0d0d16 ring.
        let dot = iced::widget::canvas::Path::circle(last, 3.0 * self.scale);
        frame.fill(&dot, Color::from_rgb(0.9569, 1.0, 0.9725));
        frame.stroke(
            &dot,
            iced::widget::canvas::Stroke {
                width: 1.4 * self.scale,
                ..iced::widget::canvas::Stroke::default()
                    .with_color(Color::from_rgb(0.0510, 0.0510, 0.0863))
            },
        );

        vec![frame.into_geometry()]
    }
}

/// The Most Played ranking: position, name, a proportional track and the
/// tracked time (`#page-host #stats-modal .rank-row`).
fn stats_ranked(state: &Silo) -> Element<'_, Message> {
    let mut ranked: Vec<&Game> = state
        .games()
        .iter()
        .filter(|game| game.playtime_minutes > 0)
        .collect();
    ranked.sort_by_key(|game| std::cmp::Reverse(game.playtime_minutes));
    ranked.truncate(8);

    let head = text("Most played")
        .size(17.0)
        .font(crate::ui_font(iced::font::Weight::Semibold))
        .color(Color::from_rgb(0.9294, 0.9294, 0.9412));

    if ranked.is_empty() {
        return iced::widget::column![
            head,
            text("No playtime yet - launch a game to get started.")
                .size(12)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.45)),
        ]
        .spacing(10)
        .width(Length::Fill)
        .into();
    }

    let max = ranked
        .first()
        .map(|game| game.playtime_minutes)
        .unwrap_or(1)
        .max(1);

    let rows = ranked
        .iter()
        .enumerate()
        .map(|(index, game)| {
            let percent =
                ((game.playtime_minutes as f32 / max as f32) * 100.0).clamp(0.0, 100.0) as u16;
            let filled = percent.clamp(1, 100);
            let track = container(
                row![
                    container(Space::new())
                        .width(Length::FillPortion(filled))
                        .height(Length::Fixed(4.0))
                        .style(|_: &Theme| container::Style {
                            background: Some(Background::Color(live_accent())),
                            border: Border {
                                color: Color::TRANSPARENT,
                                width: 0.0,
                                radius: 999.0.into(),
                            },
                            ..container::Style::default()
                        }),
                    Space::new()
                        .width(Length::FillPortion(100 - filled))
                        .height(Length::Fixed(4.0)),
                ]
                .width(Length::Fill),
            )
            .width(Length::FillPortion(1))
            .height(Length::Fixed(4.0))
            .style(|_: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgb(0.1098, 0.1098, 0.1255))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 999.0.into(),
                },
                ..container::Style::default()
            });

            row![
                text((index + 1).to_string())
                    .size(13)
                    .color(PAGE_MUTED)
                    .width(Length::Fixed(26.0)),
                text(game.name.clone())
                    .size(14)
                    .font(crate::ui_font(iced::font::Weight::Semibold))
                    .color(Color::from_rgb(0.9294, 0.9294, 0.9412))
                    .width(Length::FillPortion(2)),
                track,
                text(crate::stats::tracked_time(
                    game.playtime_minutes,
                    game.uncertain_playtime_minutes,
                ))
                .size(13)
                .color(Color::from_rgb(0.7882, 0.7882, 0.8118))
                .width(Length::Fixed(88.0))
                .align_x(Alignment::End),
            ]
            .spacing(16.0)
            .height(Length::Fixed(44.0))
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .into()
        })
        .collect::<Vec<Element<'_, Message>>>();

    container(
        iced::widget::column![
            head,
            container(iced::widget::column(rows).spacing(0))
                .width(Length::Fill)
                .style(|_: &Theme| container::Style {
                    border: Border {
                        color: Color::from_rgb(0.0902, 0.0941, 0.1137),
                        width: 0.0,
                        radius: 0.0.into(),
                    },
                    ..container::Style::default()
                }),
        ]
        .spacing(10)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .style(|_: &Theme| container::Style {
        border: Border {
            color: PAGE_LINE,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn stats_games(state: &Silo, scale: f32) -> Element<'_, Message> {
    let stats = state.stats();
    let ordered = stats.ordered_games(state.games());
    if ordered.is_empty() {
        return container(text("No games in your library yet.").size(12).color(MUTED))
            .width(Length::Fill)
            .height(Length::Fixed(PLOT_HEIGHT))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .into();
    }

    let detail = stats.detail_game(state.games());
    let ink = Color::from_rgb(0.9294, 0.9294, 0.9412);
    let list = ordered
        .iter()
        .map(|game| {
            let active = detail.is_some_and(|shown| shown.id == game.id);
            let sessions = game.session_count;
            button(
                iced::widget::column![
                    text(ellipsize(&game.name, 26))
                        .size(14.0 * scale)
                        .font(crate::ui_font(iced::font::Weight::Semibold))
                        .color(ink),
                    text(format!(
                        "{} · {} session{}",
                        crate::stats::tracked_time(
                            game.playtime_minutes,
                            game.uncertain_playtime_minutes
                        ),
                        sessions,
                        if sessions == 1 { "" } else { "s" }
                    ))
                    .size(12.0 * scale)
                    .color(PAGE_MUTED),
                ]
                .spacing(2.0 * scale)
                .width(Length::Fill),
            )
            .width(Length::Fill)
            .padding(Padding {
                top: 6.0 * scale,
                bottom: 6.0 * scale,
                right: 10.0 * scale,
                left: 10.0 * scale,
            })
            .on_press(Message::Stats(StatsMessage::Select(game.id.clone())))
            .style(move |_theme: &Theme, status| {
                let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: Some(Background::Color(if active {
                        Color::from_rgb(0.0902, 0.0902, 0.1098)
                    } else if hovered {
                        Color::from_rgb(0.0627, 0.0627, 0.0784)
                    } else {
                        Color::TRANSPARENT
                    })),
                    text_color: ink,
                    border: Border {
                        color: if active {
                            Color::from_rgb(0.1725, 0.1725, 0.2118)
                        } else {
                            Color::TRANSPARENT
                        },
                        width: 1.0,
                        radius: (10.0 * scale).into(),
                    },
                    shadow: Shadow::default(),
                    snap: false,
                }
            })
            .into()
        })
        .collect::<Vec<Element<'_, Message>>>();

    // The reference puts the list and the detail in the page's one scroll
    // region with `align-items: start`, so neither column has a height of its
    // own. A `Fill` height here would collapse inside the scrollable.
    let list_col = container(iced::widget::column(list).spacing(2.0))
        .width(Length::Fixed(260.0 * scale))
        .height(Length::Shrink);

    let detail_col: Element<'_, Message> = match detail {
        Some(game) => stats_game_detail(state, game, scale),
        None => Space::new()
            .width(Length::Fill)
            .height(Length::Shrink)
            .into(),
    };

    row![
        list_col,
        Space::new().width(Length::Fixed(28.0 * scale)),
        container(detail_col)
            .width(Length::Fill)
            .height(Length::Shrink),
    ]
    .width(Length::Fill)
    .height(Length::Shrink)
    .align_y(Alignment::Start)
    .into()
}

/// `renderStatsGames`'s detail column: the game's name over three figures, then
/// the same two charts scoped to that game. The reference has no recent-session
/// list, so neither does this.
fn stats_game_detail<'a>(state: &'a Silo, game: &'a Game, scale: f32) -> Element<'a, Message> {
    let cards = stat_cards(
        vec![
            (
                "Playtime",
                crate::stats::tracked_time(game.playtime_minutes, game.uncertain_playtime_minutes),
            ),
            ("Sessions", game.session_count.to_string()),
            (
                "Last played",
                crate::stats::relative_date(game.last_played.as_deref()),
            ),
        ],
        scale,
    );

    iced::widget::column![
        container(
            text(game.name.clone())
                .size(30.0 * scale)
                .font(crate::ui_font(iced::font::Weight::Bold))
                .color(Color::from_rgb(0.9647, 0.9647, 0.9725)),
        )
        .width(Length::Fill)
        .padding(Padding::ZERO),
        cards,
        stats_chart(state, ChartKind::Playtime, Some(game.id.as_str()), scale),
        stats_chart(state, ChartKind::Sessions, Some(game.id.as_str()), scale),
    ]
    .spacing(6.0 * scale)
    .width(Length::Fill)
    .into()
}

/// The whole Settings screen as the reference draws it: one scrolling column of
/// blocks in document order (library backup, store, API key, scan folders,
/// closing, two toggles, Advanced, About). Every control writes as it changes,
/// so there is no Save row; the footer keeps the reference's Back control beside
/// the status line.
fn settings_page(state: &Silo, viewport: iced::Size, scale: f32) -> Element<'_, Message> {
    let settings = state.settings();
    let rows = settings.rows();
    let index_of = |row: Row| rows.iter().position(|candidate| *candidate == row);
    let focused = |row: Row| index_of(row) == Some(settings.row);

    let mut blocks: Vec<Element<'_, Message>> = Vec::new();

    // `.set-item`: Library backup, with both buttons on the right.
    blocks.push(settings_block(
        "Library backup",
        "Export your library, or import one.",
        row![
            settings_button(scale, "Export", index_of(Row::BackupExport)),
            settings_button(scale, "Import", index_of(Row::BackupImport)),
        ]
        .spacing(8.0)
        .into(),
        focused(Row::BackupExport) || focused(Row::BackupImport),
        scale,
    ));

    // `.set-stores`: three square tiles, one per store.
    let tiles = [
        (
            include_bytes!("../assets/stores/steam.svg").as_slice(),
            Row::StoreSteam,
        ),
        (
            include_bytes!("../assets/stores/epic.svg").as_slice(),
            Row::StoreEpic,
        ),
        (
            include_bytes!("../assets/stores/gog.svg").as_slice(),
            Row::StoreGog,
        ),
    ]
    .into_iter()
    .map(|(mark, row)| store_tile(mark, index_of(row), focused(row), scale))
    .collect::<Vec<Element<'_, Message>>>();
    // `.set-item-stack`: the tiles sit under the copy, left aligned.
    blocks.push(settings_block_stack(
        "Import from a store",
        "Reads the games Steam, Epic or GOG already have installed. Nothing is \
         imported until you pick a store.",
        iced::widget::column![
            row(tiles).spacing(10.0),
            // The reference reserves the import status line under the tiles.
            Space::new().height(Length::Fixed(28.0 * scale)),
        ]
        .spacing(0.0)
        .width(Length::Fill)
        .into(),
        focused(Row::StoreSteam) || focused(Row::StoreEpic) || focused(Row::StoreGog),
        scale,
    ));

    // SteamGridDB API key: the field, SHOW, the link line and the art status.
    let key_row = row![
        iced::widget::text_input(
            "Paste your key",
            settings.values.sgdb_api_key.as_deref().unwrap_or(""),
        )
        .id(iced::widget::Id::new("settings-key"))
        .secure(!settings.reveal_key)
        .size(13)
        .padding(10)
        .on_input(|value| Message::Settings(SettingsMessage::KeyChanged(value)))
        .on_submit(Message::Settings(SettingsMessage::KeyCommitted))
        .style(page_input_style)
        .width(Length::Fill),
        settings_button_opt(
            scale,
            if settings.reveal_key { "HIDE" } else { "SHOW" },
            Some(Message::Settings(SettingsMessage::Reveal(
                !settings.reveal_key
            ))),
        ),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);
    let art_status = settings
        .status
        .clone()
        .or_else(|| settings.error.clone())
        .unwrap_or_else(|| "Checking artwork…".to_string());
    blocks.push(settings_block_stack(
        "SteamGridDB API key",
        "Adds custom logos, heroes and grids to the art picker.",
        iced::widget::column![
            key_row,
            text("Get a free key at steamgriddb.com")
                .size(12.0 * scale)
                .color(FAINT),
            text(art_status).size(12.0 * scale).color(FAINT),
        ]
        .spacing(10.0)
        .width(Length::Fill)
        .into(),
        focused(Row::ApiKey) || focused(Row::RevealKey),
        scale,
    ));

    // Scan folders at startup: the switch, the registered folders, the field.
    let mut discovery: Vec<Element<'_, Message>> = vec![settings_toggle(
        "Scan folders at startup",
        "SILO looks for installed games in these folders and always asks before adding one.",
        settings.discovery.store.enabled,
        Message::Settings(SettingsMessage::Activate),
        focused(Row::DiscoveryEnabled),
        scale,
    )];
    for (index, folder) in settings.discovery.store.folders.iter().enumerate() {
        discovery.push(
            row![
                text(folder.clone())
                    .size(12.0 * scale)
                    .color(MUTED)
                    .width(Length::Fill),
                settings_button(scale, "Remove", index_of(Row::Folder(index)),),
            ]
            .spacing(10.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .into(),
        );
    }
    discovery.push(
        row![
            iced::widget::text_input("C:\\Games", &settings.discovery.folder_input)
                .id(iced::widget::Id::new("discovery-folder"))
                .size(13)
                .padding(10)
                .on_input(|value| Message::Settings(SettingsMessage::DiscoveryFolderChanged(value)))
                .on_submit(Message::Settings(SettingsMessage::DiscoveryAddFolder))
                .style(page_input_style)
                .width(Length::Fill),
            settings_button_opt(
                scale,
                "Add folder",
                Some(Message::Settings(SettingsMessage::DiscoveryAddFolder)),
            ),
            settings_button_opt(
                scale,
                "Scan now",
                Some(Message::Settings(SettingsMessage::DiscoveryScan)),
            ),
        ]
        .spacing(8.0)
        .align_y(Alignment::Center)
        .into(),
    );
    if !settings.discovery.candidates.is_empty() {
        let mut found: Vec<Element<'_, Message>> = Vec::new();
        for (index, candidate) in settings.discovery.candidates.iter().enumerate() {
            let picked = settings.discovery.selected.contains(&candidate.key);
            found.push(
                button(
                    row![
                        text(if picked { "◉" } else { "○" })
                            .size(12.0 * scale)
                            .color(if picked { live_accent() } else { FAINT }),
                        text(candidate.name.clone())
                            .size(12.0 * scale)
                            .color(TEXT)
                            .width(Length::Fill),
                    ]
                    .spacing(8.0)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([4, 0])
                .on_press(Message::Settings(
                    SettingsMessage::DiscoveryToggleCandidate(index),
                ))
                .style(|_theme: &Theme, _status| button::Style {
                    background: None,
                    text_color: TEXT,
                    border: Border::default(),
                    ..button::Style::default()
                })
                .into(),
            );
        }
        found.push(settings_button_opt(
            scale,
            "Add selected games",
            Some(Message::Settings(SettingsMessage::DiscoveryImport)),
        ));
        discovery.push(
            iced::widget::column(found)
                .spacing(4.0)
                .width(Length::Fill)
                .into(),
        );
    }
    blocks.push(settings_block_stack(
        "",
        "",
        iced::widget::column(discovery)
            .spacing(10.0)
            .width(Length::Fill)
            .into(),
        focused(Row::DiscoveryEnabled)
            || focused(Row::DiscoveryFolderInput)
            || focused(Row::DiscoveryAddFolder)
            || focused(Row::DiscoveryScan)
            || focused(Row::DiscoveryImport),
        scale,
    ));

    // When closing SILO: three radios, each with its own description.
    let mut closing: Vec<Element<'_, Message>> = vec![
        text("When closing SILO")
            .size(14.0 * scale)
            .font(crate::ui_font(iced::font::Weight::Semibold))
            .color(TEXT)
            .into(),
    ];
    for (row, behaviour) in [
        (
            Row::CloseAsk,
            silo_core::settings::CloseBehaviour::AskEveryTime,
        ),
        (
            Row::CloseTray,
            silo_core::settings::CloseBehaviour::MinimiseToTray,
        ),
        (
            Row::CloseExit,
            silo_core::settings::CloseBehaviour::ExitApplication,
        ),
    ] {
        closing.push(settings_radio(
            row.label(),
            row.detail(),
            settings.values.close_behaviour == behaviour,
            Message::Settings(SettingsMessage::SetCloseBehaviour(behaviour)),
            focused(row),
            scale,
        ));
    }
    closing.push(
        text("This applies to closing the launcher window. Quitting from the tray always shuts SILO down.")
            .size(12.0 * scale)
            .color(FAINT)
            .into(),
    );
    blocks.push(settings_block_stack(
        "",
        "",
        iced::widget::column(closing)
            .spacing(10.0)
            .width(Length::Fill)
            .into(),
        focused(Row::CloseAsk) || focused(Row::CloseTray) || focused(Row::CloseExit),
        scale,
    ));

    blocks.push(settings_toggle_block(
        "Show game titles",
        "Display the game name as text alongside its logo.",
        settings.values.show_game_titles,
        Message::Settings(SettingsMessage::ToggleShowTitles),
        focused(Row::ShowTitles),
        scale,
    ));
    blocks.push(settings_toggle_block(
        "Always animate",
        "Animate fully even when the system asks for reduced motion.",
        settings.force_motion,
        Message::Settings(SettingsMessage::ToggleForceMotion),
        focused(Row::AlwaysAnimate),
        scale,
    ));

    // Advanced: the nav rows and the snapshot block.
    blocks.push(settings_heading("Advanced", scale));
    blocks.push(settings_nav(
        "Backup Manager",
        index_of(Row::BackupManager),
        focused(Row::BackupManager),
        scale,
    ));
    blocks.push(settings_nav(
        "Set up games from another PC",
        index_of(Row::Migration),
        focused(Row::Migration),
        scale,
    ));
    let snapshot = settings
        .selected_snapshot()
        .map(|snapshot| format!("{} · {} games", snapshot.saved_at, snapshot.games))
        .unwrap_or_else(|| "No snapshots yet".to_string());
    blocks.push(settings_block(
        "Library snapshots",
        "SILO keeps the ten newest hourly copies of your library, so a bad import or a broken edit can be undone.",
        row![
            text(snapshot).size(12.0 * scale).color(MUTED),
            settings_button(scale, "Restore", index_of(Row::SnapshotRestore)),
        ]
        .spacing(10.0)
        .align_y(Alignment::Center)
        .into(),
        focused(Row::SnapshotRestore),
        scale,
    ));
    blocks.push(settings_nav(
        "Open Logs Folder",
        index_of(Row::OpenLogs),
        focused(Row::OpenLogs),
        scale,
    ));
    blocks.push(settings_nav(
        "Check for Updates",
        index_of(Row::CheckUpdates),
        focused(Row::CheckUpdates),
        scale,
    ));

    // About: the app, its tag line and two nav rows.
    blocks.push(settings_heading("About", scale));
    blocks.push(
        iced::widget::column![
            text("SILO")
                .size(18.0 * scale)
                .font(crate::ui_font(iced::font::Weight::Semibold))
                .color(TEXT),
            text("Every game. Its own place.")
                .size(12.0 * scale)
                .color(MUTED),
        ]
        .spacing(4.0)
        .width(Length::Fill)
        .into(),
    );
    blocks.push(settings_nav(
        "Release notes",
        index_of(Row::ReleaseNotes),
        focused(Row::ReleaseNotes),
        scale,
    ));
    blocks.push(settings_nav(
        "Open-source licenses",
        index_of(Row::Licenses),
        focused(Row::Licenses),
        scale,
    ));

    let status: Element<'_, Message> = if settings.loading {
        page_status("Reading settings…".to_string(), MUTED, scale)
    } else if let Some(error) = &settings.error {
        page_status(error.clone(), live_accent(), scale)
    } else if settings.discovery.scanning {
        page_status("Scanning the registered folders…".to_string(), MUTED, scale)
    } else if settings.discovery.importing {
        page_status("Adding the selected games…".to_string(), MUTED, scale)
    } else if let Some(error) = &settings.discovery.error {
        page_status(error.clone(), live_accent(), scale)
    } else if let Some(line) = &settings.status {
        page_status(line.clone(), MUTED, scale)
    } else if let Some(line) = &settings.discovery.status {
        page_status(line.clone(), MUTED, scale)
    } else {
        page_status(
            "Everything is saved as you change it.".to_string(),
            FAINT,
            scale,
        )
    };

    let panel = PageFrame {
        scale,
        width: page_width(viewport),
        title: "Settings",
        sub: "Everything here stays on this machine.",
        trailing: None,
        close: None,
        body: container(
            iced::widget::column(blocks)
                .spacing(0.0)
                .width(Length::Fill),
        )
        .width(Length::Fill)
        .padding(Padding {
            right: 16.0 * scale,
            ..Padding::ZERO
        })
        .into(),
        footer_left: status,
        footer_right: {
            // `pagescroll.js` `uiScale()`: the page screens scale with the
            // window, 0.86 at 1536x864.
            let foot = (viewport.height / 1080.0)
                .min(viewport.width / 1920.0)
                .clamp(0.86, 1.2);
            row![
                settings_footer_button(
                    foot,
                    "Back",
                    false,
                    Some(Message::Settings(SettingsMessage::Close)),
                    Some(96.0 * foot),
                    false,
                ),
                // Inert in this pass: the label and box are the reference's,
                // the save behaviour comes later.
                settings_footer_button(foot, "Save changes", true, None, None, false),
            ]
            .spacing(10.0 * foot)
            .align_y(Alignment::Center)
            .into()
        },
    };

    page_area(panel.into_element(), viewport, scale, page_width(viewport))
}

/// `.set-item`: 14px above and below, a hairline under it, and the control on
/// the right of the title line.
fn settings_block<'a>(
    title: &'static str,
    desc: &'static str,
    control: Element<'a, Message>,
    focused: bool,
    scale: f32,
) -> Element<'a, Message> {
    let copy = iced::widget::column![
        text(title)
            .size(14.0 * scale)
            .font(crate::ui_font(iced::font::Weight::Semibold))
            .color(TEXT),
        text(desc).size(12.0 * scale).color(FAINT),
    ]
    .spacing(4.0 * scale)
    .width(Length::Fill);

    container(
        row![copy, control]
            .spacing(24.0 * scale)
            .align_y(Alignment::Start)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 10.0 * scale,
        bottom: 10.0 * scale,
        ..Padding::ZERO
    })
    .style(move |_: &Theme| settings_block_style(focused))
    .into()
}

/// A block whose control sits under the copy (`.set-item-stack`).
fn settings_block_stack<'a>(
    title: &'static str,
    desc: &'static str,
    control: Element<'a, Message>,
    focused: bool,
    scale: f32,
) -> Element<'a, Message> {
    let mut items: Vec<Element<'a, Message>> = Vec::new();
    if !title.is_empty() {
        items.push(
            text(title)
                .size(14.0 * scale)
                .font(crate::ui_font(iced::font::Weight::Semibold))
                .color(TEXT)
                .into(),
        );
    }
    if !desc.is_empty() {
        items.push(text(desc).size(12.0 * scale).color(FAINT).into());
    }
    items.push(control);

    container(
        iced::widget::column(items)
            .spacing(6.0 * scale)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 10.0 * scale,
        bottom: 10.0 * scale,
        ..Padding::ZERO
    })
    .style(move |_: &Theme| settings_block_style(focused))
    .into()
}

fn settings_block_style(focused: bool) -> container::Style {
    container::Style {
        background: focused.then_some(Background::Color(DOCK_SURFACE)),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.07),
            width: 1.0,
            radius: 0.0.into(),
        },
        ..container::Style::default()
    }
}

/// `.settings-btn`: 34px tall, 14px of side padding, a 9px radius, 13px semibold.
fn settings_button(scale: f32, label: &str, index: Option<usize>) -> Element<'static, Message> {
    settings_button_opt(
        scale,
        label,
        index.map(|index| Message::Settings(SettingsMessage::ActivateRow(index))),
    )
}

fn settings_button_opt(
    scale: f32,
    label: &str,
    message: Option<Message>,
) -> Element<'static, Message> {
    let label = label.to_string();
    let button = button(
        text(label)
            .size(13.0 * scale)
            .font(crate::ui_font(iced::font::Weight::Semibold))
            .color(PAGE_GHOST),
    )
    .height(Length::Fixed(34.0 * scale))
    .padding(Padding {
        right: 14.0 * scale,
        left: 14.0 * scale,
        ..Padding::ZERO
    });
    let button = match message {
        Some(message) => button.on_press(message),
        None => button,
    };
    button
        .style(move |_theme: &Theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(if hovered {
                    Color::from_rgb(0.0627, 0.0627, 0.0784)
                } else {
                    Color::TRANSPARENT
                })),
                text_color: PAGE_GHOST,
                border: Border {
                    color: PAGE_GHOST_LINE,
                    width: 1.0,
                    radius: (9.0 * scale).into(),
                },
                shadow: Shadow::default(),
                snap: false,
            }
        })
        .into()
}

/// `.ob-card.set-store`: an 84px square with the store's mark.
fn store_tile(
    mark: &'static [u8],
    index: Option<usize>,
    focused: bool,
    scale: f32,
) -> Element<'static, Message> {
    let button = button(
        container(
            // `.set-stores .ob-card-mark`: half the 84px plate.
            iced::widget::svg(iced::widget::svg::Handle::from_memory(mark))
                .width(Length::Fixed(42.0 * scale))
                .height(Length::Fixed(42.0 * scale))
                // The reference draws the mark in the tile's ink: dark on the
                // accent fill, light on the dark tile.
                .style(move |_: &Theme, _status| iced::widget::svg::Style {
                    color: Some(if focused { accent_ink() } else { TEXT }),
                }),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center),
    )
    .width(Length::Fixed(84.0 * scale))
    .height(Length::Fixed(84.0 * scale))
    .padding(0);
    let button = match index {
        Some(index) => button.on_press(Message::Settings(SettingsMessage::ActivateRow(index))),
        None => button,
    };
    button
        .style(move |_theme: &Theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(if focused {
                    live_accent()
                } else if hovered {
                    Color::from_rgb(0.098, 0.098, 0.11)
                } else {
                    Color::from_rgb(0.0627, 0.0627, 0.0745)
                })),
                text_color: if focused { accent_ink() } else { TEXT },
                border: Border {
                    color: if focused {
                        live_accent()
                    } else {
                        PAGE_GHOST_LINE
                    },
                    width: 1.0,
                    radius: (12.0 * scale).into(),
                },
                shadow: Shadow::default(),
                snap: false,
            }
        })
        .into()
}

/// `.settings-toggle-row`: the copy on the left, the switch on the right.
fn settings_toggle(
    title: &'static str,
    sub: &'static str,
    on: bool,
    message: Message,
    focused: bool,
    scale: f32,
) -> Element<'static, Message> {
    let copy = iced::widget::column![
        text(title)
            .size(14.0 * scale)
            .font(crate::ui_font(iced::font::Weight::Semibold))
            .color(TEXT),
        text(sub).size(12.0 * scale).color(FAINT),
    ]
    .spacing(4.0 * scale)
    .width(Length::Fill);

    let track = container(
        container(Space::new())
            .width(Length::Fixed(18.0 * scale))
            .height(Length::Fixed(18.0 * scale))
            .style(move |_: &Theme| container::Style {
                background: Some(Background::Color(if on { accent_ink() } else { MUTED })),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 9.0.into(),
                },
                ..container::Style::default()
            }),
    )
    .width(Length::Fixed(40.0 * scale))
    .height(Length::Fixed(22.0 * scale))
    .padding(2.0)
    .align_x(if on { Alignment::End } else { Alignment::Start })
    .align_y(Alignment::Center)
    .style(move |_: &Theme| container::Style {
        background: Some(Background::Color(if on {
            live_accent()
        } else {
            Color::from_rgb(0.1373, 0.1412, 0.1725)
        })),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 11.0.into(),
        },
        ..container::Style::default()
    });

    button(
        row![copy, track]
            .spacing(16.0 * scale)
            .align_y(Alignment::Center)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 14.0 * scale,
        bottom: 14.0 * scale,
        ..Padding::ZERO
    })
    .on_press(message)
    .style(move |_theme: &Theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if focused {
                DOCK_SURFACE
            } else if hovered {
                Color::from_rgba(1.0, 1.0, 1.0, 0.03)
            } else {
                Color::TRANSPARENT
            })),
            text_color: TEXT,
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.07),
                width: 1.0,
                radius: 0.0.into(),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    })
    .into()
}

/// A toggle row with its own hairline, for the two switches that stand alone.
fn settings_toggle_block(
    title: &'static str,
    sub: &'static str,
    on: bool,
    message: Message,
    focused: bool,
    scale: f32,
) -> Element<'static, Message> {
    settings_toggle(title, sub, on, message, focused, scale)
}

/// `.close-behaviour-option`: a radio mark, the label and its description.
fn settings_radio(
    label: &'static str,
    desc: &'static str,
    selected: bool,
    message: Message,
    focused: bool,
    scale: f32,
) -> Element<'static, Message> {
    button(
        row![
            text(if selected { "◉" } else { "○" })
                .size(13.0 * scale)
                .color(if selected { live_accent() } else { FAINT }),
            iced::widget::column![
                text(label)
                    .size(14.0 * scale)
                    .font(crate::ui_font(iced::font::Weight::Medium))
                    .color(TEXT),
                text(desc).size(12.0 * scale).color(FAINT),
            ]
            .spacing(3.0 * scale)
            .width(Length::Fill),
        ]
        .spacing(10.0 * scale)
        .align_y(Alignment::Start)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 6.0 * scale,
        bottom: 6.0 * scale,
        ..Padding::ZERO
    })
    .on_press(message)
    .style(move |_theme: &Theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if focused {
                DOCK_SURFACE
            } else if hovered {
                Color::from_rgba(1.0, 1.0, 1.0, 0.03)
            } else {
                Color::TRANSPARENT
            })),
            text_color: TEXT,
            border: Border::default(),
            shadow: Shadow::default(),
            snap: false,
        }
    })
    .into()
}

/// `.set-nav`: a full-width row with a chevron on the right.
fn settings_nav(
    label: &'static str,
    index: Option<usize>,
    focused: bool,
    scale: f32,
) -> Element<'static, Message> {
    let button = button(
        row![
            text(label).size(14.0 * scale).color(TEXT),
            Space::new().width(Length::Fill),
            text("›").size(16.0 * scale).color(MUTED),
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 11.0 * scale,
        bottom: 11.0 * scale,
        ..Padding::ZERO
    });
    let button = match index {
        Some(index) => button.on_press(Message::Settings(SettingsMessage::ActivateRow(index))),
        None => button,
    };
    button
        .style(move |_theme: &Theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(if focused {
                    DOCK_SURFACE
                } else if hovered {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.03)
                } else {
                    Color::TRANSPARENT
                })),
                text_color: TEXT,
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.07),
                    width: 1.0,
                    radius: 0.0.into(),
                },
                shadow: Shadow::default(),
                snap: false,
            }
        })
        .into()
}

/// `.set-group-title`: 17px semibold, 26px above the block and 6px below.
fn settings_heading(label: &'static str, scale: f32) -> Element<'static, Message> {
    container(
        text(label)
            .size(17.0 * scale)
            .font(crate::ui_font(iced::font::Weight::Semibold))
            .color(TEXT),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 26.0 * scale,
        bottom: 6.0 * scale,
        ..Padding::ZERO
    })
    .into()
}

fn notice_block<'a>(state: &'a Silo, title: &str, detail: &str) -> Element<'a, Message> {
    let mut block = iced::widget::column![text(title.to_string()).size(28).color(TEXT)].spacing(10);
    if !detail.is_empty() {
        block = block.push(text(detail.to_string()).size(14).color(MUTED));
    }

    // Centred in the space below the header, sized from the viewport so the
    // block cannot drift with a `Fill` height.
    let height = (state.viewport().height - PADDING * 2.0 - HEADER_HEIGHT).max(120.0);

    container(block)
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
}

fn library(state: &Silo, metrics: Metrics) -> Element<'_, Message> {
    let Some(game) = state.selected() else {
        return notice_block(state, "No game selected", "");
    };

    let logo = logo_block(state, game, metrics);
    let now_playing: Element<'_, Message> = match state.mode() {
        // Browsing is the rail: every game's logo on one line, with the
        // instructions laid over the bottom of the window.
        LibraryMode::Browsing => return rail_screen(state),
        LibraryMode::Details => {
            // `#details-panel.hidden { opacity: 0; transform: translateX(30px) }`
            // with its 350ms transition. Iced has no layer opacity, so the
            // column keeps full opacity and slides the 30px into place over the
            // same clock as the page entrance; the fade is an accepted
            // approximation.
            let enter = ease_out_cubic(state.motion());
            let panel = iced::widget::float(details(state, game, metrics))
                .translate(move |_bounds, _viewport| iced::Vector::new(30.0 * (1.0 - enter), 0.0));
            // Measured: the reference logo box ends at y=644 and the Iced one at
            // y=810, so it is drawn 166px higher without changing the row's
            // height (a bottom inset would have grown the row instead).
            let logo = iced::widget::float(container(logo).padding(Padding {
                left: LOGO_INSET,
                ..Padding::ZERO
            }))
            .translate(|_bounds, _viewport| iced::Vector::new(0.0, -LOGO_LIFT));
            row![logo, panel]
                .spacing(ROW_GAP)
                .align_y(Alignment::End)
                .width(Length::Fill)
                .into()
        }
    };

    // `#details-panel` is bottom-anchored: `justify-content: flex-end` with a
    // 60px bottom inset. The row's top is therefore the window height less that
    // inset and the block's own height, not a share of the free space from the
    // top. The estimate is the statistics, the 24px gaps, the dock's 26px top
    // padding, the 56px bar and the hint line.
    // Measured on the reference capture at 1536×864: the statistics ink starts
    // at y=548, the dock bar spans y=672..734 and the hint sits at y=758. The
    // reference bottom-anchors the panel; a measured top offset is the honest
    // equivalent until the block can report its own height. 301 is the value
    // that puts the statistics' first ink at 548 in this shell (a 443px offset
    // put it at 690).
    let top = if state.mode() == LibraryMode::Details {
        DETAILS_ROW_TOP
    } else {
        metrics.row_top
    };
    iced::widget::column![
        Space::new().width(Length::Fill).height(Length::Fixed(top)),
        now_playing,
        Space::new().width(Length::Fill).height(Length::Fixed(20.0)),
        footer(state),
        Space::new()
            .width(Length::Fill)
            .height(Length::Fixed(PADDING))
    ]
    .width(Length::Fill)
    .align_x(Alignment::Start)
    .into()
}

/// The browsing screen: the rail on the left and the reference's instruction
/// line over the bottom of the window.
fn rail_screen(state: &Silo) -> Element<'_, Message> {
    let viewport = state.viewport();
    let rail = container(rail(state, viewport))
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .align_x(Alignment::Start)
        .align_y(Alignment::Start);
    // The reference's preview has no instruction line: the hint belongs to the
    // details screen, where the dock is on screen.
    Stack::new()
        .push(rail)
        .width(Length::Fixed(viewport.width))
        .height(Length::Fixed(viewport.height))
        .into()
}

/// `#game-list-panel` in its resting state: every game's logo in one column on
/// the shared alignment line, scrolled so the focused logo sits on the vertical
/// centre and receding in scale and brightness with distance.
fn rail(state: &Silo, viewport: iced::Size) -> Element<'_, Message> {
    let geometry = RailGeometry::for_viewport_width(viewport.width);
    let order = state.order();
    // The rail's focus travels: scale and offset on the 560ms clock, the dim
    // on the 260ms one. Both end exactly on the focused position.
    let focused = state.rail_pos();
    let faded = state.rail_fade_pos();
    let entered = state.mode() == LibraryMode::Details;

    // Slots outside the window are dropped: there is no negative offset in the
    // layout, and squeezing a clipped slot would move every one below it.
    let mut slots: Vec<(f32, Element<'_, Message>)> = Vec::new();
    for (position, index) in order.iter().enumerate() {
        let top = rail::slot_top_at(viewport.height, focused, position);
        if top < 0.0 || top >= viewport.height || top + rail::ITEM_SIZE <= 0.0 {
            continue;
        }
        slots.push((
            top,
            rail_slot(
                state,
                &state.games()[*index],
                geometry,
                position,
                focused,
                faded,
                entered,
            ),
        ));
    }

    let mut list = iced::widget::column![].width(Length::Fixed(geometry.width));
    let mut cursor = 0.0_f32;
    for (top, slot) in slots {
        if top > cursor {
            list = list.push(
                Space::new()
                    .width(Length::Fill)
                    .height(Length::Fixed(top - cursor)),
            );
        }
        list = list.push(slot);
        cursor = top + rail::ITEM_SIZE;
    }

    // The alignment line every resting logo sits beside.
    let line = container(Space::new().width(Length::Fixed(1.0)).height(Length::Fill))
        .width(Length::Fixed(1.0))
        .height(Length::Fill)
        .style(|_: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.10))),
            ..container::Style::default()
        });
    let line_layer = container(line)
        .width(Length::Fixed(geometry.width))
        .height(Length::Fill)
        .padding(Padding {
            left: geometry.line_x(),
            ..Padding::ZERO
        });

    Stack::new()
        .push(line_layer)
        .push(list.height(Length::Fill))
        .width(Length::Fixed(geometry.width))
        .height(Length::Fill)
        .into()
}

/// One logo's slot. The reference scales the artwork about its left edge and
/// slides it off the line, inside a slot that keeps the list's 154px rhythm, so
/// a grown logo overflows its neighbours instead of pushing them around.
fn rail_slot<'a>(
    state: &'a Silo,
    game: &'a Game,
    geometry: RailGeometry,
    position: usize,
    focused: f32,
    faded: f32,
    entered: bool,
) -> Element<'a, Message> {
    let mut item = RailItem::between(geometry, position as f32 - focused);
    // Opacity and brightness settle on the faster 260ms clock.
    let dim = RailItem::between(geometry, position as f32 - faded);
    if entered && (position as f32 - focused).abs() < 0.5 {
        item = item.entered();
    }
    let extent = (rail::ITEM_SIZE - 10.0) * item.scale;

    // Iced 0.14 has no per-widget brightness or blur, so the falloff is carried
    // by opacity: opacity × brightness reproduces the reference's luminance at
    // each distance over the dark backdrop. The blur table is ported and tested
    // but not drawn.
    let alpha = (dim.opacity * dim.brightness).clamp(0.0, 1.0);
    let art: Element<'a, Message> = match state.rail_logo(game) {
        Some(handle) => image(handle.clone())
            .width(Length::Fixed(extent))
            .height(Length::Fixed(extent))
            .content_fit(ContentFit::Contain)
            .opacity(alpha)
            .into(),
        // `.fallback-letter`: no logo on disk, so the initial carries the game.
        None => text(
            game.name
                .chars()
                .next()
                .map(|letter| letter.to_uppercase().to_string())
                .unwrap_or_else(|| "?".to_string()),
        )
        .size(42.0 * item.scale)
        .font(crate::ui_font(iced::font::Weight::Black))
        .color(Color { a: alpha, ..TEXT })
        .into(),
    };

    container(art)
        .width(Length::Fixed(geometry.width))
        .height(Length::Fixed(rail::ITEM_SIZE))
        .padding(Padding {
            left: geometry.resting_left() + item.x,
            ..Padding::ZERO
        })
        .align_x(Alignment::Start)
        .align_y(Alignment::Center)
        .into()
}

fn logo_block<'a>(state: &'a Silo, game: &'a Game, metrics: Metrics) -> Element<'a, Message> {
    // `heroLogoIn`: `from { opacity: 0; transform: scale(0.45) }` to the full
    // size over 560ms with `cubic-bezier(0.2, 1.1, 0.35, 1)` and the origin at
    // the left bottom. Iced has no transform on a widget, so the image's own
    // box grows from 45% and stays pinned to the bottom-left corner of the
    // hero slot. The curve's small overshoot is dropped (`cubic-out` instead).
    let enter = ease_out_cubic(state.hero());
    let scale = 0.45 + 0.55 * enter;
    match state.logo() {
        Some(handle) => container(
            image(handle.clone())
                .width(Length::Fixed(LOGO_WIDTH * scale))
                .height(Length::Fixed(metrics.logo_height * scale))
                .content_fit(ContentFit::Contain)
                .opacity(enter),
        )
        .width(Length::Fixed(LOGO_WIDTH))
        .height(Length::Fixed(metrics.logo_height))
        .align_x(Alignment::Start)
        .align_y(Alignment::End)
        .into(),
        // No logo on disk: `heroFallbackIn` fades the title in from 14px down
        // over 480ms. The text keeps its size; only alpha and offset move.
        None => container(
            container(shadowed_text(
                game.name.clone(),
                38.0,
                crate::ui_font(iced::font::Weight::Bold),
                Color { a: enter, ..TEXT },
            ))
            .width(Length::Fixed(LOGO_WIDTH))
            .padding(Padding {
                top: 14.0 * (1.0 - enter),
                ..Padding::ZERO
            }),
        )
        .width(Length::Fixed(LOGO_WIDTH))
        .height(Length::Fixed(metrics.logo_height))
        .align_x(Alignment::Start)
        .align_y(Alignment::End)
        .into(),
    }
}

fn details<'a>(state: &'a Silo, game: &'a Game, metrics: Metrics) -> Element<'a, Message> {
    // Every block divides the width it is given, so the column adapts to a
    // resized window instead of relying on pixel values computed elsewhere.
    // `heroStatIn` 460ms `cubic-bezier(0.22, 1, 0.36, 1)` with a 60ms delay
    // per block, inside the 560ms hero clock.
    let block = |index: usize| {
        let start = 0.060 * index as f32;
        ease_out_cubic(((state.hero() * 0.560 - start) / 0.460).clamp(0.0, 1.0))
    };
    // Tauri shows all four values in a single row, with 56px between blocks.
    let stats = row![
        hover_stat(
            crate::app::StatMetric::Playtime,
            format::playtime(game.playtime_minutes),
            "PLAYTIME",
            block(0)
        ),
        hover_stat(
            crate::app::StatMetric::Sessions,
            game.session_count.to_string(),
            "SESSIONS",
            block(1)
        ),
        stat(
            crate::stats::relative_date(game.last_played.as_deref()),
            "LAST PLAYED",
            block(2)
        ),
        stage_stat(game.stage().to_string(), block(3)),
    ]
    .spacing(56.0)
    .align_y(Alignment::Start)
    .width(Length::Fixed(metrics.details_width));

    // `#details-panel:not(.is-preview)`: `#details-content` gap 14px plus
    // `#details-actions` padding-top 10px, and `.controller-instructions`
    // margin-top 10px. The measured rows: label ink ends at 496, bar top 523,
    // hint ink 593..601, BACK ink 646..653.
    let dock = container(dock(state, metrics)).padding(Padding {
        top: 23.0,
        ..Padding::ZERO
    });
    let hint = container(instructions(state)).padding(Padding {
        top: 12.0,
        ..Padding::ZERO
    });
    let back = container(details_back()).padding(Padding {
        top: 39.0,
        ..Padding::ZERO
    });
    iced::widget::column![stats, dock, hint, back]
        .spacing(0.0)
        .width(Length::Fixed(metrics.details_width))
        .align_x(Alignment::Start)
        .into()
}

/// `#btn-close-details`: a 10px semibold `← BACK` with 2px letter spacing and
/// `--text-muted`. Iced has no letter spacing, so the letters carry it as a row.
fn details_back() -> Element<'static, Message> {
    let glyph = |ch: &'static str| {
        text(ch)
            .size(10.0)
            .font(crate::ui_font(iced::font::Weight::Semibold))
            .color(MUTED)
    };
    let label = row![
        glyph("←"),
        Space::new().width(Length::Fixed(4.0)),
        glyph("B"),
        glyph("A"),
        glyph("C"),
        glyph("K"),
    ]
    .spacing(2.0)
    .align_y(Alignment::Center);
    button(label)
        .padding(0)
        .on_press(Message::Action(UiAction::Back))
        .style(|_theme: &Theme, _status| button::Style {
            background: None,
            text_color: MUTED,
            border: Border::default(),
            ..button::Style::default()
        })
        .into()
}

/// A statistic that opens the preview while the pointer is over it. The other
/// two statistics have no preview, as in the reference.
fn hover_stat(
    metric: crate::app::StatMetric,
    value: String,
    label: &'static str,
    enter: f32,
) -> Element<'static, Message> {
    iced::widget::mouse_area(stat(value, label, enter))
        .on_enter(Message::StatHover(Some(metric)))
        .on_exit(Message::StatHover(None))
        .into()
}

/// `--fs-stat` 27px at weight 500, with the mono uppercase label 8px beneath.
/// Both carry `--ink-shadow` in the reference; see [`shadowed_text`].
fn stat(value: String, label: &'static str, enter: f32) -> Element<'static, Message> {
    iced::widget::column![
        shadowed_text(
            value,
            27.0,
            crate::ui_font(iced::font::Weight::Medium),
            Color {
                a: enter,
                ..Color::WHITE
            },
        ),
        shadowed_text(
            label.to_string(),
            10.0,
            crate::mono_font(),
            Color::from_rgba(1.0, 1.0, 1.0, 0.50 * enter)
        ),
    ]
    .spacing(8)
    .padding(Padding {
        top: 12.0 * (1.0 - enter),
        ..Padding::ZERO
    })
    .into()
}

/// The stage select's chevron: the reference's 12×12 SVG triangle, filled at
/// 55% white so it matches the `fill-opacity="0.55"` in its data URI.
struct StageChevron {
    alpha: f32,
}

impl<Message> iced::widget::canvas::Program<Message> for StageChevron {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: iced::Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        let mut frame = iced::widget::canvas::Frame::new(renderer, bounds.size());
        let path = iced::widget::canvas::Path::new(|builder| {
            builder.move_to(iced::Point::new(6.0, 8.0));
            builder.line_to(iced::Point::new(1.0, 3.0));
            builder.line_to(iced::Point::new(11.0, 3.0));
            builder.close();
        });
        frame.fill(
            &path,
            Color::from_rgba(1.0, 1.0, 1.0, self.alpha.clamp(0.0, 1.0)),
        );
        vec![frame.into_geometry()]
    }
}

/// The stage block: `.status-select` draws its value with a 12px down chevron
/// at the right edge, 8px past the text. The reference's chevron ink measures
/// 988..995 for a stage value at 887..976.
fn stage_stat(value: String, enter: f32) -> Element<'static, Message> {
    // `.status-select`'s chevron is a 12×12 SVG triangle (M6 8L1 3h10z) at 55%
    // white; no UI font carries a triangle flat enough, so it is drawn.
    let chevron = iced::widget::canvas::Canvas::new(StageChevron {
        alpha: 0.55 * enter,
    })
    .width(Length::Fixed(12.0))
    .height(Length::Fixed(12.0));
    let line = row![
        shadowed_text(
            value,
            27.0,
            crate::ui_font(iced::font::Weight::Medium),
            Color {
                a: enter,
                ..Color::WHITE
            },
        ),
        chevron,
    ]
    .spacing(6.0)
    .align_y(Alignment::Center);
    iced::widget::column![
        container(line).padding(Padding {
            top: 3.0 * (1.0 - enter),
            ..Padding::ZERO
        }),
        shadowed_text(
            "STAGE".to_string(),
            10.0,
            crate::mono_font(),
            Color::from_rgba(1.0, 1.0, 1.0, 0.50 * enter)
        ),
    ]
    .spacing(8)
    .width(Length::FillPortion(1))
    .into()
}

/// One line of text with `text-shadow: var(--ink-shadow)` written out as a
/// second, darker copy of the glyphs one pixel lower.
///
/// The shadow copy sits underneath (pushed first) and is offset only vertically:
/// the reference's `0 1px` has no horizontal component. A blur is impossible in
/// Iced, so the crisp offset pass stands in for it and [`details_scrim`] supplies
/// the soft darkening the blurred shadow would have cast.
fn shadowed_text(
    value: String,
    size: f32,
    font: iced::Font,
    color: Color,
) -> Element<'static, Message> {
    let shadow = container(text(value.clone()).size(size).font(font).color(INK_SHADOW))
        .width(Length::Shrink)
        .height(Length::Shrink)
        .padding(Padding {
            top: INK_SHADOW_OFFSET,
            ..Padding::ZERO
        });

    Stack::new()
        .push(shadow)
        .push(text(value).size(size).font(font).color(color))
        .into()
}

/// The soft darkening `--ink-shadow`'s 12px blur would leave behind the details
/// column: transparent at the wash's left edge, `rgba(0,0,0,0.30)` at the
/// window's right edge. Iced cannot blur a shadow, so this gradient — not a
/// blurred copy of the glyphs — is the approved approximation.
fn details_scrim(width: f32) -> Element<'static, Message> {
    let gradient = details_scrim_gradient();

    row![
        Space::new().width(Length::Fill),
        container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fixed(width))
            .height(Length::Fill)
            .style(move |_: &Theme| container::Style {
                background: Some(Background::Gradient(gradient)),
                ..container::Style::default()
            }),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// The wash itself, kept separate from its widget so its two ends can be
/// checked: fully transparent where it meets the logo, `rgba(0,0,0,0.30)` — the
/// halo `--ink-shadow` would spread — at the window's right edge.
fn details_scrim_gradient() -> Gradient {
    // Iced measures a gradient angle from straight up, so a left-to-right wash
    // is a quarter turn (`to right` in CSS terms).
    let gradient = iced::gradient::Linear::new(Radians(std::f32::consts::FRAC_PI_2))
        .add_stop(0.0, Color::from_rgba(0.0, 0.0, 0.0, 0.0))
        .add_stop(1.0, Color::from_rgba(0.0, 0.0, 0.0, 0.30));

    Gradient::Linear(gradient)
}

/// What the details column has left for the bar once the 22px gap and the
/// delete tile are taken out. The bar is clipped to this, so nothing can draw
/// past the column.
fn dock_budget(details_width: f32) -> f32 {
    (details_width - crate::dockfill::GAP_DELETE - crate::dockfill::TILE).max(0.0)
}

fn dock(state: &Silo, metrics: Metrics) -> Element<'_, Message> {
    // `#details-actions` is `grid-template-columns: max-content max-content`
    // with `overflow: hidden`: the bar hugs the parts that fit its budget, and
    // the delete tile sits 22px past it, outside the clipped box. A part that
    // would cross the right edge is not drawn at all; the chevron takes its
    // place, so nothing is ever cut in half.
    let budget = dock_budget(metrics.details_width);
    let widths = dock_parts();
    let (visible, more) = crate::dockfill::fit(&widths, budget);
    let width = crate::dockfill::bar_width_for(&widths, visible, more).min(budget);
    if std::env::var("SILO_PROBE").as_deref() == Ok("dock") {
        let _ = std::fs::write(
            std::env::temp_dir().join("silo-probe-dock.txt"),
            format!(
                "details={:.1} budget={:.1} parts={:?} visible={visible} more={more} width={width:.1}",
                metrics.details_width, budget, widths
            ),
        );
    }

    let bar = container(dock_bar(state, &widths, visible, more, width))
        .width(Length::Fixed(width))
        .height(Length::Fixed(crate::dockfill::BAR_H))
        .clip(true);

    let delete = container(delete_button(state))
        .width(Length::Fixed(crate::dockfill::TILE))
        .height(Length::Fixed(crate::dockfill::TILE))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center);

    container(
        row![bar, delete]
            .spacing(crate::dockfill::GAP_DELETE)
            .align_y(Alignment::Center),
    )
    .into()
}

/// `.action-bar` with its one travelling accent layer.
///
/// The part widths come from `dockfill::parts`, the same array the layer's
/// offsets are computed from, so the accent can only ever land on a part's own
/// box.
fn dock_bar<'a>(
    state: &'a Silo,
    widths: &[f32; 4],
    visible: usize,
    more: bool,
    width: f32,
) -> Element<'a, Message> {
    let height = crate::dockfill::BAR_H;

    let surface = container(Space::new().width(Length::Fill).height(Length::Fill))
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .style(|_: &Theme| container::Style {
            // `.action-bar::before`: rgba(14, 14, 16, 0.55) with a 20px backdrop
            // blur. Iced has no backdrop blur and blends alpha in linear light:
            // at the reference's 0.55 the tint read 53,54,58 where the reference
            // reads 41,42,47, so 0.72 carries the same colour in linear light.
            // (The earlier sheen gradient was also rotated a quarter turn: Iced
            // measures from straight up, so FRAC_PI_2 ran it left to right and
            // made the bar's left end pale.)
            background: Some(Background::Color(Color::from_rgba(
                14.0 / 255.0,
                14.0 / 255.0,
                16.0 / 255.0,
                0.72,
            ))),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
                width: 1.0,
                radius: 14.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.38),
                offset: iced::Vector::new(0.0, 14.0),
                blur_radius: 34.0,
            },
            ..container::Style::default()
        });

    let mut layers = Stack::new().push(surface);
    let fill = state.dock_fill();
    // A hidden part has no box on screen, so its accent is not drawn either.
    if fill.visible() && fill.left() + fill.width() <= width + 0.5 {
        let accent = container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fixed(fill.width()))
            .height(Length::Fixed(crate::dockfill::PART_H))
            .style(|_: &Theme| container::Style {
                background: Some(Background::Color(live_accent())),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 10.0.into(),
                },
                ..container::Style::default()
            });
        layers = layers.push(
            container(
                row![Space::new().width(Length::Fixed(fill.left())), accent]
                    .height(Length::Fixed(height)),
            )
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .align_y(Alignment::Center),
        );
    }
    layers = layers.push(strip(state, width, height, widths, visible, more));

    container(
        layers
            .width(Length::Fixed(width))
            .height(Length::Fixed(height)),
    )
    .width(Length::Fixed(width))
    .height(Length::Fixed(height))
    .into()
}

/// The chevron that stands in for the parts the budget cannot hold.
fn dock_more() -> Element<'static, Message> {
    container(text("\u{203a}").size(20.0).color(MUTED))
        .width(Length::Fixed(crate::dockfill::AFFORDANCE))
        .height(Length::Fixed(crate::dockfill::PART_H))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
}

/// The bar's parts in one row, each in the fixed box the layer's maths used.
///
/// Only the parts that fit the budget are drawn. When the rest are hidden the
/// chevron closes the row instead of the divider and the star.
fn strip<'a>(
    state: &'a Silo,
    width: f32,
    height: f32,
    widths: &[f32; 4],
    visible: usize,
    more: bool,
) -> Element<'a, Message> {
    let mut parts: Vec<Element<'_, Message>> = DockAction::LABELLED
        .iter()
        .take(visible)
        .enumerate()
        .map(|(index, action)| slot(dock_button(*action, state), widths[index], height))
        .collect();
    if more {
        parts.push(slot(dock_more(), crate::dockfill::AFFORDANCE, height));
    } else {
        parts.push(slot(action_divider(), crate::dockfill::DIVIDER_W, height));
        parts.push(slot(favourite_button(state), crate::dockfill::FAV, height));
    }

    container(
        row(parts)
            .spacing(crate::dockfill::GAP)
            .align_y(Alignment::Center),
    )
    .width(Length::Fixed(width))
    .height(Length::Fixed(height))
    .padding(Padding {
        top: 0.0,
        right: crate::dockfill::PAD + crate::dockfill::BORDER,
        bottom: 0.0,
        left: crate::dockfill::PAD + crate::dockfill::BORDER,
    })
    .align_y(Alignment::Center)
    .into()
}

/// One part's fixed box. The button fills it; the box decides the width.
fn slot<'a>(
    child: impl Into<Element<'a, Message>>,
    width: f32,
    height: f32,
) -> Element<'a, Message> {
    container(child)
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
}

fn dock_button(action: DockAction, state: &Silo) -> Element<'static, Message> {
    let index = DockAction::ALL
        .iter()
        .position(|candidate| *candidate == action)
        .unwrap_or(0);
    let focused = state.dock_focused() && state.dock_index() == index;
    let availability = state.dock_availability(action);
    let label = action.label();
    let color = if focused {
        // Over the accent layer the label rides `--accent-ink`.
        accent_ink()
    } else if availability.is_available() {
        TEXT
    } else if availability.is_focusable() {
        MUTED
    } else {
        FAINT
    };
    // `.action-dock-btn`: an 18px glyph, then the label.
    let glyph = if focused {
        dock_icon_ink(action).or_else(|| dock_icon(action))
    } else {
        dock_icon(action)
    };
    let content: Element<'static, Message> = match glyph {
        Some(handle) => row![
            image(handle)
                .width(Length::Fixed(18.0))
                .height(Length::Fixed(18.0))
                .content_fit(ContentFit::Contain),
            text(label)
                .size(13.5)
                .font(crate::ui_font(iced::font::Weight::Semibold))
                .color(color),
        ]
        .spacing(9)
        .align_y(Alignment::Center)
        .into(),
        None => text(label)
            .size(13.5)
            .font(crate::ui_font(iced::font::Weight::Semibold))
            .color(color)
            .into(),
    };

    button(
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .padding([0, 14])
    .on_press(Message::Dock(index))
    .style(move |_theme: &Theme, status| {
        // The travelling layer supplies the focus fill inside the bar.
        dock_style(
            false,
            if focused {
                button::Status::Active
            } else {
                status
            },
            color,
        )
    })
    .into()
}

/// The dock's part widths, for the accent layer's geometry in `app`.
pub fn dock_parts() -> [f32; 4] {
    crate::dockfill::parts(DockAction::LABELLED.iter().map(|action| action.label()))
}

/// `.action-divider`: a 1px, 24px-tall `--hairline-strong` rule with 5px either
/// side, between the labelled buttons and the star.
fn action_divider() -> Element<'static, Message> {
    let rule = container(
        Space::new()
            .width(Length::Fixed(1.0))
            .height(Length::Fixed(24.0)),
    )
    .style(|_: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.14))),
        ..container::Style::default()
    });
    container(rule).padding([0, 5]).into()
}

/// The star: a 56×56 tile inside the bar, 20px glyph, no label.
fn favourite_button(state: &Silo) -> Element<'static, Message> {
    let focused = state.dock_focused() && state.dock_action() == DockAction::Favourite;
    let collected = state.selected().is_some_and(|game| game.favorite);
    let handle = if focused {
        dock_icon_ink(DockAction::Favourite)
    } else {
        dock_icon(DockAction::Favourite)
    }
    .expect("the star always has an icon");

    let tile = button(
        // The button spreads its content to the tile's left edge, so the star
        // is centred in the 44px box explicitly or it sits 12px too far left.
        container(
            image(handle)
                .width(Length::Fixed(20.0))
                .height(Length::Fixed(20.0))
                .content_fit(ContentFit::Contain),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .padding(0)
    .on_press(dock_message(DockAction::Favourite));

    if collected && !focused {
        // `--accent-soft`: a collected star keeps a faint accent wash until the
        // shared focus fill takes over. (The glyph itself is fixed ink/white
        // artwork, so it does not take the accent tint the SVG gets in the
        // reference.)
        tile.style(|_theme: &Theme, _status| button::Style {
            background: Some(Background::Color(Color::from_rgba(
                0.910, 0.910, 0.933, 0.14,
            ))),
            text_color: TEXT,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 10.0.into(),
            },
            shadow: Shadow::default(),
            snap: false,
        })
        .into()
    } else {
        tile.style(move |_theme: &Theme, status| dock_style(focused, status, TEXT))
            .into()
    }
}

/// The delete mark and its four inward-pointing arrowheads.
struct DeleteMark {
    ink: Color,
    focused: bool,
}

impl<Message> iced::widget::canvas::Program<Message> for DeleteMark {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: iced::Rectangle,
        cursor: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        use iced::widget::canvas::{Frame, Path, Stroke};
        let mut frame = Frame::new(renderer, bounds.size());
        let active = self.focused || cursor.position_in(bounds).is_some();
        let point = |x: f32, y: f32| iced::Point::new(x + 12.0, y + 12.0);
        let inset = if active { 5.0 } else { 8.0 };
        let cross = Path::new(|path| {
            path.move_to(point(inset, inset));
            path.line_to(point(32.0 - inset, 32.0 - inset));
            path.move_to(point(32.0 - inset, inset));
            path.line_to(point(inset, 32.0 - inset));
        });
        frame.stroke(
            &cross,
            Stroke::default().with_color(self.ink).with_width(1.6),
        );
        for triangle in [
            [(9.0, 0.0), (23.0, 0.0), (16.0, 6.0)],
            [(9.0, 32.0), (23.0, 32.0), (16.0, 26.0)],
            [(0.0, 9.0), (0.0, 23.0), (6.0, 16.0)],
            [(32.0, 9.0), (32.0, 23.0), (26.0, 16.0)],
        ] {
            let arrow = Path::new(|path| {
                path.move_to(point(triangle[0].0, triangle[0].1));
                path.line_to(point(triangle[1].0, triangle[1].1));
                path.line_to(point(triangle[2].0, triangle[2].1));
                path.close();
            });
            frame.fill(&arrow, self.ink);
        }
        vec![frame.into_geometry()]
    }
}

/// `#details-actions > .dock-delete`: a 56×56 tile outside the bar, on
/// `--surface-1` with a 12px radius and a hairline.
fn delete_button(state: &Silo) -> Element<'static, Message> {
    let focused = state.dock_focused() && state.dock_action() == DockAction::Delete;
    button(
        container(
            iced::widget::canvas::Canvas::new(DeleteMark { ink: TEXT, focused })
                .width(Length::Fixed(56.0))
                .height(Length::Fixed(56.0)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill),
    )
    .width(Length::Fixed(56.0))
    .height(Length::Fixed(56.0))
    .padding(0)
    .on_press(dock_message(DockAction::Delete))
    .style(move |_theme: &Theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if hovered {
                DOCK_HOVER
            } else {
                DOCK_SURFACE
            })),
            text_color: TEXT,
            border: Border {
                color: if focused { live_accent() } else { HAIRLINE },
                width: 1.0,
                radius: 12.0.into(),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    })
    .into()
}

/// Shared button treatment: focus is an accent fill with no border and no size
/// change, so the focused control never shifts its neighbours.
fn dock_style(focused: bool, status: button::Status, idle: Color) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);

    let background = if focused {
        live_accent()
    } else if hovered {
        DOCK_HOVER
    } else {
        Color::TRANSPARENT
    };

    button::Style {
        background: Some(Background::Color(background)),
        text_color: if focused { accent_ink() } else { idle },
        // Focus is a fill, never a border, so nothing appears to resize.
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        },
        shadow: Shadow::default(),
        snap: false,
    }
}

/// Contextual instructions for the details layer.
///
/// The same actions are described with the vocabulary of whichever input is
/// actually available, so a controller user is never told to press Tab and a
/// keyboard-only user is never told to press A.
fn instructions(state: &Silo) -> Element<'_, Message> {
    let key = |label: &'static str| {
        container(
            text(label)
                .size(9)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.72)),
        )
        .padding([3, 4])
        .style(|_: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.09))),
            border: Border {
                radius: 4.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        })
    };
    let label = |value: &'static str| {
        text(value)
            .size(10.5)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.48))
    };
    let hint = row![
        key("A"),
        label("/"),
        key("Enter"),
        label("Select"),
        Space::new().width(Length::Fixed(8.0)),
        key("B"),
        label("/"),
        key("Esc"),
        label("Back"),
        Space::new().width(Length::Fixed(8.0)),
        key("X"),
        label("Hold to delete")
    ]
    .spacing(3)
    .align_y(Alignment::Center);

    // The launch line takes precedence while a session is in flight or just
    // finished: it is the one fact the user needs from outside the library.
    // The hold line takes the place of the dock notice, so starting a hold does
    // not add a line and shift the layout.
    if let Some(progress) = state.hold_ring_progress() {
        // `.uninstall-hold-key`: the ring closes as the hold runs, then the
        // percentage, so the gesture is legible without reading the number.
        return iced::widget::column![
            hint,
            iced::widget::row![
                crate::holdring::hold_ring(progress, 14.0),
                text(format!(
                    "Hold to delete — {}%  ·  release to cancel",
                    (progress * 100.0).round() as u32
                ))
                .size(11)
                .color(FAINT),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(6)
        .into();
    }
    // The reference shows no second line at rest: only a launch status, or the
    // reason the focused action is unavailable, earns one below the hints.
    let secondary = if let Some(status) = state.launch_status() {
        Some(status.line().to_string())
    } else {
        state
            .dock_availability(state.dock_action())
            .reason()
            .map(str::to_string)
    };
    let secondary = if state.notice().is_empty() {
        secondary
    } else {
        Some(state.notice().to_string())
    };
    match secondary {
        Some(line) => iced::widget::column![hint, text(line).size(11).color(FAINT)]
            .spacing(6)
            .into(),
        None => hint.into(),
    }
}

fn footer(state: &Silo) -> Element<'_, Message> {
    let mut line: Vec<Element<'_, Message>> = Vec::new();
    if let Some(warning) = state.warning() {
        line.push(
            text(warning.to_string())
                .size(12)
                .color(live_accent())
                .into(),
        );
    }
    if state.mode() == LibraryMode::Browsing {
        let hint = if state.controller().is_some() {
            "D-pad  Navigate      A  Details      LB / RB  Previous / next"
        } else {
            "↑ ↓  Previous / next      →  Details"
        };
        line.push(text(hint).size(12).color(FAINT).into());
    }
    if line.is_empty() {
        return Space::new()
            .width(Length::Fill)
            .height(Length::Fixed(FOOTER_HEIGHT))
            .into();
    }
    row(line)
        .spacing(24)
        .height(Length::Fixed(FOOTER_HEIGHT))
        .into()
}

/// `#online-art-overlay`: the 560 x 400 card. `#online-art-modal` is
/// `min-height: 400px` with the 24px `.glass-panel` padding and 1px hairline,
/// so its content box is 510 x 350: a 60.5px header, a 38px search row with
/// 16px below, a 14px stage row with 12px below, the scrolling results, and
/// the 52px footer 16px below them. Iced draws the 1px hairline inside the
/// box, so the padding is 25px to put the content at x 513, y 257.
fn online_art_layer<'a>(state: &'a Silo, modal: &'a ModalState) -> Element<'a, Message> {
    use crate::onlineart::Stage;

    let Some(picker) = state.online_art() else {
        return Space::new().width(Length::Fill).height(Length::Fill).into();
    };
    let kind = picker.kind();

    // `.panel-title`: 15px, line 19.5px, 4px below; `#online-art-sub`: 14px,
    // line 21px, 16px below. Together 60.5px.
    let header = container(
        iced::widget::column![
            container(
                text(modal.modal().title())
                    .size(15)
                    .color(TEXT)
                    .font(crate::ui_font(iced::font::Weight::Semibold)),
            )
            .height(Length::Fixed(19.5))
            .align_y(Alignment::Center),
            container(text(kind.sub()).size(14).color(MUTED))
                .height(Length::Fixed(21.0))
                .align_y(Alignment::Center),
        ]
        .spacing(4.0),
    )
    .padding(Padding {
        bottom: 16.0,
        ..Padding::ZERO
    })
    .width(Length::Fill);

    // `.online-art-search-row`: 38px tall, 8px gap, 16px below. The field is
    // `height: 38px; padding: 0 13px` and takes the rest of the row; the button
    // is `min-width: 96px` and stretches to the row.
    let search: Element<'a, Message> =
        iced::widget::text_input("Search game title…", picker.query.as_str())
            .id(iced::widget::Id::new("online-art-search"))
            .size(14)
            .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(38.0)))
            .padding([0, 13])
            .width(Length::Fill)
            .on_input(Message::OnlineArtQuery)
            .on_submit(Message::OnlineArtSearch)
            .style(page_input_style)
            .into();
    // `#online-art-search:focus` (style.css:5442) is an accent line under a
    // 2px accent halo; `page_input_style` draws the line, the ring draws the halo.
    let search = iced::Element::new(FieldRing {
        child: search,
        look: FieldLook {
            body: false,
            fill: Color::TRANSPARENT,
            line: Color::TRANSPARENT,
            radius: 8.0,
            halo_alpha: SEARCH_HALO_ALPHA,
        },
    });
    let search_row = container(
        row![
            search,
            button(text("Search").size(14).color(Color::WHITE))
                .width(Length::Fixed(96.0))
                .height(Length::Fixed(38.0))
                .padding([0, 16])
                .on_press(Message::OnlineArtSearch)
                .style(glass_button_style),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding(Padding {
        bottom: 16.0,
        ..Padding::ZERO
    })
    .width(Length::Fill);

    // `.online-art-stagebar`: one 14px row, 12px below; the monitor sits at
    // the right end when the gallery is showing. `#online-art-stage` is
    // `font-family: var(--font-mono)` (JetBrains Mono, tokens.css:140),
    // 11px, `color: var(--text-muted)` (style.css:5479-5482 at 74984cf) in
    // both stages; only `#online-art-monitor` is `var(--text-faint)
    // (style.css:5484-5488)`. The reference loads JetBrains Mono at 500 and
    // 700 only (tokens.css:17-18), so the Medium face is the one it draws.
    let stage_line = match picker.stage() {
        Stage::Search => "1 · Choose the game".to_string(),
        Stage::Gallery => picker.gallery_line(),
    };
    let mut stage_children: Vec<Element<'a, Message>> = vec![
        text(stage_line)
            .size(11)
            .font(crate::mono_font())
            .color(MUTED)
            .into(),
    ];
    if picker.stage() == Stage::Gallery {
        stage_children.push(Space::new().width(Length::Fill).into());
        let monitor = picker.monitor.as_deref().unwrap_or("Monitor unknown");
        stage_children.push(text(monitor).size(10).color(FAINT).into());
    }
    let stagebar = container(
        row(stage_children)
            .spacing(8)
            .height(Length::Fixed(14.0))
            .align_y(Alignment::Center),
    )
    .padding(Padding {
        bottom: 12.0,
        ..Padding::ZERO
    })
    .width(Length::Fill);

    // `#online-art-results`: the only part that scrolls, 141.5px at stage 1.
    let results = viewport_scroll(online_art_body(state), 141.5);

    // `.online-art-footer`: 16px above, a 1px hairline, 12px below it and 39px
    // buttons at the right edge. `#btn-art-apply` has 24px side padding;
    // `#btn-online-art-cancel` 16px; the gap is 8px.
    let mut buttons: Vec<Element<'a, Message>> = vec![Space::new().width(Length::Fill).into()];
    for (index, choice) in modal.modal().choices().iter().enumerate() {
        let label = match choice {
            ModalChoice::UseThisLogo => kind.apply_label(),
            _ => choice.label(),
        };
        let side = match choice {
            ModalChoice::UseThisLogo => 24.0,
            _ => 16.0,
        };
        buttons.push(online_art_button(
            *choice,
            index,
            label,
            online_art_button_width(*choice, kind),
            side,
        ));
    }
    let rule = container(Space::new().width(Length::Fill).height(Length::Fixed(1.0)))
        .width(Length::Fill)
        .style(|_: &Theme| container::Style {
            background: Some(Background::Color(HAIRLINE)),
            ..container::Style::default()
        });
    let footer = container(
        iced::widget::column![
            rule,
            container(row(buttons).spacing(8).align_y(Alignment::Center)).padding(Padding {
                top: 12.0,
                ..Padding::ZERO
            }),
        ]
        .spacing(0.0),
    )
    .padding(Padding {
        top: 16.0,
        ..Padding::ZERO
    })
    .width(Length::Fill);

    let card: Element<'a, Message> = container(
        iced::widget::column![header, search_row, stagebar, results, footer]
            .spacing(0.0)
            .align_x(Alignment::Start),
    )
    .width(Length::Fixed(560.0))
    .height(Length::Fixed(400.0))
    .padding(25.0)
    .style(modal_card_style)
    .into();

    modal_scrim(card)
}

/// One `#online-art-footer` button: 39px tall, 14px text, 8px radius, on the
/// reference's own width (`padding: 10px 16px`, 24px for Apply, plus the 14px
/// Inter label and the 1px hairline): Cancel 80.5px, "Use this logo" 137.5px,
/// "Use this wallpaper" 174.5px. No button wears a ring: the reference focuses
/// the search field when the overlay opens.
fn online_art_button(
    choice: ModalChoice,
    index: usize,
    label: &'static str,
    width: f32,
    side: f32,
) -> Element<'static, Message> {
    button(text(label).size(14).color(availability_color(choice)))
        .width(Length::Fixed(width))
        .height(Length::Fixed(39.0))
        .padding(Padding {
            top: 0.0,
            right: side,
            bottom: 0.0,
            left: side,
        })
        .on_press(Message::ModalButton(index))
        .style(move |_theme: &Theme, status| {
            dialog_button_style(status, availability_color(choice))
        })
        .into()
}

/// The reference's footer button widths: the `.glass-btn` text at 14px Inter
/// plus the 1px hairline and the side padding.
fn online_art_button_width(choice: ModalChoice, kind: crate::onlineart::Kind) -> f32 {
    match choice {
        ModalChoice::UseThisLogo => match kind {
            crate::onlineart::Kind::Logo => 137.5,
            crate::onlineart::Kind::Wallpaper => 174.5,
        },
        _ => 80.5,
    }
}

/// `#online-art-results`: stage 1 is the match list, stage 2 the gallery of
/// that game's art. Cards carry their own thumbnail, and Apply downloads the
/// chosen one into the form's artwork slot.
fn online_art_body<'a>(state: &'a Silo) -> Element<'a, Message> {
    use crate::onlineart::Stage;

    let Some(picker) = state.online_art() else {
        return Space::new().height(Length::Fixed(0.0)).into();
    };

    let mut rows: Vec<Element<'a, Message>> = Vec::new();

    match picker.stage() {
        Stage::Search => {
            // The matches, best first: a row each, with the release year when
            // SteamGridDB gives one. An empty field shows nothing here, as the
            // reference's stage 1 does (`showStageA` hides `#online-art-empty`).
            // `.online-art-loading`: "Searching…" 12px muted, 8px above and below.
            if picker.busy {
                rows.push(
                    container(text("Searching…").size(12).color(MUTED))
                        .padding(Padding {
                            top: 8.0,
                            bottom: 8.0,
                            ..Padding::ZERO
                        })
                        .into(),
                );
            }
            for (index, game) in picker.games.iter().take(7).enumerate() {
                let label = match game.year.as_deref() {
                    Some(year) if !year.is_empty() => format!("{}  ·  {year}", game.name),
                    _ => game.name.clone(),
                };
                rows.push(
                    button(text(label).size(12).color(TEXT))
                        .width(Length::Fill)
                        .padding([8, 10])
                        .on_press(Message::OnlineArtPickGame(index))
                        .style(|_theme: &Theme, status| {
                            let hovered =
                                matches!(status, button::Status::Hovered | button::Status::Pressed);
                            button::Style {
                                background: Some(Background::Color(Color::from_rgba(
                                    1.0,
                                    1.0,
                                    1.0,
                                    if hovered { 0.08 } else { 0.03 },
                                ))),
                                text_color: TEXT,
                                border: Border {
                                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.08),
                                    width: 1.0,
                                    radius: 6.0.into(),
                                },
                                ..button::Style::default()
                            }
                        })
                        .into(),
                );
            }
        }
        Stage::Gallery => {
            // No kind segment: the overlay's slot is fixed by the button that
            // opened it, as in the reference's `#online-art-modal`.

            // Four cards a row. Each card is the thumbnail when it has arrived,
            // otherwise a plain plate, with the size under it.
            let mut grid: Vec<Element<'a, Message>> = Vec::new();
            for (index, _art) in picker.arts.iter().enumerate() {
                let selected = index == picker.selected;
                let thumb: Element<'a, Message> = match picker.thumbs.get(index) {
                    Some(Some(bytes)) => {
                        iced::widget::image(iced::widget::image::Handle::from_bytes(bytes.clone()))
                            .width(Length::Fill)
                            .height(Length::Fixed(56.0))
                            .content_fit(iced::ContentFit::Cover)
                            .into()
                    }
                    _ => container(Space::new().width(Length::Fill).height(Length::Fixed(56.0)))
                        .style(|_: &Theme| container::Style {
                            background: Some(Background::Color(Color::from_rgba(
                                1.0, 1.0, 1.0, 0.05,
                            ))),
                            ..container::Style::default()
                        })
                        .into(),
                };
                // `describeWallpaper`'s label, after the size and kind.
                let fit = state
                    .display()
                    .map(|display| {
                        silo_core::metadata::describe_wallpaper(
                            picker.arts[index].width,
                            picker.arts[index].height,
                            Some(display.screen()),
                        )
                        .label
                    })
                    .unwrap_or("Size unknown");
                let caption = format!("{} · {fit}", picker.caption(index));
                let card = button(
                    iced::widget::column![thumb, text(caption).size(9).color(FAINT),].spacing(4),
                )
                .width(Length::Fill)
                .padding(4)
                .on_press(Message::OnlineArtSelect(index))
                .style(move |_theme: &Theme, status| {
                    let hovered =
                        matches!(status, button::Status::Hovered | button::Status::Pressed);
                    button::Style {
                        background: Some(Background::Color(Color::from_rgba(
                            1.0,
                            1.0,
                            1.0,
                            if hovered { 0.08 } else { 0.02 },
                        ))),
                        text_color: TEXT,
                        border: Border {
                            color: if selected {
                                Color::WHITE
                            } else {
                                Color::from_rgba(1.0, 1.0, 1.0, 0.1)
                            },
                            width: if selected { 2.0 } else { 1.0 },
                            radius: 8.0.into(),
                        },
                        ..button::Style::default()
                    }
                });
                grid.push(card.into());
            }
            let mut lines: Vec<Element<'a, Message>> = Vec::new();
            let mut cells: Vec<Element<'a, Message>> = Vec::new();
            for card in grid {
                cells.push(card);
                if cells.len() == crate::onlineart::COLUMNS {
                    lines.push(row(std::mem::take(&mut cells)).spacing(8).into());
                }
            }
            if !cells.is_empty() {
                lines.push(row(cells).spacing(8).into());
            }
            if !lines.is_empty() {
                rows.push(iced::widget::column(lines).spacing(8).into());
            }

            // The reference's "Show more": one more page, appended to the grid.
            if picker.more {
                rows.push(small_button("Show more", Message::OnlineArtMore));
            }

            // The chosen card, and the button that downloads it.
            let preview = picker
                .selected_art()
                .map(|_| picker.caption(picker.selected))
                .unwrap_or_else(|| "Choose a card.".to_string());
            rows.push(
                row![
                    text(preview).size(11).color(MUTED).width(Length::Fill),
                    small_button("Apply", Message::OnlineArtApply),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .into(),
            );
        }
    }

    if picker.busy && picker.stage() == Stage::Gallery {
        rows.push(text("Working…").size(11).color(FAINT).into());
    }
    // `#online-art-empty`: padding 20px 0, a 13px muted line and a 12px muted
    // hint 3px under it.
    if let Some(empty) = picker.empty.as_ref() {
        rows.push(online_art_message(
            empty, 22.0, 20.0, 1.0, 13.0, 12.0, MUTED,
        ));
    }
    // `#online-art-notice`: padding 8px 0, a 12px `--warn` line and an 11px
    // muted hint 3px under it, at the top of `#online-art-results`.
    if let Some(notice) = picker.notice.as_ref() {
        rows.push(online_art_message(notice, 10.0, 8.0, 0.0, 12.0, 11.0, WARN));
    }

    iced::widget::column(rows).spacing(10).into()
}

/// `#online-art-notice` and `#online-art-empty`: a full-width column with one
/// line, an optional hint under it, and padding above and below. iced draws
/// text a little higher in its line box than the reference browser does, so
/// the reference's 3px gap and 8/20px padding are tuned here (`gap`,
/// `pad_top`, `pad_bottom`) until the capture's ink rows land on the
/// reference's.
fn online_art_message<'a>(
    message: &'a crate::onlineart::Notice,
    pad_top: f32,
    pad_bottom: f32,
    gap: f32,
    line_size: f32,
    hint_size: f32,
    line_color: Color,
) -> Element<'a, Message> {
    let mut lines = iced::widget::column![
        text(message.line.as_str())
            .size(line_size)
            .color(line_color)
    ];
    if let Some(hint) = message.hint.as_deref() {
        lines = lines.push(text(hint).size(hint_size).color(MUTED));
    }
    container(lines.spacing(gap))
        .padding(Padding {
            top: pad_top,
            bottom: pad_bottom,
            ..Padding::ZERO
        })
        .width(Length::Fill)
        .into()
}

/// `.glass-btn`: white 10% fill under an 18% hairline, 16% on hover.
fn glass_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(Background::Color(Color::from_rgba(
            1.0,
            1.0,
            1.0,
            if hovered { 0.16 } else { 0.10 },
        ))),
        text_color: Color::WHITE,
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.18),
            width: 1.0,
            radius: 8.0.into(),
        },
        ..button::Style::default()
    }
}

/// The small glass button the art gallery uses for Show more and Apply.
fn small_button<'a>(label: &'a str, message: Message) -> Element<'a, Message> {
    button(text(label).size(11).color(Color::WHITE))
        .padding(Padding {
            top: 8.0,
            right: 14.0,
            bottom: 8.0,
            left: 14.0,
        })
        .on_press(message)
        .style(glass_button_style)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_details_column_keeps_four_statistics_on_screen() {
        let viewport = iced::Size::new(1536.0, 864.0);
        let metrics = Metrics::for_viewport(viewport);
        let used = PADDING * 2.0 + LOGO_WIDTH + ROW_GAP + metrics.details_width;
        assert!(
            used <= viewport.width,
            "logo, gap and details column need {used}px of {}",
            viewport.width
        );
        // Reserve room for the four values and their three gaps.
        let stage = metrics.details_width - 3.0 * 56.0 - 260.0;
        assert!(
            stage > 100.0,
            "the stage gets {stage}px past the playtime's column"
        );
    }

    #[test]
    fn the_page_shell_pins_the_reference_scale() {
        // `tokens.css` pins `--ui-scale: 1`, so the page type and control
        // heights are the reference's own pixels at every window size.
        assert!((ui_scale(iced::Size::new(1920.0, 1080.0)) - 1.0).abs() < 1e-6);
        assert!((ui_scale(iced::Size::new(1536.0, 864.0)) - 1.0).abs() < 1e-6);
        assert!((ui_scale(iced::Size::new(3840.0, 2160.0)) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_page_panel_keeps_the_reference_gutter_and_cap() {
        // At a 1228px viewport the gutter is 2vw (24.5px a side); a wide window
        // stops at the 1200px panel.
        let narrow = page_width(iced::Size::new(1228.8, 691.2));
        assert!((narrow - (1228.8 - 24.576 * 2.0)).abs() < 0.01);
        assert_eq!(page_width(iced::Size::new(2560.0, 1440.0)), PAGE_MAX_WIDTH);
    }

    #[test]
    fn the_ink_shadow_matches_the_token() {
        // `--ink-shadow: 0 1px 12px rgba(0, 0, 0, 0.60)`; the offset pass is one
        // pixel down and has no horizontal component.
        assert_eq!(INK_SHADOW.r, 0.0);
        assert_eq!(INK_SHADOW.g, 0.0);
        assert_eq!(INK_SHADOW.b, 0.0);
        assert!((INK_SHADOW.a - 0.60).abs() < f32::EPSILON);
        assert!((INK_SHADOW_OFFSET - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn the_details_scrim_fades_in_from_the_logo_side() {
        let Gradient::Linear(linear) = details_scrim_gradient();
        let stops: Vec<_> = linear.stops.iter().flatten().collect();
        assert_eq!(stops.len(), 2);
        assert_eq!(stops[0].offset, 0.0);
        assert_eq!(stops[0].color.a, 0.0, "the wash must not touch the logo");
        assert_eq!(stops[1].offset, 1.0);
        assert!((stops[1].color.a - 0.30).abs() < f32::EPSILON);

        // The wash must run left to right. Iced measures the angle from up, so
        // the gradient's own vector is the check that matters.
        let bounds =
            iced::Rectangle::new(iced::Point::new(0.0, 0.0), iced::Size::new(400.0, 100.0));
        let (start, end) = linear.angle.to_distance(&bounds);
        assert!((start.x - 0.0).abs() < 0.01, "starts at {start:?}");
        assert!((end.x - 400.0).abs() < 0.01, "ends at {end:?}");
        assert!((start.y - 50.0).abs() < 0.01, "is horizontal at {start:?}");
    }

    #[test]
    fn a_narrow_window_still_gives_the_details_a_column() {
        let metrics = Metrics::for_viewport(iced::Size::new(800.0, 600.0));
        assert!(metrics.details_width >= 360.0);
        assert!(metrics.row_top >= 0.0);
    }
    #[test]
    fn the_back_chevron_uses_the_reference_path() {
        let [start, elbow, end] = chevron_points(16.0, 16.0);
        assert_eq!((start.x, start.y), (10.0, 3.0));
        assert_eq!((elbow.x, elbow.y), (5.0, 8.0));
        assert_eq!((end.x, end.y), (10.0, 13.0));

        // A left-pointing chevron: the elbow is the leftmost point and the two
        // tips share a column, which is what makes it read as a left arrow.
        let [start, elbow, end] = chevron_points(32.0, 32.0);
        assert!(elbow.x < start.x && elbow.x < end.x);
        assert_eq!(start.x, end.x);
        assert!(start.y < elbow.y && elbow.y < end.y);
    }

    #[test]
    fn the_trend_line_sits_on_its_baseline_and_keeps_the_reference_headroom() {
        // `renderTrendLine`: 8px side padding, an 18px top, a baseline 16px
        // above the box and a 12% headroom over the peak.
        let (points, baseline) = trend_points(&[0.0, 100.0, 0.0], 300.0, 200.0, 1.0);
        assert_eq!(baseline, 184.0);
        assert_eq!(points[0].x, 8.0);
        assert_eq!(points[2].x, 292.0);
        assert_eq!(points[0].y, baseline, "a day with nothing sits on the base");
        assert_eq!(points[1].x, 150.0);
        let expected = 18.0 + (1.0 - 100.0 / 112.0) * (baseline - 18.0);
        assert!(
            (points[1].y - expected).abs() < 0.01,
            "peak at {}",
            points[1].y
        );
        assert!(
            points[1].y > 18.0,
            "the peak keeps the reference's headroom"
        );
    }

    #[test]
    fn a_single_day_is_centred_in_the_plot() {
        let (points, _) = trend_points(&[5.0], 300.0, 200.0, 1.0);
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].x, 150.0);
        assert!(trend_points(&[], 300.0, 200.0, 1.0).0.is_empty());
    }
}
