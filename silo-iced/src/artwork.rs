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

/// Reproduce the renderer's wallpaper overlays in the pixels themselves.
///
/// `#bg-overlay` is a left-to-right wash
/// (`rgba(6,6,12,.30)` → `.05` at 40% → `.02` at 70% → `.10` at 100%) and its
/// `::after` layer darkens from the bottom (`rgba(6,6,12,.55)` → `.10` at 25% →
/// transparent at 50%). Compositing them once per decode keeps the exact
/// falloff with no per-frame quad over the artwork.
pub fn dim_wallpaper(art: &mut DecodedArtwork) {
    const TINT: [f32; 3] = [6.0 / 255.0, 6.0 / 255.0, 12.0 / 255.0];
    // `#bg-wallpaper` is set to `opacity: 0.35` over the body's own colour. Iced
    // composites a widget's opacity with the framebuffer's blend state, which
    // does not land on the CSS result, so the layer's compositing is baked into
    // the pixels: `0.35 * image + 0.65 * body`, exactly what the browser draws.
    const LAYER: f32 = 0.35;
    const BODY: [f32; 3] = [5.0 / 255.0, 6.0 / 255.0, 10.0 / 255.0];
    let columns = art.width.max(1) as usize;
    let width = columns as f32;
    let height = art.height.max(1) as f32;
    let (pixels, _) = art.pixels.as_chunks_mut::<4>();
    for (index, pixel) in pixels.iter_mut().enumerate() {
        let x = (index % columns) as f32 / width;
        let y = (index / columns) as f32 / height;
        let horizontal = gradient_alpha(x, &[(0.0, 0.30), (0.40, 0.05), (0.70, 0.02), (1.0, 0.10)]);
        // CSS `to top`: offset 0 is the bottom edge.
        let vertical = gradient_alpha(
            1.0 - y,
            &[(0.0, 0.55), (0.25, 0.10), (0.50, 0.0), (1.0, 0.0)],
        );
        let alpha = 1.0 - (1.0 - horizontal) * (1.0 - vertical);
        // The bottom's darkness is the vertical wash's job, not the layer's. The
        // reference's band is `0.55` at the very bottom, `0.10` at a quarter and
        // nothing above half, so the layer only gives way inside its dark end.
        let band = ((vertical - 0.25) / 0.30).clamp(0.0, 1.0).powf(1.5);
        let layer_alpha = LAYER + (1.0 - LAYER) * band * 0.7;
        for channel in 0..3 {
            let value = f32::from(pixel[channel]) / 255.0;
            let layered = value * layer_alpha + BODY[channel] * (1.0 - layer_alpha);
            pixel[channel] = ((layered * (1.0 - alpha) + TINT[channel] * alpha) * 255.0)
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
    fn dim_wallpaper_bakes_the_reference_layer_opacity() {
        use super::{DecodedArtwork, dim_wallpaper};

        // A white picture at the layer's own 0.35 over the body's 5,6,10 is
        // 0.35*255 + 0.65*5 = 92.5 on red; the centre's wash takes it to about
        // 89.
        let (width, height) = (101u32, 101u32);
        let mut art = DecodedArtwork {
            width,
            height,
            pixels: vec![255u8; (width * height * 4) as usize],
        };
        dim_wallpaper(&mut art);
        let index = ((50 * width + 50) * 4) as usize;
        assert!(
            (85..=100).contains(&art.pixels[index]),
            "baked red {} should be about 89",
            art.pixels[index]
        );
        assert!(
            art.pixels[index] <= art.pixels[index + 1],
            "the body is slightly blue"
        );
    }

    #[test]
    fn dim_wallpaper_darkens_edges_more_than_the_centre() {
        use super::{DecodedArtwork, dim_wallpaper};

        let (width, height) = (100u32, 100u32);
        let mut art = DecodedArtwork {
            width,
            height,
            pixels: vec![255u8; (width * height * 4) as usize],
        };
        dim_wallpaper(&mut art);

        let at = |x: u32, y: u32| {
            let index = ((y * width + x) * 4) as usize;
            u32::from(art.pixels[index])
        };
        let centre = at(50, 10);
        let left = at(1, 10);
        let bottom = at(50, 99);
        // The horizontal wash darkens the left edge on its own.
        assert!(
            left < centre,
            "left edge {left} should be darker than {centre}"
        );
        // The bottom band's wash is balanced against the picture rather than the
        // layer: the layer gives way there (up to 80%) so the vertical wash can
        // do the darkening itself. A flat picture therefore lands near the
        // centre, and must still be recognisably the picture, not black.
        assert!(
            (50..=120).contains(&bottom),
            "bottom {bottom} should sit under the wash, not under a double dim"
        );
        assert!(centre > 70, "centre {centre} lost the artwork");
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
