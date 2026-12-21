//! JSON & TOML formatting, minification, key sorting, string escaping and conversion.

use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonAction {
    Format2,
    Format4,
    Minify,
    SortKeys,
    Escape,
    Unescape,
    JsonToToml,
    TomlToJson,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonResult {
    pub output: String,
    pub lines: usize,
    pub chars: usize,
    pub bytes: usize,
}

pub fn run(input: &str, action: JsonAction) -> Result<JsonResult, String> {
    let output = match action {
        JsonAction::Format2 => {
            let value = parse_json(input)?;
            serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
        }
        JsonAction::Format4 => {
            let value = parse_json(input)?;
            format_with_indent(&value, b"    ")?
        }
        JsonAction::Minify => {
            let value = parse_json(input)?;
            serde_json::to_string(&value).map_err(|e| e.to_string())?
        }
        JsonAction::SortKeys => {
            let value = sort_value(parse_json(input)?);
            serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
        }
        JsonAction::Escape => serde_json::to_string(input).map_err(|e| e.to_string())?,
        JsonAction::Unescape => unescape_json_string(input)?,
        JsonAction::JsonToToml => {
            let value = parse_json(input)?;
            let toml_val: toml::Value =
                serde_json::from_value(value).map_err(|e| format!("TOML conversion error: {e}"))?;
            toml::to_string_pretty(&toml_val).map_err(|e| format!("TOML serialize error: {e}"))?
        }
        JsonAction::TomlToJson => {
            let toml_val: toml::Value =
                toml::from_str(input).map_err(|e| format!("Invalid TOML: {e}"))?;
            serde_json::to_string_pretty(&toml_val)
                .map_err(|e| format!("JSON serialize error: {e}"))?
        }
    };
    let lines = if output.is_empty() {
        0
    } else {
        output.lines().count()
    };
    let chars = output.chars().count();
    let bytes = output.len();
    Ok(JsonResult {
        output,
        lines,
        chars,
        bytes,
    })
}

fn parse_json(input: &str) -> Result<Value, String> {
    serde_json::from_str(input).map_err(|e| {
        format!(
            "Invalid JSON at line {}, column {}: {}",
            e.line(),
            e.column(),
            e
        )
    })
}

fn format_with_indent(value: &Value, indent: &[u8]) -> Result<String, String> {
    let mut buf = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent);
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, formatter);
    serde::Serialize::serialize(value, &mut ser).map_err(|e| e.to_string())?;
    String::from_utf8(buf).map_err(|e| e.to_string())
}

fn sort_value(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> =
                map.into_iter().map(|(k, v)| (k, sort_value(v))).collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            let mut sorted = Map::with_capacity(entries.len());
            for (k, v) in entries {
                sorted.insert(k, v);
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sort_value).collect()),
        other => other,
    }
}

fn unescape_json_string(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        serde_json::from_str::<String>(trimmed).map_err(|e| format!("Invalid JSON string: {e}"))
    } else {
        let wrapped = format!("\"{trimmed}\"");
        serde_json::from_str::<String>(&wrapped).map_err(|e| format!("Invalid escaped string: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sorts_and_converts_json_toml() {
        let input = r#"{"b":1,"a":{"d":true,"c":2}}"#;
        let sorted = run(input, JsonAction::SortKeys).unwrap();
        let a_pos = sorted.output.find("\"a\"").unwrap();
        let b_pos = sorted.output.find("\"b\"").unwrap();
        assert!(a_pos < b_pos);

        let minified = run(&sorted.output, JsonAction::Minify).unwrap();
        assert!(!minified.output.contains('\n'));

        let toml_out = run(input, JsonAction::JsonToToml).unwrap();
        assert!(toml_out.output.contains("b = 1"));
        let back = run(&toml_out.output, JsonAction::TomlToJson).unwrap();
        assert!(back.output.contains("\"d\": true"));
    }

    #[test]
    fn escapes_and_unescapes() {
        let raw = "hello\n\"world\"";
        let esc = run(raw, JsonAction::Escape).unwrap();
        assert_eq!(esc.output, r#""hello\n\"world\"""#);
        let unesc = run(&esc.output, JsonAction::Unescape).unwrap();
        assert_eq!(unesc.output, raw);
    }
}
