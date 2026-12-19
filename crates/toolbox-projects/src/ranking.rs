use std::collections::HashSet;

use url::Url;

use crate::{ProjectTarget, RecentProject};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetIdentityPolicy {
    CaseInsensitiveAscii,
    CaseSensitive,
}

impl TargetIdentityPolicy {
    pub const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::CaseInsensitiveAscii
        } else {
            Self::CaseSensitive
        }
    }
}

pub fn deduplicate(projects: Vec<RecentProject>) -> Vec<RecentProject> {
    deduplicate_with_policy(projects, TargetIdentityPolicy::current())
}

pub fn deduplicate_with_policy(
    mut projects: Vec<RecentProject>,
    policy: TargetIdentityPolicy,
) -> Vec<RecentProject> {
    projects.sort_by_key(|project| project.recent_index);
    let mut seen = HashSet::with_capacity(projects.len());
    projects
        .into_iter()
        .filter(|project| seen.insert(target_key_with_policy(&project.target, policy)))
        .collect()
}

pub fn search_projects(projects: &[RecentProject], query: &str) -> Vec<RecentProject> {
    search_project_indices(projects.iter(), query)
        .into_iter()
        .map(|index| projects[index].clone())
        .collect()
}

/// Rank projects by index without cloning non-matching items or repeating
/// case-folding inside the sort comparator.
pub(crate) fn search_project_indices<'a>(
    projects: impl ExactSizeIterator<Item = &'a RecentProject>,
    query: &str,
) -> Vec<usize> {
    let trimmed = query.trim().to_lowercase();
    let items: Vec<&'a RecentProject> = projects.collect();
    if trimmed.is_empty() {
        let mut indices: Vec<usize> = (0..items.len()).collect();
        indices.sort_by(|&a, &b| {
            items[a]
                .recent_index
                .cmp(&items[b].recent_index)
                .then_with(|| items[a].id.0.cmp(&items[b].id.0))
        });
        return indices;
    }

    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    let mut scored: Vec<(i64, usize, String)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, project)| {
            let name_lower = project.name.to_lowercase();
            let detail_lower = project.detail.to_lowercase();
            let value = score_tokens(&name_lower, &detail_lower, &trimmed, &tokens)?;
            Some((value, index, name_lower))
        })
        .collect();

    scored.sort_by(|(l_score, l_idx, l_name), (r_score, r_idx, r_name)| {
        r_score
            .cmp(l_score)
            .then_with(|| items[*l_idx].recent_index.cmp(&items[*r_idx].recent_index))
            .then_with(|| l_name.cmp(r_name))
            .then_with(|| items[*l_idx].id.0.cmp(&items[*r_idx].id.0))
    });
    scored.into_iter().map(|(_, index, _)| index).collect()
}

pub fn target_key(target: &ProjectTarget) -> String {
    target_key_with_policy(target, TargetIdentityPolicy::current())
}

pub fn target_key_with_policy(target: &ProjectTarget, policy: TargetIdentityPolicy) -> String {
    match target {
        ProjectTarget::LocalPath(path) => {
            let raw = path.to_string_lossy();
            // Only normalize Windows path separators under Windows policy; on
            // Unix `\` is a literal filename character and must stay distinct
            // from `/`.
            let mut normalized = if matches!(policy, TargetIdentityPolicy::CaseInsensitiveAscii) {
                raw.replace('\\', "/")
            } else {
                raw.into_owned()
            };
            while normalized.ends_with('/') {
                normalized.pop();
            }
            if matches!(policy, TargetIdentityPolicy::CaseInsensitiveAscii) {
                normalized.make_ascii_lowercase();
            }
            format!("path:{normalized}")
        }
        ProjectTarget::Uri(uri) => format!("uri:{}", canonical_uri_key(uri)),
    }
}

/// Canonicalize percent-encoding (`%2B` vs `+`, `%3A` vs `:`, uppercase vs
/// lowercase hex escapes) and trailing path slashes for URI identity keying
/// without losing literal `%2F` path-segment boundaries.
fn canonical_uri_key(uri: &str) -> String {
    let Ok(url) = Url::parse(uri) else {
        return uri.trim_end_matches('/').to_owned();
    };
    let mut out = format!("{}://", url.scheme());
    if !url.username().is_empty() {
        out.push_str(&canonical_percent_component(url.username(), false));
        if let Some(password) = url.password() {
            out.push(':');
            out.push_str(&canonical_percent_component(password, false));
        }
        out.push('@');
    }
    if let Some(host) = url.host_str() {
        out.push_str(&canonical_percent_component(host, false));
    }
    if let Some(port) = url.port() {
        use std::fmt::Write;
        let _ = write!(out, ":{port}");
    }
    let path = url.path().trim_end_matches('/');
    if !path.is_empty() {
        out.push_str(&canonical_percent_component(path, true));
    }
    if let Some(query) = url.query() {
        out.push('?');
        out.push_str(&canonical_percent_component(query, false));
    }
    if let Some(fragment) = url.fragment() {
        out.push('#');
        out.push_str(&canonical_percent_component(fragment, false));
    }
    out
}

