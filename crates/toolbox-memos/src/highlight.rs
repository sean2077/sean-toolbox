//! Lightweight pure-Rust lexical syntax highlighter for code memo previews.
//! Avoids heavyweight regex/grammar dependencies while supporting common
//! languages with theme-neutral semantic token kinds.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    Type,
    String,
    Number,
    Comment,
    Property,
    Operator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
    pub text: String,
    pub kind: TokenKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightLine {
    pub spans: Vec<HighlightSpan>,
}

/// Supported display names for code languages in the UI selector.
pub const CODE_LANGUAGES: &[&str] = &[
    "plain",
    "rust",
    "python",
    "javascript",
    "typescript",
    "bash",
    "powershell",
    "json",
    "yaml",
    "toml",
    "sql",
    "go",
    "c",
    "cpp",
    "java",
    "html",
    "css",
    "markdown",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    Plain,
    CStyle,
    Rust,
    Python,
    Shell,
    Json,
    YamlToml,
    Sql,
    Markup,
    Css,
    Markdown,
}

fn classify_lang(lang: Option<&str>) -> Lang {
    let norm = lang.unwrap_or("").trim().to_ascii_lowercase();
    match norm.as_str() {
        "rust" | "rs" => Lang::Rust,
        "python" | "py" => Lang::Python,
        "bash" | "sh" | "zsh" | "shell" | "powershell" | "ps1" | "pwsh" => Lang::Shell,
        "json" | "jsonc" => Lang::Json,
        "yaml" | "yml" | "toml" | "ini" => Lang::YamlToml,
        "sql" => Lang::Sql,
        "html" | "xml" | "svg" => Lang::Markup,
        "css" | "scss" | "less" => Lang::Css,
        "markdown" | "md" => Lang::Markdown,
        "javascript" | "js" | "jsx" | "typescript" | "ts" | "tsx" | "go" | "c" | "cpp" | "c++"
        | "cxx" | "java" | "csharp" | "cs" | "swift" | "kotlin" => Lang::CStyle,
        _ => Lang::Plain,
    }
}

fn is_keyword(lang: Lang, word: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            word,
            "fn" | "let"
                | "mut"
                | "pub"
                | "struct"
                | "enum"
                | "impl"
                | "trait"
                | "for"
                | "while"
                | "loop"
                | "if"
                | "else"
                | "match"
                | "return"
                | "use"
                | "mod"
                | "crate"
                | "super"
                | "self"
                | "Self"
                | "where"
                | "async"
                | "await"
                | "move"
                | "ref"
                | "const"
                | "static"
                | "type"
                | "unsafe"
                | "extern"
                | "in"
                | "as"
                | "break"
                | "continue"
                | "true"
                | "false"
        ),
        Lang::CStyle => matches!(
            word,
            "function"
                | "const"
                | "let"
                | "var"
                | "return"
                | "if"
                | "else"
                | "for"
                | "while"
                | "do"
                | "switch"
                | "case"
                | "default"
                | "break"
                | "continue"
                | "class"
                | "interface"
                | "type"
                | "enum"
                | "struct"
                | "import"
                | "export"
                | "from"
                | "as"
                | "async"
                | "await"
                | "try"
                | "catch"
                | "finally"
                | "throw"
                | "new"
                | "this"
                | "super"
                | "public"
                | "private"
                | "protected"
                | "static"
                | "void"
                | "package"
                | "func"
                | "defer"
                | "go"
                | "chan"
                | "select"
                | "range"
                | "true"
                | "false"
                | "null"
                | "nil"
                | "undefined"
                | "nullptr"
                | "include"
                | "namespace"
                | "using"
                | "template"
                | "auto"
        ),
        Lang::Python => matches!(
            word,
            "def"
                | "class"
                | "return"
                | "if"
                | "elif"
                | "else"
                | "for"
                | "while"
                | "break"
                | "continue"
                | "pass"
                | "import"
                | "from"
                | "as"
                | "with"
                | "try"
                | "except"
                | "finally"
                | "raise"
                | "yield"
                | "lambda"
                | "async"
                | "await"
                | "and"
                | "or"
                | "not"
                | "in"
                | "is"
                | "None"
                | "True"
                | "False"
                | "global"
                | "nonlocal"
                | "assert"
        ),
        Lang::Shell => matches!(
            word,
            "if" | "then"
                | "else"
                | "elif"
                | "fi"
                | "for"
                | "do"
                | "done"
                | "while"
                | "until"
                | "case"
                | "esac"
                | "in"
                | "function"
                | "local"
                | "export"
                | "return"
                | "exit"
                | "set"
                | "unset"
                | "true"
                | "false"
                | "param"
                | "foreach"
                | "try"
                | "catch"
        ),
        Lang::Json => matches!(word, "true" | "false" | "null"),
        Lang::YamlToml => matches!(word, "true" | "false" | "null" | "yes" | "no"),
        Lang::Sql => {
            let up = word.to_ascii_uppercase();
            matches!(
                up.as_str(),
                "SELECT"
                    | "FROM"
                    | "WHERE"
                    | "INSERT"
                    | "INTO"
                    | "VALUES"
                    | "UPDATE"
                    | "SET"
                    | "DELETE"
                    | "CREATE"
                    | "TABLE"
                    | "DROP"
                    | "ALTER"
                    | "JOIN"
                    | "LEFT"
                    | "RIGHT"
                    | "INNER"
                    | "OUTER"
                    | "ON"
                    | "AS"
                    | "AND"
                    | "OR"
                    | "NOT"
                    | "IN"
                    | "IS"
                    | "NULL"
                    | "ORDER"
                    | "BY"
                    | "GROUP"
                    | "HAVING"
                    | "LIMIT"
                    | "OFFSET"
                    | "DISTINCT"
                    | "CASE"
                    | "WHEN"
                    | "THEN"
                    | "ELSE"
                    | "END"
                    | "UNION"
                    | "ALL"
                    | "ASC"
                    | "DESC"
            )
        }
        _ => false,
    }
}

