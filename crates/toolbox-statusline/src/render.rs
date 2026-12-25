use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::git::{BgRefreshTask, git_state};
use crate::payload::{StatusFields, fmt_reset};
use crate::util::{humanize_tokens, round_int, unix_now_secs};

// ==== display switches ====
const SHOW_VERSION: bool = true;
const SHOW_MODEL: bool = true;
const SHOW_EFFORT: bool = true;
const SHOW_MODE: bool = true;
const SHOW_CTX: bool = true;
const SHOW_CTX_TOKENS: bool = true;
const SHOW_RATE: bool = true;
const SHOW_QUOTA: bool = true;
const SHOW_CWD: bool = true;
const SHOW_GIT: bool = true;
const SHOW_LINES: bool = true;
const SHOW_SESSION: bool = true;
const SHOW_SESSION_NAME: bool = true;
const SESSION_ID_LEN: Option<usize> = None;

// ---- ANSI colors ----
const C_PATH: &str = "\x1b[0;34m";
const C_BRANCH: &str = "\x1b[0;32m";
const C_DIRTY: &str = "\x1b[0;31m";
const C_WT: &str = "\x1b[0;33m";
const C_DIM: &str = "\x1b[0;90m";
const C_MODEL: &str = "\x1b[1;36m";
const C_ADD: &str = "\x1b[0;32m";
const C_DEL: &str = "\x1b[0;31m";
const C_RATE: &str = "\x1b[0;35m";
const R: &str = "\x1b[0m";
const C_SKILL: &str = "\x1b[0;36m";
const C_VER: &str = "\x1b[1;35m";
const C_NAME: &str = "\x1b[1;37m";
const C_MODE: &str = "\x1b[1;33m";
const C_CTX_LOW: &str = "\x1b[38;5;117m";
const C_CTX_MID: &str = "\x1b[38;5;215m";
const C_CTX_HIGH: &str = "\x1b[1;38;5;203m";
const C_RATE_TAG: &str = "\x1b[38;5;147m";
const C_POOL: &str = "\x1b[1;38;5;147m";

fn rate_color(remain: i64) -> &'static str {
    if remain >= 50 {
        "\x1b[1;32m"
    } else if remain >= 20 {
        "\x1b[1;33m"
    } else {
        "\x1b[1;31m"
    }
}

fn registry_name(sid: &str, sessions_dir: &Path) -> String {
    if sid.is_empty() || !sessions_dir.is_dir() {
        return String::new();
    }
    let Ok(entries) = fs::read_dir(sessions_dir) else {
        return String::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            name.ends_with(".json").then_some(name)
        })
        .collect();
    names.sort();

    for fname in names {
        let path = sessions_dir.join(fname);
        if !path.is_file() {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        if !text.contains(sid) {
            continue;
        }
        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if obj.get("sessionId").and_then(Value::as_str) == Some(sid)
            && let Some(name) = obj.get("name").and_then(Value::as_str)
            && !name.is_empty()
        {
            return name.to_string();
        }
    }
    String::new()
}

