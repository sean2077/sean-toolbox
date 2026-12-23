//! Pure-Rust developer utilities engine for Sean Toolbox.

pub mod codec;
pub mod color;
pub mod crypto_hash;
pub mod detect;
pub mod diff;
pub mod fold;
pub mod generator;
pub mod json_tool;
pub mod jwt;
pub mod network;
pub mod qrcode_tool;
pub mod radix;
pub mod regex_tool;
pub mod text_tool;
pub mod time_tool;

use pinyin::ToPinyin;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolId {
    Json,
    Codec,
    Hash,
    Jwt,
    Time,
    Regex,
    Diff,
    Generator,
    Text,
    Radix,
    Network,
    Color,
    QrCode,
}

impl ToolId {
    pub const ALL: [Self; 13] = [
        Self::Json,
        Self::Codec,
        Self::Hash,
        Self::Jwt,
        Self::Time,
        Self::Regex,
        Self::Diff,
        Self::Generator,
        Self::Text,
        Self::Radix,
        Self::Network,
        Self::Color,
        Self::QrCode,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Codec => "codec",
            Self::Hash => "hash",
            Self::Jwt => "jwt",
            Self::Time => "time",
            Self::Regex => "regex",
            Self::Diff => "diff",
            Self::Generator => "generator",
            Self::Text => "text",
            Self::Radix => "radix",
            Self::Network => "network",
            Self::Color => "color",
            Self::QrCode => "qrcode",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "json" => Some(Self::Json),
            "codec" => Some(Self::Codec),
            "hash" => Some(Self::Hash),
            "jwt" => Some(Self::Jwt),
            "time" => Some(Self::Time),
            "regex" => Some(Self::Regex),
            "diff" => Some(Self::Diff),
            "generator" | "uuid" => Some(Self::Generator),
            "text" => Some(Self::Text),
            "radix" => Some(Self::Radix),
            "network" | "ip" | "cidr" => Some(Self::Network),
            "color" => Some(Self::Color),
            "qrcode" | "qr" => Some(Self::QrCode),
            _ => None,
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&item| item == self).unwrap_or(0)
    }

    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or(Self::Json)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolCategory {
    Format,
    Crypto,
    TimeRegex,
    TextGen,
    NetVisual,
}

#[derive(Debug, Clone, Copy)]
pub struct ToolSpec {
    pub id: ToolId,
    pub category: ToolCategory,
    pub name_en: &'static str,
    pub name_zh: &'static str,
    pub subtitle_en: &'static str,
    pub subtitle_zh: &'static str,
    pub keywords: &'static [&'static str],
}

