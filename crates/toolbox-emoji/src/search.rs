//! Fast offline lexical + pinyin + alias + fuzzy search and RRF hybrid fusion.

use crate::catalog::{Catalog, EmojiCategory, EmojiEntry};
use crate::state::EmojiState;
use std::collections::{HashMap, HashSet};

/// Filter tab selected in the emoji picker when browsing or searching.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum BrowseTab {
    #[default]
    Recent,
    Category(EmojiCategory),
}

impl BrowseTab {
    pub const ALL: [Self; 11] = [
        Self::Recent,
        Self::Category(EmojiCategory::Smileys),
        Self::Category(EmojiCategory::People),
        Self::Category(EmojiCategory::Animals),
        Self::Category(EmojiCategory::Food),
        Self::Category(EmojiCategory::Travel),
        Self::Category(EmojiCategory::Activities),
        Self::Category(EmojiCategory::Objects),
        Self::Category(EmojiCategory::Symbols),
        Self::Category(EmojiCategory::Flags),
        Self::Category(EmojiCategory::Extras),
    ];

    pub fn from_index(idx: usize) -> Self {
        Self::ALL.get(idx).copied().unwrap_or(Self::Recent)
    }

    pub fn index(self) -> usize {
        match self {
            Self::Recent => 0,
            Self::Category(c) => (c as usize) + 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchSource {
    Browse,
    Exact,
    Prefix,
    Pinyin,
    Fuzzy,
    Semantic,
    Hybrid,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub index: usize,
    pub score: f32,
    pub source: MatchSource,
}

/// Browse items for an empty query under the selected tab.
pub fn browse(catalog: &Catalog, state: &EmojiState, tab: BrowseTab, now: u64) -> Vec<SearchHit> {
    match tab {
        BrowseTab::Recent => {
            let mut out = Vec::new();
            let mut seen = HashSet::new();

            // 1. Pinned favorites first (in user order).
            for fav_id in &state.favorites {
                if let Some(idx) = catalog.index_of(fav_id)
                    && seen.insert(idx)
                {
                    out.push(SearchHit {
                        index: idx,
                        score: 2000.0,
                        source: MatchSource::Browse,
                    });
                }
            }

            // 2. Frequent & recent items sorted by frecency.
            let mut recents: Vec<(usize, f32)> = state
                .usage
                .keys()
                .filter_map(|id| {
                    let idx = catalog.index_of(id)?;
                    if seen.contains(&idx) {
                        return None;
                    }
                    Some((idx, state.frecency(id, now)))
                })
                .collect();
            recents.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            for (idx, score) in recents.into_iter().take(48) {
                seen.insert(idx);
                out.push(SearchHit {
                    index: idx,
                    score: 1000.0 + score,
                    source: MatchSource::Browse,
                });
            }

            // 3. Starter popular emojis so a fresh install is immediately useful.
            for idx in catalog.starter_indices() {
                if seen.insert(idx) {
                    out.push(SearchHit {
                        index: idx,
                        score: 100.0,
                        source: MatchSource::Browse,
                    });
                }
            }
            out
        }
        BrowseTab::Category(category) => catalog
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, e)| e.category == category)
            .map(|(index, _)| SearchHit {
                index,
                score: 1.0,
                source: MatchSource::Browse,
            })
            .collect(),
    }
}

/// Tier 1 lexical search: exact glyph, `:shortcode:`, custom aliases, CLDR zh/en names & keywords,
/// Chinese colloquial/Gitmoji aliases, full & initial pinyin, multi-token, and bounded fuzzy matching.
pub fn lexical_search(
    catalog: &Catalog,
    state: &EmojiState,
    query: &str,
    now: u64,
    limit: usize,
) -> Vec<SearchHit> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let query_lc = trimmed.to_lowercase();
    let stripped_colon = query_lc.trim_matches(':');
    let colon_hint = query_lc.starts_with(':');
    let tokens: Vec<&str> = query_lc
        .split(|c: char| c.is_whitespace() || c == '_' || c == '-')
        .map(|t| t.trim_matches(':'))
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return Vec::new();
    }

    // Precompute custom-alias pinyin for any user-defined Chinese aliases.
    let custom_pinyin: HashMap<&str, Vec<(String, String, String)>> = state
        .custom_aliases
        .iter()
        .map(|(id, aliases)| {
            let pre = aliases
                .iter()
                .map(|a| {
                    let lc = a.to_lowercase();
                    let (py_full, py_init) = catalog.pinyin().convert(a).unwrap_or_default();
                    (lc, py_full, py_init)
                })
                .collect();
            (id.as_str(), pre)
        })
        .collect();

    let mut hits = Vec::new();
    for (index, entry) in catalog.entries().iter().enumerate() {
        let custom = custom_pinyin.get(entry.id.as_str()).map(Vec::as_slice);
        if let Some((base_score, source)) = score_entry(
            entry,
            trimmed,
            &query_lc,
            stripped_colon,
            colon_hint,
            &tokens,
            custom,
        ) {
            let frecency_boost = state.frecency(&entry.id, now).min(6.0) * 4.0;
            let fav_boost = if state.is_favorite(&entry.id) {
                6.0
            } else {
                0.0
            };
            hits.push(SearchHit {
                index,
                score: base_score + frecency_boost + fav_boost,
                source,
            });
        }
    }

    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.index.cmp(&b.index))
    });
    hits.truncate(limit);
    hits
}

