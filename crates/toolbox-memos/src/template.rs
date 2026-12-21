//! Dynamic template placeholder expansion for memos (`{{date}}`, `{{time}}`,
//! `{{datetime}}`, `{{clipboard}}`).

use chrono::{DateTime, Local};

/// Expand supported template placeholders using the supplied local timestamp
/// and optional clipboard text. Unknown `{{...}}` sequences are preserved.
pub fn expand_template(input: &str, now: DateTime<Local>, clipboard: Option<&str>) -> String {
    if !input.contains("{{") {
        return input.to_owned();
    }
    let date = now.format("%Y-%m-%d").to_string();
    let time = now.format("%H:%M:%S").to_string();
    let datetime = now.format("%Y-%m-%d %H:%M:%S").to_string();
    let clip = clipboard.unwrap_or("");

    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let key = after_open[..end].trim();
        match key {
            "date" => out.push_str(&date),
            "time" => out.push_str(&time),
            "datetime" => out.push_str(&datetime),
            "clipboard" => out.push_str(clip),
            _ => {
                out.push_str("{{");
                out.push_str(&after_open[..end]);
                out.push_str("}}");
            }
        }
        rest = &after_open[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Expand template placeholders against the current local wall clock.
pub fn expand_now(input: &str, clipboard: Option<&str>) -> String {
    expand_template(input, Local::now(), clipboard)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn expands_known_placeholders_and_preserves_unknown() {
        let dt = Local.with_ymd_and_hms(2026, 12, 21, 14, 5, 9).unwrap();
        let input =
            "Date={{date}} Time={{ time }} Full={{datetime}} Clip={{clipboard}} Keep={{unknown}}";
        let result = expand_template(input, dt, Some("hello"));
        assert_eq!(
            result,
            "Date=2026-12-21 Time=14:05:09 Full=2026-12-21 14:05:09 Clip=hello Keep={{unknown}}"
        );
    }

    #[test]
    fn missing_clipboard_expands_empty_and_unclosed_braces_stay_intact() {
        let dt = Local.with_ymd_and_hms(2026, 12, 21, 9, 0, 0).unwrap();
        assert_eq!(expand_template("[{{clipboard}}]", dt, None), "[]");
        assert_eq!(expand_template("raw {{date", dt, None), "raw {{date");
    }
}
