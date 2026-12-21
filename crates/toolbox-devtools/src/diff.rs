//! Line-level text diff with unified patch formatting.

use similar::{ChangeTag, TextDiff};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Equal,
    Insert,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffResult {
    pub lines: Vec<DiffLine>,
    pub added: usize,
    pub removed: usize,
    pub unchanged: usize,
    pub unified: String,
}

pub fn compute_diff(left: &str, right: &str, ignore_whitespace: bool) -> DiffResult {
    let left_norm;
    let right_norm;
    let (a, b) = if ignore_whitespace {
        left_norm = normalize_ws(left);
        right_norm = normalize_ws(right);
        (left_norm.as_str(), right_norm.as_str())
    } else {
        (left, right)
    };

    let diff = TextDiff::from_lines(a, b);
    let mut lines = Vec::new();
    let mut added = 0;
    let mut removed = 0;
    let mut unchanged = 0;

    for change in diff.iter_all_changes() {
        let kind = match change.tag() {
            ChangeTag::Equal => {
                unchanged += 1;
                DiffKind::Equal
            }
            ChangeTag::Insert => {
                added += 1;
                DiffKind::Insert
            }
            ChangeTag::Delete => {
                removed += 1;
                DiffKind::Delete
            }
        };
        let text = change
            .value()
            .trim_end_matches(&['\r', '\n'][..])
            .to_string();
        lines.push(DiffLine {
            kind,
            old_line: change.old_index().map(|i| i + 1),
            new_line: change.new_index().map(|i| i + 1),
            text,
        });
    }

    let unified = diff
        .unified_diff()
        .context_radius(3)
        .header("original", "modified")
        .to_string();

    DiffResult {
        lines,
        added,
        removed,
        unchanged,
        unified,
    }
}

fn normalize_ws(input: &str) -> String {
    input
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_added_and_removed_lines() {
        let res = compute_diff("a\nb\nc\n", "a\nB\nc\nd\n", false);
        assert_eq!(res.added, 2);
        assert_eq!(res.removed, 1);
        assert_eq!(res.unchanged, 2);
        assert!(res.unified.contains("-b"));
        assert!(res.unified.contains("+B"));
    }
}