pub const TOOL_CATALOG: [ToolSpec; 13] = [
    ToolSpec {
        id: ToolId::Json,
        category: ToolCategory::Format,
        name_en: "JSON / TOML",
        name_zh: "JSON / TOML",
        subtitle_en: "Format, minify, sort keys, escape & TOML",
        subtitle_zh: "格式化、压缩、键排序、转义与 TOML 互转",
        keywords: &[
            "json",
            "toml",
            "format",
            "pretty",
            "minify",
            "escape",
            "格式化",
            "压缩",
            "转义",
        ],
    },
    ToolSpec {
        id: ToolId::Codec,
        category: ToolCategory::Format,
        name_en: "Encode / Decode",
        name_zh: "编解码与 URL",
        subtitle_en: "Base64, URL & query, Unicode, HTML, Hex, Gzip",
        subtitle_zh: "Base64、URL 解析、Unicode、HTML、Hex、Gzip",
        keywords: &[
            "base64", "url", "query", "uri", "unicode", "html", "hex", "gzip", "encode", "decode",
            "编码", "解码", "压缩",
        ],
    },
    ToolSpec {
        id: ToolId::Hash,
        category: ToolCategory::Crypto,
        name_en: "Hash & HMAC",
        name_zh: "哈希与 HMAC",
        subtitle_en: "MD5, SHA-1/256/384/512, BLAKE2b, CRC32",
        subtitle_zh: "MD5、SHA 系列、BLAKE2b、CRC32 与 HMAC",
        keywords: &[
            "hash", "hmac", "md5", "sha1", "sha256", "sha384", "sha512", "blake2", "crc32",
            "digest", "摘要", "签名", "校验",
        ],
    },
    ToolSpec {
        id: ToolId::Jwt,
        category: ToolCategory::Crypto,
        name_en: "JWT Inspector",
        name_zh: "JWT 解析",
        subtitle_en: "Decode header, payload & expiry claims",
        subtitle_zh: "解析 Header、Payload 与过期时间",
        keywords: &["jwt", "token", "bearer", "jws", "claims", "令牌", "鉴权"],
    },
    ToolSpec {
        id: ToolId::Time,
        category: ToolCategory::TimeRegex,
        name_en: "Timestamp",
        name_zh: "时间戳转换",
        subtitle_en: "Unix s/ms/ns, ISO-8601, UTC & local time",
        subtitle_zh: "Unix 秒/毫秒/纳秒、ISO-8601 与本地/UTC 时间",
        keywords: &[
            "time",
            "timestamp",
            "unix",
            "epoch",
            "iso",
            "utc",
            "date",
            "日期",
            "时间",
        ],
    },
    ToolSpec {
        id: ToolId::Regex,
        category: ToolCategory::TimeRegex,
        name_en: "Regex Tester",
        name_zh: "正则测试",
        subtitle_en: "Match, capture groups & replacement preview",
        subtitle_zh: "匹配高亮、捕获组与替换预览",
        keywords: &[
            "regex", "regexp", "match", "replace", "capture", "正则", "匹配", "替换",
        ],
    },
    ToolSpec {
        id: ToolId::Diff,
        category: ToolCategory::TextGen,
        name_en: "Text Diff",
        name_zh: "文本对比",
        subtitle_en: "Line diff with unified export",
        subtitle_zh: "逐行差异对比与 Unified Diff 导出",
        keywords: &["diff", "compare", "patch", "对比", "差异", "比较"],
    },
    ToolSpec {
        id: ToolId::Generator,
        category: ToolCategory::TextGen,
        name_en: "UUID & Random",
        name_zh: "UUID 与随机",
        subtitle_en: "UUID v4/v7, passwords, hex & URL tokens",
        subtitle_zh: "UUID v4/v7、强密码、Hex 与随机 Token",
        keywords: &[
            "uuid", "guid", "random", "password", "token", "secret", "随机", "密码", "生成",
        ],
    },
    ToolSpec {
        id: ToolId::Text,
        category: ToolCategory::TextGen,
        name_en: "Text & Case",
        name_zh: "文本与命名",
        subtitle_en: "camel/snake/kebab case, line ops & stats",
        subtitle_zh: "驼峰/下划线命名转换、行处理与字数统计",
        keywords: &[
            "text", "case", "camel", "snake", "pascal", "kebab", "sort", "dedup", "lines", "count",
            "命名", "驼峰", "去重", "排序", "统计",
        ],
    },
    ToolSpec {
        id: ToolId::Radix,
        category: ToolCategory::NetVisual,
        name_en: "Number Base",
        name_zh: "进制转换",
        subtitle_en: "Binary, Octal, Decimal, Hex & Base36",
        subtitle_zh: "二/八/十/十六/三十六进制互转",
        keywords: &[
            "radix",
            "base",
            "binary",
            "octal",
            "decimal",
            "hex",
            "bin",
            "进制",
            "二进制",
        ],
    },
    ToolSpec {
        id: ToolId::Network,
        category: ToolCategory::NetVisual,
        name_en: "IP / CIDR",
        name_zh: "IP / 子网计算",
        subtitle_en: "IPv4 & IPv6 subnet, mask & host range",
        subtitle_zh: "IPv4/IPv6 网段、掩码、广播与可用主机范围",
        keywords: &[
            "ip", "cidr", "subnet", "netmask", "ipv4", "ipv6", "network", "子网", "网段", "掩码",
        ],
    },
    ToolSpec {
        id: ToolId::Color,
        category: ToolCategory::NetVisual,
        name_en: "Color Converter",
        name_zh: "颜色转换",
        subtitle_en: "HEX, RGB, HSL, OKLCH & WCAG contrast",
        subtitle_zh: "HEX、RGB、HSL、OKLCH 互转与对比度",
        keywords: &[
            "color", "hex", "rgb", "hsl", "oklch", "wcag", "palette", "颜色", "色彩",
        ],
    },
    ToolSpec {
        id: ToolId::QrCode,
        category: ToolCategory::NetVisual,
        name_en: "QR Code",
        name_zh: "二维码生成",
        subtitle_en: "Generate crisp QR codes with copy & save",
        subtitle_zh: "离线生成二维码，支持复制与保存 PNG",
        keywords: &["qr", "qrcode", "barcode", "scan", "二维码", "生成"],
    },
];

