//! Offline Unicode/CLDR emoji catalog, pinyin lookup, and skin-tone variants.

use flate2::read::GzDecoder;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::Read;
use std::sync::OnceLock;

const CATALOG_GZ: &[u8] = include_bytes!("../data/catalog.json.gz");
const PINYIN_GZ: &[u8] = include_bytes!("../data/pinyin.json.gz");

/// Semantic/display category of an emoji or curated symbol/kaomoji entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum EmojiCategory {
    Smileys = 0,
    People = 1,
    Animals = 2,
    Food = 3,
    Travel = 4,
    Activities = 5,
    Objects = 6,
    Symbols = 7,
    Flags = 8,
    Extras = 9,
}

impl EmojiCategory {
    pub const ALL: [Self; 10] = [
        Self::Smileys,
        Self::People,
        Self::Animals,
        Self::Food,
        Self::Travel,
        Self::Activities,
        Self::Objects,
        Self::Symbols,
        Self::Flags,
        Self::Extras,
    ];

    pub fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Smileys,
            1 => Self::People,
            2 => Self::Animals,
            3 => Self::Food,
            4 => Self::Travel,
            5 => Self::Activities,
            6 => Self::Objects,
            7 => Self::Symbols,
            8 => Self::Flags,
            _ => Self::Extras,
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Smileys => "😀",
            Self::People => "👋",
            Self::Animals => "🐱",
            Self::Food => "☕",
            Self::Travel => "🚀",
            Self::Activities => "🎉",
            Self::Objects => "💻",
            Self::Symbols => "✅",
            Self::Flags => "🏁",
            Self::Extras => "⌘",
        }
    }
}

/// Fitzpatrick skin-tone preference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SkinTone {
    #[default]
    Default = 0,
    Light = 1,
    MediumLight = 2,
    Medium = 3,
    MediumDark = 4,
    Dark = 5,
}

impl SkinTone {
    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Light,
            2 => Self::MediumLight,
            3 => Self::Medium,
            4 => Self::MediumDark,
            5 => Self::Dark,
            _ => Self::Default,
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn from_config(tone: toolbox_core::EmojiSkinTone) -> Self {
        match tone {
            toolbox_core::EmojiSkinTone::Default => Self::Default,
            toolbox_core::EmojiSkinTone::Light => Self::Light,
            toolbox_core::EmojiSkinTone::MediumLight => Self::MediumLight,
            toolbox_core::EmojiSkinTone::Medium => Self::Medium,
            toolbox_core::EmojiSkinTone::MediumDark => Self::MediumDark,
            toolbox_core::EmojiSkinTone::Dark => Self::Dark,
        }
    }

    pub fn sample_swatch(self) -> &'static str {
        match self {
            Self::Default => "👋",
            Self::Light => "👋🏻",
            Self::MediumLight => "👋🏼",
            Self::Medium => "👋🏽",
            Self::MediumDark => "👋🏾",
            Self::Dark => "👋🏿",
        }
    }
}

#[derive(Debug, Deserialize)]
struct RawEntry {
    id: String,
    g: String,
    c: u8,
    en: String,
    zh: String,
    #[serde(default)]
    ek: Vec<String>,
    #[serde(default)]
    zk: Vec<String>,
    #[serde(default)]
    sc: Vec<String>,
    #[serde(default)]
    al: Vec<String>,
    #[serde(default)]
    sk: Vec<String>,
    #[serde(default)]
    ex: bool,
}

/// Precomputed searchable pinyin forms for a Chinese phrase.
#[derive(Debug, Clone)]
pub struct PinyinTerm {
    /// Concatenated full pinyin without spaces, lowercase (e.g. "jiaban").
    pub full: String,
    /// First letters of each syllable, lowercase (e.g. "jb").
    pub initials: String,
    /// Priority tier (0 = name/alias, 1 = keyword).
    pub tier: u8,
}