/// Decide whether Tier 2 offline semantic search should be triggered for `query`.
///
/// Skips queries where dense embedding models only inject noise: explicit `:shortcode:`
/// lookups, single ASCII characters, exact glyph pastes, and pure single-token ASCII pinyin
/// queries that Tier 1 already resolved cleanly.
pub fn should_run_semantic(query: &str, lexical: &[SearchHit]) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with(':') {
        return false;
    }
    if lexical.first().is_some_and(|h| h.score >= 900.0) {
        return false;
    }
    if trimmed.is_ascii() {
        let alnum_len = trimmed.bytes().filter(u8::is_ascii_alphanumeric).count();
        if alnum_len <= 1 {
            return false;
        }
        let single_word = !trimmed.chars().any(char::is_whitespace);
        if single_word
            && lexical
                .first()
                .is_some_and(|h| h.source == MatchSource::Pinyin)
        {
            return false;
        }
    }
    true
}

/// Reciprocal Rank Fusion blending Tier 1 lexical results with Tier 2 semantic results.
///
/// `semantic` holds `(catalog_index, confidence)` pairs sorted descending, where `confidence`
/// is a calibrated strength in `[0.0, 1.0]` (or legacy cosine score). Strong exact/prefix
/// lexical matches retain top priority while high-confidence semantic hits surface
/// natural-language intent matches (e.g. "加班到崩溃", "礼貌拒绝") without tail noise.
pub fn rrf_fuse(lexical: &[SearchHit], semantic: &[(usize, f32)], limit: usize) -> Vec<SearchHit> {
    if semantic.is_empty() {
        return lexical.iter().take(limit).cloned().collect();
    }
    const K_LEX: f32 = 18.0;
    const K_SEM: f32 = 22.0;

    let has_strong_lexical = lexical
        .first()
        .is_some_and(|h| matches!(h.source, MatchSource::Exact | MatchSource::Pinyin));

    let mut combined: HashMap<usize, (f32, bool, bool, MatchSource)> = HashMap::new();

    for (rank, hit) in lexical.iter().enumerate() {
        // Give exact/high-confidence lexical matches extra anchor weight so obvious
        // keyword or shortcode queries never drift away when semantic results arrive.
        let lex_weight = match hit.source {
            MatchSource::Exact => 2.4,
            MatchSource::Prefix => 1.55,
            MatchSource::Pinyin => 1.45,
            _ => 0.9,
        };
        let rrf = lex_weight / (K_LEX + (rank as f32) + 1.0);
        combined.insert(hit.index, (rrf, true, false, hit.source));
    }

    for (rank, &(index, confidence)) in semantic.iter().enumerate() {
        if confidence < 0.15 {
            continue;
        }
        let already_lexical = combined.contains_key(&index);
        // When lexical already nailed an exact/pinyin query, require stronger semantic
        // confidence before appending purely semantic items to avoid tail clutter.
        if has_strong_lexical && !already_lexical && confidence < 0.35 {
            continue;
        }
        let sem_weight = 0.45 + 1.25 * confidence.clamp(0.0, 1.0);
        let rrf = sem_weight / (K_SEM + (rank as f32) + 1.0);
        combined
            .entry(index)
            .and_modify(|(score, _has_lex, has_sem, src)| {
                *score += rrf;
                *has_sem = true;
                *src = MatchSource::Hybrid;
            })
            .or_insert((rrf, false, true, MatchSource::Semantic));
    }

    let mut out: Vec<SearchHit> = combined
        .into_iter()
        .map(|(index, (score, _, _, source))| SearchHit {
            index,
            score,
            source,
        })
        .collect();
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.index.cmp(&b.index))
    });
    out.truncate(limit);
    out
}

