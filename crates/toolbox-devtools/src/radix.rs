//! Arbitrary integer base / radix conversion up to 128-bit signed/unsigned.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadixResult {
    pub binary: String,
    pub binary_grouped: String,
    pub octal: String,
    pub decimal: String,
    pub hex_lower: String,
    pub hex_upper: String,
    pub base36: String,
    pub bit_length: u32,
}

/// Convert `input` using `radix` (`0` = auto-detect `0x`/`0b`/`0o` or decimal, else 2..=36).
pub fn convert(input: &str, radix: u32) -> Result<RadixResult, String> {
    let cleaned: String = input
        .trim()
        .chars()
        .filter(|c| *c != '_' && !c.is_whitespace())
        .collect();
    if cleaned.is_empty() {
        return Err("Enter an integer to convert".into());
    }

    let (negative, rest) = if let Some(stripped) = cleaned.strip_prefix('-') {
        (true, stripped)
    } else if let Some(stripped) = cleaned.strip_prefix('+') {
        (false, stripped)
    } else {
        (false, cleaned.as_str())
    };

    let (actual_radix, digits) = if radix == 0 {
        if let Some(d) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            (16, d)
        } else if let Some(d) = rest.strip_prefix("0b").or_else(|| rest.strip_prefix("0B")) {
            (2, d)
        } else if let Some(d) = rest.strip_prefix("0o").or_else(|| rest.strip_prefix("0O")) {
            (8, d)
        } else {
            (10, rest)
        }
    } else {
        if !(2..=36).contains(&radix) {
            return Err("Radix must be between 2 and 36".into());
        }
        let d = match radix {
            16 => rest
                .strip_prefix("0x")
                .or_else(|| rest.strip_prefix("0X"))
                .unwrap_or(rest),
            2 => rest
                .strip_prefix("0b")
                .or_else(|| rest.strip_prefix("0B"))
                .unwrap_or(rest),
            8 => rest
                .strip_prefix("0o")
                .or_else(|| rest.strip_prefix("0O"))
                .unwrap_or(rest),
            _ => rest,
        };
        (radix, d)
    };

    let mag = u128::from_str_radix(digits, actual_radix)
        .map_err(|e| format!("Invalid base-{actual_radix} integer: {e}"))?;

    let sign = if negative && mag != 0 { "-" } else { "" };
    let bin_raw = format!("{mag:b}");
    let bit_length = if mag == 0 {
        1
    } else {
        128 - mag.leading_zeros()
    };

    Ok(RadixResult {
        binary: format!("{sign}{bin_raw}"),
        binary_grouped: format!("{sign}{}", group_bits(&bin_raw)),
        octal: format!("{sign}{mag:o}"),
        decimal: format!("{sign}{mag}"),
        hex_lower: format!("{sign}0x{mag:x}"),
        hex_upper: format!("{sign}0x{mag:X}"),
        base36: format!("{sign}{}", encode_base36(mag)),
        bit_length,
    })
}

fn group_bits(bits: &str) -> String {
    let rem = bits.len() % 4;
    let pad = if rem == 0 { 0 } else { 4 - rem };
    let padded = format!("{}{bits}", "0".repeat(pad));
    padded
        .as_bytes()
        .chunks(4)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(" ")
}

fn encode_base36(mut value: u128) -> String {
    if value == 0 {
        return "0".into();
    }
    const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut chars = Vec::new();
    while value > 0 {
        chars.push(ALPHABET[(value % 36) as usize] as char);
        value /= 36;
    }
    chars.into_iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_across_bases() {
        let res = convert("0xFF", 0).unwrap();
        assert_eq!(res.decimal, "255");
        assert_eq!(res.binary_grouped, "1111 1111");
        assert_eq!(res.octal, "377");
        assert_eq!(res.base36, "73");
        assert_eq!(res.bit_length, 8);
    }
}
