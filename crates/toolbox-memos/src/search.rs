//! Search, Chinese pinyin/initial matching, tag filtering, and frecency ranking.

use pinyin::ToPinyin;
use std::collections::BTreeMap;
use toolbox_core::memos::{MemoItem, MemoKind, MemoSortMode};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct UsageEntry {
    pub use_count: u64,
    pub last_used_at: u64,
}

pub type UsageMap = BTreeMap<String, UsageEntry>;

#[derive(Debug, Clone, Default)]
pub struct MemoQuery {
    pub text: String,
    pub kind: Option<MemoKind>,
    pub tag: Option<String>,
    pub trash: bool,
    pub sort: MemoSortMode,
}

/// Compute lowercase full pinyin (joined) and initial letters for Chinese text.
pub fn pinyin_keys(text: &str) -> (String, String) {
    let mut full = String::with_capacity(text.len());
    let mut initials = String::with_capacity(text.len());
    for ch in text.chars() {
        if let Some(py) = ch.to_pinyin() {
            let plain = py.plain();
            full.push_str(plain);
            if let Some(first) = plain.chars().next() {
                initials.push(first);
            }
        } else {
            for lower in ch.to_lowercase() {
                full.push(lower);
                if lower.is_alphanumeric() {
                    initials.push(lower);
                }
            }
        }
    }
    (full, initials)
}

fn match_field(field: &str, needle: &str) -> u32 {
    if field.is_empty() || needle.is_empty() {
        return 0;
    }
    let lower = field.to_lowercase();
    if lower == needle {
        return 120;
    }
    if lower.starts_with(needle) {
        return 95;
    }
    if lower.contains(needle) {
        return 75;
    }
    // Pinyin matching is only needed when the needle contains ASCII letters
    // and the field contains non-ASCII characters.
    if needle.is_ascii() && !field.is_ascii() {
        let (full, initials) = pinyin_keys(field);
        if initials.starts_with(needle) || full.starts_with(needle) {
            return 70;
        }
        if initials.contains(needle) || full.contains(needle) {
            return 55;
        }
    }
    0
}

fn score_item(item: &MemoItem, text_terms: &[String], hash_tags: &[String]) -> Option<u32> {
    for tag_filter in hash_tags {
        let matched = item.tags.iter().any(|tag| match_field(tag, tag_filter) > 0);
        if !matched {
            return None;
        }
    }
    if text_terms.is_empty() {
        return Some(1);
    }
    let mut total = 0u32;
    for term in text_terms {
        let title_score = match_field(&item.title, term) * 3;
        let tag_score = item
            .tags
            .iter()
            .map(|tag| match_field(tag, term) * 2)
            .max()
            .unwrap_or(0);
        let lang_score = item
            .language
            .as_deref()
            .map(|lang| match_field(lang, term))
            .unwrap_or(0);
        let content_score = match_field(&item.content, term);
        let best = title_score
            .max(tag_score)
            .max(lang_score)
            .max(content_score);
        if best == 0 {
            return None;
        }
        total = total.saturating_add(best);
    }
    Some(total)
}

/// Frecency score combining total use count with recency decay.
pub fn frecency_score(usage: Option<&UsageEntry>, now: u64) -> u64 {
    let Some(entry) = usage else {
        return 0;
    };
    let age_secs = now.saturating_sub(entry.last_used_at);
    let recency_weight = if age_secs < 3_600 {
        100
    } else if age_secs < 86_400 {
        70
    } else if age_secs < 7 * 86_400 {
        40
    } else if age_secs < 30 * 86_400 {
        20
    } else {
        10
    };
    entry
        .use_count
        .saturating_mul(10)
        .saturating_add(recency_weight)
}