pub fn render(
    fields: &StatusFields,
    agent_label: &str,
    disable_session_name: bool,
    config_dir: &Path,
) -> (String, Option<BgRefreshTask>) {
    let now = unix_now_secs();
    let mut out = String::with_capacity(256);
    let mut printed = false;

    let push_sep = |out: &mut String, printed: &mut bool| {
        if *printed {
            out.push_str(" \x1b[0;90m\u{00b7}\x1b[0m ");
        }
        *printed = true;
    };
    let push_bar = |out: &mut String, printed: &mut bool| {
        if *printed {
            out.push_str(" \x1b[0;90m|\x1b[0m ");
        }
        *printed = true;
    };

    let model_base = if fields.model.is_empty() {
        "unknown"
    } else {
        fields.model.as_str()
    };
    let model = model_base
        .replacen(" (", "(", 1)
        .replacen(" context)", ")", 1);

    // ---- version: <label> vX.Y.Z ----
    if SHOW_VERSION && !fields.version.is_empty() {
        push_sep(&mut out, &mut printed);
        out.push_str(&format!("{C_VER}{agent_label} v{}{R}", fields.version));
    }

    // ---- model + effort ----
    if SHOW_MODEL {
        push_sep(&mut out, &mut printed);
        out.push_str(&format!("{C_MODEL}{model}{R}"));
        if SHOW_EFFORT && !fields.effort.is_empty() {
            out.push_str(&format!(" {C_SKILL}{}{R}", fields.effort));
        }
    }

    // ---- context: cool-to-warm mini gauge + % + token counts ----
    if SHOW_CTX && !fields.used_pct.is_empty() {
        let used_int = round_int(&fields.used_pct);
        let c = if used_int <= 50 {
            C_CTX_LOW
        } else if used_int <= 80 {
            C_CTX_MID
        } else {
            C_CTX_HIGH
        };
        let filled = (used_int + 10).div_euclid(20).clamp(0, 5) as usize;
        let ctx_fill = "\u{25aa}".repeat(filled);
        let ctx_empty = "\u{25ab}".repeat(5 - filled);
        let mut ctx_bar = if !ctx_fill.is_empty() {
            format!("{c}{ctx_fill}")
        } else {
            String::new()
        };
        if !ctx_empty.is_empty() {
            ctx_bar.push_str(C_DIM);
            ctx_bar.push_str(&ctx_empty);
        }
        push_sep(&mut out, &mut printed);
        out.push_str(&format!("{C_DIM}ctx{R} {ctx_bar}{R} {c}{used_int}%{R}"));
        if SHOW_CTX_TOKENS && !fields.total_input.is_empty() && !fields.ctx_size.is_empty() {
            out.push_str(&format!(
                "{C_DIM}({}/{}){R}",
                humanize_tokens(&fields.total_input),
                humanize_tokens(&fields.ctx_size)
            ));
        }
    }

    // ---- session id ----
    if SHOW_SESSION && !fields.session_id.is_empty() {
        let sid: String = match SESSION_ID_LEN {
            Some(limit) => fields.session_id.chars().take(limit).collect(),
            None => fields.session_id.clone(),
        };
        push_sep(&mut out, &mut printed);
        out.push_str(&format!("{C_DIM}{sid}{R}"));
        if SHOW_SESSION_NAME && !disable_session_name {
            let name = registry_name(&fields.session_id, &config_dir.join("sessions"));
            if !name.is_empty() {
                out.push_str(&format!(" {C_NAME}({name}){R}"));
            }
        }
    }

    // ---- rate limits: bracketed quota group ----
    if SHOW_RATE {
        let mut rate = String::new();
        if !fields.five_pct.is_empty() {
            let remain = 100 - round_int(&fields.five_pct);
            rate = format!("{C_RATE_TAG}5h{R} {}{remain}%{R}", rate_color(remain));
            let rst = fmt_reset(&fields.five_reset, "%H:%M");
            if !rst.is_empty() {
                rate.push_str(&format!(" {C_DIM}\u{21ba}{rst}{R}"));
            }
        }
        if !fields.week_pct.is_empty() {
            if !rate.is_empty() {
                rate.push_str(&format!(" {C_DIM}\u{00b7}{R} "));
            }
            let remain = 100 - round_int(&fields.week_pct);
            rate.push_str(&format!(
                "{C_RATE_TAG}7d{R} {}{remain}%{R}",
                rate_color(remain)
            ));
            let rst = fmt_reset(&fields.week_reset, "%m-%d %H:%M");
            if !rst.is_empty() {
                rate.push_str(&format!(" {C_DIM}\u{21ba}{rst}{R}"));
            }
        }
        if !rate.is_empty() && !fields.rate_pool.is_empty() {
            rate = format!("{C_POOL}{}{R} {rate}", fields.rate_pool);
        }

        let mut alt = String::new();
        if !fields.alt_pool.is_empty() {
            let remain5 =
                (!fields.alt_five_pct.is_empty()).then(|| 100 - round_int(&fields.alt_five_pct));
            let remain7 =
                (!fields.alt_week_pct.is_empty()).then(|| 100 - round_int(&fields.alt_week_pct));
            match (remain5, remain7) {
                (Some(r5), Some(r7)) => {
                    alt = format!(
                        "{C_RATE_TAG}{}{R} {}{r5}%{R}{C_DIM}/{R}{}{r7}%{R}",
                        fields.alt_pool,
                        rate_color(r5),
                        rate_color(r7)
                    );
                }
                (Some(r5), None) => {
                    alt = format!(
                        "{C_RATE_TAG}{} 5h{R} {}{r5}%{R}",
                        fields.alt_pool,
                        rate_color(r5)
                    );
                }
                (None, Some(r7)) => {
                    alt = format!(
                        "{C_RATE_TAG}{} 7d{R} {}{r7}%{R}",
                        fields.alt_pool,
                        rate_color(r7)
                    );
                }
                (None, None) => {}
            }
        }

        if !alt.is_empty() {
            rate = if !rate.is_empty() {
                format!("{rate} {C_DIM}|{R} {alt}")
            } else {
                alt
            };
        }
        if !rate.is_empty() {
            push_sep(&mut out, &mut printed);
            out.push_str(&format!("{C_DIM}[{R}{rate}{C_DIM}]{R}"));
        }
    }

    // ---- quota: agy fallback scalar quota ----
    if SHOW_QUOTA && !fields.quota_pct.is_empty() {
        let pct = round_int(&fields.quota_pct);
        push_sep(&mut out, &mut printed);
        out.push_str(&format!(
            "{C_DIM}[{R}{C_RATE_TAG}quota{R} {C_RATE}{pct}%{R}{C_DIM}]{R}"
        ));
    }

    // ---- location ----
    let mut bg_task: Option<BgRefreshTask> = None;
    if SHOW_CWD && !fields.cwd.is_empty() {
        push_bar(&mut out, &mut printed);
        out.push_str(&format!("{C_PATH}{}{R}", fields.cwd));
        if SHOW_GIT {
            let (sl_branch, sl_dirty, task) = git_state(&fields.cwd, config_dir, now);
            bg_task = task;
            let branch = if !fields.wt_branch.is_empty() {
                fields.wt_branch.as_str()
            } else {
                sl_branch.as_str()
            };
            if !branch.is_empty() {
                out.push_str(&format!("  {C_BRANCH}\u{e0a0} {branch}{R}"));
                if sl_dirty > 0 {
                    out.push_str(&format!(" {C_DIRTY}\u{25cf}{sl_dirty}{R}"));
                }
            }
            if !fields.git_worktree.is_empty() {
                out.push_str(&format!("  {C_WT}(wt:{}){R}", fields.git_worktree));
            }
            if !fields.wt_orig_cwd.is_empty() && fields.wt_orig_cwd != fields.cwd {
                out.push_str(&format!("  {C_DIM}\u{2190} from {}{R}", fields.wt_orig_cwd));
            }
        }
    }

    // ---- lines changed ----
    if SHOW_LINES && (!fields.lines_added.is_empty() || !fields.lines_removed.is_empty()) {
        push_sep(&mut out, &mut printed);
        let added = if fields.lines_added.is_empty() {
            "0"
        } else {
            fields.lines_added.as_str()
        };
        let removed = if fields.lines_removed.is_empty() {
            "0"
        } else {
            fields.lines_removed.as_str()
        };
        out.push_str(&format!("{C_ADD}+{added}{R}/{C_DEL}-{removed}{R}"));
    }

    // ---- agent mode: agy cycle_mode at the right edge ----
    if SHOW_MODE && !fields.mode.is_empty() {
        let low = fields.mode.to_ascii_lowercase();
        let mode_label = if low == "plan" {
            "Plan"
        } else if low == "auto" {
            "Auto"
        } else if matches!(
            low.as_str(),
            "accept-edits" | "accept_edits" | "acceptedits"
        ) || (low.starts_with("accept") && low.ends_with("edits"))
        {
            "Accept Edits"
        } else {
            fields.mode.as_str()
        };
        push_sep(&mut out, &mut printed);
        out.push_str(&format!("{C_MODE}{mode_label}{R}"));
    }

    (out, bg_task)
}
