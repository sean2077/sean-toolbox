use std::collections::BTreeMap;

use chrono::{DateTime, Local, NaiveDateTime, Utc};
use serde_json::{Map, Value};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct StatusFields {
    pub version: String,
    pub session_id: String,
    pub model: String,
    pub model_id: String,
    pub effort: String,
    pub mode: String,
    pub cwd: String,
    pub git_worktree: String,
    pub wt_branch: String,
    pub wt_orig_cwd: String,
    pub used_pct: String,
    pub total_input: String,
    pub ctx_size: String,
    pub lines_added: String,
    pub lines_removed: String,
    pub five_pct: String,
    pub week_pct: String,
    pub five_reset: String,
    pub week_reset: String,
    pub quota_pct: String,
    pub rate_pool: String,
    pub alt_pool: String,
    pub alt_five_pct: String,
    pub alt_week_pct: String,
}

fn is_unsigned_decimal(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut parts = s.split('.');
    let Some(int_part) = parts.next() else {
        return false;
    };
    if int_part.is_empty() || !int_part.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    match (parts.next(), parts.next()) {
        (None, None) => true,
        (Some(frac), None) => !frac.is_empty() && frac.bytes().all(|b| b.is_ascii_digit()),
        _ => false,
    }
}

pub fn parse_num(val: Option<&Value>) -> Option<f64> {
    match val? {
        Value::Bool(_) => None,
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()),
        Value::String(s) if is_unsigned_decimal(s) => {
            s.parse::<f64>().ok().filter(|f| f.is_finite())
        }
        _ => None,
    }
}

pub fn as_str(val: Option<&Value>) -> String {
    match val {
        None | Some(Value::Null) | Some(Value::Object(_)) | Some(Value::Array(_)) => String::new(),
        Some(Value::Bool(b)) => {
            if *b {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else if let Some(f) = n.as_f64() {
                format_f64_str(f)
            } else {
                n.to_string()
            }
        }
        Some(Value::String(s)) => s.clone(),
    }
}

fn format_f64_str(f: f64) -> String {
    if !f.is_finite() {
        return String::new();
    }
    if f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 {
        format!("{}", f as i64)
    } else {
        f.to_string()
    }
}

fn opt_f64_str(v: Option<f64>) -> String {
    v.map(format_f64_str).unwrap_or_default()
}

fn opt_i64_str(v: Option<i64>) -> String {
    v.map(|x| x.to_string()).unwrap_or_default()
}

fn obj_get<'a>(obj: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a Value> {
    obj?.get(key)
}

fn obj_child<'a>(obj: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a Map<String, Value>> {
    obj?.get(key)?.as_object()
}

fn first_nonempty_str(values: &[Option<&Value>]) -> String {
    for v in values {
        if let Some(Value::String(s)) = v
            && !s.is_empty()
        {
            return s.clone();
        }
    }
    String::new()
}

pub fn parse_iso_epoch(raw: Option<&Value>) -> Option<i64> {
    let s = raw?.as_str()?.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        let ts = dt.timestamp();
        return (ts > 0).then_some(ts);
    }
    // Support Python datetime.fromisoformat variants (space separator, missing timezone).
    let normalized = s.replace(' ', "T");
    if let Ok(dt) = DateTime::parse_from_rfc3339(&normalized) {
        let ts = dt.timestamp();
        return (ts > 0).then_some(ts);
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(&normalized, fmt) {
            let ts = naive.and_utc().timestamp();
            return (ts > 0).then_some(ts);
        }
    }
    None
}

pub fn fmt_reset(epoch_str: &str, fmt: &str) -> String {
    if epoch_str.is_empty() {
        return String::new();
    }
    let Ok(f) = epoch_str.parse::<f64>() else {
        return String::new();
    };
    if !f.is_finite() {
        return String::new();
    }
    let ts = f as i64;
    if ts <= 0 {
        return String::new();
    }
    let Some(utc) = DateTime::<Utc>::from_timestamp(ts, 0) else {
        return String::new();
    };
    utc.with_timezone(&Local).format(fmt).to_string()
}