fn score_entry(
    entry: &EmojiEntry,
    raw_query: &str,
    query_lc: &str,
    stripped_colon: &str,
    colon_hint: bool,
    tokens: &[&str],
    custom_aliases: Option<&[(String, String, String)]>,
) -> Option<(f32, MatchSource)> {
    // 0. Exact glyph match (including skin-tone variants).
    if entry.glyph == raw_query || entry.skins.iter().any(|s| s == raw_query) {
        return Some((1000.0, MatchSource::Exact));
    }

    let mut best_score = 0.0_f32;
    let mut best_source = MatchSource::Fuzzy;

    macro_rules! consider {
        ($score:expr, $source:expr) => {{
            let s: f32 = $score;
            if s > best_score {
                best_score = s;
                best_source = $source;
            }
        }};
    }

    // 1. User custom aliases (highest priority for user's own vocabulary).
    if let Some(aliases) = custom_aliases {
        for (alias_lc, py_full, py_init) in aliases {
            if alias_lc == query_lc {
                consider!(260.0, MatchSource::Exact);
            } else if alias_lc.starts_with(query_lc) {
                consider!(210.0, MatchSource::Prefix);
            } else if alias_lc.contains(query_lc) {
                consider!(165.0, MatchSource::Prefix);
            }
            if is_ascii_query(stripped_colon)
                && !py_full.is_empty()
                && let Some((s, src)) = score_pinyin(stripped_colon, py_full, py_init, 0, 25.0)
            {
                consider!(s, src);
            }
        }
    }

    // 2. Shortcode matching (boosted if query starts with `:`).
    let sc_bonus = if colon_hint { 30.0 } else { 0.0 };
    for sc in &entry.shortcodes_lc {
        if sc == stripped_colon {
            consider!(245.0 + sc_bonus, MatchSource::Exact);
        } else if sc.starts_with(stripped_colon) {
            consider!(185.0 + sc_bonus, MatchSource::Prefix);
        } else if stripped_colon.len() >= 2 && sc.contains(stripped_colon) {
            consider!(130.0 + sc_bonus, MatchSource::Prefix);
        }
    }

    // 3. Direct full-query matching on Chinese name, curated aliases, English name.
    if entry.zh_name_lc == query_lc || entry.en_name_lc == query_lc {
        consider!(240.0, MatchSource::Exact);
    } else if entry.zh_name_lc.starts_with(query_lc) || entry.en_name_lc.starts_with(query_lc) {
        consider!(185.0, MatchSource::Prefix);
    } else if entry.zh_name_lc.contains(query_lc) || entry.en_name_lc.contains(query_lc) {
        consider!(145.0, MatchSource::Prefix);
    }

    for alias in &entry.aliases_lc {
        if alias == query_lc {
            consider!(235.0, MatchSource::Exact);
        } else if alias.starts_with(query_lc) {
            consider!(180.0, MatchSource::Prefix);
        } else if query_lc.chars().count() >= 2 && alias.contains(query_lc) {
            consider!(140.0, MatchSource::Prefix);
        }
    }

    // 4. CLDR keywords (Chinese & English).
    for kw in entry
        .zh_keywords_lc
        .iter()
        .chain(entry.en_keywords_lc.iter())
    {
        if kw == query_lc {
            consider!(190.0, MatchSource::Exact);
        } else if kw.starts_with(query_lc) {
            consider!(150.0, MatchSource::Prefix);
        } else if query_lc.chars().count() >= 2 && kw.contains(query_lc) {
            consider!(115.0, MatchSource::Prefix);
        }
    }

    // 5. Pinyin full & initials matching (ASCII queries).
    if is_ascii_query(stripped_colon) {
        for py in &entry.pinyin_terms {
            if let Some((s, src)) =
                score_pinyin(stripped_colon, &py.full, &py.initials, py.tier, 0.0)
            {
                consider!(s, src);
            }
        }
    }

    // 6. Multi-token AND/partial scoring (e.g. "git merge", "加班 崩溃").
    if tokens.len() > 1 {
        let mut matched_tokens = 0usize;
        let mut token_sum = 0.0_f32;
        for &tok in tokens {
            if let Some(ts) = score_single_token(entry, tok, custom_aliases) {
                matched_tokens += 1;
                token_sum += ts;
            }
        }
        if matched_tokens == tokens.len() {
            consider!(
                140.0 + (token_sum / tokens.len() as f32) * 0.55,
                MatchSource::Prefix
            );
        } else if matched_tokens > 0 && matched_tokens * 2 >= tokens.len() {
            let ratio = matched_tokens as f32 / tokens.len() as f32;
            consider!(
                65.0 * ratio + (token_sum / tokens.len() as f32) * 0.3,
                MatchSource::Fuzzy
            );
        }
    }

    // 6.5. Chinese natural-sentence reverse-term matching: unspaced Chinese phrases like
    //      "气死我了", "下班喝一杯", "项目上线成功", "修了个严重的bug" contain known 2+ char
    //      Chinese aliases/names/keywords or embedded >=3 char ASCII dev terms.
    if best_score < 140.0
        && query_lc.chars().count() >= 3
        && has_cjk(query_lc)
        && let Some((s, src)) = score_chinese_sentence(entry, query_lc, custom_aliases)
    {
        consider!(s, src);
    }

    // 7. Bounded fuzzy fallback (edit distance <= 1 for ASCII len 4..=6, <= 2 for >= 7;
    //    or ordered character subsequence for multi-char CJK phrases).
    if best_score == 0.0 {
        if is_ascii_query(stripped_colon) && stripped_colon.len() >= 4 {
            let max_dist = if stripped_colon.len() >= 7 { 2 } else { 1 };
            let mut best_dist = usize::MAX;
            for candidate in entry
                .shortcodes_lc
                .iter()
                .chain(entry.aliases_lc.iter())
                .chain(entry.en_keywords_lc.iter())
                .chain(std::iter::once(&entry.en_name_lc))
            {
                if candidate.is_ascii()
                    && candidate.len().abs_diff(stripped_colon.len()) <= max_dist
                {
                    let d = bounded_damerau_levenshtein(stripped_colon, candidate, max_dist);
                    if d < best_dist {
                        best_dist = d;
                    }
                }
            }
            if best_dist <= max_dist {
                consider!(80.0 - (best_dist as f32) * 20.0, MatchSource::Fuzzy);
            }
        } else if query_lc.chars().count() >= 2 && !query_lc.is_ascii() {
            // Check if all query CJK chars appear in combined Chinese fields (handles e.g. "加班崩溃" matching "加班" + "崩溃" or "开心笑").
            let q_chars: Vec<char> = query_lc.chars().filter(|c| !c.is_whitespace()).collect();
            let mut hit_chars = 0usize;
            for &ch in &q_chars {
                if entry.zh_name_lc.contains(ch)
                    || entry.aliases_lc.iter().any(|a| a.contains(ch))
                    || entry.zh_keywords_lc.iter().any(|k| k.contains(ch))
                    || custom_aliases.is_some_and(|ca| ca.iter().any(|(a, _, _)| a.contains(ch)))
                {
                    hit_chars += 1;
                }
            }
            if hit_chars == q_chars.len() && q_chars.len() >= 2 {
                consider!(72.0, MatchSource::Fuzzy);
            }
        }
    }

    if best_score > 0.0 {
        Some((best_score, best_source))
    } else {
        None
    }
}

