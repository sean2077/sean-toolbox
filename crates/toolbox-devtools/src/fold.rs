//! Pure-Rust code folding analysis for formatted JSON, TOML, and structured outputs.

use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldKind {
    Object,
    Array,
    Section,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldRegion {
    pub start_line: usize,
    pub end_line: usize,
    pub depth: usize,
    pub kind: FoldKind,
    pub child_count: usize,
    pub closing_suffix: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleFoldLine {
    pub line_index: usize,
    pub foldable: bool,
    pub folded: bool,
    pub fold_summary: String,
}

impl FoldRegion {
    pub fn summary(&self, zh: bool) -> String {
        let count_label = match self.kind {
            FoldKind::Object => {
                if zh {
                    format!("{} 项", self.child_count)
                } else if self.child_count == 1 {
                    "1 key".to_owned()
                } else {
                    format!("{} keys", self.child_count)
                }
            }
            FoldKind::Array => {
                if zh {
                    format!("{} 项", self.child_count)
                } else if self.child_count == 1 {
                    "1 item".to_owned()
                } else {
                    format!("{} items", self.child_count)
                }
            }
            FoldKind::Section => {
                if zh {
                    format!("{} 行", self.child_count)
                } else if self.child_count == 1 {
                    "1 line".to_owned()
                } else {
                    format!("{} lines", self.child_count)
                }
            }
        };
        if self.closing_suffix.is_empty() {
            format!("… {count_label}")
        } else {
            format!("… {count_label} {}", self.closing_suffix)
        }
    }
}

/// Discover multi-line foldable regions for `text`.
///
/// Supports JSON / bracket-delimited `{ ... }` and `[ ... ]` blocks (string-aware)
/// as well as TOML `[section]` blocks when `lang == Some("toml")`.
pub fn find_fold_regions(text: &str, lang: Option<&str>) -> Vec<FoldRegion> {
    if text.is_empty() {
        return Vec::new();
    }
    if matches!(lang, Some("toml")) {
        return find_toml_fold_regions(text);
    }
    find_bracket_fold_regions(text)
}

struct OpenFrame {
    start_line: usize,
    depth: usize,
    kind: FoldKind,
    saw_content: bool,
    comma_count: usize,
}

fn find_bracket_fold_regions(text: &str) -> Vec<FoldRegion> {
    let lines: Vec<&str> = text.lines().collect();
    let mut stack: Vec<OpenFrame> = Vec::new();
    let mut regions: Vec<FoldRegion> = Vec::new();

    for (line_idx, line) in lines.iter().enumerate() {
        let bytes = line.as_bytes();
        let mut i = 0;
        let mut in_string = false;
        while i < bytes.len() {
            let b = bytes[i];
            if in_string {
                if b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == b'"' {
                    in_string = false;
                }
                i += 1;
                continue;
            }
            if b == b'"' {
                if let Some(top) = stack.last_mut() {
                    top.saw_content = true;
                }
                in_string = true;
                i += 1;
                continue;
            }
            match b {
                b'{' | b'[' => {
                    if let Some(top) = stack.last_mut() {
                        top.saw_content = true;
                    }
                    let depth = stack.len();
                    let kind = if b == b'{' {
                        FoldKind::Object
                    } else {
                        FoldKind::Array
                    };
                    stack.push(OpenFrame {
                        start_line: line_idx,
                        depth,
                        kind,
                        saw_content: false,
                        comma_count: 0,
                    });
                }
                b'}' | b']' => {
                    let expected = if b == b'}' {
                        FoldKind::Object
                    } else {
                        FoldKind::Array
                    };
                    if let Some(pos) = stack.iter().rposition(|frame| frame.kind == expected) {
                        let frame = stack.remove(pos);
                        stack.truncate(pos);
                        if line_idx > frame.start_line {
                            let child_count = if frame.saw_content {
                                frame.comma_count + 1
                            } else {
                                0
                            };
                            let rest = line[i..].trim();
                            let closing_suffix = if rest.starts_with("},") || rest.starts_with("],")
                            {
                                rest[..2].to_owned()
                            } else {
                                rest[..1].to_owned()
                            };
                            regions.push(FoldRegion {
                                start_line: frame.start_line,
                                end_line: line_idx,
                                depth: frame.depth,
                                kind: frame.kind,
                                child_count,
                                closing_suffix,
                            });
                        }
                    }
                }
                b',' => {
                    if let Some(top) = stack.last_mut() {
                        top.comma_count += 1;
                    }
                }
                b' ' | b'\t' | b'\r' => {}
                _ => {
                    if let Some(top) = stack.last_mut() {
                        top.saw_content = true;
                    }
                }
            }
            i += 1;
        }
    }

    // Keep at most one region per start_line (the outermost/longest one) and sort by start_line.
    regions.sort_by(|a, b| {
        a.start_line
            .cmp(&b.start_line)
            .then_with(|| b.end_line.cmp(&a.end_line))
    });
    regions.dedup_by_key(|r| r.start_line);
    regions
}

fn find_toml_fold_regions(text: &str) -> Vec<FoldRegion> {
    let lines: Vec<&str> = text.lines().collect();
    let mut headers: Vec<usize> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && !trimmed.starts_with("[ ") {
            headers.push(idx);
        }
    }
    let mut regions = Vec::new();
    for (h_idx, &start_line) in headers.iter().enumerate() {
        let next_boundary = headers.get(h_idx + 1).copied().unwrap_or(lines.len());
        let mut end_line = next_boundary.saturating_sub(1);
        while end_line > start_line && lines[end_line].trim().is_empty() {
            end_line -= 1;
        }
        if end_line > start_line {
            regions.push(FoldRegion {
                start_line,
                end_line,
                depth: 0,
                kind: FoldKind::Section,
                child_count: end_line - start_line,
                closing_suffix: String::new(),
            });
        }
    }
    regions
}

/// Choose the set of `start_line`s to collapse for a "Collapse All" button.
/// Prefers collapsing nested blocks (`depth >= 1`) so the root structure stays
/// visible; falls back to collapsing `depth == 0` when only root-level regions exist.
pub fn collapse_all_targets(regions: &[FoldRegion]) -> HashSet<usize> {
    let nested: HashSet<usize> = regions
        .iter()
        .filter(|r| r.depth >= 1)
        .map(|r| r.start_line)
        .collect();
    if !nested.is_empty() {
        return nested;
    }
    regions.iter().map(|r| r.start_line).collect()
}

/// Project `total_lines` into visible rows given `regions` and `collapsed` start lines,
/// bounded by `max_visible_lines`.
pub fn compute_visible_lines(
    total_lines: usize,
    regions: &[FoldRegion],
    collapsed: &HashSet<usize>,
    max_visible_lines: usize,
    zh: bool,
) -> (Vec<VisibleFoldLine>, bool) {
    let by_start: HashMap<usize, &FoldRegion> = regions.iter().map(|r| (r.start_line, r)).collect();
    let mut out = Vec::with_capacity(total_lines.min(max_visible_lines));
    let mut idx = 0;
    let mut truncated = false;

    while idx < total_lines {
        if out.len() >= max_visible_lines {
            truncated = true;
            break;
        }
        if let Some(region) = by_start.get(&idx) {
            if collapsed.contains(&idx) {
                out.push(VisibleFoldLine {
                    line_index: idx,
                    foldable: true,
                    folded: true,
                    fold_summary: region.summary(zh),
                });
                idx = region.end_line + 1;
                continue;
            }
            out.push(VisibleFoldLine {
                line_index: idx,
                foldable: true,
                folded: false,
                fold_summary: String::new(),
            });
        } else {
            out.push(VisibleFoldLine {
                line_index: idx,
                foldable: false,
                folded: false,
                fold_summary: String::new(),
            });
        }
        idx += 1;
    }
    (out, truncated)
}

/// Extract text to copy when the user clicks `line_index`.
/// If `line_index` is currently folded, returns the full folded block (`start..=end`);
/// otherwise returns that single line.
pub fn copy_text_for_line(
    text: &str,
    regions: &[FoldRegion],
    collapsed: &HashSet<usize>,
    line_index: usize,
) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    if line_index >= lines.len() {
        return None;
    }
    if collapsed.contains(&line_index)
        && let Some(region) = regions.iter().find(|r| r.start_line == line_index)
    {
        let end = region.end_line.min(lines.len() - 1);
        return Some(lines[line_index..=end].join("\n"));
    }
    Some(lines[line_index].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_JSON: &str = r#"{
  "service": "sean-toolbox",
  "meta": {
    "braces_in_str": "{not [a] fold}",
    "escaped": "\"hello}\"",
    "count": 13
  },
  "tools": [
    "json",
    "jwt",
    "diff"
  ],
  "empty": {}
}"#;

    #[test]
    fn finds_nested_json_fold_regions_ignoring_braces_inside_strings() {
        let regions = find_fold_regions(SAMPLE_JSON, Some("json"));
        assert_eq!(regions.len(), 3);

        // Root object (lines 0..=13) has 4 top-level keys: service, meta, tools, empty.
        assert_eq!(regions[0].start_line, 0);
        assert_eq!(regions[0].end_line, 13);
        assert_eq!(regions[0].depth, 0);
        assert_eq!(regions[0].kind, FoldKind::Object);
        assert_eq!(regions[0].child_count, 4);
        assert_eq!(regions[0].closing_suffix, "}");

        // "meta": { ... } (lines 2..=6) has 3 keys.
        assert_eq!(regions[1].start_line, 2);
        assert_eq!(regions[1].end_line, 6);
        assert_eq!(regions[1].depth, 1);
        assert_eq!(regions[1].kind, FoldKind::Object);
        assert_eq!(regions[1].child_count, 3);
        assert_eq!(regions[1].closing_suffix, "},");

        // "tools": [ ... ] (lines 7..=11) has 3 items.
        assert_eq!(regions[2].start_line, 7);
        assert_eq!(regions[2].end_line, 11);
        assert_eq!(regions[2].depth, 1);
        assert_eq!(regions[2].kind, FoldKind::Array);
        assert_eq!(regions[2].child_count, 3);
        assert_eq!(regions[2].closing_suffix, "],");
    }

    #[test]
    fn collapse_all_keeps_root_open_and_hides_nested_children() {
        let regions = find_fold_regions(SAMPLE_JSON, Some("json"));
        let collapsed = collapse_all_targets(&regions);
        assert_eq!(collapsed, HashSet::from([2, 7]));

        let total = SAMPLE_JSON.lines().count();
        let (visible, truncated) = compute_visible_lines(total, &regions, &collapsed, 800, false);
        assert!(!truncated);
        let visible_indices: Vec<usize> = visible.iter().map(|v| v.line_index).collect();
        assert_eq!(visible_indices, vec![0, 1, 2, 7, 12, 13]);
        assert!(visible[2].folded);
        assert_eq!(visible[2].fold_summary, "… 3 keys },");
        assert!(visible[3].folded);
        assert_eq!(visible[3].fold_summary, "… 3 items ],");

        // Copying a folded line extracts the whole block.
        let copied_block = copy_text_for_line(SAMPLE_JSON, &regions, &collapsed, 7).unwrap();
        assert!(copied_block.contains("\"tools\": ["));
        assert!(copied_block.contains("\"diff\""));
        assert!(copied_block.ends_with("],"));

        // Copying an unfolded line extracts only that line.
        let copied_line = copy_text_for_line(SAMPLE_JSON, &regions, &collapsed, 1).unwrap();
        assert_eq!(copied_line, r#"  "service": "sean-toolbox","#);
    }

    #[test]
    fn finds_toml_section_fold_regions() {
        let toml =
            "[package]\nname = \"demo\"\nversion = \"1.0\"\n\n[dependencies]\nserde = \"1\"\n";
        let regions = find_fold_regions(toml, Some("toml"));
        assert_eq!(regions.len(), 2);
        assert_eq!(regions[0].start_line, 0);
        assert_eq!(regions[0].end_line, 2);
        assert_eq!(regions[0].child_count, 2);
        assert_eq!(regions[1].start_line, 4);
        assert_eq!(regions[1].end_line, 5);
        assert_eq!(regions[1].child_count, 1);
    }
}