pub fn extract_claude(data: Option<&Map<String, Value>>) -> StatusFields {
    let model_obj = obj_child(data, "model");
    let effort_obj = obj_child(data, "effort");
    let ws = obj_child(data, "workspace");
    let wt = obj_child(data, "worktree");
    let cw = obj_child(data, "context_window");
    let cost = obj_child(data, "cost");
    let rl = obj_child(data, "rate_limits");
    let five = obj_child(rl, "five_hour");
    let seven = obj_child(rl, "seven_day");
    let quota = obj_child(data, "quota");

    let cwd_val = match obj_get(ws, "current_dir") {
        Some(v) if !v.is_null() => Some(v),
        _ => obj_get(data, "cwd"),
    };

    let model_raw = as_str(obj_get(model_obj, "display_name"));
    let model = if model_raw.is_empty() {
        "unknown".to_string()
    } else {
        model_raw
    };

    StatusFields {
        version: as_str(obj_get(data, "version")),
        session_id: as_str(obj_get(data, "session_id")),
        model,
        model_id: as_str(obj_get(model_obj, "id")),
        effort: as_str(obj_get(effort_obj, "level")),
        mode: as_str(obj_get(data, "mode")),
        cwd: as_str(cwd_val),
        git_worktree: as_str(obj_get(ws, "git_worktree")),
        wt_branch: as_str(obj_get(wt, "branch")),
        wt_orig_cwd: as_str(obj_get(wt, "original_cwd")),
        used_pct: as_str(obj_get(cw, "used_percentage")),
        total_input: as_str(obj_get(cw, "total_input_tokens")),
        ctx_size: as_str(obj_get(cw, "context_window_size")),
        lines_added: as_str(obj_get(cost, "total_lines_added")),
        lines_removed: as_str(obj_get(cost, "total_lines_removed")),
        five_pct: as_str(obj_get(five, "used_percentage")),
        week_pct: as_str(obj_get(seven, "used_percentage")),
        five_reset: as_str(obj_get(five, "resets_at")),
        week_reset: as_str(obj_get(seven, "resets_at")),
        quota_pct: as_str(obj_get(quota, "used_percentage")),
        rate_pool: String::new(),
        alt_pool: String::new(),
        alt_five_pct: String::new(),
        alt_week_pct: String::new(),
    }
}

fn agy_model_hint(d: &Map<String, Value>) -> String {
    let hint = match d.get("model") {
        Some(Value::Object(m)) => {
            let parts: Vec<&str> = ["id", "display_name", "name"]
                .into_iter()
                .filter_map(|k| m.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()))
                .collect();
            parts.join(" ")
        }
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    };
    let final_hint = if hint.is_empty() {
        d.get("display_name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    } else {
        hint
    };
    final_hint.to_ascii_lowercase()
}

fn agy_provider_prefix(d: &Map<String, Value>) -> &'static str {
    let hint = agy_model_hint(d);
    const KEYWORDS_3P: &[&str] = &[
        "claude",
        "opus",
        "sonnet",
        "haiku",
        "gpt",
        "openai",
        "oss",
        "llama",
        "mistral",
        "anthropic",
    ];
    if KEYWORDS_3P.iter().any(|kw| hint.contains(kw)) {
        return "3p";
    }
    const KEYWORDS_GEMINI: &[&str] = &[
        "gemini",
        "neon",
        "carbon",
        "hydrogen",
        "argon",
        "orchestrator",
    ];
    if KEYWORDS_GEMINI.iter().any(|kw| hint.contains(kw)) {
        return "gemini";
    }
    ""
}

fn agy_pool_label(pool: &str) -> String {
    match pool {
        "gemini" => "Gem".to_string(),
        "3p" => "3P".to_string(),
        other => other.to_string(),
    }
}

fn agy_bucket_used(b: Option<&Map<String, Value>>) -> Option<f64> {
    let rf = parse_num(b?.get("remaining_fraction"))?;
    Some((1.0 - rf.clamp(0.0, 1.0)) * 100.0)
}

fn agy_bucket_reset(b: Option<&Map<String, Value>>) -> Option<i64> {
    let obj = b?;
    let ris = parse_num(obj.get("reset_in_seconds")).unwrap_or(0.0);
    if ris <= 0.0 {
        return None;
    }
    parse_iso_epoch(obj.get("reset_time"))
}