fn score_pinyin(
    query: &str,
    full: &str,
    initials: &str,
    tier: u8,
    bonus: f32,
) -> Option<(f32, MatchSource)> {
    let tier_penalty = if tier == 0 { 0.0 } else { 22.0 };
    if full == query {
        Some((195.0 - tier_penalty + bonus, MatchSource::Pinyin))
    } else if query.len() >= 2 && full.starts_with(query) {
        Some((155.0 - tier_penalty + bonus, MatchSource::Pinyin))
    } else if initials == query && query.len() >= 2 {
        Some((175.0 - tier_penalty + bonus, MatchSource::Pinyin))
    } else if query.len() >= 2 && initials.starts_with(query) {
        Some((140.0 - tier_penalty + bonus, MatchSource::Pinyin))
    } else if query.len() >= 3 && full.contains(query) {
        Some((110.0 - tier_penalty + bonus, MatchSource::Pinyin))
    } else {
        None
    }
}

fn score_single_token(
    entry: &EmojiEntry,
    token: &str,
    custom_aliases: Option<&[(String, String, String)]>,
) -> Option<f32> {
    if let Some(aliases) = custom_aliases {
        for (a, py_full, py_init) in aliases {
            if a.contains(token)
                || (is_ascii_query(token)
                    && token.len() >= 2
                    && (py_full.starts_with(token) || py_init.starts_with(token)))
            {
                return Some(180.0);
            }
        }
    }
    if entry.zh_name_lc.contains(token)
        || entry.en_name_lc.contains(token)
        || entry.shortcodes_lc.iter().any(|s| s.contains(token))
        || entry.aliases_lc.iter().any(|a| a.contains(token))
    {
        return Some(150.0);
    }
    if entry.zh_keywords_lc.iter().any(|k| k.contains(token))
        || entry.en_keywords_lc.iter().any(|k| k.contains(token))
    {
        return Some(110.0);
    }
    if is_ascii_query(token)
        && token.len() >= 2
        && entry
            .pinyin_terms
            .iter()
            .any(|p| p.full.starts_with(token) || p.initials.starts_with(token))
    {
        return Some(105.0);
    }
    None
}

