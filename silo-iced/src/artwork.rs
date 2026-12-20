//! Decoded-artwork cache.
//!
//! Decoding a 4K wallpaper is expensive, so a decoded image is kept only as
//! long as it is useful and only while the cache stays inside a fixed budget.
//! The cache is an LRU over bytes actually held in memory: every entry knows its
//! decoded pixel size, and inserting an entry evicts the least recently used
//! ones until the budget is met again. There is no "preload the library" path —
//! the application asks for one visible image plus at most one ahead.
//!
//! Entries are keyed by path *and* fingerprint (size and modification time), so
//! an artwork file replaced on disk is decoded again instead of the previous
//! pixels being shown forever.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use iced::widget::image::Handle;

/// The decoded size limit for a background. A 1920-wide wallpaper fits without
/// scaling; anything larger is reduced, which bounds memory per entry.
pub const WALLPAPER_MAX_DIMENSION: u32 = 2560;
/// Logos are drawn small, so a much smaller texture is enough.
pub const LOGO_MAX_DIMENSION: u32 = 1024;
/// Decoded artwork this process will keep at once.
pub const DEFAULT_BUDGET_BYTES: usize = 128 * 1024 * 1024;

/// The identity of one file version: its length and modification time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint {
    len: u64,
    modified_nanos: u128,
}

impl Fingerprint {
    pub fn of(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        let modified_nanos = metadata
            .modified()
            .ok()
            .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        Some(Self {
            len: metadata.len(),
            modified_nanos,
        })
    }
}

/// One decoded image, in RGBA8.
#[derive(Debug, Clone)]
pub struct DecodedArtwork {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl DecodedArtwork {
    pub fn byte_size(&self) -> usize {
        self.pixels.len()
    }
}

/// Decode a file, scaling it down so neither side exceeds `max_dimension`.
/// A file that is not a decodable image is an error the caller reports; it is
/// never turned into a blank image.
pub fn decode(path: &Path, max_dimension: u32) -> Result<DecodedArtwork, String> {
    let image = image::open(path).map_err(|error| format!("could not decode artwork: {error}"))?;
    Ok(bounded(image, max_dimension))
}

/// Decode an image already in memory: a remote logo fetched from its stored
/// `http`/`https` URL, which the reference draws with a plain `<img src>`.
pub fn decode_bytes(bytes: &[u8], max_dimension: u32) -> Result<DecodedArtwork, String> {
    let image = image::load_from_memory(bytes)
        .map_err(|error| format!("could not decode artwork: {error}"))?;
    Ok(bounded(image, max_dimension))
}

/// Scale down so neither side exceeds `max_dimension`, then hand back RGBA8.
fn bounded(image: image::DynamicImage, max_dimension: u32) -> DecodedArtwork {
    let limit = max_dimension.max(1);
    let scaled = if image.width() > limit || image.height() > limit {
        image.thumbnail(limit, limit)
    } else {
        image
    };
    let rgba = scaled.to_rgba8();
    DecodedArtwork {
        width: rgba.width(),
        height: rgba.height(),
        pixels: rgba.into_raw(),
    }
}

struct Entry {
    fingerprint: Fingerprint,
    handle: Handle,
    bytes: usize,
    /// Monotonic use counter; the smallest value is evicted first.
    used: u64,
}

/// A bounded LRU of decoded artwork.
#[derive(Debug)]
pub struct ArtworkCache {
    entries: HashMap<PathBuf, Entry>,
    pending: std::collections::HashSet<PathBuf>,
    budget: usize,
    held: usize,
    clock: u64,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Entry")
            .field("bytes", &self.bytes)
            .field("used", &self.used)
            .finish()
    }
}

impl Default for ArtworkCache {
    fn default() -> Self {
        Self::with_budget(DEFAULT_BUDGET_BYTES)
    }
}

impl ArtworkCache {
    pub fn with_default_budget() -> Self {
        Self::default()
    }

    pub fn with_budget(budget: usize) -> Self {
        Self {
            entries: HashMap::new(),
            pending: std::collections::HashSet::new(),
            budget,
            held: 0,
            clock: 0,
        }
    }

