//! Smart clipboard content detection for one-click routing to the best tool.

use crate::{ToolId, color, jwt, network, time_tool};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detection {
    pub tool: ToolId,
    pub reason_en: &'static str,
    pub reason_zh: &'static str,
    pub preview: String,
}

/// Inspect clipboard text and suggest the most relevant developer tool, if any.
pub fn detect_clipboard(text: &str) -> Option<Detection> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 256 * 1024 {
        return None;
    }

    // 1. JWT token (three base64url segments starting with JSON header)
    if !trimmed.contains(char::is_whitespace) && jwt::inspect_jwt(trimmed).is_ok() {
        return Some(make(ToolId::Jwt, "JWT token", "JWT 令牌", trimmed));
    }

    // 2. JSON object or array
    if ((trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']')))
        && serde_json::from_str::<serde_json::Value>(trimmed).is_ok()
    {
        return Some(make(ToolId::Json, "JSON payload", "JSON 数据", trimmed));
    }

    // 3. Unix timestamp (10-digit seconds or 13-digit milliseconds)
    if (trimmed.len() == 10 || trimmed.len() == 13)
        && trimmed.bytes().all(|b| b.is_ascii_digit())
        && time_tool::parse_timestamp(trimmed).is_ok()
    {
        return Some(make(ToolId::Time, "Unix timestamp", "Unix 时间戳", trimmed));
    }

    // 4. Color literal (#RGB, #RRGGBB, rgb(...), hsl(...), oklch(...))
    if !trimmed.contains('\n') && trimmed.len() <= 64 && color::parse_color(trimmed).is_ok() {
        return Some(make(ToolId::Color, "Color value", "颜色值", trimmed));
    }

    // 5. IPv4/IPv6 CIDR
    if !trimmed.contains(char::is_whitespace)
        && trimmed.contains('/')
        && network::calculate_subnet(trimmed).is_ok()
    {
        return Some(make(ToolId::Network, "IP / CIDR", "IP / 子网", trimmed));
    }

    // 6. URL with query params or percent-encoding
    if !trimmed.contains(char::is_whitespace)
        && (trimmed.starts_with("http://") || trimmed.starts_with("https://"))
        && (trimmed.contains('?') || trimmed.contains('%'))
        && url::Url::parse(trimmed).is_ok()
    {
        return Some(make(
            ToolId::Codec,
            "URL with query / encoding",
            "带参数或编码的 URL",
            trimmed,
        ));
    }

    // 7. Base64 text that decodes to readable UTF-8 (avoid short words)
    if !trimmed.contains(char::is_whitespace)
        && trimmed.len() >= 16
        && trimmed.len().is_multiple_of(4)
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_'))
        && let Ok(decoded) = crate::codec::base64_decode(trimmed, false)
        && decoded.len() >= 8
        && decoded
            .chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
    {
        return Some(make(
            ToolId::Codec,
            "Base64 string",
            "Base64 编码串",
            trimmed,
        ));
    }

    None
}

fn make(tool: ToolId, reason_en: &'static str, reason_zh: &'static str, input: &str) -> Detection {
    let single_line: String = input
        .chars()
        .map(|c| {
            if c == '\n' || c == '\r' || c == '\t' {
                ' '
            } else {
                c
            }
        })
        .take(56)
        .collect();
    let preview = if input.chars().count() > 56 {
        format!("{single_line}…")
    } else {
        single_line
    };
    Detection {
        tool,
        reason_en,
        reason_zh,
        preview,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_common_developer_payloads() {
        let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IlNlYW4ifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
        assert_eq!(detect_clipboard(jwt).unwrap().tool, ToolId::Jwt);
        assert_eq!(
            detect_clipboard(r#"{"a":1,"b":[2,3]}"#).unwrap().tool,
            ToolId::Json
        );
        assert_eq!(detect_clipboard("1700000000").unwrap().tool, ToolId::Time);
        assert_eq!(detect_clipboard("#315fcb").unwrap().tool, ToolId::Color);
        assert_eq!(
            detect_clipboard("10.0.0.1/24").unwrap().tool,
            ToolId::Network
        );
        assert_eq!(
            detect_clipboard("https://example.com/path?a=1&b=%E4%B8%AD%E6%96%87")
                .unwrap()
                .tool,
            ToolId::Codec
        );
        assert_eq!(
            detect_clipboard("SGVsbG8sIFNlYW4gVG9vbGJveCE=")
                .unwrap()
                .tool,
            ToolId::Codec
        );
        assert!(detect_clipboard("hello world").is_none());
    }
}