fn is_type_name(lang: Lang, word: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            word,
            "String"
                | "str"
                | "Vec"
                | "Option"
                | "Result"
                | "Box"
                | "Arc"
                | "Rc"
                | "HashMap"
                | "BTreeMap"
                | "HashSet"
                | "Path"
                | "PathBuf"
                | "bool"
                | "char"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "f32"
                | "f64"
        ),
        Lang::CStyle => matches!(
            word,
            "string"
                | "number"
                | "boolean"
                | "any"
                | "unknown"
                | "never"
                | "int"
                | "long"
                | "short"
                | "float"
                | "double"
                | "char"
                | "bool"
                | "size_t"
                | "uint32_t"
                | "int64_t"
                | "String"
                | "Array"
                | "Map"
                | "Set"
                | "Promise"
                | "Record"
                | "error"
                | "byte"
                | "rune"
        ),
        Lang::Python => matches!(
            word,
            "str" | "int" | "float" | "bool" | "list" | "dict" | "set" | "tuple" | "bytes"
        ),
        _ => false,
    }
}

fn push_span(spans: &mut Vec<HighlightSpan>, text: &str, kind: TokenKind) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut()
        && last.kind == kind
    {
        last.text.push_str(text);
        return;
    }
    spans.push(HighlightSpan {
        text: text.to_owned(),
        kind,
    });
}

/// Highlight up to `max_lines` of `code` for display in a code preview.
pub fn highlight_code(code: &str, language: Option<&str>, max_lines: usize) -> Vec<HighlightLine> {
    let lang = classify_lang(language);
    let mut lines = Vec::new();
    let mut in_block_comment = false;

    for (idx, raw_line) in code.split('\n').enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if idx >= max_lines || lang == Lang::Plain {
            lines.push(HighlightLine {
                spans: vec![HighlightSpan {
                    text: line.to_owned(),
                    kind: TokenKind::Plain,
                }],
            });
            continue;
        }
        let spans = match lang {
            Lang::Markdown => highlight_markdown_line(line),
            Lang::Markup => highlight_markup_line(line),
            Lang::YamlToml => highlight_yaml_toml_line(line),
            Lang::Json => highlight_json_line(line),
            _ => highlight_code_line(line, lang, &mut in_block_comment),
        };
        lines.push(HighlightLine { spans });
    }
    if lines.is_empty() {
        lines.push(HighlightLine { spans: Vec::new() });
    }
    lines
}