pub fn tool_spec(id: ToolId) -> &'static ToolSpec {
    TOOL_CATALOG
        .iter()
        .find(|spec| spec.id == id)
        .unwrap_or(&TOOL_CATALOG[0])
}

/// Filter tool catalog by English/Chinese name, subtitle, keywords, or Chinese pinyin / initials.
pub fn filter_tools(query: &str) -> Vec<&'static ToolSpec> {
    let trimmed = query.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return TOOL_CATALOG.iter().collect();
    }
    let terms: Vec<&str> = trimmed.split_whitespace().collect();
    let mut scored: Vec<(i32, &'static ToolSpec)> = TOOL_CATALOG
        .iter()
        .filter_map(|spec| score_tool(spec, &terms).map(|score| (score, spec)))
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.id.index().cmp(&b.1.id.index()))
    });
    scored.into_iter().map(|(_, spec)| spec).collect()
}

fn score_tool(spec: &ToolSpec, terms: &[&str]) -> Option<i32> {
    let name_en = spec.name_en.to_ascii_lowercase();
    let name_zh = spec.name_zh.to_lowercase();
    let sub_en = spec.subtitle_en.to_ascii_lowercase();
    let sub_zh = spec.subtitle_zh.to_lowercase();
    let (py_full, py_init) = pinyin_keys(spec.name_zh);
    let (sub_py_full, sub_py_init) = pinyin_keys(spec.subtitle_zh);

    let mut total = 0;
    for term in terms {
        let mut term_score = 0;
        if spec.id.as_str() == *term || name_en == *term || name_zh == *term {
            term_score = 100;
        } else if name_en.starts_with(term) || name_zh.starts_with(term) {
            term_score = 80;
        } else if spec.keywords.contains(term) {
            term_score = 75;
        } else if name_en.contains(term) || name_zh.contains(term) {
            term_score = 60;
        } else if py_init.contains(term) || py_full.contains(term) {
            term_score = 55;
        } else if spec.keywords.iter().any(|k| k.contains(term)) {
            term_score = 45;
        } else if sub_en.contains(term)
            || sub_zh.contains(term)
            || sub_py_init.contains(term)
            || sub_py_full.contains(term)
        {
            term_score = 30;
        }
        if term_score == 0 {
            return None;
        }
        total += term_score;
    }
    Some(total)
}

pub fn pinyin_keys(text: &str) -> (String, String) {
    let mut full = String::new();
    let mut initials = String::new();
    for ch in text.chars() {
        if let Some(py) = ch.to_pinyin() {
            let plain = py.plain();
            full.push_str(plain);
            if let Some(first) = plain.chars().next() {
                initials.push(first);
            }
        } else if ch.is_ascii_alphanumeric() {
            let low = ch.to_ascii_lowercase();
            full.push(low);
            initials.push(low);
        }
    }
    (full, initials)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_id_round_trips() {
        for id in ToolId::ALL {
            assert_eq!(ToolId::parse(id.as_str()), Some(id));
            assert_eq!(ToolId::from_index(id.index()), id);
        }
    }

    #[test]
    fn filter_supports_english_chinese_and_pinyin() {
        let json = filter_tools("json");
        assert_eq!(json[0].id, ToolId::Json);

        let zh = filter_tools("时间戳");
        assert_eq!(zh[0].id, ToolId::Time);

        let initials = filter_tools("ewm");
        assert!(initials.iter().any(|s| s.id == ToolId::QrCode));

        let full_py = filter_tools("zhengze");
        assert!(full_py.iter().any(|s| s.id == ToolId::Regex));
    }
}
