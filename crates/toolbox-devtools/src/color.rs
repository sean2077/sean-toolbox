//! Color parsing and conversion across HEX, RGB, HSL, OKLCH with WCAG contrast ratios.

#[derive(Debug, Clone, PartialEq)]
pub struct ColorInfo {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
    pub hex: String,
    pub hex8: String,
    pub rgb: String,
    pub hsl: String,
    pub oklch: String,
    pub contrast_white: String,
    pub contrast_black: String,
}

pub fn parse_color(input: &str) -> Result<ColorInfo, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Enter a color (#315fcb, rgb(49, 95, 203), hsl(222, 61%, 49%))".into());
    }
    let (r, g, b, a) = if let Some(hex_str) = trimmed.strip_prefix('#') {
        parse_hex(hex_str)?
    } else if trimmed.to_ascii_lowercase().starts_with("rgb") {
        parse_rgb(trimmed)?
    } else if trimmed.to_ascii_lowercase().starts_with("hsl") {
        parse_hsl(trimmed)?
    } else {
        return Err("Unsupported color syntax (use #HEX, rgb(...), rgba(...), or hsl(...))".into());
    };

    let (h, s, l) = rgb_to_hsl(r, g, b);
    let (ok_l, ok_c, ok_h) = rgb_to_oklch(r, g, b);
    let lum = relative_luminance(r, g, b);
    let c_white = (1.05) / (lum + 0.05);
    let c_black = (lum + 0.05) / 0.05;

    let alpha_pct = f64::from(a) / 255.0;
    let rgb = if a == 255 {
        format!("rgb({r}, {g}, {b})")
    } else {
        format!("rgba({r}, {g}, {b}, {alpha_pct:.2})")
    };
    let hsl = if a == 255 {
        format!("hsl({h:.0}, {s:.1}%, {l:.1}%)")
    } else {
        format!("hsla({h:.0}, {s:.1}%, {l:.1}%, {alpha_pct:.2})")
    };

    Ok(ColorInfo {
        r,
        g,
        b,
        a,
        hex: format!("#{r:02x}{g:02x}{b:02x}"),
        hex8: format!("#{r:02x}{g:02x}{b:02x}{a:02x}"),
        rgb,
        hsl,
        oklch: format!("oklch({:.1}% {:.4} {:.1})", ok_l * 100.0, ok_c, ok_h),
        contrast_white: format!("{c_white:.2}:1 ({})", wcag_grade(c_white)),
        contrast_black: format!("{c_black:.2}:1 ({})", wcag_grade(c_black)),
    })
}

fn parse_hex(s: &str) -> Result<(u8, u8, u8, u8), String> {
    match s.len() {
        3 => {
            let r = u8::from_str_radix(&s[0..1], 16).map_err(|_| "Invalid #RGB hex")? * 17;
            let g = u8::from_str_radix(&s[1..2], 16).map_err(|_| "Invalid #RGB hex")? * 17;
            let b = u8::from_str_radix(&s[2..3], 16).map_err(|_| "Invalid #RGB hex")? * 17;
            Ok((r, g, b, 255))
        }
        4 => {
            let r = u8::from_str_radix(&s[0..1], 16).map_err(|_| "Invalid #RGBA hex")? * 17;
            let g = u8::from_str_radix(&s[1..2], 16).map_err(|_| "Invalid #RGBA hex")? * 17;
            let b = u8::from_str_radix(&s[2..3], 16).map_err(|_| "Invalid #RGBA hex")? * 17;
            let a = u8::from_str_radix(&s[3..4], 16).map_err(|_| "Invalid #RGBA hex")? * 17;
            Ok((r, g, b, a))
        }
        6 => {
            let r = u8::from_str_radix(&s[0..2], 16).map_err(|_| "Invalid #RRGGBB hex")?;
            let g = u8::from_str_radix(&s[2..4], 16).map_err(|_| "Invalid #RRGGBB hex")?;
            let b = u8::from_str_radix(&s[4..6], 16).map_err(|_| "Invalid #RRGGBB hex")?;
            Ok((r, g, b, 255))
        }
        8 => {
            let r = u8::from_str_radix(&s[0..2], 16).map_err(|_| "Invalid #RRGGBBAA hex")?;
            let g = u8::from_str_radix(&s[2..4], 16).map_err(|_| "Invalid #RRGGBBAA hex")?;
            let b = u8::from_str_radix(&s[4..6], 16).map_err(|_| "Invalid #RRGGBBAA hex")?;
            let a = u8::from_str_radix(&s[6..8], 16).map_err(|_| "Invalid #RRGGBBAA hex")?;
            Ok((r, g, b, a))
        }
        _ => Err("HEX color must have 3, 4, 6, or 8 digits".into()),
    }
}

fn parse_rgb(input: &str) -> Result<(u8, u8, u8, u8), String> {
    let inner = extract_parens(input)?;
    let parts: Vec<&str> = inner
        .split([',', '/', ' '])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() != 3 && parts.len() != 4 {
        return Err("rgb() expects 3 or 4 components".into());
    }
    let r = parse_u8_channel(parts[0])?;
    let g = parse_u8_channel(parts[1])?;
    let b = parse_u8_channel(parts[2])?;
    let a = if parts.len() == 4 {
        parse_alpha(parts[3])?
    } else {
        255
    };
    Ok((r, g, b, a))
}