fn highlight_markdown_line(line: &str) -> Vec<HighlightSpan> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![HighlightSpan {
            text: line.to_owned(),
            kind: TokenKind::Keyword,
        }];
    }
    if trimmed.starts_with("```") {
        return vec![HighlightSpan {
            text: line.to_owned(),
            kind: TokenKind::Comment,
        }];
    }
    if trimmed.starts_with('>') {
        return vec![HighlightSpan {
            text: line.to_owned(),
            kind: TokenKind::Comment,
        }];
    }
    let mut spans = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find('`') {
        push_span(&mut spans, &rest[..start], TokenKind::Plain);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('`') {
            push_span(
                &mut spans,
                &rest[start..start + 1 + end + 1],
                TokenKind::String,
            );
            rest = &after[end + 1..];
        } else {
            push_span(&mut spans, &rest[start..], TokenKind::Plain);
            return spans;
        }
    }
    push_span(&mut spans, rest, TokenKind::Plain);
    spans
}

fn highlight_markup_line(line: &str) -> Vec<HighlightSpan> {
    let mut spans = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if line[i..].starts_with("<!--") {
            let end = line[i..].find("-->").map_or(bytes.len(), |p| i + p + 3);
            push_span(&mut spans, &line[i..end], TokenKind::Comment);
            i = end;
        } else if bytes[i] == b'<' {
            let end = line[i..].find('>').map_or(bytes.len(), |p| i + p + 1);
            push_span(&mut spans, &line[i..end], TokenKind::Keyword);
            i = end;
        } else {
            let next = line[i..].find('<').map_or(bytes.len(), |p| i + p);
            push_span(&mut spans, &line[i..next], TokenKind::Plain);
            i = next;
        }
    }
    spans
}

fn highlight_yaml_toml_line(line: &str) -> Vec<HighlightSpan> {
    let mut spans = Vec::new();
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![HighlightSpan {
            text: line.to_owned(),
            kind: TokenKind::Comment,
        }];
    }
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        return vec![HighlightSpan {
            text: line.to_owned(),
            kind: TokenKind::Type,
        }];
    }
    if let Some(sep) = line.find([':', '=']) {
        let key_part = &line[..sep];
        if !key_part.trim().is_empty() && !key_part.contains('"') && !key_part.contains('\'') {
            push_span(&mut spans, key_part, TokenKind::Property);
            push_span(&mut spans, &line[sep..=sep], TokenKind::Operator);
            let mut dummy = false;
            spans.extend(highlight_code_line(
                &line[sep + 1..],
                Lang::YamlToml,
                &mut dummy,
            ));
            return spans;
        }
    }
    let mut dummy = false;
    highlight_code_line(line, Lang::YamlToml, &mut dummy)
}

fn highlight_json_line(line: &str) -> Vec<HighlightSpan> {
    let mut spans = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            let after = line[i..].trim_start();
            let kind = if after.starts_with(':') {
                TokenKind::Property
            } else {
                TokenKind::String
            };
            push_span(&mut spans, &line[start..i], kind);
        } else if b.is_ascii_digit()
            || (b == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit())
        {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_digit()
                    || matches!(bytes[i], b'.' | b'e' | b'E' | b'+' | b'-'))
            {
                i += 1;
            }
            push_span(&mut spans, &line[start..i], TokenKind::Number);
        } else if b.is_ascii_alphabetic() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let word = &line[start..i];
            let kind = if is_keyword(Lang::Json, word) {
                TokenKind::Keyword
            } else {
                TokenKind::Plain
            };
            push_span(&mut spans, word, kind);
        } else if matches!(b, b'{' | b'}' | b'[' | b']' | b':' | b',') {
            push_span(&mut spans, &line[i..i + 1], TokenKind::Operator);
            i += 1;
        } else {
            let next = next_char_boundary(line, i);
            push_span(&mut spans, &line[i..next], TokenKind::Plain);
            i = next;
        }
    }
    spans
}

