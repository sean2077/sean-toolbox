//! Native system color emoji font rasterizer with bounded LRU RGBA8 cache.
//!
//! Slint's femtovg and software renderers do not natively rasterize color emoji
//! tables (`CBDT`, `sbix`, `COLR`). This module locates the platform's native
//! color emoji font (`Segoe UI Emoji`, `Noto Color Emoji`, `Apple Color Emoji`),
//! shapes complex emoji sequences (ZWJ, skin tones, variation selectors, flags)
//! via `swash`, and renders crisp RGBA8 bitmaps into a bounded cache.

use fontdb::Database;
use image::{RgbaImage, imageops::FilterType};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use swash::FontRef;
use swash::scale::{Render, ScaleContext, Source, StrikeWith, image::Content};
use swash::shape::ShapeContext;

const MAX_CACHE_ENTRIES: usize = 512;

/// Rasterized RGBA8 square icon ready for `slint::Image::from_rgba8`.
#[derive(Debug, Clone)]
pub struct RasterizedEmoji {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

struct LoadedFont {
    data: Arc<Vec<u8>>,
    index: usize,
}

impl LoadedFont {
    fn font_ref(&self) -> Option<FontRef<'_>> {
        FontRef::from_index(&self.data, self.index)
    }
}

pub struct ColorEmojiRasterizer {
    fonts: Vec<LoadedFont>,
    shape_ctx: ShapeContext,
    scale_ctx: ScaleContext,
    cache: HashMap<(String, u32), Option<RasterizedEmoji>>,
    lru: VecDeque<(String, u32)>,
}

impl ColorEmojiRasterizer {
    /// Discover and load available platform color emoji fonts (never panics if none exist).
    pub fn new() -> Self {
        let fonts = discover_color_emoji_fonts();
        Self {
            fonts,
            shape_ctx: ShapeContext::new(),
            scale_ctx: ScaleContext::new(),
            cache: HashMap::new(),
            lru: VecDeque::new(),
        }
    }

    pub fn has_color_font(&self) -> bool {
        !self.fonts.is_empty()
    }

    /// Rasterize `glyph` into a centered `target_px x target_px` RGBA8 image.
    /// Returns `None` if no loaded color emoji font can render a color glyph for it
    /// (e.g. plain Unicode symbols or kaomoji, which should fall back to text rendering).
    pub fn rasterize(&mut self, glyph: &str, target_px: u32) -> Option<RasterizedEmoji> {
        if self.fonts.is_empty() || glyph.is_empty() || target_px == 0 {
            return None;
        }
        let target_px = target_px.clamp(16, 128);
        let key = (glyph.to_owned(), target_px);
        if let Some(cached) = self.cache.get(&key) {
            return cached.clone();
        }

        let rendered = self.render_uncached(glyph, target_px);
        self.insert_cache(key, rendered.clone());
        rendered
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.lru.clear();
    }

    fn insert_cache(&mut self, key: (String, u32), value: Option<RasterizedEmoji>) {
        if self.cache.len() >= MAX_CACHE_ENTRIES
            && let Some(oldest) = self.lru.pop_front()
        {
            self.cache.remove(&oldest);
        }
        self.lru.push_back(key.clone());
        self.cache.insert(key, value);
    }

    fn render_uncached(&mut self, glyph: &str, target_px: u32) -> Option<RasterizedEmoji> {
        for font in &self.fonts {
            let Some(font_ref) = font.font_ref() else {
                continue;
            };
            if let Some(img) = try_render_with_font(
                &mut self.shape_ctx,
                &mut self.scale_ctx,
                font_ref,
                glyph,
                target_px,
            ) {
                return Some(img);
            }
        }
        None
    }
}

fn try_render_with_font(
    shape_ctx: &mut ShapeContext,
    scale_ctx: &mut ScaleContext,
    font: FontRef<'_>,
    text: &str,
    target_px: u32,
) -> Option<RasterizedEmoji> {
    let mut shaper = shape_ctx.builder(font).size(target_px as f32).build();
    shaper.add_str(text);
    let mut glyph_ids = Vec::new();
    shaper.shape_with(|cluster| {
        for g in cluster.glyphs {
            if g.id != 0 {
                glyph_ids.push(g.id);
            }
        }
    });
    // Reject unmapped or multi-glyph broken fallbacks (except keycap/composite when single glyph fails).
    if glyph_ids.is_empty() || glyph_ids.len() > 2 {
        return None;
    }

    let mut scaler = scale_ctx
        .builder(font)
        .size(target_px as f32)
        .hint(true)
        .build();

    let renderer = Render::new(&[
        Source::ColorOutline(0),
        Source::ColorBitmap(StrikeWith::BestFit),
    ]);

    // Most emoji sequences shape to a single composite glyph ID via GSUB ligatures.
    let glyph_id = glyph_ids[0];
    let scaled = renderer.render(&mut scaler, glyph_id)?;
    if scaled.content != Content::Color
        || scaled.placement.width == 0
        || scaled.placement.height == 0
    {
        return None;
    }

    let sw = scaled.placement.width;
    let sh = scaled.placement.height;
    if scaled.data.len() < (sw as usize) * (sh as usize) * 4 {
        return None;
    }
    let src = RgbaImage::from_raw(sw, sh, scaled.data)?;
    let fitted = fit_square_rgba(&src, target_px);
    Some(RasterizedEmoji {
        width: target_px,
        height: target_px,
        rgba: fitted.into_raw(),
    })
}