fn parse_hsl(input: &str) -> Result<(u8, u8, u8, u8), String> {
    let inner = extract_parens(input)?;
    let parts: Vec<&str> = inner
        .split([',', '/', ' '])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() != 3 && parts.len() != 4 {
        return Err("hsl() expects 3 or 4 components".into());
    }
    let h: f64 = parts[0]
        .trim_end_matches("deg")
        .parse()
        .map_err(|_| "Invalid HSL hue")?;
    let s: f64 = parts[1]
        .trim_end_matches('%')
        .parse()
        .map_err(|_| "Invalid HSL saturation")?;
    let l: f64 = parts[2]
        .trim_end_matches('%')
        .parse()
        .map_err(|_| "Invalid HSL lightness")?;
    let a = if parts.len() == 4 {
        parse_alpha(parts[3])?
    } else {
        255
    };
    let (r, g, b) = hsl_to_rgb(
        h.rem_euclid(360.0),
        s.clamp(0.0, 100.0) / 100.0,
        l.clamp(0.0, 100.0) / 100.0,
    );
    Ok((r, g, b, a))
}

fn extract_parens(input: &str) -> Result<&str, String> {
    let start = input.find('(').ok_or("Missing '('")?;
    let end = input.rfind(')').ok_or("Missing ')'")?;
    if end <= start {
        return Err("Invalid color parentheses".into());
    }
    Ok(&input[start + 1..end])
}

fn parse_u8_channel(token: &str) -> Result<u8, String> {
    if let Some(pct) = token.strip_suffix('%') {
        let v: f64 = pct.parse().map_err(|_| "Invalid percentage channel")?;
        Ok(((v.clamp(0.0, 100.0) / 100.0) * 255.0).round() as u8)
    } else {
        let v: f64 = token.parse().map_err(|_| "Invalid numeric channel")?;
        Ok(v.clamp(0.0, 255.0).round() as u8)
    }
}

fn parse_alpha(token: &str) -> Result<u8, String> {
    if let Some(pct) = token.strip_suffix('%') {
        let v: f64 = pct.parse().map_err(|_| "Invalid alpha percentage")?;
        Ok(((v.clamp(0.0, 100.0) / 100.0) * 255.0).round() as u8)
    } else {
        let v: f64 = token.parse().map_err(|_| "Invalid alpha value")?;
        Ok((v.clamp(0.0, 1.0) * 255.0).round() as u8)
    }
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let rf = f64::from(r) / 255.0;
    let gf = f64::from(g) / 255.0;
    let bf = f64::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d.abs() < 1e-9 {
        return (0.0, 0.0, l * 100.0);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - rf).abs() < 1e-9 {
        (gf - bf) / d + if gf < bf { 6.0 } else { 0.0 }
    } else if (max - gf).abs() < 1e-9 {
        (bf - rf) / d + 2.0
    } else {
        (rf - gf) / d + 4.0
    };
    h *= 60.0;
    (h, s * 100.0, l * 100.0)
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (u8, u8, u8) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    (
        ((r1 + m) * 255.0).round() as u8,
        ((g1 + m) * 255.0).round() as u8,
        ((b1 + m) * 255.0).round() as u8,
    )
}

fn srgb_to_linear(channel: u8) -> f64 {
    let c = f64::from(channel) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance(r: u8, g: u8, b: u8) -> f64 {
    0.2126 * srgb_to_linear(r) + 0.7152 * srgb_to_linear(g) + 0.0722 * srgb_to_linear(b)
}

fn rgb_to_oklch(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let lr = srgb_to_linear(r);
    let lg = srgb_to_linear(g);
    let lb = srgb_to_linear(b);

    let l = (0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb).cbrt();
    let m = (0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb).cbrt();
    let s = (0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb).cbrt();

    let ok_l = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
    let ok_a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
    let ok_b = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;

    let ok_c = (ok_a * ok_a + ok_b * ok_b).sqrt();
    let ok_h = ok_b.atan2(ok_a).to_degrees().rem_euclid(360.0);
    (ok_l, ok_c, if ok_c < 1e-6 { 0.0 } else { ok_h })
}

fn wcag_grade(ratio: f64) -> &'static str {
    if ratio >= 7.0 {
        "AAA"
    } else if ratio >= 4.5 {
        "AA"
    } else if ratio >= 3.0 {
        "AA Large"
    } else {
        "Fail"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_rgb_and_hsl() {
        let c = parse_color("#315fcb").unwrap();
        assert_eq!((c.r, c.g, c.b), (49, 95, 203));
        assert_eq!(c.rgb, "rgb(49, 95, 203)");
        assert!(c.contrast_white.contains("AA"));

        let c2 = parse_color("rgb(49, 95, 203)").unwrap();
        assert_eq!(c2.hex, "#315fcb");

        let c3 = parse_color("hsl(222, 61%, 49%)").unwrap();
        assert_eq!(c3.a, 255);
    }
}
