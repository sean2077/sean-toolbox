pub mod git;
pub mod payload;
pub mod render;
pub mod util;
pub mod wezterm;

use std::io::{self, Read, Write};
use std::path::Path;

use serde_json::Value;

use crate::git::{run_refresh_worker, spawn_bg_refresh};
use crate::payload::{extract_agy, extract_claude};
use crate::render::render;
use crate::util::{config_dir, unix_now_secs};
use crate::wezterm::{maybe_sync_wezterm_state, sync_wezterm_user_vars};

const MAX_STDIN_BYTES: u64 = 1024 * 1024;

pub fn run_stdin(mode: &str) -> i32 {
    let mut buf = Vec::new();
    let _ = io::stdin().take(MAX_STDIN_BYTES).read_to_end(&mut buf);
    let raw = String::from_utf8_lossy(&buf);

    let parsed: Option<Value> = if !raw.trim().is_empty() {
        serde_json::from_str(&raw).ok()
    } else {
        None
    };

    let (fields, agent_label, disable_session_name) = if mode == "agy" {
        let Some(ref val) = parsed else {
            return 0;
        };
        let Some(f) = extract_agy(val) else {
            return 0;
        };
        let label = std::env::var("SL_AGENT_LABEL")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "agy".to_string());
        (f, label, true)
    } else {
        let f = extract_claude(parsed.as_ref().and_then(Value::as_object));
        let label = std::env::var("SL_AGENT_LABEL")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "CC".to_string());
        let disable_name = std::env::var("SL_DISABLE_SESSION_NAME").as_deref() == Ok("1");
        (f, label, disable_name)
    };

    let cfg_dir = config_dir();
    let (output, bg_task) = render(&fields, &agent_label, disable_session_name, &cfg_dir);
    if !output.is_empty() {
        let mut stdout = io::stdout().lock();
        let _ = stdout.write_all(output.as_bytes());
        let _ = stdout.flush();
    }
    if let Some(task) = bg_task {
        spawn_bg_refresh(&task, unix_now_secs());
    }
    maybe_sync_wezterm_state(mode, &fields, &cfg_dir);
    0
}

pub fn run_cli(args: &[String]) -> i32 {
    if args.len() == 1 && matches!(args[0].as_str(), "--version" | "-V") {
        let _ = writeln!(
            io::stdout(),
            "sean-toolbox-statusline {}",
            env!("CARGO_PKG_VERSION")
        );
        return 0;
    }
    if args.len() == 4 && args[0] == "--refresh-git" {
        return run_refresh_worker(&args[1], Path::new(&args[2]), Path::new(&args[3]));
    }
    if args.len() == 8 && args[0] == "--sync-wezterm" {
        return sync_wezterm_user_vars(
            &args[1],
            Path::new(&args[2]),
            &args[3],
            &args[4],
            &args[5],
            &args[6],
            &args[7],
        );
    }
    let mode = if args.iter().any(|a| a == "--agy") {
        "agy"
    } else {
        "claude"
    };
    run_stdin(mode)
}
