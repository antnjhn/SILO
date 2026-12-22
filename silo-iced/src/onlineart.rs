//! `#online-art-overlay` — the SteamGridDB art browser from `artpicker.js`.
//!
//! Two stages, as in the reference:
//!
//! 1. **Search.** A title goes to SteamGridDB and the confident matches come
//!    back as a list. The game the Add/Edit form is showing seeds the field.
//! 2. **Gallery.** One page of that game's art for the kind its field group
//!    opened with (the Background wallpaper group is `heroes`, the Logo group
//!    is `logos`), each card carrying its thumbnail, size
//!    and kind. Choosing a card previews it; Apply downloads it and hands the
//!    file to the form's artwork slot, which the existing filing path copies
//!    into the artwork folder on save.
//!
//! The reference's card says how SILO will render the wallpaper (monitor fit,
//! cropping); that description belongs to the display settings the native shell
//! does not have yet, so the preview shows size and kind only.
//!
//! Network work runs on a worker thread; this module holds only state.

use silo_core::metadata::{SgdbArt, SgdbGame};

/// Which art slot the gallery is browsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Wallpaper,
    Logo,
}

impl Kind {
    /// The kind a field group's Search online button opens: the Logo group
    /// searches logos, the Background wallpaper group searches heroes.
    pub fn of_role(role: crate::artpicker::Role) -> Kind {
        match role {
            crate::artpicker::Role::Logo => Kind::Logo,
            crate::artpicker::Role::Wallpaper => Kind::Wallpaper,
        }
    }

    /// `#online-art-sub`, word for word, for the slot the overlay was opened
    /// for.
    pub fn sub(self) -> &'static str {
        match self {
            Kind::Logo => "Search a game, then pick its logo.",
            Kind::Wallpaper => "Search a game, then pick its wallpaper.",
        }
    }

    /// `#btn-art-apply` for the slot the overlay was opened for.
    pub fn apply_label(self) -> &'static str {
        match self {
            Kind::Logo => "Use this logo",
            Kind::Wallpaper => "Use this wallpaper",
        }
    }

    /// The SteamGridDB collection, which is what the API calls the slot.
    pub fn sgdb(self) -> &'static str {
        match self {
            Kind::Wallpaper => "heroes",
            Kind::Logo => "logos",
        }
    }

    /// The artwork slot the downloaded file belongs in.
    pub fn role(self) -> crate::artpicker::Role {
        match self {
            Kind::Wallpaper => crate::artpicker::Role::Wallpaper,
            Kind::Logo => crate::artpicker::Role::Logo,
        }
    }
}

/// Which of the two stages the overlay is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Search,
    Gallery,
}

/// `KEY_HINT` in `artpicker.js`: the hint line under a failed search or gallery load.
pub const KEY_HINT: &str = "Add your free key in Settings → SteamGridDB.";

/// `SGDB_NO_KEY` in `src-tauri/src/metadata.rs`: the error line when the
/// settings hold no SteamGridDB key.
pub const NO_KEY: &str = "SteamGridDB API key is not set. Add it in Settings.";

/// One of the two-line result messages: `#online-art-notice` (a `--warn` line
/// and a muted hint) and `#online-art-empty` (two muted lines) share this shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub line: String,
    pub hint: Option<String>,
}

impl Notice {
    /// A single muted line.
    pub fn line(line: impl Into<String>) -> Self {
        Self {
            line: line.into(),
            hint: None,
        }
    }

    /// A line with a hint under it.
    pub fn with_hint(line: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            line: line.into(),
            hint: Some(hint.into()),
        }
    }

    /// The notice a missing key shows: the backend's error line and `KEY_HINT`.
    pub fn no_key() -> Self {
        Self::with_hint(NO_KEY, KEY_HINT)
    }
}

/// Everything the overlay draws.
#[derive(Debug, Clone, Default)]
pub struct Picker {
    pub query: String,
    pub stage: Option<Stage>,
    pub kind: Option<Kind>,
    pub games: Vec<SgdbGame>,
    pub game: Option<SgdbGame>,
    pub arts: Vec<SgdbArt>,
    /// One thumbnail per art, in the same order; `None` until it arrives.
    pub thumbs: Vec<Option<Vec<u8>>>,
    pub selected: usize,
    pub busy: bool,
    /// `#online-art-notice`: a failed search or gallery load.
    pub notice: Option<Notice>,
    /// `#online-art-empty`: a search that returned no games.
    pub empty: Option<Notice>,
    /// The title the gallery is showing, for the stage line.
    pub gallery_title: String,
    /// The SteamGridDB page the grid currently holds (0-based).
    pub page: u32,
    /// Whether SteamGridDB has more pages after [`Self::page`].
    pub more: bool,
    /// `#online-art-monitor`: `1920 × 1080`, or nothing when unknown.
    pub monitor: Option<String>,
}

