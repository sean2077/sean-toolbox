//! Naming-case conversions, line transforms, and text statistics.

use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextStats {
    pub chars: usize,
    pub bytes: usize,
    pub words: usize,
    pub lines: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseRow {
    pub label: &'static str,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineTransform {
    TrimLines,
    RemoveEmpty,
    Deduplicate,
    SortAsc,
    SortDesc,
    ReverseLines,
    JoinComma,
    JoinSpace,
    NumberLines,
}

pub fn stats(input: &str) -> TextStats {
    TextStats {
        chars: input.chars().count(),
        bytes: input.len(),
        words: input.split_whitespace().count(),
        lines: if input.is_empty() {
            0
        } else {
            input.lines().count()
        },
    }
}

pub fn case_variants(input: &str) -> Vec<CaseRow> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let words = split_identifier_words(trimmed);
    let lower_words: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();

    let camel = lower_words
        .iter()
        .enumerate()
        .map(|(i, w)| if i == 0 { w.clone() } else { capitalize(w) })
        .collect::<String>();
    let pascal = lower_words
        .iter()
        .map(|w| capitalize(w))
        .collect::<String>();
    let snake = lower_words.join("_");
    let screaming = lower_words
        .iter()
        .map(|w| w.to_uppercase())
        .collect::<Vec<_>>()
        .join("_");
    let kebab = lower_words.join("-");
    let dot = lower_words.join(".");
    let title = lower_words
        .iter()
        .map(|w| capitalize(w))
        .collect::<Vec<_>>()
        .join(" ");

    vec![
        CaseRow {
            label: "camelCase",
            value: camel,
        },
        CaseRow {
            label: "PascalCase",
            value: pascal,
        },
        CaseRow {
            label: "snake_case",
            value: snake,
        },
        CaseRow {
            label: "SCREAMING_SNAKE",
            value: screaming,
        },
        CaseRow {
            label: "kebab-case",
            value: kebab,
        },
        CaseRow {
            label: "dot.case",
            value: dot,
        },
        CaseRow {
            label: "Title Case",
            value: title,
        },
        CaseRow {
            label: "UPPERCASE",
            value: trimmed.to_uppercase(),
        },
        CaseRow {
            label: "lowercase",
            value: trimmed.to_lowercase(),
        },
    ]
}

pub fn transform_lines(input: &str, op: LineTransform) -> String {
    let mut lines: Vec<String> = input.lines().map(ToString::to_string).collect();
    match op {
        LineTransform::TrimLines => {
            lines = lines.into_iter().map(|l| l.trim().to_string()).collect();
            lines.join("\n")
        }
        LineTransform::RemoveEmpty => {
            lines.retain(|l| !l.trim().is_empty());
            lines.join("\n")
        }
        LineTransform::Deduplicate => {
            let mut seen = HashSet::new();
            lines.retain(|l| seen.insert(l.clone()));
            lines.join("\n")
        }
        LineTransform::SortAsc => {
            lines.sort();
            lines.join("\n")
        }
        LineTransform::SortDesc => {
            lines.sort();
            lines.reverse();
            lines.join("\n")
        }
        LineTransform::ReverseLines => {
            lines.reverse();
            lines.join("\n")
        }
        LineTransform::JoinComma => lines
            .into_iter()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        LineTransform::JoinSpace => lines
            .into_iter()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        LineTransform::NumberLines => lines
            .into_iter()
            .enumerate()
            .map(|(i, l)| format!("{}. {l}", i + 1))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn split_identifier_words(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = input.chars().collect();
    for (i, &ch) in chars.iter().enumerate() {
        if !ch.is_alphanumeric() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            continue;
        }
        let prev = i.checked_sub(1).map(|idx| chars[idx]);
        let next = chars.get(i + 1).copied();
        let boundary = if let Some(p) = prev {
            (p.is_lowercase() && ch.is_uppercase())
                || (p.is_uppercase() && ch.is_uppercase() && next.is_some_and(char::is_lowercase))
                || (p.is_alphabetic() && ch.is_ascii_digit())
                || (p.is_ascii_digit() && ch.is_alphabetic())
        } else {
            false
        };
        if boundary && !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
        current.push(ch);
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_naming_styles_including_acronyms() {
        let rows = case_variants("HTTPResponseCode");
        assert_eq!(rows[0].value, "httpResponseCode");
        assert_eq!(rows[1].value, "HttpResponseCode");
        assert_eq!(rows[2].value, "http_response_code");
        assert_eq!(rows[4].value, "http-response-code");
    }

    #[test]
    fn transforms_lines() {
        assert_eq!(
            transform_lines("b\na\nb\n", LineTransform::Deduplicate),
            "b\na"
        );
        assert_eq!(
            transform_lines("b\na\nc", LineTransform::SortAsc),
            "a\nb\nc"
        );
    }
}
