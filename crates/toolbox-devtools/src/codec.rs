//! Encoders & decoders: Base64, URL (+ query parser), Unicode, HTML entities, Hex, Gzip+Base64.

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use std::io::{Read, Write};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecKind {
    Base64,
    Base64Url,
    Url,
    Unicode,
    Html,
    Hex,
    GzipBase64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    pub scheme: String,
    pub host: String,
    pub port: String,
    pub path: String,
    pub fragment: String,
    pub query_params: Vec<(String, String)>,
}

pub fn encode(input: &str, kind: CodecKind) -> Result<String, String> {
    match kind {
        CodecKind::Base64 => Ok(STANDARD.encode(input.as_bytes())),
        CodecKind::Base64Url => Ok(URL_SAFE_NO_PAD.encode(input.as_bytes())),
        CodecKind::Url => Ok(utf8_percent_encode(input, NON_ALPHANUMERIC).to_string()),
        CodecKind::Unicode => Ok(unicode_encode(input)),
        CodecKind::Html => Ok(html_encode(input)),
        CodecKind::Hex => Ok(hex::encode(input.as_bytes())),
        CodecKind::GzipBase64 => gzip_base64_encode(input),
    }
}

pub fn decode(input: &str, kind: CodecKind) -> Result<String, String> {
    match kind {
        CodecKind::Base64 => base64_decode(input, false),
        CodecKind::Base64Url => base64_decode(input, true),
        CodecKind::Url => percent_decode_str(input)
            .decode_utf8()
            .map(|s| s.into_owned())
            .map_err(|e| format!("Invalid UTF-8 after URL decode: {e}")),
        CodecKind::Unicode => unicode_decode(input),
        CodecKind::Html => Ok(html_decode(input)),
        CodecKind::Hex => hex_decode(input),
        CodecKind::GzipBase64 => gzip_base64_decode(input),
    }
}

pub fn base64_decode(input: &str, prefer_url_safe: bool) -> Result<String, String> {
    let compact: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    let engines: [&base64::engine::GeneralPurpose; 4] = if prefer_url_safe {
        [&URL_SAFE_NO_PAD, &URL_SAFE, &STANDARD, &STANDARD_NO_PAD]
    } else {
        [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE_NO_PAD, &URL_SAFE]
    };
    for engine in engines {
        if let Ok(bytes) = engine.decode(&compact) {
            return String::from_utf8(bytes)
                .map_err(|e| format!("Decoded bytes are not valid UTF-8: {e}"));
        }
    }
    Err("Invalid Base64 input".into())
}

pub fn parse_url(input: &str) -> Result<ParsedUrl, String> {
    let parsed = url::Url::parse(input.trim()).map_err(|e| format!("Invalid URL: {e}"))?;
    let query_params = parsed
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    Ok(ParsedUrl {
        scheme: parsed.scheme().to_string(),
        host: parsed.host_str().unwrap_or_default().to_string(),
        port: parsed.port().map(|p| p.to_string()).unwrap_or_default(),
        path: parsed.path().to_string(),
        fragment: parsed.fragment().unwrap_or_default().to_string(),
        query_params,
    })
}