impl Default for ColorEmojiRasterizer {
    fn default() -> Self {
        Self::new()
    }
}

/// Resize `src` preserving aspect ratio to fit inside a `target x target` transparent square
/// with small padding so glyphs never touch tile borders.
fn fit_square_rgba(src: &RgbaImage, target: u32) -> RgbaImage {
    let inner = target.saturating_sub(4).max(1);
    let sw = src.width().max(1);
    let sh = src.height().max(1);
    let scale = (inner as f32 / sw as f32).min(inner as f32 / sh as f32);
    let nw = ((sw as f32 * scale).round() as u32).clamp(1, inner);
    let nh = ((sh as f32 * scale).round() as u32).clamp(1, inner);

    let resized = if nw == sw && nh == sh {
        src.clone()
    } else {
        image::imageops::resize(src, nw, nh, FilterType::Triangle)
    };

    let mut canvas = RgbaImage::new(target, target);
    let ox = (target - nw) / 2;
    let oy = (target - nh) / 2;
    image::imageops::overlay(&mut canvas, &resized, i64::from(ox), i64::from(oy));
    canvas
}

fn discover_color_emoji_fonts() -> Vec<LoadedFont> {
    let mut loaded = Vec::new();
    let mut seen_paths = std::collections::HashSet::new();

    // 1. Check well-known platform system paths first (instant, avoids full fontdb scan if present).
    for (path, index) in known_system_emoji_font_paths() {
        if path.is_file()
            && seen_paths.insert(path.clone())
            && let Ok(bytes) = fs::read(&path)
        {
            let arc = Arc::new(bytes);
            if FontRef::from_index(&arc, index).is_some() {
                loaded.push(LoadedFont { data: arc, index });
            }
        }
    }
    if !loaded.is_empty() {
        return loaded;
    }

    // 2. Fall back to scanning system fonts via `fontdb`.
    let mut db = Database::new();
    db.load_system_fonts();
    let preferred_families: &[&str] = if cfg!(windows) {
        &["Segoe UI Emoji", "Noto Color Emoji", "Twemoji"]
    } else if cfg!(target_os = "macos") {
        &["Apple Color Emoji", "Noto Color Emoji"]
    } else {
        &[
            "Noto Color Emoji",
            "Twitter Color Emoji",
            "Twemoji",
            "EmojiOne Color",
            "JoyPixels",
            "Segoe UI Emoji",
        ]
    };

    for family in preferred_families {
        for face in db.faces() {
            let matches = face
                .families
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(family));
            if !matches {
                continue;
            }
            if let fontdb::Source::File(path) = &face.source
                && seen_paths.insert(path.clone())
                && let Ok(bytes) = fs::read(path)
            {
                let arc = Arc::new(bytes);
                let idx = face.index as usize;
                if FontRef::from_index(&arc, idx).is_some() {
                    loaded.push(LoadedFont {
                        data: arc,
                        index: idx,
                    });
                }
            }
        }
    }

    loaded
}

fn known_system_emoji_font_paths() -> Vec<(PathBuf, usize)> {
    #[cfg(windows)]
    {
        let windir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        vec![(windir.join("Fonts").join("seguiemj.ttf"), 0)]
    }
    #[cfg(target_os = "macos")]
    {
        vec![(
            PathBuf::from("/System/Library/Fonts/Apple Color Emoji.ttc"),
            0,
        )]
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        vec![
            (
                PathBuf::from("/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf"),
                0,
            ),
            (
                PathBuf::from("/usr/share/fonts/noto-emoji/NotoColorEmoji.ttf"),
                0,
            ),
            (
                PathBuf::from("/usr/share/fonts/google-noto-emoji-color-fonts/NotoColorEmoji.ttf"),
                0,
            ),
            (PathBuf::from("/usr/share/fonts/TTF/NotoColorEmoji.ttf"), 0),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterizer_renders_color_emoji_when_system_font_available() {
        let mut r = ColorEmojiRasterizer::new();
        if r.has_color_font() {
            let rocket = r
                .rasterize("🚀", 48)
                .expect("system color emoji font should render rocket");
            assert_eq!(rocket.width, 48);
            assert_eq!(rocket.height, 48);
            assert_eq!(rocket.rgba.len(), 48 * 48 * 4);
            // Must contain non-transparent pixels.
            assert!(rocket.rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0));
            // Plain ASCII kaomoji should not claim a color glyph.
            assert!(r.rasterize("orz", 48).is_none());
        }
    }
}
