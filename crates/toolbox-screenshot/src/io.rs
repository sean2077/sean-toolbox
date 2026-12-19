//! Export helpers: clipboard copy (image & text), PNG/JPEG file writing,
//! and timestamped Quick Save directory management.

use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::sync::{Mutex, OnceLock};

/// Supported output formats for Quick Save and Save As.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ImageFormat {
    #[default]
    Png,
    Jpeg,
}

impl ImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
        }
    }

    pub fn from_path(path: &Path) -> Self {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("jpg" | "jpeg") => Self::Jpeg,
            _ => Self::Png,
        }
    }
}

#[cfg(target_os = "linux")]
fn is_wayland_display() -> bool {
    std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
        || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

#[cfg(target_os = "linux")]
fn persistent_clipboard() -> &'static Mutex<Option<arboard::Clipboard>> {
    static CLIPBOARD: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();
    CLIPBOARD.get_or_init(|| Mutex::new(None))
}

/// Copy an RGBA image to the system clipboard (compatible with cross-machine
/// clipboard sync on Windows and Linux Wayland).
pub fn copy_image_to_clipboard(image: &image::RgbaImage) -> Result<(), String> {
    // On Wayland, prefer `wl-copy` first because it forks a background selection
    // owner that outlives the on-demand UI process and reliably feeds clipboard
    // managers / cross-machine sync.
    #[cfg(target_os = "linux")]
    if is_wayland_display() && copy_png_via_wl_copy(image).is_ok() {
        return Ok(());
    }

    let img_data = arboard::ImageData {
        width: image.width() as usize,
        height: image.height() as usize,
        bytes: Cow::Borrowed(image.as_raw()),
    };

    #[cfg(target_os = "linux")]
    {
        if let Ok(mut guard) = persistent_clipboard().lock() {
            if guard.is_none() {
                *guard = arboard::Clipboard::new().ok();
            }
            if let Some(cb) = guard.as_mut()
                && cb.set_image(img_data.clone()).is_ok()
            {
                return Ok(());
            }
        }
    }

    let arboard_err = match arboard::Clipboard::new().and_then(|mut cb| cb.set_image(img_data)) {
        Ok(()) => return Ok(()),
        Err(err) => err.to_string(),
    };

    #[cfg(target_os = "linux")]
    if copy_png_via_wl_copy(image).is_ok() {
        return Ok(());
    }

    Err(format!("Failed to copy image to clipboard: {arboard_err}"))
}

/// Copy UTF-8 text (HEX color, OCR result, QR link) to the system clipboard.
pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if is_wayland_display() && copy_text_via_wl_copy(text).is_ok() {
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        if let Ok(mut guard) = persistent_clipboard().lock() {
            if guard.is_none() {
                *guard = arboard::Clipboard::new().ok();
            }
            if let Some(cb) = guard.as_mut()
                && cb.set_text(text).is_ok()
            {
                return Ok(());
            }
        }
    }

    let arboard_err = match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text)) {
        Ok(()) => return Ok(()),
        Err(err) => err.to_string(),
    };

    #[cfg(target_os = "linux")]
    if copy_text_via_wl_copy(text).is_ok() {
        return Ok(());
    }

    Err(format!("Failed to copy text to clipboard: {arboard_err}"))
}

#[cfg(target_os = "linux")]
fn copy_png_via_wl_copy(image: &image::RgbaImage) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let png_bytes = encode_image(image, ImageFormat::Png)?;
    let mut child = Command::new("wl-copy")
        .args(["--type", "image/png"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(&png_bytes).map_err(|e| e.to_string())?;
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("wl-copy exited with {status}"))
    }
}

#[cfg(target_os = "linux")]
fn copy_text_via_wl_copy(text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("wl-copy exited with {status}"))
    }
}

/// Encode `image` to PNG or JPEG bytes.
pub fn encode_image(image: &image::RgbaImage, format: ImageFormat) -> Result<Vec<u8>, String> {
    let mut out = std::io::Cursor::new(Vec::new());
    match format {
        ImageFormat::Png => {
            image::DynamicImage::ImageRgba8(image.clone())
                .write_to(&mut out, image::ImageFormat::Png)
                .map_err(|e| format!("PNG encode failed: {e}"))?;
        }
        ImageFormat::Jpeg => {
            let rgb = image::DynamicImage::ImageRgba8(image.clone()).to_rgb8();
            let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92);
            encoder
                .encode_image(&rgb)
                .map_err(|e| format!("JPEG encode failed: {e}"))?;
        }
    }
    Ok(out.into_inner())
}