/// A single catalog item (standard emoji, symbol, or kaomoji).
#[derive(Debug, Clone)]
pub struct EmojiEntry {
    pub id: String,
    pub glyph: String,
    pub category: EmojiCategory,
    pub en_name: String,
    pub zh_name: String,
    pub en_keywords: Vec<String>,
    pub zh_keywords: Vec<String>,
    pub shortcodes: Vec<String>,
    pub aliases: Vec<String>,
    /// Five uniform skin-tone variants in Fitzpatrick order (1F3FB..1F3FF), if supported.
    pub skins: Vec<String>,
    /// True for curated plain-text Unicode symbols and kaomoji.
    pub is_extra: bool,
    // Precomputed lowercase fields for zero-allocation hot search paths.
    pub(crate) en_name_lc: String,
    pub(crate) zh_name_lc: String,
    pub(crate) shortcodes_lc: Vec<String>,
    pub(crate) aliases_lc: Vec<String>,
    pub(crate) en_keywords_lc: Vec<String>,
    pub(crate) zh_keywords_lc: Vec<String>,
    pub(crate) pinyin_terms: Vec<PinyinTerm>,
}

impl EmojiEntry {
    pub fn supports_skin_tone(&self) -> bool {
        self.skins.len() == 5
    }

    /// Resolve the displayed/copied glyph under a given skin-tone preference.
    pub fn glyph_with_tone(&self, tone: SkinTone) -> &str {
        match tone {
            SkinTone::Default => &self.glyph,
            _ if self.skins.len() == 5 => &self.skins[tone.index() - 1],
            _ => &self.glyph,
        }
    }

    /// Primary `:shortcode:` string, if any.
    pub fn primary_shortcode(&self) -> Option<String> {
        self.shortcodes.first().map(|s| format!(":{s}:"))
    }

    /// Format Unicode codepoints of the resolved glyph, e.g. `U+1F680` or `U+1F44B U+1F3FB`.
    pub fn codepoints_label(&self, tone: SkinTone) -> String {
        format_codepoints(self.glyph_with_tone(tone))
    }

    /// Build a deduplicated, language-grouped text description for semantic embedding.
    ///
    /// Chinese terms are joined with compact commas (no spaces, avoiding spurious SentencePiece
    /// metaspace tokens) and generic CLDR anatomy/boilerplate tags are stripped from keyword lists
    /// so each emoji's distinctive meaning stays sharp.
    pub fn semantic_passage_body(&self) -> String {
        const NOISE_ZH: &[&str] = &["脸", "手", "身体", "表情", "颜文字"];
        const NOISE_EN: &[&str] = &["face", "hand", "body", "person", "kaomoji", "smiley"];

        let mut zh_terms: Vec<&str> = Vec::with_capacity(14);
        let mut en_terms: Vec<&str> = Vec::with_capacity(12);
        let mut seen_zh: Vec<String> = Vec::with_capacity(14);
        let mut seen_en: Vec<String> = Vec::with_capacity(12);

        fn push_unique<'a>(
            out: &mut Vec<&'a str>,
            seen: &mut Vec<String>,
            term: &'a str,
            cap: usize,
        ) {
            let t = term.trim();
            if t.is_empty() || out.len() >= cap {
                return;
            }
            let lc = t.to_lowercase();
            if !seen.iter().any(|s| s == &lc) {
                seen.push(lc);
                out.push(t);
            }
        }

        if contains_cjk(&self.zh_name) {
            push_unique(&mut zh_terms, &mut seen_zh, &self.zh_name, 12);
        }
        push_unique(&mut en_terms, &mut seen_en, &self.en_name, 10);

        for alias in &self.aliases {
            if contains_cjk(alias) {
                push_unique(&mut zh_terms, &mut seen_zh, alias, 12);
            } else if alias.is_ascii() {
                push_unique(&mut en_terms, &mut seen_en, alias, 10);
            }
        }
        for kw in &self.zh_keywords {
            if !NOISE_ZH.contains(&kw.as_str()) {
                push_unique(&mut zh_terms, &mut seen_zh, kw, 12);
            }
        }
        for kw in &self.en_keywords {
            let lc = kw.to_lowercase();
            if !NOISE_EN.contains(&lc.as_str()) {
                push_unique(&mut en_terms, &mut seen_en, kw, 10);
            }
        }

        match (zh_terms.is_empty(), en_terms.is_empty()) {
            (false, false) => format!("{};{}", zh_terms.join(","), en_terms.join(", ")),
            (false, true) => zh_terms.join(","),
            (true, false) => en_terms.join(", "),
            (true, true) => self.zh_name.clone(),
        }
    }

    /// Build a compact bilingual text passage representing this item for semantic embedding
    /// (with the E5 `"passage: "` prefix).
    pub fn semantic_passage(&self) -> String {
        format!("passage: {}", self.semantic_passage_body())
    }
}

