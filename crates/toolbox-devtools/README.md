# toolbox-devtools

Pure-Rust developer utilities engine for Sean Toolbox:

- **Tool catalog & search**: Chinese/English/pinyin lookup across all built-in tools.
- **Smart clipboard detection**: identifies JWT, JSON, timestamps, URLs, Base64, colors, and IP/CIDR strings for one-click routing.
- **Format & conversion**: JSON/TOML formatting, minification, key sorting, escaping, and cross-conversion.
- **Encoding & compression**: Base64 (Standard / URL-safe), URL percent-encoding and query parsing, Unicode escapes, HTML entities, Hex, and Gzip+Base64.
- **Hashing & HMAC**: MD5, SHA-1, SHA-256, SHA-384, SHA-512, BLAKE2b-256, CRC32, and HMAC variants.
- **JWT inspector**: Header/Payload decoding with human-readable timestamps and expiry evaluation.
- **Timestamp converter**: Unix s/ms/us/ns, ISO-8601, RFC 2822, local/UTC and relative delta.
- **Regex tester**: live match spans, capture groups, flags, and replacement preview.
- **Text diff**: line-level diff with unified output and whitespace toggle.
- **Generators**: UUID v4/v7, secure random passwords, hex and URL-safe tokens.
- **Text & case**: naming-style matrix (`camelCase`, `snake_case`, etc.), line transforms, and stats.
- **Radix, IP/CIDR, Color, QR Code**: multi-base numbers up to 128-bit, IPv4/IPv6 subnetting, HEX/RGB/HSL/OKLCH with WCAG contrast, and RGBA QR code rendering.