    /// The cached handle for `path`, or `None` when it is absent or the file has
    /// changed since it was decoded.
    pub fn lookup(&mut self, path: &Path) -> Option<Handle> {
        let entry = self.entries.get(path)?;
        let current = Fingerprint::of(path);
        if current != Some(entry.fingerprint) {
            let bytes = entry.bytes;
            self.entries.remove(path);
            self.held = self.held.saturating_sub(bytes);
            return None;
        }
        self.clock += 1;
        let clock = self.clock;
        let entry = self.entries.get_mut(path)?;
        entry.used = clock;
        Some(entry.handle.clone())
    }

    /// Insert a decoded image, evicting older entries until the budget holds.
    /// An image larger than the whole budget is simply not cached.
    pub fn insert(
        &mut self,
        path: &Path,
        fingerprint: Fingerprint,
        decoded: &DecodedArtwork,
    ) -> Option<Handle> {
        let bytes = decoded.byte_size();
        if bytes > self.budget {
            return None;
        }
        if let Some(previous) = self.entries.remove(path) {
            self.held = self.held.saturating_sub(previous.bytes);
        }
        self.clock += 1;
        let handle = Handle::from_rgba(decoded.width, decoded.height, decoded.pixels.clone());
        self.entries.insert(
            path.to_path_buf(),
            Entry {
                fingerprint,
                handle: handle.clone(),
                bytes,
                used: self.clock,
            },
        );
        self.held += bytes;

        while self.held > self.budget && !self.entries.is_empty() {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(path, _)| path.clone());
            match oldest {
                Some(path) => {
                    if let Some(entry) = self.entries.remove(&path) {
                        self.held = self.held.saturating_sub(entry.bytes);
                    }
                }
                None => break,
            }
        }
        Some(handle)
    }

    pub fn is_pending(&self, path: &Path) -> bool {
        self.pending.contains(path)
    }

    pub fn mark_pending(&mut self, path: &Path) {
        self.pending.insert(path.to_path_buf());
    }

    pub fn clear_pending(&mut self, path: &Path) {
        self.pending.remove(path);
    }

    /// Forget one path, for a file that was replaced or removed.
    pub fn invalidate(&mut self, path: &Path) {
        if let Some(entry) = self.entries.remove(path) {
            self.held = self.held.saturating_sub(entry.bytes);
        }
        self.pending.remove(path);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn held_bytes(&self) -> usize {
        self.held
    }

    pub fn budget(&self) -> usize {
        self.budget
    }
}