fn unicode_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if ch.is_ascii() && !ch.is_control() {
            out.push(ch);
        } else {
            let mut buf = [0u16; 2];
            for unit in ch.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

fn unicode_decode(input: &str) -> Result<String, String> {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() && chars[i + 1] == 'u' {
            if i + 2 < chars.len() && chars[i + 2] == '{' {
                let mut end = i + 3;
                while end < chars.len() && chars[end] != '}' {
                    end += 1;
                }
                if end < chars.len() {
                    let hex_str: String = chars[i + 3..end].iter().collect();
                    let code = u32::from_str_radix(&hex_str, 16)
                        .map_err(|_| format!("Invalid Unicode escape \\u{{{hex_str}}}"))?;
                    let ch = char::from_u32(code)
                        .ok_or_else(|| format!("Invalid Unicode scalar U+{code:X}"))?;
                    out.push(ch);
                    i = end + 1;
                    continue;
                }
            } else if i + 5 < chars.len() {
                let hex_str: String = chars[i + 2..i + 6].iter().collect();
                if let Ok(unit) = u16::from_str_radix(&hex_str, 16) {
                    if (0xD800..=0xDBFF).contains(&unit)
                        && i + 11 < chars.len()
                        && chars[i + 6] == '\\'
                        && chars[i + 7] == 'u'
                    {
                        let low_hex: String = chars[i + 8..i + 12].iter().collect();
                        if let Ok(low) = u16::from_str_radix(&low_hex, 16)
                            && (0xDC00..=0xDFFF).contains(&low)
                        {
                            let combined =
                                0x10000 + (((unit as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                            if let Some(ch) = char::from_u32(combined) {
                                out.push(ch);
                                i += 12;
                                continue;
                            }
                        }
                    }
                    if let Some(ch) = char::from_u32(unit as u32) {
                        out.push(ch);
                        i += 6;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    Ok(out)
}

fn html_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn html_decode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        rest = &rest[idx..];
        if let Some(semi) = rest.find(';') {
            let entity = &rest[1..semi];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" | "#x27" => Some('\''),
                "nbsp" => Some('\u{00A0}'),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

fn hex_decode(input: &str) -> Result<String, String> {
    let cleaned: String = input
        .replace("0x", "")
        .replace("0X", "")
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ':' && *c != '-')
        .collect();
    let bytes = hex::decode(&cleaned).map_err(|e| format!("Invalid Hex: {e}"))?;
    String::from_utf8(bytes).map_err(|e| format!("Decoded bytes are not valid UTF-8: {e}"))
}

fn gzip_base64_encode(input: &str) -> Result<String, String> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(input.as_bytes())
        .map_err(|e| format!("Gzip error: {e}"))?;
    let bytes = encoder.finish().map_err(|e| format!("Gzip error: {e}"))?;
    Ok(STANDARD.encode(bytes))
}

fn gzip_base64_decode(input: &str) -> Result<String, String> {
    let compact: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = STANDARD
        .decode(&compact)
        .or_else(|_| URL_SAFE_NO_PAD.decode(&compact))
        .map_err(|e| format!("Invalid Base64: {e}"))?;
    let mut decoder = GzDecoder::new(&bytes[..]);
    let mut out = Vec::new();
    // Guard against zip bombs (16 MiB cap).
    decoder
        .by_ref()
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("Invalid Gzip stream: {e}"))?;
    if out.len() > 16 * 1024 * 1024 {
        return Err("Decompressed payload exceeds 16 MiB limit".into());
    }
    String::from_utf8(out).map_err(|e| format!("Decompressed bytes are not valid UTF-8: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_all_codecs() {
        let sample = "Hello 中文 & <tag> 😀";
        for kind in [
            CodecKind::Base64,
            CodecKind::Base64Url,
            CodecKind::Url,
            CodecKind::Unicode,
            CodecKind::Html,
            CodecKind::Hex,
            CodecKind::GzipBase64,
        ] {
            let encoded = encode(sample, kind).unwrap();
            let decoded = decode(&encoded, kind).unwrap();
            assert_eq!(decoded, sample, "failed for {kind:?}");
        }
    }

    #[test]
    fn parses_url_query_params() {
        let parsed =
            parse_url("https://api.example.com:8443/v1/items?q=hello+world&lang=zh#top").unwrap();
        assert_eq!(parsed.scheme, "https");
        assert_eq!(parsed.host, "api.example.com");
        assert_eq!(parsed.port, "8443");
        assert_eq!(parsed.path, "/v1/items");
        assert_eq!(parsed.fragment, "top");
        assert_eq!(
            parsed.query_params,
            vec![
                ("q".into(), "hello world".into()),
                ("lang".into(), "zh".into()),
            ]
        );
    }
}
