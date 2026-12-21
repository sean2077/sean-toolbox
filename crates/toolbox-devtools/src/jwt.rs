//! JWT token decoder and claim inspector (no signature verification network calls).

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Local, Utc};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JwtStatus {
    NoExpiry,
    Valid,
    Expired,
    NotYetValid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JwtClaimRow {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JwtInspection {
    pub header_json: String,
    pub payload_json: String,
    pub signature: String,
    pub algorithm: String,
    pub status: JwtStatus,
    pub status_detail: String,
    pub claims: Vec<JwtClaimRow>,
}

pub fn inspect_jwt(input: &str) -> Result<JwtInspection, String> {
    let trimmed = input
        .trim()
        .strip_prefix("Bearer ")
        .or_else(|| input.trim().strip_prefix("bearer "))
        .unwrap_or(input.trim())
        .trim();

    let parts: Vec<&str> = trimmed.split('.').collect();
    if parts.len() != 3 {
        return Err("JWT must have 3 dot-separated segments (header.payload.signature)".into());
    }

    let header_bytes = URL_SAFE_NO_PAD
        .decode(parts[0].trim_end_matches('='))
        .map_err(|e| format!("Invalid JWT header Base64URL: {e}"))?;
    let payload_bytes = URL_SAFE_NO_PAD
        .decode(parts[1].trim_end_matches('='))
        .map_err(|e| format!("Invalid JWT payload Base64URL: {e}"))?;

    let header_val: Value = serde_json::from_slice(&header_bytes)
        .map_err(|e| format!("Invalid JWT header JSON: {e}"))?;
    if !header_val.is_object() {
        return Err("JWT header must be a JSON object".into());
    }
    let payload_val: Value = serde_json::from_slice(&payload_bytes)
        .map_err(|e| format!("Invalid JWT payload JSON: {e}"))?;

    let algorithm = header_val
        .get("alg")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();

    let now = Utc::now().timestamp();
    let mut claims = Vec::new();
    let mut status = JwtStatus::NoExpiry;
    let mut status_detail = String::new();

    if let Some(obj) = payload_val.as_object() {
        for key in ["iss", "sub", "aud", "jti"] {
            if let Some(val) = obj.get(key) {
                claims.push(JwtClaimRow {
                    label: key.to_string(),
                    value: match val {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    },
                });
            }
        }
        for key in ["iat", "nbf", "exp"] {
            if let Some(ts) = obj.get(key).and_then(Value::as_i64)
                && let Some(dt) = DateTime::from_timestamp(ts, 0)
            {
                let local = dt.with_timezone(&Local);
                claims.push(JwtClaimRow {
                    label: key.to_string(),
                    value: format!("{ts} ({})", local.format("%Y-%m-%d %H:%M:%S %:z")),
                });
            }
        }
        if let Some(nbf) = obj.get("nbf").and_then(Value::as_i64)
            && now < nbf
        {
            status = JwtStatus::NotYetValid;
            status_detail = format_duration(nbf - now);
        }
        if let Some(exp) = obj.get("exp").and_then(Value::as_i64) {
            if now >= exp {
                status = JwtStatus::Expired;
                status_detail = format_duration(now - exp);
            } else if status != JwtStatus::NotYetValid {
                status = JwtStatus::Valid;
                status_detail = format_duration(exp - now);
            }
        }
    }

    Ok(JwtInspection {
        header_json: serde_json::to_string_pretty(&header_val).map_err(|e| e.to_string())?,
        payload_json: serde_json::to_string_pretty(&payload_val).map_err(|e| e.to_string())?,
        signature: parts[2].to_string(),
        algorithm,
        status,
        status_detail,
        claims,
    })
}

fn format_duration(seconds: i64) -> String {
    let s = seconds.unsigned_abs();
    let days = s / 86_400;
    let hours = (s % 86_400) / 3_600;
    let mins = (s % 3_600) / 60;
    let secs = s % 60;
    if days > 0 {
        format!("{days}d {hours}h {mins}m")
    } else if hours > 0 {
        format!("{hours}h {mins}m {secs}s")
    } else if mins > 0 {
        format!("{mins}m {secs}s")
    } else {
        format!("{secs}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_bearer_jwt_and_claims() {
        let token = "Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwiZXhwIjoxfQ.sig";
        let info = inspect_jwt(token).unwrap();
        assert_eq!(info.algorithm, "HS256");
        assert_eq!(info.status, JwtStatus::Expired);
        assert!(info.payload_json.contains("1234567890"));
        assert_eq!(info.signature, "sig");
    }
}
