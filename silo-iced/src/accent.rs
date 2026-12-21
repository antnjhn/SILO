//! `library.js` dynamic accent colour.
//!
//! Ported from the reference's accent block in `src/renderer/js/library.js`:
//! `extractDominantColor`, `normalizeAccent`, `inkForAccent` and the
//! `updateAccentFromGame` switch in the app state. The focused game's
//! wallpaper is drawn at 48x48, its pixels are bucketed 4 bits a channel and
//! scored by saturation-weighted count, and the winning bucket's average colour
//! is lifted into a readable band. No wallpaper, grayscale art (saturation
//! under 0.10) or a failed decode settles on the neutral `#e8e8ee` fallback.
//! `tokens.css` transitions `--accent` over 400ms with CSS `ease`; [`Accent`]
//! runs that same cross-fade on the frame clock.

use std::path::Path;
use std::time::Instant;

use iced::Color;
use image::RgbaImage;

/// `ACCENT_FALLBACK`: `#e8e8ee`, the neutral ivory.
pub const FALLBACK: Color = Color::from_rgb(232.0 / 255.0, 232.0 / 255.0, 238.0 / 255.0);

/// `SIZE` in `extractDominantColor`: the canvas the wallpaper is drawn into.
const SAMPLE: u32 = 48;
/// `--accent` transition in `tokens.css`: 400ms ease.
const FADE_SECS: f32 = 0.4;

/// The live accent: where it is, where it started, where it is going and when
/// the 400ms cross-fade began.
#[derive(Debug, Clone)]
pub struct Accent {
    current: [f32; 3],
    from: [f32; 3],
    to: [f32; 3],
    started: Option<Instant>,
}

impl Default for Accent {
    fn default() -> Self {
        let base = [FALLBACK.r, FALLBACK.g, FALLBACK.b];
        Self {
            current: base,
            from: base,
            to: base,
            started: None,
        }
    }
}

impl Accent {
    pub fn new() -> Self {
        Self::default()
    }

    /// The accent to draw now, mid-fade included.
    pub fn color(&self) -> Color {
        Color {
            r: self.current[0],
            g: self.current[1],
            b: self.current[2],
            a: 1.0,
        }
    }

    pub fn is_animating(&self) -> bool {
        self.started.is_some()
    }

    /// `applyAccentColor` under `transition: --accent 400ms ease`: keep the
    /// colour it has now as the start and ease to the new one.
    pub fn set(&mut self, color: Color, now: Instant) {
        let goal = [color.r, color.g, color.b];
        if self.started.is_none() && self.to == goal {
            return;
        }
        if self.to == goal {
            return;
        }
        self.from = self.current;
        self.to = goal;
        self.started = Some(now);
    }

    /// One frame of the cross-fade.
    pub fn tick(&mut self, now: Instant) {
        let Some(started) = self.started else {
            return;
        };
        let elapsed = now.saturating_duration_since(started).as_secs_f32();
        let t = (elapsed / FADE_SECS).clamp(0.0, 1.0);
        // `ease` is `cubic-bezier(0.25, 0.1, 0.25, 1)`.
        let eased = crate::rail::cubic_bezier(0.25, 0.1, 0.25, 1.0, t);
        for channel in 0..3 {
            self.current[channel] =
                self.from[channel] + (self.to[channel] - self.from[channel]) * eased;
        }
        if t >= 1.0 {
            self.current = self.to;
            self.started = None;
        }
    }
}