fn highlight_code_line(line: &str, lang: Lang, in_block_comment: &mut bool) -> Vec<HighlightSpan> {
    let mut spans = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;

    if *in_block_comment {
        if let Some(end) = line.find("*/") {
            push_span(&mut spans, &line[..end + 2], TokenKind::Comment);
            i = end + 2;
            *in_block_comment = false;
        } else {
            return vec![HighlightSpan {
                text: line.to_owned(),
                kind: TokenKind::Comment,
            }];
        }
    }

    let c_comments = matches!(lang, Lang::Rust | Lang::CStyle | Lang::Css);
    let hash_comments = matches!(lang, Lang::Python | Lang::Shell | Lang::YamlToml);
    let sql_comments = matches!(lang, Lang::Sql);

    while i < bytes.len() {
        let rest = &line[i..];
        if c_comments && rest.starts_with("//") {
            push_span(&mut spans, rest, TokenKind::Comment);
            break;
        }
        if c_comments && rest.starts_with("/*") {
            if let Some(end) = rest[2..].find("*/") {
                let stop = i + 2 + end + 2;
                push_span(&mut spans, &line[i..stop], TokenKind::Comment);
                i = stop;
            } else {
                *in_block_comment = true;
                push_span(&mut spans, rest, TokenKind::Comment);
                break;
            }
            continue;
        }
        if hash_comments && bytes[i] == b'#' {
            push_span(&mut spans, rest, TokenKind::Comment);
            break;
        }
        if sql_comments && rest.starts_with("--") {
            push_span(&mut spans, rest, TokenKind::Comment);
            break;
        }
        if matches!(bytes[i], b'"' | b'\'' | b'`') {
            let quote = bytes[i];
            // In Rust, treat `'a` lifetime as plain/type rather than unclosed string.
            if lang == Lang::Rust && quote == b'\'' {
                let is_char_lit = bytes.get(i + 2) == Some(&b'\'')
                    || (bytes.get(i + 1) == Some(&b'\\') && bytes.get(i + 3) == Some(&b'\''));
                if !is_char_lit {
                    let start = i;
                    i += 1;
                    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_')
                    {
                        i += 1;
                    }
                    push_span(&mut spans, &line[start..i], TokenKind::Type);
                    continue;
                }
            }
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else if bytes[i] == quote {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            push_span(&mut spans, &line[start..i], TokenKind::String);
            continue;
        }
        if bytes[i].is_ascii_digit() {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'_'))
            {
                i += 1;
            }
            push_span(&mut spans, &line[start..i], TokenKind::Number);
            continue;
        }
        if bytes[i].is_ascii_alphabetic()
            || bytes[i] == b'_'
            || (lang == Lang::Shell && bytes[i] == b'$')
        {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            let kind = if lang == Lang::Shell && word.starts_with('$') {
                TokenKind::Property
            } else if is_keyword(lang, word) {
                TokenKind::Keyword
            } else if is_type_name(lang, word) {
                TokenKind::Type
            } else if lang == Lang::Css && line[i..].trim_start().starts_with(':') {
                TokenKind::Property
            } else {
                TokenKind::Plain
            };
            push_span(&mut spans, word, kind);
            continue;
        }
        let next = next_char_boundary(line, i);
        let ch = &line[i..next];
        let kind = if ch.len() == 1
            && matches!(
                bytes[i],
                b'=' | b'+' | b'-' | b'*' | b'/' | b'%' | b'!' | b'<' | b'>' | b'&' | b'|'
            ) {
            TokenKind::Operator
        } else {
            TokenKind::Plain
        };
        push_span(&mut spans, ch, kind);
        i = next;
    }
    spans
}

fn next_char_boundary(s: &str, i: usize) -> usize {
    let mut next = i + 1;
    while next < s.len() && !s.is_char_boundary(next) {
        next += 1;
    }
    next.min(s.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_rust_keywords_strings_and_comments() {
        let lines = highlight_code(
            "let x: u32 = 42; // hi\nfn main() { \"ok\" }",
            Some("rust"),
            50,
        );
        assert_eq!(lines.len(), 2);
        assert!(
            lines[0]
                .spans
                .iter()
                .any(|s| s.kind == TokenKind::Keyword && s.text == "let")
        );
        assert!(
            lines[0]
                .spans
                .iter()
                .any(|s| s.kind == TokenKind::Type && s.text == "u32")
        );
        assert!(
            lines[0]
                .spans
                .iter()
                .any(|s| s.kind == TokenKind::Number && s.text == "42")
        );
        assert!(
            lines[0]
                .spans
                .iter()
                .any(|s| s.kind == TokenKind::Comment && s.text == "// hi")
        );
        assert!(
            lines[1]
                .spans
                .iter()
                .any(|s| s.kind == TokenKind::String && s.text == "\"ok\"")
        );
    }

    #[test]
    fn highlights_json_properties_and_values() {
        let lines = highlight_code("{\"key\": true, \"n\": 12}", Some("json"), 50);
        assert!(
            lines[0]
                .spans
                .iter()
                .any(|s| s.kind == TokenKind::Property && s.text == "\"key\"")
        );
        assert!(
            lines[0]
                .spans
                .iter()
                .any(|s| s.kind == TokenKind::Keyword && s.text == "true")
        );
        assert!(
            lines[0]
                .spans
                .iter()
                .any(|s| s.kind == TokenKind::Number && s.text == "12")
        );
    }
}