fn agy_bucket_active(b: Option<&Map<String, Value>>) -> bool {
    let Some(obj) = b else {
        return false;
    };
    let ris = parse_num(obj.get("reset_in_seconds")).unwrap_or(0.0);
    let rf = parse_num(obj.get("remaining_fraction")).unwrap_or(1.0);
    ris > 0.0 || rf < 1.0
}

#[derive(Default)]
struct QuotaPool<'a> {
    five: Option<&'a Map<String, Value>>,
    weekly: Option<&'a Map<String, Value>>,
}

impl QuotaPool<'_> {
    fn is_active(&self) -> bool {
        agy_bucket_active(self.five) || agy_bucket_active(self.weekly)
    }
}

fn strip_bucket_suffix(key: &str, suffix: &str) -> Option<String> {
    let low = key.to_ascii_lowercase();
    if low == suffix {
        return Some(String::new());
    }
    let dash_suffix = format!("-{suffix}");
    low.strip_suffix(&dash_suffix).map(str::to_string)
}

fn agy_quota_pools(q: &Map<String, Value>) -> BTreeMap<String, QuotaPool<'_>> {
    let mut pools: BTreeMap<String, QuotaPool<'_>> = BTreeMap::new();
    for (key, val) in q {
        let Some(obj) = val.as_object() else {
            continue;
        };
        if obj.get("disabled").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if parse_num(obj.get("remaining_fraction")).is_none() {
            continue;
        }
        if let Some(pool) = strip_bucket_suffix(key, "5h") {
            pools.entry(pool).or_default().five = Some(obj);
        } else if let Some(pool) = strip_bucket_suffix(key, "weekly") {
            pools.entry(pool).or_default().weekly = Some(obj);
        }
    }
    pools
}

fn first_truthy_str(candidates: &[Option<&Value>]) -> String {
    for v in candidates {
        let s = as_str(*v);
        if !s.is_empty() {
            return s;
        }
    }
    String::new()
}

