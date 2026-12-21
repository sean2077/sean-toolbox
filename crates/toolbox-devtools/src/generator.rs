//! Cryptographically secure UUID, password, and token generators.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneratorKind {
    UuidV4,
    UuidV7,
    Password,
    HexToken,
    UrlSafeToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GeneratorOptions {
    pub kind: GeneratorKind,
    pub count: usize,
    pub length: usize,
    pub uppercase: bool,
    pub lowercase: bool,
    pub digits: bool,
    pub symbols: bool,
}

impl Default for GeneratorOptions {
    fn default() -> Self {
        Self {
            kind: GeneratorKind::UuidV4,
            count: 5,
            length: 24,
            uppercase: true,
            lowercase: true,
            digits: true,
            symbols: true,
        }
    }
}

pub fn generate(options: GeneratorOptions) -> Result<Vec<String>, String> {
    let count = options.count.clamp(1, 50);
    let length = options.length.clamp(4, 128);
    let mut results = Vec::with_capacity(count);
    for _ in 0..count {
        let item = match options.kind {
            GeneratorKind::UuidV4 => Uuid::new_v4().to_string(),
            GeneratorKind::UuidV7 => Uuid::now_v7().to_string(),
            GeneratorKind::Password => generate_password(
                length,
                options.uppercase,
                options.lowercase,
                options.digits,
                options.symbols,
            )?,
            GeneratorKind::HexToken => {
                let mut buf = vec![0u8; length.div_ceil(2)];
                fill_random(&mut buf)?;
                let mut s = hex::encode(buf);
                s.truncate(length);
                s
            }
            GeneratorKind::UrlSafeToken => {
                let byte_len = (length * 3).div_ceil(4) + 2;
                let mut buf = vec![0u8; byte_len];
                fill_random(&mut buf)?;
                let mut s = URL_SAFE_NO_PAD.encode(buf);
                s.truncate(length);
                s
            }
        };
        results.push(item);
    }
    Ok(results)
}

fn generate_password(
    length: usize,
    uppercase: bool,
    lowercase: bool,
    digits: bool,
    symbols: bool,
) -> Result<String, String> {
    let mut charset = Vec::new();
    if uppercase {
        charset.extend_from_slice(b"ABCDEFGHJKLMNPQRSTUVWXYZ");
    }
    if lowercase {
        charset.extend_from_slice(b"abcdefghijkmnopqrstuvwxyz");
    }
    if digits {
        charset.extend_from_slice(b"23456789");
    }
    if symbols {
        charset.extend_from_slice(b"!@#$%^&*()-_=+[]{}");
    }
    if charset.is_empty() {
        return Err("Select at least one character group".into());
    }
    let mut out = String::with_capacity(length);
    let max_unbiased = (256 / charset.len()) * charset.len();
    let mut raw = [0u8; 64];
    while out.len() < length {
        fill_random(&mut raw)?;
        for &b in &raw {
            if out.len() >= length {
                break;
            }
            if (b as usize) < max_unbiased {
                out.push(charset[(b as usize) % charset.len()] as char);
            }
        }
    }
    Ok(out)
}

fn fill_random(buf: &mut [u8]) -> Result<(), String> {
    getrandom::fill(buf).map_err(|e| format!("System RNG unavailable: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_requested_counts_and_lengths() {
        let uuids = generate(GeneratorOptions {
            kind: GeneratorKind::UuidV7,
            count: 3,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(uuids.len(), 3);
        assert!(uuids.iter().all(|u| Uuid::parse_str(u).is_ok()));

        let pwds = generate(GeneratorOptions {
            kind: GeneratorKind::Password,
            count: 2,
            length: 32,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(pwds.len(), 2);
        assert!(pwds.iter().all(|p| p.len() == 32));
    }
}
