//! Pure-Rust QR code RGBA rasterizer for Slint display and clipboard/file export.

use qrcode::{Color, EcLevel, QrCode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrEcLevel {
    Low,
    Medium,
    Quartile,
    High,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub modules: usize,
}

pub fn generate_qr(content: &str, ec: QrEcLevel, target_size: u32) -> Result<QrImage, String> {
    if content.is_empty() {
        return Err("Enter text or a URL to generate a QR code".into());
    }
    let level = match ec {
        QrEcLevel::Low => EcLevel::L,
        QrEcLevel::Medium => EcLevel::M,
        QrEcLevel::Quartile => EcLevel::Q,
        QrEcLevel::High => EcLevel::H,
    };
    let code = QrCode::with_error_correction_level(content.as_bytes(), level)
        .map_err(|e| format!("Cannot encode QR code: {e}"))?;
    let modules = code.width();
    let quiet = 4usize;
    let total_modules = modules + quiet * 2;
    let scale = (target_size as usize / total_modules).max(2);
    let dim = total_modules * scale;
    let mut rgba = vec![255u8; dim * dim * 4];

    for y in 0..modules {
        for x in 0..modules {
            if code[(x, y)] == Color::Dark {
                let px_start = (x + quiet) * scale;
                let py_start = (y + quiet) * scale;
                for dy in 0..scale {
                    let row_offset = (py_start + dy) * dim;
                    for dx in 0..scale {
                        let idx = (row_offset + px_start + dx) * 4;
                        rgba[idx] = 0x17;
                        rgba[idx + 1] = 0x19;
                        rgba[idx + 2] = 0x1f;
                        rgba[idx + 3] = 0xff;
                    }
                }
            }
        }
    }

    Ok(QrImage {
        width: dim as u32,
        height: dim as u32,
        rgba,
        modules,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_rgba_qr() {
        let img = generate_qr(
            "https://github.com/sean2077/sean-toolbox",
            QrEcLevel::Medium,
            256,
        )
        .unwrap();
        assert_eq!(img.width, img.height);
        assert_eq!(img.rgba.len(), (img.width * img.height * 4) as usize);
        assert!(img.modules >= 21);
    }
}
