//! PNG ↔ Win32 DIB conversion, kept platform-independent so it is unit-tested
//! on every host.

use image::{ImageFormat, ImageReader};
use std::io::Cursor;

/// Upper bounds on decoded clipboard bitmaps to block decompression bombs and
/// prevent `i32`/`u32` overflow in Win32 `BITMAPINFOHEADER` fields.
const MAX_IMAGE_DIM: u32 = 16_384;
const MAX_DECODED_PIXELS: u64 = 64 * 1024 * 1024;
const BI_BITFIELDS: u32 = 3;
const BI_ALPHABITFIELDS: u32 = 6;

fn check_dimensions(width: u32, height: u32) -> Option<(u32, u32)> {
    if width == 0 || height == 0 || width > MAX_IMAGE_DIM || height > MAX_IMAGE_DIM {
        return None;
    }
    let pixels = (width as u64).checked_mul(height as u64)?;
    if pixels > MAX_DECODED_PIXELS {
        return None;
    }
    Some((width, height))
}

pub(crate) fn png_to_dib(png: &[u8]) -> Option<Vec<u8>> {
    let reader = ImageReader::with_format(Cursor::new(png), ImageFormat::Png);
    let (width_u32, height_u32) = reader.into_dimensions().ok()?;
    let (width_u32, height_u32) = check_dimensions(width_u32, height_u32)?;
    let image = image::load_from_memory_with_format(png, ImageFormat::Png)
        .ok()?
        .to_rgba8();
    if image.width() != width_u32 || image.height() != height_u32 {
        return None;
    }
    let width = i32::try_from(width_u32).ok()?;
    let height = i32::try_from(height_u32).ok()?;
    let pixel_bytes = (width_u32 as usize)
        .checked_mul(height_u32 as usize)?
        .checked_mul(4)?;
    let image_size = u32::try_from(pixel_bytes).ok()?;
    let mut dib = Vec::with_capacity(40usize.checked_add(pixel_bytes)?);
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&width.to_le_bytes());
    dib.extend_from_slice(&height.to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&image_size.to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    for y in (0..height_u32).rev() {
        for x in 0..width_u32 {
            let pixel = image.get_pixel(x, y);
            dib.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    Some(dib)
}

/// Compute the BMP `bfOffBits` pixel-data offset for a Win32 `CF_DIB` /
/// `CF_DIBV5` buffer, accounting for the 12-byte (`BI_BITFIELDS`) or 16-byte
/// (`BI_ALPHABITFIELDS`) color masks appended after a 40-byte
/// `BITMAPINFOHEADER`.
pub(crate) fn dib_pixel_offset(dib: &[u8]) -> Option<u32> {
    if dib.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().ok()?);
    if header_size < 40 || (header_size as usize) > dib.len() {
        return None;
    }
    let bit_count = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    let compression = u32::from_le_bytes(dib[16..20].try_into().ok()?);
    let colors_used = u32::from_le_bytes(dib[32..36].try_into().ok()?);
    let masks: u32 = if header_size == 40 {
        match compression {
            BI_BITFIELDS => 12,
            BI_ALPHABITFIELDS => 16,
            _ => 0,
        }
    } else {
        0
    };
    let palette: u32 = if bit_count <= 8 {
        if colors_used > 0 {
            if colors_used > 256 {
                return None;
            }
            colors_used
        } else {
            1u32.checked_shl(u32::from(bit_count))?
        }
    } else {
        0
    };
    let data_start = header_size
        .checked_add(masks)?
        .checked_add(palette.checked_mul(4)?)?;
    if (data_start as usize) > dib.len() {
        return None;
    }
    14u32.checked_add(data_start)
}

pub(crate) fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    let offset = dib_pixel_offset(dib)?;
    let total_size = u32::try_from(14usize.checked_add(dib.len())?).ok()?;
    let mut bmp = Vec::with_capacity(total_size as usize);
    bmp.extend_from_slice(&0x4D42u16.to_le_bytes());
    bmp.extend_from_slice(&total_size.to_le_bytes());
    bmp.extend_from_slice(&[0, 0, 0, 0]);
    bmp.extend_from_slice(&offset.to_le_bytes());
    bmp.extend_from_slice(dib);
    let (width, height) = ImageReader::with_format(Cursor::new(&bmp), ImageFormat::Bmp)
        .into_dimensions()
        .ok()?;
    check_dimensions(width, height)?;
    let image = image::load_from_memory_with_format(&bmp, ImageFormat::Bmp).ok()?;
    let mut output = Cursor::new(Vec::new());
    image.write_to(&mut output, ImageFormat::Png).ok()?;
    Some(output.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};

    fn png() -> Vec<u8> {
        let image: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_pixel(2, 2, Rgba([10, 20, 30, 255]));
        let mut output = Cursor::new(Vec::new());
        image.write_to(&mut output, ImageFormat::Png).unwrap();
        output.into_inner()
    }

    #[test]
    fn png_dib_round_trip_keeps_dimensions_and_colors() {
        let png = png();
        let dib = png_to_dib(&png).unwrap();
        assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 40);
        let decoded = dib_to_png(&dib).unwrap();
        let image = image::load_from_memory_with_format(&decoded, ImageFormat::Png).unwrap();
        assert_eq!(image.width(), 2);
        assert_eq!(image.height(), 2);
        assert_eq!(image.to_rgba8().get_pixel(0, 0).0, [10, 20, 30, 255]);
    }

    #[test]
    fn malformed_dib_is_rejected() {
        assert!(dib_to_png(b"short").is_none());
    }

    #[test]
    fn bitfields_dib_includes_mask_offset_and_decodes_pixels() {
        // 40-byte BITMAPINFOHEADER + 12-byte BI_BITFIELDS masks + 1x1 BGRA pixel.
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes());
        dib.extend_from_slice(&1i32.to_le_bytes());
        dib.extend_from_slice(&1i32.to_le_bytes());
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&32u16.to_le_bytes());
        dib.extend_from_slice(&BI_BITFIELDS.to_le_bytes());
        dib.extend_from_slice(&4u32.to_le_bytes());
        dib.extend_from_slice(&0i32.to_le_bytes());
        dib.extend_from_slice(&0i32.to_le_bytes());
        dib.extend_from_slice(&0u32.to_le_bytes());
        dib.extend_from_slice(&0u32.to_le_bytes());
        // R, G, B channel masks (standard Windows 32-bit BGRX screenshot layout).
        dib.extend_from_slice(&0x00FF_0000u32.to_le_bytes());
        dib.extend_from_slice(&0x0000_FF00u32.to_le_bytes());
        dib.extend_from_slice(&0x0000_00FFu32.to_le_bytes());
        // Pixel: R=10, G=20, B=30.
        dib.extend_from_slice(&[30, 20, 10, 0]);
        assert_eq!(dib_pixel_offset(&dib), Some(14 + 40 + 12));
        let png = dib_to_png(&dib).expect("BI_BITFIELDS DIB should decode");
        let decoded = image::load_from_memory_with_format(&png, ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded.dimensions(), (1, 1));
        assert_eq!(&decoded.get_pixel(0, 0).0[..3], &[10, 20, 30]);
    }

    #[test]
    fn oversized_png_dimensions_are_rejected_before_allocating() {
        // Minimal PNG header (IHDR) declaring 30000x30000 dimensions.
        let mut png = Vec::new();
        png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        png.extend_from_slice(&13u32.to_be_bytes());
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(b"IHDR");
        ihdr.extend_from_slice(&30_000u32.to_be_bytes());
        ihdr.extend_from_slice(&30_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        png.extend_from_slice(&ihdr);
        png.extend_from_slice(&0u32.to_be_bytes());
        assert!(png_to_dib(&png).is_none());
    }
}
