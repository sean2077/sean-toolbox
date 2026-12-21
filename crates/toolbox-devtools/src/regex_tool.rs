//! Live regex matching, capture group extraction, and replacement preview.

use regex::RegexBuilder;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RegexFlags {
    pub case_insensitive: bool,
    pub multi_line: bool,
    pub dot_matches_new_line: bool,
    pub global: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegexMatchItem {
    pub index: usize,
    pub start: usize,
    pub end: usize,
    pub matched: String,
    pub groups: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegexOutput {
    pub matches: Vec<RegexMatchItem>,
    pub replaced: String,
}

pub fn evaluate(
    pattern: &str,
    text: &str,
    replacement: &str,
    flags: RegexFlags,
) -> Result<RegexOutput, String> {
    if pattern.is_empty() {
        return Ok(RegexOutput {
            matches: Vec::new(),
            replaced: text.to_string(),
        });
    }
    let re = RegexBuilder::new(pattern)
        .case_insensitive(flags.case_insensitive)
        .multi_line(flags.multi_line)
        .dot_matches_new_line(flags.dot_matches_new_line)
        .size_limit(4 * 1024 * 1024)
        .build()
        .map_err(|e| format!("Invalid regex: {e}"))?;

    let group_names: Vec<Option<&str>> = re.capture_names().collect();
    let mut matches = Vec::new();
    let limit = if flags.global { 500 } else { 1 };
    for (idx, caps) in re.captures_iter(text).take(limit).enumerate() {
        let Some(full) = caps.get(0) else {
            continue;
        };
        let mut groups = Vec::new();
        for g in 1..caps.len() {
            if let Some(m) = caps.get(g) {
                let label = group_names
                    .get(g)
                    .and_then(|name| *name)
                    .map(|name| format!("${g} ({name})"))
                    .unwrap_or_else(|| format!("${g}"));
                groups.push(format!("{label} = {}", m.as_str()));
            }
        }
        matches.push(RegexMatchItem {
            index: idx + 1,
            start: full.start(),
            end: full.end(),
            matched: full.as_str().to_string(),
            groups,
        });
    }

    let replaced = if flags.global {
        re.replace_all(text, replacement).into_owned()
    } else {
        re.replace(text, replacement).into_owned()
    };

    Ok(RegexOutput { matches, replaced })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_named_groups_and_replaces() {
        let flags = RegexFlags {
            global: true,
            ..Default::default()
        };
        let out = evaluate(
            r"(?P<key>[a-z]+)=(?P<val>\d+)",
            "a=10 b=20",
            "$key:$val",
            flags,
        )
        .unwrap();
        assert_eq!(out.matches.len(), 2);
        assert_eq!(out.matches[0].groups[0], "$1 (key) = a");
        assert_eq!(out.replaced, "a:10 b:20");
    }
}