/// Reproduce the wallpaper's CSS stack in the pixels themselves.
///
/// `#bg-wallpaper` is a layer at `opacity: 0.35` over the page's `#05060A`,
/// then `#bg-overlay` is a left-to-right wash
/// (`rgba(6,6,12,.30)` → `.05` at 40% → `.02` at 70% → `.10` at 100%) and its
/// `::after` darkens from the bottom (`rgba(6,6,12,.55)` → `.10` at 25% →
/// transparent at 50%). Iced blends a widget's opacity and its gradient
/// backgrounds in linear light, which does not land on the CSS result, so the
/// whole stack is baked in sRGB values into the pixels.
///
/// The two washes are fixed to the window (`position: fixed; inset: 0`), not to
/// the artwork. A `Cover` cropped picture shows only part of its width — this
/// 3840×1240 wallpaper shows its middle 57% — so each pixel is mapped through
/// the cover transform to its window position before the stops are read.
pub fn dim_wallpaper(art: &mut DecodedArtwork, viewport_width: f32, viewport_height: f32) {
    const TINT: [f32; 3] = [6.0 / 255.0, 6.0 / 255.0, 12.0 / 255.0];
    const BODY: [f32; 3] = [5.0, 6.0, 10.0];
    // Chrome stores the `opacity: 0.35` layer with an 8-bit premultiplied
    // alpha of 89/255 and floors the body showing through it; that quantisation
    // is visible as one level on white pixels.
    let layer_alpha: f32 = (0.35_f32 * 255.0).floor() / 255.0;
    let under = BODY.map(|channel| (channel * (1.0 - layer_alpha)).floor());
    let columns = art.width.max(1) as usize;
    let width = columns as f32;
    let height = art.height.max(1) as f32;
    // `background-size: cover; background-position: center`.
    let cover = (viewport_width / width).max(viewport_height / height);
    let offset_x = (viewport_width - width * cover) / 2.0;
    let offset_y = (viewport_height - height * cover) / 2.0;
    let (pixels, _) = art.pixels.as_chunks_mut::<4>();
    for (index, pixel) in pixels.iter_mut().enumerate() {
        let column = (index % columns) as f32;
        let row = (index / columns) as f32;
        let x = (column * cover + offset_x) / viewport_width;
        let y = (row * cover + offset_y) / viewport_height;
        let horizontal = gradient_alpha(x, &[(0.0, 0.30), (0.40, 0.05), (0.70, 0.02), (1.0, 0.10)]);
        // CSS `to top`: offset 0 is the bottom edge.
        let vertical = gradient_alpha(
            1.0 - y,
            &[(0.0, 0.55), (0.25, 0.10), (0.50, 0.0), (1.0, 0.0)],
        );
        let alpha = 1.0 - (1.0 - horizontal) * (1.0 - vertical);
        for channel in 0..3 {
            let value = f32::from(pixel[channel]);
            let layered = (value * layer_alpha).floor() + under[channel];
            pixel[channel] = (layered * (1.0 - alpha) + TINT[channel] * 255.0 * alpha)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
}

fn gradient_alpha(position: f32, stops: &[(f32, f32)]) -> f32 {
    let mut previous = stops[0];
    for stop in &stops[1..] {
        if position <= stop.0 {
            let span = (stop.0 - previous.0).max(f32::EPSILON);
            let t = ((position - previous.0) / span).clamp(0.0, 1.0);
            return previous.1 + (stop.1 - previous.1) * t;
        }
        previous = *stop;
    }
    previous.1
}

/// `applyInstallWallpaperFilter`: a game that is not installed gets
/// `grayscale(0.7) brightness(0.7)` on its wallpaper, so the background reads as
/// inactive. CSS grayscale mixes each channel toward the luminance by 0.7.
pub fn dull_wallpaper(art: &mut DecodedArtwork) {
    let (pixels, _) = art.pixels.as_chunks_mut::<4>();
    for pixel in pixels.iter_mut() {
        let red = f32::from(pixel[0]);
        let green = f32::from(pixel[1]);
        let blue = f32::from(pixel[2]);
        let luminance = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
        for channel in pixel.iter_mut().take(3) {
            let grey = f32::from(*channel) * 0.3 + luminance * 0.7;
            *channel = (grey * 0.7).round().clamp(0.0, 255.0) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dull_wallpaper_desaturates_and_dims_by_the_references_amounts() {
        use super::{DecodedArtwork, dull_wallpaper};

        let mut art = DecodedArtwork {
            width: 1,
            height: 1,
            pixels: vec![200, 100, 50, 255],
        };
        dull_wallpaper(&mut art);

        // luminance = .2126*200 + .7152*100 + .0722*50 = 117.8
        // grey = value*.3 + luminance*.7, then brightness .7
        let expected = |value: f32| {
            ((value * 0.3 + 117.83 * 0.7) * 0.7)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        assert_eq!(art.pixels[0], expected(200.0));
        assert_eq!(art.pixels[1], expected(100.0));
        assert_eq!(art.pixels[2], expected(50.0));
        assert_eq!(art.pixels[3], 255, "alpha is untouched");
        // The channels move toward each other: the red stays the brightest.
        assert!(art.pixels[0] > art.pixels[1] && art.pixels[1] > art.pixels[2]);
    }

    #[test]
    fn dim_wallpaper_bakes_the_window_washes_through_the_cover_crop() {
        use super::{DecodedArtwork, dim_wallpaper};

        // A 400×100 white picture in a 200×200 window is cover-scaled ×2 to
        // 800×200 and centred: its own x=100..300 is what the window shows.
        let (width, height) = (400u32, 100u32);
        let mut art = DecodedArtwork {
            width,
            height,
            pixels: vec![255u8; (width * height * 4) as usize],
        };
        dim_wallpaper(&mut art, 200.0, 200.0);
        let at = |x: u32, y: u32| {
            let index = ((y * width + x) * 4) as usize;
            [
                art.pixels[index],
                art.pixels[index + 1],
                art.pixels[index + 2],
            ]
        };
        // Window centre (image x=200, y=50): the horizontal wash is 0.04 there
        // and the vertical wash is 0. The layer lands at (92, 92, 95), then
        // 92*0.96 + 6*0.04 = 88.6 on red and 95*0.96 + 12*0.04 = 91.7 on blue.
        assert_eq!(at(200, 50), [89, 89, 92]);
        // The cropped-away left edge is the first stop (0.30), and the visible
        // right edge is at window x=1.0 (0.10): the wash follows the window,
        // not the picture's own x.
        // Image x=0..100 falls outside the window and clamps to the first stop
        // (0.30). The window centre is at x=0.5 (alpha 0.04) and the visible
        // right edge at x=1.0 reads the last stop (0.10), so the middle is the
        // lightest point and both ends are darker.
        let left = at(0, 50);
        let centre = at(200, 50);
        let right = at(399, 50);
        assert_eq!(
            left,
            at(100, 50),
            "the cropped-away part clamps to the left stop"
        );
        assert!(
            left[0] < centre[0],
            "the left stop is darker than the centre"
        );
        assert!(
            right[0] < centre[0],
            "the right stop is darker than the centre"
        );
        // The bottom of the window is darkened by the vertical wash.
        let bottom = at(200, 99);
        assert!(
            bottom[0] < at(200, 50)[0],
            "bottom {bottom:?} sits under the wash"
        );
    }

    use super::*;

    fn write(path: &Path, width: u32, height: u32) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([1, 2, 3, 255]));
        image.save(path).unwrap();
    }

    fn decoded(width: u32, height: u32) -> DecodedArtwork {
        DecodedArtwork {
            width,
            height,
            pixels: vec![0u8; (width * height * 4) as usize],
        }
    }

    fn temp(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "silo-cache-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn remote_bytes_decode_like_a_file() {
        let root = temp("remote");
        let path = root.join("logo.png");
        write(&path, 4, 4);
        let bytes = std::fs::read(&path).unwrap();
        let from_bytes = super::decode_bytes(&bytes, 2).unwrap();
        let from_file = super::decode(&path, 2).unwrap();
        assert_eq!(from_bytes.width, from_file.width);
        assert_eq!(from_bytes.height, from_file.height);
        assert_eq!(from_bytes.pixels, from_file.pixels);
        assert!(
            super::decode_bytes(b"not an image", 1024).is_err(),
            "garbage bytes must not turn into a blank picture"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_decoded_file_keeps_the_aspect_ratio_and_fits_the_limit() {
        let root = temp("decode");
        let path = root.join("wide.png");
        write(&path, 64, 32);
        let decoded = decode(&path, 16).unwrap();
        assert!(decoded.width <= 16 && decoded.height <= 16);
        assert_eq!(decoded.width / 2, decoded.height);
        assert_eq!(
            decoded.pixels.len(),
            (decoded.width * decoded.height * 4) as usize
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_broken_file_is_an_error_not_a_blank_image() {
        let root = temp("broken");
        let path = root.join("bad.png");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&path, b"not an image").unwrap();
        assert!(decode(&path, 16).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_budget_evicts_the_least_recently_used_entry() {
        let root = temp("budget");
        let first = root.join("first.png");
        let second = root.join("second.png");
        write(&first, 4, 4);
        write(&second, 4, 4);
        // Two entries of 64 bytes each fit in 100 only one at a time.
        let mut cache = ArtworkCache::with_budget(100);
        cache.insert(&first, Fingerprint::of(&first).unwrap(), &decoded(4, 4));
        cache.lookup(&first);
        cache.insert(&second, Fingerprint::of(&second).unwrap(), &decoded(4, 4));
        assert_eq!(cache.len(), 1);
        assert!(
            cache.lookup(&first).is_none(),
            "the older entry was evicted"
        );
        assert!(cache.lookup(&second).is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_replaced_file_is_decoded_again_instead_of_served_from_the_cache() {
        let root = temp("fingerprint");
        let path = root.join("art.png");
        write(&path, 4, 4);
        let mut cache = ArtworkCache::with_budget(DEFAULT_BUDGET_BYTES);
        cache.insert(&path, Fingerprint::of(&path).unwrap(), &decoded(4, 4));
        assert!(cache.lookup(&path).is_some());

        write(&path, 8, 8);
        assert!(
            cache.lookup(&path).is_none(),
            "a changed file must not serve the previous pixels"
        );
        assert_eq!(cache.len(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_image_larger_than_the_whole_budget_is_not_cached() {
        let root = temp("huge");
        let path = root.join("huge.png");
        write(&path, 4, 4);
        let mut cache = ArtworkCache::with_budget(10);
        assert!(
            cache
                .insert(&path, Fingerprint::of(&path).unwrap(), &decoded(4, 4))
                .is_none()
        );
        assert!(cache.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
