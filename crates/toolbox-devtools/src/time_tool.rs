//! Timestamp & datetime parsing and multi-format conversion.

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeConversion {
    pub unix_seconds: i64,
    pub unix_millis: i64,
    pub unix_micros: i64,
    pub unix_nanos: i128,
    pub local_formatted: String,
    pub local_iso: String,
    pub utc_iso: String,
    pub rfc2822: String,
    pub relative: String,
}

pub fn now_conversion() -> TimeConversion {
    format_datetime(Utc::now())
}

pub fn parse_timestamp(input: &str) -> Result<TimeConversion, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(now_conversion());
    }

    if let Ok(num) = trimmed.parse::<i128>() {
        let abs = num.unsigned_abs();
        let dt = if abs < 10_000_000_000 {
            DateTime::from_timestamp(num as i64, 0)
        } else if abs < 10_000_000_000_000 {
            DateTime::from_timestamp_millis(num as i64)
        } else if abs < 10_000_000_000_000_000 {
            DateTime::from_timestamp_micros(num as i64)
        } else {
            let secs = num.div_euclid(1_000_000_000) as i64;
            let nanos = num.rem_euclid(1_000_000_000) as u32;
            DateTime::from_timestamp(secs, nanos)
        };
        return dt
            .map(format_datetime)
            .ok_or_else(|| "Timestamp out of valid range".into());
    }

    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Ok(format_datetime(dt.with_timezone(&Utc)));
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(trimmed) {
        return Ok(format_datetime(dt.with_timezone(&Utc)));
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y/%m/%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, fmt)
            && let Some(local) = Local.from_local_datetime(&naive).earliest()
        {
            return Ok(format_datetime(local.with_timezone(&Utc)));
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        && let Some(naive) = date.and_hms_opt(0, 0, 0)
        && let Some(local) = Local.from_local_datetime(&naive).earliest()
    {
        return Ok(format_datetime(local.with_timezone(&Utc)));
    }

    Err(
        "Unrecognized timestamp or date format (try Unix s/ms, ISO-8601, or YYYY-MM-DD HH:MM:SS)"
            .into(),
    )
}

fn format_datetime(utc: DateTime<Utc>) -> TimeConversion {
    let local = utc.with_timezone(&Local);
    let unix_seconds = utc.timestamp();
    let unix_millis = utc.timestamp_millis();
    let unix_micros = utc.timestamp_micros();
    let unix_nanos =
        i128::from(unix_seconds) * 1_000_000_000 + i128::from(utc.timestamp_subsec_nanos());

    let diff = Utc::now().timestamp() - unix_seconds;
    let abs = diff.unsigned_abs();
    let relative = if abs < 2 {
        "just now".into()
    } else {
        let span = if abs < 60 {
            format!("{abs}s")
        } else if abs < 3_600 {
            format!("{}m {}s", abs / 60, abs % 60)
        } else if abs < 86_400 {
            format!("{}h {}m", abs / 3_600, (abs % 3_600) / 60)
        } else {
            format!("{}d {}h", abs / 86_400, (abs % 86_400) / 3_600)
        };
        if diff > 0 {
            format!("{span} ago")
        } else {
            format!("in {span}")
        }
    };

    TimeConversion {
        unix_seconds,
        unix_millis,
        unix_micros,
        unix_nanos,
        local_formatted: local.format("%Y-%m-%d %H:%M:%S").to_string(),
        local_iso: local.to_rfc3339(),
        utc_iso: utc.to_rfc3339(),
        rfc2822: utc.to_rfc2822(),
        relative,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_seconds_millis_and_iso() {
        let s = parse_timestamp("1700000000").unwrap();
        assert_eq!(s.unix_seconds, 1_700_000_000);
        assert_eq!(s.unix_millis, 1_700_000_000_000);

        let ms = parse_timestamp("1700000000123").unwrap();
        assert_eq!(ms.unix_millis, 1_700_000_000_123);

        let iso = parse_timestamp("2023-11-14T22:13:20Z").unwrap();
        assert_eq!(iso.unix_seconds, 1_700_000_000);
    }
}
