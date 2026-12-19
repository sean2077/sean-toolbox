//! Pure-Rust local QR code detection and decoding using `rqrr`.

use crate::model::RectI;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QrCodeResult {
    pub content: String,
    pub is_url: bool,
    /// Bounding box in the input image coordinates.
    pub rect: RectI,
}

/// Detect and decode all QR codes present in `image`.
pub fn decode_qr_codes(image: &image::RgbaImage) -> Vec<QrCodeResult> {
    if image.width() < 21 || image.height() < 21 {
        return Vec::new();
    }
    let luma = image::DynamicImage::ImageRgba8(image.clone()).to_luma8();
    let mut prepared = rqrr::PreparedImage::prepare(luma);
    let grids = prepared.detect_grids();
    let mut results = Vec::new();
    for grid in grids {
        let bounds = grid.bounds;
        let min_x = bounds.iter().map(|p| p.x).min().unwrap_or(0).max(0);
        let min_y = bounds.iter().map(|p| p.y).min().unwrap_or(0).max(0);
        let max_x = bounds.iter().map(|p| p.x).max().unwrap_or(0).max(min_x);
        let max_y = bounds.iter().map(|p| p.y).max().unwrap_or(0).max(min_y);
        if let Ok((_meta, content)) = grid.decode() {
            let trimmed = content.trim().to_owned();
            if trimmed.is_empty() {
                continue;
            }
            let is_url = trimmed.starts_with("https://") || trimmed.starts_with("http://");
            results.push(QrCodeResult {
                content: trimmed,
                is_url,
                rect: RectI::from_points(min_x, min_y, max_x + 1, max_y + 1),
            });
        }
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_image_returns_no_qr_codes() {
        let img = image::RgbaImage::from_pixel(128, 128, image::Rgba([255, 255, 255, 255]));
        assert!(decode_qr_codes(&img).is_empty());
    }

    #[test]
    fn tiny_image_short_circuits_cleanly() {
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 0, 255]));
        assert!(decode_qr_codes(&img).is_empty());
    }
}
