use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::payload::{StatusFields, as_str};
use crate::util::{
    atomic_write, command_for_binary, find_in_path, home_dir, is_safe_effort, is_safe_model_id,
    is_safe_session_id, spawn_detached_self,
};

const CLAUDE_VALUE_FLAGS: &[&str] = &[
    "--settings",
    "--effort",
    "--model",
    "--permission-mode",
    "--add-dir",
];
const CLAUDE_BOOL_FLAGS: &[&str] = &["--dangerously-skip-permissions"];
const AGY_VALUE_FLAGS: &[&str] = &[
    "--model",
    "--effort",
    "--mode",
    "--agent",
    "--add-dir",
    "--project",
    "--settings",
];
const AGY_BOOL_FLAGS: &[&str] = &[
    "--dangerously-skip-permissions",
    "--new-project",
    "--sandbox",
    "--remote-agent",
    "--remote-control",
];

fn env_trimmed(name: &str) -> String {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

pub fn sock_instance_key(sock: &str) -> String {
    let raw = sock.trim();
    if raw.is_empty() {
        return String::new();
    }
    let Some(last) = raw.split(['/', '\\']).rfind(|p| !p.is_empty()) else {
        return String::new();
    };
    let base = if cfg!(windows) {
        last.to_ascii_lowercase()
    } else {
        last.to_string()
    };
    let sanitized: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if matches!(sanitized.as_str(), "" | "." | "..") {
        String::new()
    } else {
        sanitized
    }
}

fn agent_panes_root() -> PathBuf {
    let override_dir = env_trimmed("AGENT_PANES_DIR");
    if !override_dir.is_empty() {
        return PathBuf::from(override_dir);
    }
    let home = home_dir();
    #[cfg(windows)]
    {
        let local_app_data = env_trimmed("LOCALAPPDATA");
        if !local_app_data.is_empty() {
            return PathBuf::from(local_app_data).join("agent-panes");
        }
        home.join("AppData").join("Local").join("agent-panes")
    }
    #[cfg(target_os = "macos")]
    {
        home.join("Library").join("Caches").join("agent-panes")
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let runtime_dir = env_trimmed("XDG_RUNTIME_DIR");
        if !runtime_dir.is_empty() {
            return PathBuf::from(runtime_dir).join("agent-panes");
        }
        home.join(".local").join("state").join("agent-panes")
    }
}

fn pane_record_path(mode: &str, config_dir: &Path, sock: &str, pane: &str) -> Option<PathBuf> {
    if mode == "agy" {
        let key = sock_instance_key(sock);
        if key.is_empty() {
            return None;
        }
        return Some(agent_panes_root().join(key).join(format!("{pane}.json")));
    }
    let base = sock.trim().split(['/', '\\']).next_back().unwrap_or("");
    if base.is_empty() {
        return None;
    }
    let state_override = env_trimmed("WEZTERM_TABS_STATE_DIR");
    let state_dir = if !state_override.is_empty() {
        PathBuf::from(state_override)
    } else {
        config_dir.join("state").join("wezterm-tabs")
    };
    Some(
        state_dir
            .join("sessions")
            .join(base)
            .join(format!("{pane}.json")),
    )
}

fn read_json_dict(path: &Path) -> Option<Map<String, Value>> {
    let bytes = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let parsed: Value = serde_json::from_str(&text).ok()?;
    parsed.as_object().cloned()
}

fn shquote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

fn resolve_zsh_for_restore() -> String {
    let override_zsh = env_trimmed("WEZTERM_TABS_ZSH");
    if !override_zsh.is_empty() {
        return override_zsh;
    }
    #[cfg(windows)]
    {
        let home = home_dir();
        let pf = env_trimmed("ProgramFiles");
        let pf = if pf.is_empty() {
            PathBuf::from("C:/Program Files")
        } else {
            PathBuf::from(pf)
        };
        let la = env_trimmed("LOCALAPPDATA");
        let la = if la.is_empty() {
            home.join("AppData").join("Local")
        } else {
            PathBuf::from(la)
        };
        let candidates = [
            pf.join("Git").join("usr").join("bin").join("zsh.exe"),
            la.join("Programs")
                .join("Git")
                .join("usr")
                .join("bin")
                .join("zsh.exe"),
            home.join("scoop")
                .join("apps")
                .join("git")
                .join("current")
                .join("usr")
                .join("bin")
                .join("zsh.exe"),
        ];
        for candidate in candidates {
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
        }
        find_in_path("zsh.exe")
            .or_else(|| find_in_path("zsh"))
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        if let Some(found) = find_in_path("zsh") {
            return found.to_string_lossy().into_owned();
        }
        for candidate in [
            "/usr/bin/zsh",
            "/bin/zsh",
            "/opt/homebrew/bin/zsh",
            "/usr/local/bin/zsh",
        ] {
            if Path::new(candidate).is_file() {
                return candidate.to_string();
            }
        }
        String::new()
    }
}

fn resolve_wezterm_for_sync() -> Option<PathBuf> {
    let override_bin = env_trimmed("WEZTERM_TABS_WEZTERM");
    if !override_bin.is_empty() {
        return Some(PathBuf::from(override_bin));
    }
    let name = if cfg!(windows) {
        "wezterm.exe"
    } else {
        "wezterm"
    };
    let mut exe_dir = env_trimmed("WEZTERM_EXECUTABLE_DIR");
    if exe_dir.is_empty() {
        let exe = env_trimmed("WEZTERM_EXECUTABLE");
        if !exe.is_empty()
            && let Some(parent) = Path::new(&exe).parent()
        {
            exe_dir = parent.to_string_lossy().into_owned();
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if !exe_dir.is_empty() {
        candidates.push(PathBuf::from(&exe_dir).join(name));
    }
    let home = home_dir();
    #[cfg(windows)]
    {
        candidates.push(
            home.join(".local")
                .join("opt")
                .join("wezterm")
                .join("wezterm.exe"),
        );
        let la = env_trimmed("LOCALAPPDATA");
        if !la.is_empty() {
            candidates.push(
                PathBuf::from(la)
                    .join("Programs")
                    .join("WezTerm")
                    .join("wezterm.exe"),
            );
        }
    }
    #[cfg(not(windows))]
    {
        candidates.push(home.join(".local").join("bin").join("wezterm"));
        #[cfg(target_os = "macos")]
        candidates.push(PathBuf::from(
            "/Applications/WezTerm.app/Contents/MacOS/wezterm",
        ));
    }
    for candidate in candidates {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    find_in_path(name)
}

fn extract_launch_argv(record: Option<&Map<String, Value>>) -> Vec<String> {
    let Some(arr) = record
        .and_then(|r| r.get("launch_argv"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|x| x.as_str().filter(|s| !s.is_empty()).map(str::to_string))
        .collect()
}

pub fn build_claude_restore_argv_live(
    session_id: &str,
    record: Option<&Map<String, Value>>,
    model_id: &str,
    effort: &str,
) -> Option<Vec<String>> {
    let zsh = resolve_zsh_for_restore();
    if zsh.is_empty() {
        return None;
    }

    let mut source = extract_launch_argv(record);
    if source.is_empty() {
        source.push("claude".to_string());
        if let Some(rec) = record {
            let sp = as_str(rec.get("settings_path"));
            if !sp.is_empty() && Path::new(&sp).is_file() {
                source.push("--settings".to_string());
                source.push(sp);
            }
            let old_m = as_str(rec.get("model"));
            if !old_m.is_empty() {
                source.push("--model".to_string());
                source.push(old_m);
            }
            let old_e = as_str(rec.get("effort"));
            if !old_e.is_empty() {
                source.push("--effort".to_string());
                source.push(old_e);
            }
        }
    }

    let mut kept: Vec<String> = vec![
        source
            .first()
            .cloned()
            .unwrap_or_else(|| "claude".to_string()),
    ];
    let mut permission_flag = false;
    let mut i = 1;
    while i < source.len() {
        let arg = &source[i];
        let (flag, has_eq) = match arg.find('=') {
            Some(pos) => (&arg[..pos], true),
            None => (arg.as_str(), false),
        };
        if matches!(flag, "--model" | "--effort") {
            if !has_eq && i + 1 < source.len() && !source[i + 1].starts_with('-') {
                i += 1;
            }
            i += 1;
            continue;
        }
        if CLAUDE_VALUE_FLAGS.contains(&flag) {
            if has_eq {
                kept.push(arg.clone());
                if flag == "--permission-mode" {
                    permission_flag = true;
                }
            } else if i + 1 < source.len() && !source[i + 1].starts_with('-') {
                kept.push(arg.clone());
                kept.push(source[i + 1].clone());
                if flag == "--permission-mode" {
                    permission_flag = true;
                }
                i += 1;
            }
        } else if CLAUDE_BOOL_FLAGS.contains(&flag) {
            kept.push(arg.clone());
            permission_flag = true;
        }
        i += 1;
    }

    let mut eff_clean = if is_safe_effort(effort) {
        effort.to_ascii_lowercase()
    } else {
        String::new()
    };
    let mut mid_clean = if is_safe_model_id(model_id) {
        model_id.to_string()
    } else {
        String::new()
    };
    if mid_clean.is_empty()
        && let Some(rec) = record
    {
        let old_m = as_str(rec.get("model"));
        if is_safe_model_id(&old_m) {
            mid_clean = old_m;
        }
    }
    if eff_clean.is_empty()
        && let Some(rec) = record
    {
        let old_e = as_str(rec.get("effort"));
        if is_safe_effort(&old_e) {
            eff_clean = old_e.to_ascii_lowercase();
        }
    }

    if !mid_clean.is_empty() {
        kept.push("--model".to_string());
        kept.push(mid_clean);
    }
    if !eff_clean.is_empty() {
        kept.push("--effort".to_string());
        kept.push(eff_clean);
    }

    let mut parts: Vec<String> = Vec::new();
    if kept[0] == "claude" && !permission_flag {
        parts.push("claude".to_string());
    } else {
        parts.push(shquote(&kept[0]));
    }
    for item in &kept[1..] {
        parts.push(shquote(item));
    }
    parts.push("--resume".to_string());
    parts.push(shquote(session_id));
    let inner = format!("{}; exec zsh -i", parts.join(" "));
    Some(vec![zsh, "-i".to_string(), "-c".to_string(), inner])
}

pub fn build_agy_restore_argv_live(
    session_id: &str,
    record: Option<&Map<String, Value>>,
    model_id: &str,
    effort: &str,
) -> Vec<String> {
    let mut source = extract_launch_argv(record);
    if source.is_empty() {
        source.push("agy".to_string());
    }
    let mut out = vec!["agy".to_string()];
    let mut i = 1;
    while i < source.len() {
        let arg = &source[i];
        let (flag, has_eq) = match arg.find('=') {
            Some(pos) => (&arg[..pos], true),
            None => (arg.as_str(), false),
        };
        if matches!(
            flag,
            "--model" | "--effort" | "--conversation" | "--resume" | "-r"
        ) {
            if !has_eq && i + 1 < source.len() && !source[i + 1].starts_with('-') {
                i += 1;
            }
            i += 1;
            continue;
        }
        if matches!(flag, "--continue" | "-c")
            || (arg.starts_with("-r")
                && arg.len() > 2
                && !arg[2..].starts_with(char::is_whitespace))
        {
            i += 1;
            continue;
        }
        if AGY_BOOL_FLAGS.contains(&flag) {
            out.push(arg.clone());
        } else if AGY_VALUE_FLAGS.contains(&flag) {
            if has_eq {
                out.push(arg.clone());
            } else if i + 1 < source.len() {
                out.push(arg.clone());
                out.push(source[i + 1].clone());
                i += 1;
            }
        }
        i += 1;
    }

    if is_safe_model_id(model_id) {
        out.push("--model".to_string());
        out.push(model_id.to_string());
    }
    if is_safe_effort(effort) {
        out.push("--effort".to_string());
        out.push(effort.to_ascii_lowercase());
    }
    out.push("--conversation".to_string());
    out.push(session_id.to_string());
    out
}

pub fn sync_wezterm_user_vars(
    mode: &str,
    config_dir: &Path,
    pane: &str,
    session_id: &str,
    model_display: &str,
    model_id: &str,
    effort: &str,
) -> i32 {
    let sock = env_trimmed("WEZTERM_UNIX_SOCKET");
    if sock.is_empty()
        || pane.is_empty()
        || !pane.bytes().all(|b| b.is_ascii_digit())
        || !is_safe_session_id(session_id)
    {
        return 0;
    }

    let record = pane_record_path(mode, config_dir, &sock, pane)
        .as_deref()
        .and_then(read_json_dict);
    let allow_unreg = std::env::var("SL_WEZTERM_SYNC_ALLOW_UNREGISTERED").as_deref() == Ok("1");
    match &record {
        None if !allow_unreg => return 0,
        Some(rec) if as_str(rec.get("session_id")) != session_id => return 0,
        _ => {}
    }

    let Some(binary) = resolve_wezterm_for_sync() else {
        return 0;
    };

    let mut cli_args = vec![
        "cli".to_string(),
        "--no-auto-start".to_string(),
        "set-user-var".to_string(),
        "--pane-id".to_string(),
        pane.to_string(),
    ];
    let disp = model_display.trim();
    if !disp.is_empty() && !disp.eq_ignore_ascii_case("unknown") {
        cli_args.push("--var".to_string());
        cli_args.push(format!("agent.model={disp}"));
    }
    if is_safe_model_id(model_id) {
        cli_args.push("--var".to_string());
        cli_args.push(format!("agent.model_id={model_id}"));
    }
    let eff_clean = if is_safe_effort(effort) {
        effort.to_ascii_lowercase()
    } else {
        String::new()
    };
    if !eff_clean.is_empty() {
        cli_args.push("--var".to_string());
        cli_args.push(format!("agent.effort={eff_clean}"));
    } else {
        cli_args.push("--unset".to_string());
        cli_args.push("agent.effort".to_string());
    }

    let restore_argv = if mode == "agy" {
        Some(build_agy_restore_argv_live(
            session_id,
            record.as_ref(),
            model_id,
            &eff_clean,
        ))
    } else {
        build_claude_restore_argv_live(session_id, record.as_ref(), model_id, &eff_clean)
    };
    if let Some(argv) = restore_argv
        && let Ok(encoded) = serde_json::to_string(&argv)
    {
        cli_args.push("--var".to_string());
        cli_args.push(format!("agent.restore_argv={encoded}"));
    }

    let mut cmd = command_for_binary(&binary, &cli_args);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    if let Ok(mut child) = cmd.spawn() {
        let deadline = Instant::now() + Duration::from_millis(1500);
        loop {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => break,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }
    0
}

pub fn maybe_sync_wezterm_state(mode: &str, fields: &StatusFields, config_dir: &Path) {
    if std::env::var("SL_DISABLE_WEZTERM_SYNC").as_deref() == Ok("1") {
        return;
    }
    let pane = env_trimmed("WEZTERM_PANE");
    let sock = env_trimmed("WEZTERM_UNIX_SOCKET");
    let session_id = fields.session_id.trim();
    if pane.is_empty()
        || !pane.bytes().all(|b| b.is_ascii_digit())
        || sock.is_empty()
        || !is_safe_session_id(session_id)
    {
        return;
    }

    let record = pane_record_path(mode, config_dir, &sock, &pane)
        .as_deref()
        .and_then(read_json_dict);
    let allow_unreg = std::env::var("SL_WEZTERM_SYNC_ALLOW_UNREGISTERED").as_deref() == Ok("1");
    match &record {
        None if !allow_unreg => return,
        Some(rec) if as_str(rec.get("session_id")) != session_id => return,
        _ => {}
    }

    let mut model_display = fields
        .model
        .replacen(" (", "(", 1)
        .replacen(" context)", ")", 1)
        .trim()
        .to_string();
    if model_display.eq_ignore_ascii_case("unknown") {
        model_display.clear();
    }
    let model_id = fields.model_id.trim().to_string();
    let effort = fields.effort.trim().to_ascii_lowercase();
    if model_display.is_empty() && model_id.is_empty() && effort.is_empty() {
        return;
    }

    let sock_key = sock_instance_key(&sock);
    if sock_key.is_empty() {
        return;
    }
    let cache_path = config_dir
        .join("state")
        .join("statusline")
        .join("wezterm-vars")
        .join(format!("{sock_key}-{pane}.json"));

    let desired = json!({
        "mode": mode,
        "session_id": session_id,
        "model": model_display,
        "model_id": model_id,
        "effort": effort,
    });
    if let Some(cached) = read_json_dict(&cache_path)
        && Value::Object(cached) == desired
    {
        return;
    }
    if let Ok(encoded) = serde_json::to_vec(&desired) {
        atomic_write(&cache_path, &encoded);
    }

    if std::env::var("SL_WEZTERM_SYNC_INLINE").as_deref() == Ok("1") {
        let _ = sync_wezterm_user_vars(
            mode,
            config_dir,
            &pane,
            session_id,
            &model_display,
            &model_id,
            &effort,
        );
        return;
    }

    let args = vec![
        "--sync-wezterm".to_string(),
        mode.to_string(),
        config_dir.to_string_lossy().into_owned(),
        pane,
        session_id.to_string(),
        model_display,
        model_id,
        effort,
    ];
    let _ = spawn_detached_self(&args, None);
}