pub fn extract_agy(data: &Value) -> Option<StatusFields> {
    let d = data.as_object()?;
    let cw = d.get("context_window").and_then(Value::as_object);
    let usage = d.get("usage").and_then(Value::as_object);
    let q = d.get("quota").and_then(Value::as_object);

    let provider = agy_provider_prefix(d);
    let pools = q.map(agy_quota_pools).unwrap_or_default();

    let mut ordered_keys: Vec<String> = Vec::new();
    for preferred in ["gemini", "3p"] {
        if pools.contains_key(preferred) {
            ordered_keys.push(preferred.to_string());
        }
    }
    for k in pools.keys() {
        if k != "gemini" && k != "3p" {
            ordered_keys.push(k.clone());
        }
    }
    let active_keys: Vec<String> = ordered_keys
        .iter()
        .filter(|k| pools.get(*k).is_some_and(QuotaPool::is_active))
        .cloned()
        .collect();

    let primary_key: Option<String> = if !provider.is_empty() && pools.contains_key(provider) {
        Some(provider.to_string())
    } else if provider.is_empty() {
        if pools.contains_key("gemini") {
            Some("gemini".to_string())
        } else if let Some(first) = active_keys.first() {
            Some(first.clone())
        } else {
            ordered_keys.first().cloned()
        }
    } else {
        active_keys.first().cloned()
    };

    let primary_pool = primary_key.as_deref().and_then(|k| pools.get(k));
    let five = primary_pool.and_then(|p| p.five);
    let seven = primary_pool.and_then(|p| p.weekly);

    let alt_key: Option<String> = primary_key
        .as_deref()
        .and_then(|pk| active_keys.iter().find(|k| k.as_str() != pk).cloned());
    let alt_pool = alt_key.as_deref().and_then(|k| pools.get(k));
    let alt_five = alt_pool.and_then(|p| p.five);
    let alt_seven = alt_pool.and_then(|p| p.weekly);

    let total_in = [
        parse_num(obj_get(cw, "total_input_tokens")),
        parse_num(d.get("total_input_tokens")),
        parse_num(obj_get(usage, "total_input_tokens")),
        parse_num(obj_get(usage, "input_tokens")),
    ]
    .into_iter()
    .flatten()
    .next();

    let numeric_cw = d
        .get("context_window")
        .filter(|v| v.is_number())
        .and_then(|v| parse_num(Some(v)));
    let ctx_sz = [
        parse_num(obj_get(cw, "context_window_size")),
        parse_num(d.get("context_window_size")),
        numeric_cw,
    ]
    .into_iter()
    .flatten()
    .next();

    let raw_pct = [
        parse_num(obj_get(cw, "used_percentage")),
        parse_num(d.get("used_percentage")),
        parse_num(obj_get(usage, "used_percentage")),
    ]
    .into_iter()
    .flatten()
    .next();

    let used_pct = if let Some(p) = raw_pct {
        Some(p)
    } else if let (Some(ti), Some(cs)) = (total_in, ctx_sz)
        && cs > 0.0
    {
        Some((ti * 100.0 / cs).floor())
    } else {
        None
    };

    let (model_id_val, model_raw) = match d.get("model") {
        Some(Value::Object(m)) => (
            as_str(m.get("id")),
            first_truthy_str(&[m.get("display_name"), m.get("name")]),
        ),
        other => (String::new(), as_str(other)),
    };
    let model_val = if !model_raw.is_empty() {
        model_raw
    } else {
        let fallback = as_str(d.get("display_name"));
        if fallback.is_empty() {
            "unknown".to_string()
        } else {
            fallback
        }
    };

    let eff_primary = match d.get("effort") {
        Some(Value::Object(e)) => as_str(e.get("level")),
        other => as_str(other),
    };
    let eff_val = if !eff_primary.is_empty() {
        eff_primary
    } else {
        first_truthy_str(&[d.get("thinkingLevel"), d.get("thinking_level")])
    };

    let raw_mode = first_nonempty_str(&[d.get("cycle_mode"), d.get("mode"), d.get("agent_mode")]);
    let mode_val = raw_mode.to_ascii_lowercase();

    let ws_dir = match d.get("workspace") {
        Some(Value::Object(ws)) => first_truthy_str(&[ws.get("current_dir"), ws.get("directory")]),
        other => as_str(other),
    };
    let cwd_val = if !ws_dir.is_empty() {
        ws_dir
    } else {
        first_truthy_str(&[
            d.get("cwd"),
            d.get("current_dir"),
            d.get("workspace_directory"),
        ])
    };

    let q_rem = parse_num(obj_get(q, "remaining_percentage"));
    let scalar_quota = [
        parse_num(obj_get(q, "used_percentage")),
        parse_num(obj_get(q, "used_pct")),
        q_rem.map(|r| 100.0 - r),
    ]
    .into_iter()
    .flatten()
    .next();

    Some(StatusFields {
        version: as_str(d.get("version")),
        session_id: first_nonempty_str(&[
            d.get("conversation_id"),
            d.get("session_id"),
            d.get("conversationId"),
        ]),
        model: model_val,
        model_id: model_id_val,
        effort: eff_val,
        mode: mode_val,
        cwd: cwd_val,
        git_worktree: String::new(),
        wt_branch: String::new(),
        wt_orig_cwd: String::new(),
        used_pct: opt_f64_str(used_pct),
        total_input: opt_f64_str(total_in),
        ctx_size: opt_f64_str(ctx_sz),
        lines_added: String::new(),
        lines_removed: String::new(),
        five_pct: opt_f64_str(agy_bucket_used(five)),
        week_pct: opt_f64_str(agy_bucket_used(seven)),
        five_reset: opt_i64_str(agy_bucket_reset(five)),
        week_reset: opt_i64_str(agy_bucket_reset(seven)),
        quota_pct: opt_f64_str(scalar_quota),
        rate_pool: primary_key
            .as_deref()
            .map(agy_pool_label)
            .unwrap_or_default(),
        alt_pool: alt_key.as_deref().map(agy_pool_label).unwrap_or_default(),
        alt_five_pct: opt_f64_str(agy_bucket_used(alt_five)),
        alt_week_pct: opt_f64_str(agy_bucket_used(alt_seven)),
    })
}
