//! Off-screen capture of the running scene.
//!
//! A native window cannot be captured by a test runner, but Slint can take a
//! snapshot of its own surface. `SILO_SNAPSHOT=<file.png>` renders the window
//! once, writes it, and quits — which is how a layout change is reviewed in a
//! diff instead of by eye. It is a normal part of the binary, not a test-only
//! build: the same scene the user sees is the one captured.

use std::path::Path;

use slint::{Rgba8Pixel, SharedPixelBuffer};

/// Write a Slint snapshot as an RGBA PNG.
pub fn write_png(
    path: &Path,
    buffer: &SharedPixelBuffer<Rgba8Pixel>,
) -> Result<(), Box<dyn std::error::Error>> {
    // The surface is read back without meaningful alpha (the window has no
    // transparency), so the alpha channel must be dropped: writing it verbatim
    // produces a fully transparent PNG that every viewer shows as blank.
    let mut rgb = Vec::with_capacity(buffer.as_bytes().len() / 4 * 3);
    for pixel in buffer.as_bytes().chunks(4) {
        rgb.extend_from_slice(pixel.get(..3).unwrap_or(pixel));
    }

    let image = image::RgbImage::from_raw(buffer.width(), buffer.height(), rgb)
        .ok_or("snapshot buffer size does not match its dimensions")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    image.save(path)?;
    Ok(())
}