fn canonical_percent_component(input: &str, preserve_encoded_slash: bool) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_digit(bytes[i + 1]), hex_digit(bytes[i + 2]))
        {
            let decoded = (hi << 4) | lo;
            let unescaped_safe = decoded.is_ascii_alphanumeric()
                || matches!(decoded, b'-' | b'.' | b'_' | b'~' | b'+' | b':' | b'@');
            if unescaped_safe && !(preserve_encoded_slash && decoded == b'/') {
                out.push(decoded as char);
            } else {
                use std::fmt::Write;
                let _ = write!(out, "%{decoded:02X}");
            }
            i += 3;
            continue;
        }
        let ch = input[i..].chars().next().expect("valid UTF-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn score_tokens(name: &str, detail: &str, full_query: &str, tokens: &[&str]) -> Option<i64> {
    if tokens.len() <= 1 {
        return score_single(name, detail, full_query);
    }
    // Also check if the full query (with spaces) matches verbatim first.
    let mut total = 0i64;
    for token in tokens {
        total += score_single(name, detail, token)?;
    }
    if name.contains(full_query) {
        total += 4_000;
    } else if detail.contains(full_query) {
        total += 1_500;
    }
    Some(total)
}

fn score_single(name: &str, detail: &str, query: &str) -> Option<i64> {
    if name == query {
        return Some(10_000);
    }
    if name.starts_with(query) {
        return Some(7_500 - (name.len().saturating_sub(query.len()).min(500) as i64));
    }
    if let Some(pos) = name.find(query) {
        let boundary_bonus = if is_boundary(name, pos) { 1_000 } else { 0 };
        return Some(5_000 + boundary_bonus - (pos.min(500) as i64));
    }
    if let Some(pos) = detail.find(query) {
        let boundary_bonus = if is_boundary(detail, pos) { 500 } else { 0 };
        return Some(3_000 + boundary_bonus);
    }
    if let Some(bonus) = fuzzy_score(name, query) {
        return Some(1_500 + bonus);
    }
    // Restrict detail fuzzy matching to individual path segments (e.g. parent
    // folder + repo name) so scattered letters across `/home/user/Workspace`
    // do not flood results with unrelated matches.
    let best_segment = detail
        .split(['/', '\\', ':'])
        .filter(|segment| !segment.is_empty())
        .filter_map(|segment| fuzzy_score(segment, query))
        .max();
    best_segment.map(|bonus| 1_000 + bonus)
}

fn is_boundary(text: &str, byte_index: usize) -> bool {
    if byte_index == 0 {
        return true;
    }
    text[..byte_index]
        .chars()
        .next_back()
        .is_some_and(is_separator)
}

fn is_separator(ch: char) -> bool {
    matches!(
        ch,
        '/' | '\\' | '-' | '_' | '.' | ' ' | ':' | '+' | '[' | ']'
    )
}

/// Subsequence match with quality bonus for word-boundary hits, consecutive
/// characters, and compact match span.
fn fuzzy_score(haystack: &str, needle: &str) -> Option<i64> {
    let mut needle_chars = needle.chars();
    let Some(mut expected) = needle_chars.next() else {
        return Some(0);
    };
    let mut prev_sep = true;
    let mut prev_matched = false;
    let mut first_match: Option<usize> = None;
    let mut bonus = 0i64;
    for (idx, ch) in haystack.chars().enumerate() {
        if ch == expected {
            if first_match.is_none() {
                first_match = Some(idx);
            }
            if prev_sep {
                bonus += 40;
            }
            if prev_matched {
                bonus += 25;
            }
            prev_matched = true;
            match needle_chars.next() {
                Some(next) => expected = next,
                None => {
                    let span = idx.saturating_sub(first_match.unwrap_or(0));
                    let gap_penalty = (span as i64).min(200);
                    return Some(bonus - gap_penalty);
                }
            }
        } else {
            prev_matched = false;
        }
        prev_sep = is_separator(ch);
    }
    None
}
