//! Screenshot for the AI context. Our own windows are excluded from capture
//! (content protection), so the image shows what the user sees, not the overlay.

use std::io::Cursor;

use anyhow::{Context, Result, anyhow};
use base64::Engine;
use image::DynamicImage;
use image::imageops::FilterType;

/// Long edge sent to the model: enough to read on-screen text, ~1.5k tokens.
const MAX_EDGE: u32 = 1568;

/// Captures the monitor under (x, y) — or the primary one — as base64 JPEG.
pub fn capture_jpeg_base64(point: Option<(i32, i32)>) -> Result<String> {
    let monitor = match point.and_then(|(x, y)| xcap::Monitor::from_point(x, y).ok()) {
        Some(m) => m,
        None => xcap::Monitor::all()
            .context("cannot list monitors")?
            .into_iter()
            .find(|m| m.is_primary().unwrap_or(false))
            .ok_or_else(|| anyhow!("no monitor found"))?,
    };
    let rgba = monitor
        .capture_image()
        .context("screen capture failed (on macOS allow Screen Recording for Live Captions)")?;
    let mut img = DynamicImage::ImageRgba8(rgba);
    if img.width().max(img.height()) > MAX_EDGE {
        img = img.resize(MAX_EDGE, MAX_EDGE, FilterType::Triangle);
    }
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut jpeg), 80)
        .encode_image(&DynamicImage::ImageRgb8(img.to_rgb8()))
        .context("cannot encode screenshot")?;
    Ok(base64::engine::general_purpose::STANDARD.encode(jpeg))
}