fn is_ascii_query(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn has_cjk(s: &str) -> bool {
    s.chars()
        .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c) || ('\u{3400}'..='\u{4DBF}').contains(&c))
}

/// Check whether `needle` (ASCII) appears in `haystack` on ASCII alphanumeric boundaries,
/// allowing CJK characters directly adjacent (e.g. `"bug"` in `"修了个严重的bug"`).
fn contains_ascii_word(haystack: &str, needle: &str) -> bool {
    if needle.len() < 3 || !needle.is_ascii() {
        return false;
    }
    let bytes = haystack.as_bytes();
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(needle) {
        let idx = start + rel;
        let end = idx + needle.len();
        let left_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

/// Score a multi-character Chinese sentence (e.g. "下班喝一杯", "气死我了", "项目上线成功")
/// by finding distinct 2+ char Chinese aliases/names/keywords (or embedded >=3 char ASCII terms)
/// contained inside the query.
fn score_chinese_sentence<'a>(
    entry: &'a EmojiEntry,
    query_lc: &str,
    custom_aliases: Option<&'a [(String, String, String)]>,
) -> Option<(f32, MatchSource)> {
    const GENERIC_ZH: &[&str] = &["表情", "颜文字", "符号", "标志", "按钮"];
    let query_chars = query_lc.chars().filter(|c| !c.is_whitespace()).count();
    if query_chars < 3 {
        return None;
    }

    let mut matched: Vec<&'a str> = Vec::new();
    let mut covered_chars = 0usize;
    let mut best_tier = 0u8; // 3=custom, 2=name/alias, 1=keyword

    let mut try_term = |term: &'a str, tier: u8| {
        if term.is_empty() || GENERIC_ZH.contains(&term) {
            return;
        }
        let t_chars = term.chars().count();
        let hit = if has_cjk(term) {
            t_chars >= 2 && t_chars < query_chars && query_lc.contains(term)
        } else {
            contains_ascii_word(query_lc, term)
        };
        if !hit {
            return;
        }
        // Avoid double-counting substrings of an already-matched longer term (e.g. "上线" inside "上线成功").
        if matched.iter().any(|m| m.contains(term)) {
            best_tier = best_tier.max(tier);
            return;
        }
        // If this term subsumes a shorter previous match, replace its char count.
        matched.retain(|m| {
            if term.contains(m) {
                covered_chars = covered_chars.saturating_sub(m.chars().count());
                false
            } else {
                true
            }
        });
        matched.push(term);
        covered_chars += t_chars;
        best_tier = best_tier.max(tier);
    };

    if let Some(aliases) = custom_aliases {
        for (a, _, _) in aliases {
            try_term(a, 3);
        }
    }
    try_term(&entry.zh_name_lc, 2);
    for alias in &entry.aliases_lc {
        try_term(alias, 2);
    }
    for kw in &entry.zh_keywords_lc {
        try_term(kw, 1);
    }

    if matched.is_empty() {
        return None;
    }

    let coverage = (covered_chars.min(query_chars) as f32) / (query_chars as f32);
    let multi_bonus = if matched.len() >= 2 { 24.0 } else { 0.0 };
    let tier_base = match best_tier {
        3 => 130.0,
        2 => 102.0,
        _ => 78.0,
    };
    let score = tier_base + coverage * 36.0 + multi_bonus;
    let source = if best_tier >= 2 && (matched.len() >= 2 || coverage >= 0.45) {
        MatchSource::Prefix
    } else {
        MatchSource::Fuzzy
    };
    Some((score, source))
}