/// `inkForAccent`: black or white, whichever reads better on the fill.
pub fn prefers_black_ink(r: f32, g: f32, b: f32) -> bool {
    let f = |c: f32| {
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
    let on_black = (luminance + 0.05) / 0.05;
    let on_white = 1.05 / (luminance + 0.05);
    on_black >= on_white
}

/// `accentForWallpaper` + `normalizeAccent`: the accent for one wallpaper file,
/// or `None` when the art yields nothing saturated enough.
pub fn from_wallpaper(path: &Path) -> Option<Color> {
    let image = image::open(path).ok()?.to_rgba8();
    from_image(&image)
}

/// The sampling half for an already decoded image: draw it at 48x48 and pick
/// the most saturated dominant colour.
pub fn from_image(image: &RgbaImage) -> Option<Color> {
    let small = sample_small(image);
    let raw = extract(&small)?;
    let [r, g, b] = normalise(raw[0], raw[1], raw[2]);
    Some(Color::from_rgb8(r, g, b))
}

/// `<canvas>` `drawImage(img, 0, 0, 48, 48)`: each of the 48x48 samples is the
/// area average of the source pixels under it, in premultiplied alpha, as the
/// canvas composites them.
fn sample_small(image: &RgbaImage) -> RgbaImage {
    let (sw, sh) = image.dimensions();
    let mut out = RgbaImage::new(SAMPLE, SAMPLE);
    if sw == 0 || sh == 0 {
        return out;
    }
    let scale_x = sw as f32 / SAMPLE as f32;
    let scale_y = sh as f32 / SAMPLE as f32;
    for ty in 0..SAMPLE {
        let y0 = ty as f32 * scale_y;
        let y1 = (ty + 1) as f32 * scale_y;
        for tx in 0..SAMPLE {
            let x0 = tx as f32 * scale_x;
            let x1 = (tx + 1) as f32 * scale_x;
            let (mut r, mut g, mut b, mut a, mut total) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
            for sy in y0.floor() as u32..y1.ceil() as u32 {
                if sy >= sh {
                    break;
                }
                let wy = (y1.min((sy + 1) as f32) - y0.max(sy as f32)).max(0.0) as f64;
                for sx in x0.floor() as u32..x1.ceil() as u32 {
                    if sx >= sw {
                        break;
                    }
                    let wx = (x1.min((sx + 1) as f32) - x0.max(sx as f32)).max(0.0) as f64;
                    let weight = wx * wy;
                    let pixel = image.get_pixel(sx, sy).0;
                    let alpha = f64::from(pixel[3]);
                    r += f64::from(pixel[0]) * alpha * weight;
                    g += f64::from(pixel[1]) * alpha * weight;
                    b += f64::from(pixel[2]) * alpha * weight;
                    a += alpha * weight;
                    total += weight;
                }
            }
            let pixel = if a > 0.0 && total > 0.0 {
                [
                    (r / a).round().clamp(0.0, 255.0) as u8,
                    (g / a).round().clamp(0.0, 255.0) as u8,
                    (b / a).round().clamp(0.0, 255.0) as u8,
                    (a / total).round().clamp(0.0, 255.0) as u8,
                ]
            } else {
                [0, 0, 0, 0]
            };
            out.put_pixel(tx, ty, image::Rgba(pixel));
        }
    }
    out
}

/// `rgbToHsl`: hue in degrees, saturation and lightness in 0..=1.
fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let (r, g, b) = (r / 255.0, g / 255.0, b / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let segment = ((h / 60.0).floor() as i32).rem_euclid(6) as usize;
    let table = [
        [c, x, 0.0],
        [x, c, 0.0],
        [0.0, c, x],
        [0.0, x, c],
        [x, 0.0, c],
        [c, 0.0, x],
    ];
    let [rr, gg, bb] = table[segment];
    [rr + m, gg + m, bb + m]
}

/// `normalizeAccent`: lift a dark or dull winner into lightness 0.6..=0.78 and
/// saturation 0.35..=0.85, keeping its hue, and round to 8-bit channels.
fn normalise(r: f32, g: f32, b: f32) -> [u8; 3] {
    let (h, s, l) = rgb_to_hsl(r, g, b);
    let l = l.clamp(0.6, 0.78);
    let s = s.clamp(0.35, 0.85);
    let [rr, gg, bb] = hsl_to_rgb(h, s, l);
    [
        (rr * 255.0).round().clamp(0.0, 255.0) as u8,
        (gg * 255.0).round().clamp(0.0, 255.0) as u8,
        (bb * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

/// `extractDominantColor` over the sampled 48x48 pixels: skip transparent,
/// crushed-black and blown-white pixels, bucket by the top 4 bits a channel,
/// weight each pixel `0.25 + saturation`, and take the bucket with the highest
/// weight times count. `None` when nothing is saturated enough.
fn extract(image: &RgbaImage) -> Option<[f32; 3]> {
    struct Bucket {
        r: f64,
        g: f64,
        b: f64,
        n: f64,
        w: f64,
    }
    let mut buckets: Vec<Option<Bucket>> = (0..4096).map(|_| None).collect();
    let mut order: Vec<usize> = Vec::new();
    for pixel in image.pixels() {
        let [r, g, b, a] = pixel.0;
        if a < 125 {
            continue;
        }
        let (_, s, l) = rgb_to_hsl(f32::from(r), f32::from(g), f32::from(b));
        if l < 0.08 || l > 0.95 {
            continue;
        }
        let key =
            ((usize::from(r) >> 4) << 8) | ((usize::from(g) >> 4) << 4) | (usize::from(b) >> 4);
        let entry = buckets[key].get_or_insert_with(|| {
            order.push(key);
            Bucket {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                n: 0.0,
                w: 0.0,
            }
        });
        entry.r += f64::from(r);
        entry.g += f64::from(g);
        entry.b += f64::from(b);
        entry.n += 1.0;
        entry.w += 0.25 + f64::from(s);
    }
    let mut best: Option<(f64, f64, f64, f64)> = None;
    for key in order {
        let Some(entry) = buckets[key].as_ref() else {
            continue;
        };
        let score = entry.w * entry.n;
        if best.is_none_or(|current| score > current.3) {
            best = Some((
                entry.r / entry.n,
                entry.g / entry.n,
                entry.b / entry.n,
                score,
            ));
        }
    }
    let (r, g, b, _) = best?;
    let (_, s, _) = rgb_to_hsl(r as f32, g as f32, b as f32);
    if s < 0.10 {
        return None;
    }
    Some([r as f32, g as f32, b as f32])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u32, height: u32, rgba: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(width, height, image::Rgba(rgba))
    }

    #[test]
    fn the_fallback_is_the_references_neutral_ivory() {
        assert_eq!(FALLBACK.r, 232.0 / 255.0);
        assert_eq!(FALLBACK.g, 232.0 / 255.0);
        assert_eq!(FALLBACK.b, 238.0 / 255.0);
    }

    #[test]
    fn a_dark_saturated_colour_is_lifted_into_the_readable_band() {
        // (4, 120, 166) is the reference's raw pick for the cyan wallpaper:
        // lightness 0.33, saturation 0.95 -> clamped to 0.60 and 0.85.
        assert_eq!(normalise(4.0, 120.0, 166.0), [66, 190, 240]);
    }

    #[test]
    fn grayscale_art_has_no_accent() {
        assert!(from_image(&solid(64, 64, [128, 128, 128, 255])).is_none());
        assert!(from_image(&solid(64, 64, [10, 10, 10, 255])).is_none());
        assert!(from_image(&solid(64, 64, [250, 250, 250, 255])).is_none());
    }

    #[test]
    fn transparent_pixels_are_skipped_like_the_canvas_does() {
        assert!(from_image(&solid(64, 64, [20, 180, 220, 0])).is_none());
    }

    #[test]
    fn a_vivid_wallpaper_gives_its_normalised_colour() {
        let cyan = from_image(&solid(48, 48, [4, 120, 166, 255])).unwrap();
        assert_eq!(
            [
                (cyan.r * 255.0).round() as u8,
                (cyan.g * 255.0).round() as u8,
                (cyan.b * 255.0).round() as u8
            ],
            [66, 190, 240]
        );
    }

    #[test]
    fn the_accent_cross_fades_over_400ms_and_lands_on_the_goal() {
        let mut accent = Accent::new();
        let start = Instant::now();
        let goal = Color::from_rgb8(66, 191, 240);
        accent.set(goal, start);
        assert!(accent.is_animating());
        assert_eq!(accent.color().r, FALLBACK.r, "nothing has moved yet");
        accent.tick(start + std::time::Duration::from_millis(200));
        let mid = accent.color();
        assert!(mid.b > FALLBACK.b && mid.b < goal.b, "halfway across");
        accent.tick(start + std::time::Duration::from_millis(400));
        assert!(!accent.is_animating());
        assert_eq!(accent.color().r, goal.r);
        assert_eq!(accent.color().g, goal.g);
        assert_eq!(accent.color().b, goal.b);
    }

    #[test]
    fn ink_is_black_on_ivory_and_on_cyan() {
        assert!(prefers_black_ink(FALLBACK.r, FALLBACK.g, FALLBACK.b));
        assert!(prefers_black_ink(
            66.0 / 255.0,
            191.0 / 255.0,
            240.0 / 255.0
        ));
        assert!(!prefers_black_ink(0.05, 0.05, 0.2));
    }
}