/// Filter and rank memos according to the active query, usage map, and current time.
pub fn query_memos<'a>(
    items: &'a [MemoItem],
    usage: &UsageMap,
    query: &MemoQuery,
    now: u64,
) -> Vec<&'a MemoItem> {
    let mut hash_tags = Vec::new();
    let mut text_terms = Vec::new();
    for raw in query.text.split_whitespace() {
        if let Some(tag) = raw.strip_prefix('#')
            && !tag.is_empty()
        {
            hash_tags.push(tag.to_lowercase());
        } else {
            text_terms.push(raw.to_lowercase());
        }
    }

    let mut scored: Vec<(&MemoItem, u32, u64)> = items
        .iter()
        .filter(|item| {
            if query.trash {
                if !item.is_trashed() {
                    return false;
                }
            } else if !item.is_live() {
                return false;
            }
            if let Some(kind) = query.kind
                && item.kind != kind
            {
                return false;
            }
            if let Some(tag) = &query.tag {
                if tag == "__untagged__" {
                    if !item.tags.is_empty() {
                        return false;
                    }
                } else if !item.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                    return false;
                }
            }
            true
        })
        .filter_map(|item| {
            let match_score = score_item(item, &text_terms, &hash_tags)?;
            let rank = match query.sort {
                MemoSortMode::Frecency => frecency_score(usage.get(&item.id), now),
                MemoSortMode::Updated => item.updated_at,
            };
            Some((item, match_score, rank))
        })
        .collect();

    scored.sort_by(|a, b| {
        if query.trash {
            b.0.deleted_at
                .cmp(&a.0.deleted_at)
                .then_with(|| b.0.updated_at.cmp(&a.0.updated_at))
        } else {
            b.0.pinned
                .cmp(&a.0.pinned)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| b.0.updated_at.cmp(&a.0.updated_at))
                .then_with(|| a.0.id.cmp(&b.0.id))
        }
    });

    scored.into_iter().map(|(item, _, _)| item).collect()
}

/// Collect unique tags across live items with counts, sorted by count desc then name asc.
pub fn collect_tag_counts(items: &[MemoItem]) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for item in items.iter().filter(|i| i.is_live()) {
        for tag in &item.tags {
            *counts.entry(tag.clone()).or_insert(0) += 1;
        }
    }
    let mut list: Vec<(String, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str, title: &str, content: &str, tags: &[&str]) -> MemoItem {
        MemoItem {
            id: id.into(),
            kind: MemoKind::Text,
            title: title.into(),
            content: content.into(),
            tags: tags.iter().map(|t| (*t).into()).collect(),
            updated_at: 100,
            ..Default::default()
        }
    }

    #[test]
    fn matches_chinese_pinyin_full_and_initials() {
        let items = vec![
            sample("1", "常用收货地址", "北京市朝阳区", &["生活"]),
            sample("2", "公司邮箱", "sean@example.com", &["工作"]),
        ];
        let usage = UsageMap::new();
        let res = query_memos(
            &items,
            &usage,
            &MemoQuery {
                text: "shdz".into(),
                ..Default::default()
            },
            200,
        );
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].id, "1");

        let res2 = query_memos(
            &items,
            &usage,
            &MemoQuery {
                text: "youxiang".into(),
                ..Default::default()
            },
            200,
        );
        assert_eq!(res2.len(), 1);
        assert_eq!(res2[0].id, "2");
    }

    #[test]
    fn ranks_pinned_first_then_frecency() {
        let mut a = sample("a", "alpha", "hello", &[]);
        a.updated_at = 500;
        let mut b = sample("b", "beta", "hello", &[]);
        b.updated_at = 100;
        let mut c = sample("c", "gamma", "hello", &[]);
        c.pinned = true;
        c.updated_at = 50;

        let mut usage = UsageMap::new();
        usage.insert(
            "b".into(),
            UsageEntry {
                use_count: 10,
                last_used_at: 990,
            },
        );
        let items = vec![a, b, c];
        let res = query_memos(&items, &usage, &MemoQuery::default(), 1000);
        let ids: Vec<&str> = res.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["c", "b", "a"]);
    }

    #[test]
    fn hash_tag_query_filters_tags() {
        let items = vec![
            sample("1", "A", "cmd 1", &["ops", "linux"]),
            sample("2", "B", "cmd 2", &["life"]),
        ];
        let res = query_memos(
            &items,
            &UsageMap::new(),
            &MemoQuery {
                text: "#ops cmd".into(),
                ..Default::default()
            },
            200,
        );
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].id, "1");
    }
}