fn contains_cjk(s: &str) -> bool {
    s.chars()
        .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c) || ('\u{3400}'..='\u{4DBF}').contains(&c))
}

pub fn format_codepoints(text: &str) -> String {
    text.chars()
        .map(|c| format!("U+{:04X}", c as u32))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Complete Hanzi -> lowercase ASCII pinyin lookup table (no tone marks, `ü` -> `v`).
pub struct PinyinMap {
    map: HashMap<char, String>,
}

impl PinyinMap {
    fn load() -> Self {
        let mut decoder = GzDecoder::new(PINYIN_GZ);
        let mut json = String::new();
        decoder
            .read_to_string(&mut json)
            .expect("embedded pinyin.json.gz must decompress");
        let raw: HashMap<String, String> =
            serde_json::from_str(&json).expect("embedded pinyin.json.gz must parse");
        let mut map = HashMap::with_capacity(raw.len());
        for (k, v) in raw {
            if let Some(ch) = k.chars().next() {
                map.insert(ch, v);
            }
        }
        Self { map }
    }

    /// Convert any text containing CJK characters into `(full_pinyin, initials)`.
    /// Returns `None` if no CJK characters are present.
    pub fn convert(&self, text: &str) -> Option<(String, String)> {
        let mut has_cjk = false;
        let mut full = String::new();
        let mut initials = String::new();
        for ch in text.chars() {
            if let Some(py) = self.map.get(&ch) {
                has_cjk = true;
                full.push_str(py);
                if let Some(first) = py.chars().next() {
                    initials.push(first);
                }
            } else if ch.is_ascii_alphanumeric() {
                let lower = ch.to_ascii_lowercase();
                full.push(lower);
                initials.push(lower);
            }
        }
        if has_cjk && !full.is_empty() {
            Some((full, initials))
        } else {
            None
        }
    }
}

/// Starter popular emoji IDs shown on the Recent/Popular tab before the user has any history.
pub const STARTER_IDS: &[&str] = &[
    "1f602",
    "1f605",
    "1f44d",
    "1f64f",
    "1f680",
    "2728",
    "1f525",
    "1f389",
    "2705",
    "2764-fe0f",
    "1f914",
    "1f440",
    "1fae0",
    "1f62d",
    "1f436",
    "1f349",
    "2615",
    "1f44c",
    "1f44f",
    "1f4af",
    "1f41b",
    "1f4dd",
    "26a0-fe0f",
    "1f4a1",
];

/// Immutable loaded catalog shared across the UI and worker threads.
pub struct Catalog {
    entries: Vec<EmojiEntry>,
    by_id: HashMap<String, usize>,
    pinyin: PinyinMap,
    fingerprint: u64,
}

impl Catalog {
    pub fn global() -> &'static Self {
        static INSTANCE: OnceLock<Catalog> = OnceLock::new();
        INSTANCE.get_or_init(Self::load)
    }

    fn load() -> Self {
        let pinyin = PinyinMap::load();
        let mut decoder = GzDecoder::new(CATALOG_GZ);
        let mut json = String::new();
        decoder
            .read_to_string(&mut json)
            .expect("embedded catalog.json.gz must decompress");
        let fingerprint = fnv1a_64(json.as_bytes());
        let raw_entries: Vec<RawEntry> =
            serde_json::from_str(&json).expect("embedded catalog.json.gz must parse");

        let mut entries = Vec::with_capacity(raw_entries.len());
        let mut by_id = HashMap::with_capacity(raw_entries.len());

        for raw in raw_entries {
            let mut pinyin_terms = Vec::new();
            let mut push_py = |text: &str, tier: u8| {
                if let Some((full, initials)) = pinyin.convert(text)
                    && !pinyin_terms
                        .iter()
                        .any(|t: &PinyinTerm| t.full == full && t.initials == initials)
                {
                    pinyin_terms.push(PinyinTerm {
                        full,
                        initials,
                        tier,
                    });
                }
            };
            push_py(&raw.zh, 0);
            for alias in &raw.al {
                push_py(alias, 0);
            }
            for kw in &raw.zk {
                push_py(kw, 1);
            }

            let entry = EmojiEntry {
                en_name_lc: raw.en.to_lowercase(),
                zh_name_lc: raw.zh.to_lowercase(),
                shortcodes_lc: raw.sc.iter().map(|s| s.to_lowercase()).collect(),
                aliases_lc: raw.al.iter().map(|s| s.to_lowercase()).collect(),
                en_keywords_lc: raw.ek.iter().map(|s| s.to_lowercase()).collect(),
                zh_keywords_lc: raw.zk.iter().map(|s| s.to_lowercase()).collect(),
                pinyin_terms,
                id: raw.id,
                glyph: raw.g,
                category: EmojiCategory::from_u8(raw.c),
                en_name: raw.en,
                zh_name: raw.zh,
                en_keywords: raw.ek,
                zh_keywords: raw.zk,
                shortcodes: raw.sc,
                aliases: raw.al,
                skins: raw.sk,
                is_extra: raw.ex,
            };
            let idx = entries.len();
            by_id.insert(entry.id.clone(), idx);
            entries.push(entry);
        }

        Self {
            entries,
            by_id,
            pinyin,
            fingerprint,
        }
    }

    pub fn entries(&self) -> &[EmojiEntry] {
        &self.entries
    }

    pub fn get(&self, index: usize) -> Option<&EmojiEntry> {
        self.entries.get(index)
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    pub fn by_id(&self, id: &str) -> Option<&EmojiEntry> {
        self.index_of(id).and_then(|idx| self.entries.get(idx))
    }

    pub fn pinyin(&self) -> &PinyinMap {
        &self.pinyin
    }

    pub fn fingerprint(&self) -> u64 {
        self.fingerprint
    }

    pub fn starter_indices(&self) -> Vec<usize> {
        STARTER_IDS
            .iter()
            .filter_map(|id| self.index_of(id))
            .collect()
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_loads_with_unicode_and_curated_entries() {
        let catalog = Catalog::global();
        assert!(catalog.entries().len() >= 1950);
        let rocket = catalog.by_id("1f680").expect("rocket emoji exists");
        assert_eq!(rocket.glyph, "🚀");
        assert!(rocket.shortcodes.iter().any(|s| s == "rocket"));
        assert!(rocket.aliases.iter().any(|s| s == "deploy"));

        let wave = catalog.by_id("1f44b").expect("waving hand exists");
        assert!(wave.supports_skin_tone());
        assert_eq!(wave.glyph_with_tone(SkinTone::Default), "👋");
        assert_eq!(wave.glyph_with_tone(SkinTone::Light), "👋🏻");
        assert_eq!(wave.glyph_with_tone(SkinTone::Dark), "👋🏿");

        let shrug = catalog.by_id("kao_shrug").expect("kaomoji exists");
        assert!(shrug.is_extra);
        assert_eq!(shrug.category, EmojiCategory::Extras);
    }

    #[test]
    fn pinyin_conversion_handles_chinese_and_mixed_text() {
        let catalog = Catalog::global();
        let (full, initials) = catalog.pinyin().convert("加班崩溃").unwrap();
        assert_eq!(full, "jiabanbengkui");
        assert_eq!(initials, "jbbk");
        assert!(catalog.pinyin().convert("rocket").is_none());
    }

    #[test]
    fn semantic_passage_body_deduplicates_and_groups_by_language() {
        let catalog = Catalog::global();
        let rocket = catalog.by_id("1f680").unwrap();
        let body = rocket.semantic_passage_body();
        let (zh_part, en_part) = body.split_once(';').expect("bilingual separator");
        assert!(zh_part.starts_with("火箭,"));
        assert!(
            !zh_part.contains("火箭,火箭"),
            "duplicates should be stripped"
        );
        assert!(
            !zh_part.contains(' '),
            "Chinese terms should use compact commas"
        );
        assert!(en_part.starts_with("rocket, "));
        assert!(en_part.contains("deploy"));

        let crying = catalog.by_id("1f62d").unwrap();
        let cry_body = crying.semantic_passage_body();
        assert!(
            !cry_body
                .split(';')
                .next()
                .unwrap()
                .split(',')
                .any(|w| w == "脸")
        );
    }
}