impl Picker {
    /// A fresh picker for one slot. The kind is fixed for the life of the
    /// overlay: the reference has no kind switch inside it.
    pub fn new(kind: Kind) -> Self {
        Self {
            stage: Some(Stage::Search),
            kind: Some(kind),
            ..Self::default()
        }
    }

    /// Open for the slot the pressed button belongs to, with the form's game
    /// name in the field, as the reference does.
    pub fn open(&mut self, kind: Kind, name: &str) {
        *self = Self::new(kind);
        self.query = name.to_string();
    }

    pub fn stage(&self) -> Stage {
        self.stage.unwrap_or(Stage::Search)
    }

    pub fn kind(&self) -> Kind {
        self.kind.unwrap_or(Kind::Wallpaper)
    }

    pub fn selected_art(&self) -> Option<&SgdbArt> {
        self.arts.get(self.selected)
    }

    /// The stage line above the gallery, `2 · Wallpapers for Hollow Knight`.
    pub fn gallery_line(&self) -> String {
        let noun = match self.kind() {
            Kind::Wallpaper => "Wallpapers",
            Kind::Logo => "Logos",
        };
        format!("2 · {noun} for {}", self.gallery_title)
    }

    /// Move the gallery selection, clamped rather than wrapped: the cards are a
    /// row-major grid and wrapping off the last card would feel like a jump.
    pub fn step(&mut self, delta: i32) {
        if self.arts.is_empty() {
            return;
        }
        let last = self.arts.len() - 1;
        let next = self.selected as i32 + delta;
        self.selected = next.clamp(0, last as i32) as usize;
    }

    /// Move a whole row in the four-column grid.
    pub fn row_step(&mut self, delta: i32) {
        if self.arts.is_empty() {
            return;
        }
        let columns = COLUMNS as i32;
        let last = self.arts.len() as i32 - 1;
        let next = (self.selected as i32 + delta * columns).clamp(0, last);
        self.selected = next as usize;
    }

    /// The art arrives; the first card starts selected, as it does in the
    /// reference's gallery.
    pub fn show_arts(&mut self, arts: Vec<SgdbArt>) {
        self.selected = 0;
        self.thumbs = vec![None; arts.len()];
        self.arts = arts;
        self.stage = Some(Stage::Gallery);
        self.busy = false;
        if self.arts.is_empty() {
            self.notice = Some(Notice::line("That game has no art in this slot yet."));
        }
    }

    /// A page of art with its place in the catalogue, replacing the grid.
    pub fn show_page(&mut self, arts: Vec<SgdbArt>, page: u32, more: bool) {
        self.show_arts(arts);
        self.page = page;
        self.more = more;
    }

    /// The next page, appended to the grid. The selection does not move, so the
    /// card under the cursor stays where it is.
    pub fn append_page(&mut self, arts: Vec<SgdbArt>, page: u32, more: bool) {
        self.thumbs.extend(arts.iter().map(|_| None));
        self.arts.extend(arts);
        self.page = page;
        self.more = more;
        self.busy = false;
    }

    pub fn thumb(&mut self, index: usize, bytes: Vec<u8>) {
        if let Some(slot) = self.thumbs.get_mut(index) {
            *slot = Some(bytes);
        }
    }

    /// A card's caption: `1920 × 1080 · PNG`, and the style when SteamGridDB
    /// names one.
    pub fn caption(&self, index: usize) -> String {
        let Some(art) = self.arts.get(index) else {
            return String::new();
        };
        let mime = art
            .mime
            .rsplit('/')
            .next()
            .unwrap_or("image")
            .to_uppercase();
        let mut line = format!("{} × {} · {}", art.width, art.height, mime);
        if let Some(style) = art.style.as_deref()
            && !style.trim().is_empty()
        {
            line.push_str(" · ");
            line.push_str(style.trim());
        }
        line
    }
}

/// One page of art, its thumbnails and the catalogue's position after it.
pub type Gallery = (Vec<SgdbArt>, Vec<Option<Vec<u8>>>, u32, bool);