/// Atomically save `image` to `path`, inferring PNG/JPEG from the file extension.
pub fn save_image_to_path(image: &image::RgbaImage, path: &Path) -> Result<PathBuf, String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| format!("Invalid save path: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("Cannot create directory {}: {e}", parent.display()))?;
    let format = ImageFormat::from_path(path);
    let bytes = encode_image(image, format)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    use std::io::Write;
    temp.write_all(&bytes)
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    temp.persist(path)
        .map_err(|e| format!("Cannot save {}: {}", path.display(), e.error))?;
    Ok(path.to_path_buf())
}

/// Default directory for Quick Save when the user has not configured a custom folder.
pub fn default_quick_save_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            return profile.join("Pictures").join("Screenshots");
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            return home.join("Pictures").join("Screenshots");
        }
    }
    std::env::temp_dir().join("SeanToolboxScreenshots")
}

/// Generate a collision-free timestamped filename and save `image` into `dir`.
pub fn quick_save_image(
    image: &image::RgbaImage,
    custom_dir: Option<&str>,
    format: ImageFormat,
) -> Result<PathBuf, String> {
    let dir = custom_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(default_quick_save_dir);
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Cannot create save directory {}: {e}", dir.display()))?;
    let stamp = local_timestamp_compact();
    let ext = format.extension();
    let mut candidate = dir.join(format!("Screenshot_{stamp}.{ext}"));
    for seq in 1u32..=999 {
        if !candidate.exists() {
            break;
        }
        candidate = dir.join(format!("Screenshot_{stamp}_{seq}.{ext}"));
    }
    save_image_to_path(image, &candidate)
}

/// Build a `YYYYMMDD_HHMMSS` timestamp in local time (UTC fallback if unavailable).
pub fn local_timestamp_compact() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (year, month, day, hour, minute, second) = civil_from_unix_local(secs);
    format!("{year:04}{month:02}{day:02}_{hour:02}{minute:02}{second:02}")
}

#[cfg(unix)]
fn civil_from_unix_local(secs: i64) -> (i32, u32, u32, u32, u32, u32) {
    let t = secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ptr = unsafe { libc::localtime_r(&t, &mut tm) };
    if ptr.is_null() {
        return civil_from_unix_utc(secs);
    }
    (
        tm.tm_year + 1900,
        (tm.tm_mon + 1).max(1) as u32,
        tm.tm_mday.max(1) as u32,
        tm.tm_hour.max(0) as u32,
        tm.tm_min.max(0) as u32,
        tm.tm_sec.clamp(0, 59) as u32,
    )
}

#[cfg(not(unix))]
fn civil_from_unix_local(secs: i64) -> (i32, u32, u32, u32, u32, u32) {
    civil_from_unix_utc(secs)
}

fn civil_from_unix_utc(secs: i64) -> (i32, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400) as u32;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;
    // Howard Hinnant's civil-from-days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + i64::from(m <= 2)) as i32;
    (year, m, d, hour, minute, second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_save_writes_valid_png_and_jpeg_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let img = image::RgbaImage::from_pixel(32, 24, image::Rgba([45, 120, 210, 255]));
        let p1 = quick_save_image(&img, dir.path().to_str(), ImageFormat::Png).unwrap();
        let p2 = quick_save_image(&img, dir.path().to_str(), ImageFormat::Png).unwrap();
        assert_ne!(p1, p2);
        assert!(p1.exists() && p2.exists());
        assert_eq!(image::open(&p1).unwrap().to_rgba8().dimensions(), (32, 24));

        let pj = quick_save_image(&img, dir.path().to_str(), ImageFormat::Jpeg).unwrap();
        assert_eq!(pj.extension().and_then(|e| e.to_str()), Some("jpg"));
        assert_eq!(image::open(&pj).unwrap().to_rgba8().dimensions(), (32, 24));
    }
}