fn bounded_damerau_levenshtein(a: &str, b: &str, max_dist: usize) -> usize {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    let m = a_bytes.len();
    let n = b_bytes.len();
    if m.abs_diff(n) > max_dist {
        return max_dist + 1;
    }
    let mut prev2 = vec![0usize; n + 1];
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        let mut row_min = curr[0];
        for j in 1..=n {
            let cost = usize::from(a_bytes[i - 1] != b_bytes[j - 1]);
            let mut v = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1
                && j > 1
                && a_bytes[i - 1] == b_bytes[j - 2]
                && a_bytes[i - 2] == b_bytes[j - 1]
            {
                v = v.min(prev2[j - 2] + 1);
            }
            curr[j] = v;
            row_min = row_min.min(v);
        }
        if row_min > max_dist {
            return max_dist + 1;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_search_handles_chinese_pinyin_shortcodes_slang_and_fuzzy() {
        let catalog = Catalog::global();
        let mut state = EmojiState::default();
        let now = 1_750_000_000;

        // Shortcode with colon
        let hits = lexical_search(catalog, &state, ":rocket:", now, 10);
        assert_eq!(catalog.get(hits[0].index).unwrap().glyph, "🚀");

        // Developer keyword
        let hits = lexical_search(catalog, &state, "lgtm", now, 10);
        assert!(
            hits.iter()
                .any(|h| catalog.get(h.index).unwrap().glyph == "👍")
        );

        // Chinese colloquial meme
        let hits = lexical_search(catalog, &state, "狗头", now, 10);
        assert!(
            hits.iter()
                .take(3)
                .any(|h| catalog.get(h.index).unwrap().glyph == "🐶")
        );

        // Pinyin full & initials
        let hits = lexical_search(catalog, &state, "chigua", now, 10);
        assert!(
            hits.iter()
                .take(5)
                .any(|h| catalog.get(h.index).unwrap().glyph == "🍉")
        );
        let hits = lexical_search(catalog, &state, "lmjj", now, 10);
        assert!(!hits.is_empty());

        // Fuzzy English typo ("rokcet" -> rocket)
        let hits = lexical_search(catalog, &state, "rokcet", now, 10);
        assert!(
            hits.iter()
                .take(5)
                .any(|h| catalog.get(h.index).unwrap().glyph == "🚀")
        );

        // Custom alias + pinyin for custom alias
        state.add_custom_alias("1f980", "铁锈语言");
        let hits = lexical_search(catalog, &state, "tiexiuyuyan", now, 10);
        assert_eq!(catalog.get(hits[0].index).unwrap().glyph, "🦀");
    }

    #[test]
    fn rrf_fusion_blends_lexical_and_semantic_results() {
        let lex = vec![
            SearchHit {
                index: 10,
                score: 150.0,
                source: MatchSource::Prefix,
            },
            SearchHit {
                index: 20,
                score: 120.0,
                source: MatchSource::Fuzzy,
            },
        ];
        let sem = vec![(20, 0.88), (30, 0.85), (40, 0.79)];
        let fused = rrf_fuse(&lex, &sem, 10);
        assert!(
            fused
                .iter()
                .any(|h| h.index == 20 && h.source == MatchSource::Hybrid)
        );
        assert!(
            fused
                .iter()
                .any(|h| h.index == 30 && h.source == MatchSource::Semantic)
        );
    }

    #[test]
    fn lexical_search_handles_unspaced_chinese_sentences_and_mixed_dev_terms() {
        let catalog = Catalog::global();
        let state = EmojiState::default();
        let now = 1_750_000_000;

        let angry = lexical_search(catalog, &state, "气死我了", now, 10);
        assert!(
            angry.iter().take(5).any(|h| matches!(
                catalog.get(h.index).unwrap().glyph.as_str(),
                "😡" | "😤" | "🤬"
            )),
            "expected angry emoji for 气死我了"
        );

        let drinks = lexical_search(catalog, &state, "下班喝一杯", now, 10);
        assert_eq!(catalog.get(drinks[0].index).unwrap().glyph, "🍺");

        let ship = lexical_search(catalog, &state, "项目上线成功", now, 10);
        assert!(ship.iter().take(5).any(|h| matches!(
            catalog.get(h.index).unwrap().glyph.as_str(),
            "🚀" | "🎉" | "🥳"
        )));

        let bug = lexical_search(catalog, &state, "修了个严重的bug", now, 10);
        assert!(
            bug.iter()
                .take(5)
                .any(|h| matches!(catalog.get(h.index).unwrap().glyph.as_str(), "🐛" | "🐞"))
        );
    }

    #[test]
    fn semantic_gating_skips_shortcodes_single_chars_and_pure_pinyin() {
        let catalog = Catalog::global();
        let state = EmojiState::default();
        let now = 1_750_000_000;

        let sc = lexical_search(catalog, &state, ":rocket:", now, 10);
        assert!(!should_run_semantic(":rocket:", &sc));

        let single = lexical_search(catalog, &state, "z", now, 10);
        assert!(!should_run_semantic("z", &single));

        let pinyin = lexical_search(catalog, &state, "chigua", now, 10);
        assert!(!should_run_semantic("chigua", &pinyin));

        let pinyin_init = lexical_search(catalog, &state, "lmjj", now, 10);
        assert!(!should_run_semantic("lmjj", &pinyin_init));

        let glyph = lexical_search(catalog, &state, "🚀", now, 10);
        assert!(!should_run_semantic("🚀", &glyph));

        // Natural-language Chinese and English queries MUST run semantic search.
        let zh_nl = lexical_search(catalog, &state, "下雨了没带伞", now, 10);
        assert!(should_run_semantic("下雨了没带伞", &zh_nl));

        let en_nl = lexical_search(catalog, &state, "celebrate shipping a new release", now, 10);
        assert!(should_run_semantic(
            "celebrate shipping a new release",
            &en_nl
        ));

        let en_word = lexical_search(catalog, &state, "coffee", now, 10);
        assert!(should_run_semantic("coffee", &en_word));
    }

    #[test]
    fn rrf_fusion_trims_low_confidence_semantic_tail_on_exact_lexical_queries() {
        let lex = vec![SearchHit {
            index: 10,
            score: 240.0,
            source: MatchSource::Exact,
        }];
        let sem = vec![(10, 0.85), (20, 0.50), (30, 0.20), (40, 0.10)];
        let fused = rrf_fuse(&lex, &sem, 10);
        assert_eq!(fused[0].index, 10);
        assert!(fused.iter().any(|h| h.index == 20));
        assert!(
            !fused.iter().any(|h| h.index == 30 || h.index == 40),
            "weak semantic-only tail should be filtered when lexical has an Exact hit"
        );
    }
}