/// Cards per row in the gallery, as `.online-art-grid` uses four.
pub const COLUMNS: usize = 4;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_page_appends_and_keeps_the_selection() {
        let mut picker = Picker::new(Kind::Wallpaper);
        picker.show_page(vec![art(1, 1920, 620), art(2, 3840, 1240)], 0, true);
        picker.step(1);
        assert_eq!(picker.selected, 1);
        picker.append_page(vec![art(3, 1920, 620), art(4, 3840, 1240)], 1, false);
        assert_eq!(picker.arts.len(), 4);
        assert_eq!(picker.thumbs.len(), 4);
        assert_eq!(picker.selected, 1, "the card under the cursor stays put");
        assert_eq!(picker.page, 1);
        assert!(!picker.more);
    }

    fn game(name: &str) -> SgdbGame {
        SgdbGame {
            id: "7".to_string(),
            name: name.to_string(),
            year: None,
        }
    }

    fn art(id: u32, width: u32, height: u32) -> SgdbArt {
        SgdbArt {
            id,
            url: format!("https://cdn.example/{id}.png"),
            thumb: format!("https://cdn.example/{id}t.png"),
            width,
            height,
            mime: "image/png".to_string(),
            style: None,
            author: None,
            animated: false,
        }
    }

    #[test]
    fn opening_the_picker_seeds_the_field_with_the_forms_title() {
        let mut picker = Picker::new(Kind::Logo);
        picker.open(Kind::Logo, "Hollow Knight");
        assert_eq!(picker.query, "Hollow Knight");
        assert_eq!(picker.stage(), Stage::Search);
        assert_eq!(picker.kind(), Kind::Logo, "the Logo group opens logos");
        assert!(picker.thumbs.is_empty());
    }

    #[test]
    fn each_slot_brings_its_own_collection_copy_and_apply_label() {
        assert_eq!(Kind::of_role(crate::artpicker::Role::Logo), Kind::Logo);
        assert_eq!(
            Kind::of_role(crate::artpicker::Role::Wallpaper),
            Kind::Wallpaper
        );
        assert_eq!(Kind::Logo.sgdb(), "logos");
        assert_eq!(Kind::Wallpaper.sgdb(), "heroes");
        assert_eq!(Kind::Logo.sub(), "Search a game, then pick its logo.");
        assert_eq!(
            Kind::Wallpaper.sub(),
            "Search a game, then pick its wallpaper."
        );
        assert_eq!(Kind::Logo.apply_label(), "Use this logo");
        assert_eq!(Kind::Wallpaper.apply_label(), "Use this wallpaper");
        let mut picker = Picker::new(Kind::Wallpaper);
        picker.open(Kind::Wallpaper, "Hollow Knight");
        assert_eq!(
            picker.kind(),
            Kind::Wallpaper,
            "the wallpaper group opens heroes"
        );
    }

    #[test]
    fn the_gallery_clamps_its_selection_and_keeps_a_thumbnail_per_card() {
        let mut picker = Picker::new(Kind::Wallpaper);
        picker.show_arts(vec![art(1, 1920, 620), art(2, 3840, 1240)]);
        assert_eq!(picker.stage(), Stage::Gallery);
        assert_eq!(picker.thumbs.len(), 2, "one slot per card");
        assert_eq!(picker.selected, 0);
        picker.step(-1);
        assert_eq!(picker.selected, 0, "the first card does not wrap");
        picker.step(1);
        assert_eq!(picker.selected, 1);
        picker.step(5);
        assert_eq!(picker.selected, 1, "the last card does not wrap");
        picker.row_step(-1);
        assert_eq!(picker.selected, 0);
    }

    #[test]
    fn an_empty_gallery_says_so_instead_of_selecting_nothing() {
        let mut picker = Picker::new(Kind::Wallpaper);
        picker.show_arts(Vec::new());
        assert_eq!(picker.selected_art(), None);
        assert_eq!(
            picker.notice.as_ref().map(|notice| notice.line.as_str()),
            Some("That game has no art in this slot yet.")
        );
        picker.step(1);
        assert_eq!(picker.selected, 0);
    }

    #[test]
    fn the_no_key_notice_carries_the_reference_copy() {
        let notice = Notice::no_key();
        assert_eq!(
            notice.line,
            "SteamGridDB API key is not set. Add it in Settings."
        );
        assert_eq!(
            notice.hint.as_deref(),
            Some("Add your free key in Settings → SteamGridDB.")
        );
    }

    #[test]
    fn the_caption_reads_the_size_kind_and_style() {
        let mut picker = Picker::new(Kind::Wallpaper);
        picker.show_arts(vec![art(1, 3840, 1240)]);
        assert_eq!(picker.caption(0), "3840 × 1240 · PNG");
        picker.arts[0].style = Some("alternate".to_string());
        assert_eq!(picker.caption(0), "3840 × 1240 · PNG · alternate");
    }

    #[test]
    fn the_kinds_map_to_the_servers_collections_and_the_artwork_slots() {
        assert_eq!(Kind::Wallpaper.sgdb(), "heroes");
        assert_eq!(Kind::Logo.sgdb(), "logos");
        assert_eq!(
            Kind::Logo.role(),
            crate::artpicker::Role::Logo,
            "a logo lands in the logo slot"
        );
        let mut picker = Picker::new(Kind::Wallpaper);
        picker.game = Some(game("Celeste"));
        picker.gallery_title = "Celeste".to_string();
        assert_eq!(picker.gallery_line(), "2 · Wallpapers for Celeste");
    }
}
