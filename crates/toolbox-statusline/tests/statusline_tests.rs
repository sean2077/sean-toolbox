use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use serde_json::{Value, json};
use tempfile::TempDir;
use toolbox_statusline::git::{CacheRead, read_cache, read_git_head_branch};
use toolbox_statusline::util::{atomic_write, fnv1a_32};

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_sean-toolbox-statusline")
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if next == 'm' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

struct Harness {
    _tmp: TempDir,
    work: PathBuf,
    config: PathBuf,
}

impl Harness {
    fn new() -> Self {
        let tmp = TempDir::new().expect("tempdir");
        let work = tmp.path().to_path_buf();
        let config = work.join("config");
        fs::create_dir_all(&config).expect("mkdir config");
        Self {
            _tmp: tmp,
            work,
            config,
        }
    }

    fn run_bin(
        &self,
        args: &[&str],
        stdin_str: &str,
        extra_env: &[(&str, &str)],
        timeout: Duration,
    ) -> (i32, String, String) {
        let mut cmd = Command::new(bin_path());
        cmd.args(args)
            .current_dir(&self.work)
            .env("CLAUDE_CONFIG_DIR", &self.config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("WEZTERM_PANE")
            .env_remove("WEZTERM_UNIX_SOCKET")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("spawn statusline");
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(stdin_str.as_bytes());
        }
        let deadline = Instant::now() + timeout;
        loop {
            match child.try_wait().expect("try_wait") {
                Some(_) => break,
                None if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("statusline exceeded timeout {timeout:?}");
                }
                None => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        let out = child.wait_with_output().expect("wait_with_output");
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn run_agy(&self, payload: &Value) -> (i32, String, String) {
        self.run_bin(
            &["--agy"],
            &payload.to_string(),
            &[],
            Duration::from_secs(5),
        )
    }

    fn run_claude(&self, payload: &Value) -> (i32, String, String) {
        self.run_bin(&[], &payload.to_string(), &[], Duration::from_secs(5))
    }

    fn wait_for_bg_locks(&self) {
        let cache_dir = self.config.join("state").join("statusline").join("git");
        if !cache_dir.is_dir() {
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let has_lock = fs::read_dir(&cache_dir)
                .ok()
                .map(|rd| {
                    rd.flatten()
                        .any(|e| e.file_name().to_string_lossy().ends_with(".lock"))
                })
                .unwrap_or(false);
            if !has_lock {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn find_python() -> String {
        for cand in ["python3", "python"] {
            if let Some(p) = toolbox_statusline::util::find_in_path(cand) {
                let low = p.to_string_lossy().to_ascii_lowercase();
                if !low.contains("windowsapps") {
                    return p.to_string_lossy().into_owned();
                }
            }
        }
        panic!("python executable not found for fake git/wezterm test driver");
    }

    fn make_fake_git(&self, dir_name: &str, py_body: &str) -> PathBuf {
        let fakebin = self.work.join(dir_name);
        fs::create_dir_all(&fakebin).expect("mkdir fakebin");
        let driver = fakebin.join("_fake_git.py");
        fs::write(&driver, py_body).expect("write fake git driver");
        let py = Self::find_python();
        #[cfg(windows)]
        {
            let wrapper = fakebin.join("git.cmd");
            fs::write(
                &wrapper,
                format!("@echo off\r\n\"{py}\" -S \"{}\" %*\r\n", driver.display()),
            )
            .expect("write git.cmd");
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let wrapper = fakebin.join("git");
            fs::write(
                &wrapper,
                format!(
                    "#!/bin/sh\nexec \"{py}\" -S \"{}\" \"$@\"\n",
                    driver.display()
                ),
            )
            .expect("write git");
            fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).expect("chmod");
        }
        fakebin
    }

    fn make_fake_wezterm(&self, dir_name: &str, log_path: &Path) -> PathBuf {
        let bin_dir = self.work.join(dir_name);
        fs::create_dir_all(&bin_dir).expect("mkdir fake wezterm");
        let driver = bin_dir.join("_fake_wezterm.py");
        let escaped_log = serde_json::to_string(&log_path.to_string_lossy()).expect("json");
        fs::write(
            &driver,
            format!(
                "import json, sys\nwith open({escaped_log}, 'a', encoding='utf-8') as f:\n    f.write(json.dumps(sys.argv[1:]) + '\\n')\n"
            ),
        )
        .expect("write fake wezterm driver");
        let py = Self::find_python();
        #[cfg(windows)]
        {
            let exe = bin_dir.join("wezterm.cmd");
            fs::write(
                &exe,
                format!("@echo off\r\n\"{py}\" -S \"{}\" %*\r\n", driver.display()),
            )
            .expect("write wezterm.cmd");
            exe
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let exe = bin_dir.join("wezterm");
            fs::write(
                &exe,
                format!(
                    "#!/bin/sh\nexec \"{py}\" -S \"{}\" \"$@\"\n",
                    driver.display()
                ),
            )
            .expect("write wezterm");
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).expect("chmod");
            exe
        }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.wait_for_bg_locks();
    }
}

fn prepend_path(dir: &Path) -> String {
    let orig = std::env::var("PATH").unwrap_or_default();
    let sep = if cfg!(windows) { ";" } else { ":" };
    format!("{}{sep}{orig}", dir.display())
}

#[test]
fn object_payload_renders_agy_label_context_and_quota() {
    let h = Harness::new();
    let (rc, out, err) = h.run_agy(&json!({
        "version": "1.5.20",
        "session_id": "session-1",
        "model": {"display_name": "Gemini 4 Neon"},
        "effort": {"level": "xhigh"},
        "workspace": {"current_dir": h.work},
        "context_window": {
            "used_percentage": 42,
            "total_input_tokens": 420000,
            "context_window_size": 1000000
        },
        "quota": {"used_percentage": 7}
    }));
    assert_eq!(rc, 0);
    assert!(err.is_empty());
    let visible = strip_ansi(&out);
    for needle in [
        "agy v1.5.20",
        "Gemini 4 Neon",
        "xhigh",
        "ctx ▪▪▫▫▫ 42%",
        "(420k/1000k)",
        "session-1",
        "[quota 7%]",
    ] {
        assert!(
            visible.contains(needle),
            "missing {needle:?} in {visible:?}"
        );
    }
}

#[test]
fn cycle_mode_renders_at_right_edge() {
    let h = Harness::new();
    let (rc, out, err) = h.run_agy(&json!({
        "version": "1.5.20",
        "conversation_id": "c",
        "model": {"id": "gemini-4-neon-xhigh", "display_name": "Gemini 4 Neon"},
        "workspace": {"current_dir": h.work},
        "context_window": {"used_percentage": 1},
        "cycle_mode": "plan"
    }));
    assert_eq!(rc, 0);
    assert!(err.is_empty());
    let visible = strip_ansi(&out);
    assert!(visible.trim_end().ends_with("Plan"), "got: {visible}");
    assert!(!visible.contains("Neon · Plan"));
    assert!(out.contains("\x1b[1;33mPlan"));

    let (rc2, out2, _) = h.run_agy(&json!({
        "version": "1.5.20",
        "conversation_id": "c",
        "model": "Gemini 4 Neon",
        "workspace": {"current_dir": h.work},
        "context_window": {"used_percentage": 1},
        "cycle_mode": "accept-edits"
    }));
    assert_eq!(rc2, 0);
    assert!(strip_ansi(&out2).trim_end().ends_with("Accept Edits"));
}

#[test]
fn string_numbers_and_numeric_context_window_normalized() {
    let h = Harness::new();
    let (rc, out, _) = h.run_agy(&json!({
        "version": "1.5.20",
        "session_id": "session-2",
        "model": "Gemini 4 Neon",
        "workspace": h.work,
        "context_window": {"used_percentage": "42"}
    }));
    assert_eq!(rc, 0);
    assert!(out.contains("Gemini 4 Neon"));
    assert!(strip_ansi(&out).contains("ctx ▪▪▫▫▫ 42%"));

    let (rc2, out2, _) = h.run_agy(&json!({
        "version": "1.5.20",
        "cwd": h.work,
        "context_window": 1000000,
        "total_input_tokens": 420000,
        "used_percentage": 42
    }));
    assert_eq!(rc2, 0);
    assert!(strip_ansi(&out2).contains("ctx ▪▪▫▫▫ 42%"));
}

#[test]
fn quota_pool_locking_secondary_and_freshly_reset_buckets() {
    let h = Harness::new();
    let quota = json!({
        "3p-weekly": {"remaining_fraction": 0.8635, "reset_time": "2026-12-14T15:10:47Z", "reset_in_seconds": 590000},
        "3p-5h": {"remaining_fraction": 0.7270, "reset_time": "2026-12-07T20:10:47Z", "reset_in_seconds": 7000},
        "gemini-weekly": {"remaining_fraction": 0.5559, "reset_time": "2026-12-12T21:48:02Z", "reset_in_seconds": 440000},
        "gemini-5h": {"remaining_fraction": 0.8724, "reset_time": "2026-12-07T20:21:02Z", "reset_in_seconds": 7500}
    });

    for model in [
        json!({"id": "Orchestrator (Neon)", "display_name": "Orchestrator (Neon)"}),
        json!({"id": "gemini-pro-orchestrator", "display_name": "Orchestrator (Carbon)"}),
        json!(null),
    ] {
        let (rc, out, err) = h.run_agy(&json!({
            "version": "1.5.25",
            "conversation_id": "c",
            "model": model,
            "workspace": {"current_dir": h.work},
            "context_window": {"used_percentage": 1},
            "quota": quota
        }));
        assert_eq!(rc, 0);
        assert!(err.is_empty());
        let visible = strip_ansi(&out);
        assert!(visible.contains("[Gem 5h 87% ↺"), "got: {visible}");
        assert!(visible.contains("· 7d 56% ↺"), "got: {visible}");
        assert!(visible.contains("| 3P 73%/86%]"), "got: {visible}");
    }

    let (rc, out, _) = h.run_agy(&json!({
        "version": "1.5.25",
        "conversation_id": "c",
        "model": {"id": "gemini-pro-orchestrator", "display_name": "Orchestrator (Opus)"},
        "workspace": {"current_dir": h.work},
        "context_window": {"used_percentage": 1},
        "quota": quota
    }));
    assert_eq!(rc, 0);
    let visible = strip_ansi(&out);
    assert!(visible.contains("[3P 5h 73% ↺"), "got: {visible}");
    assert!(visible.contains("| Gem 87%/56%]"), "got: {visible}");

    // Freshly reset 5h must not leak 1970 and must not borrow from 3p.
    let (rc, out, _) = h.run_agy(&json!({
        "version": "1.5.25",
        "conversation_id": "c",
        "model": {"id": "gemini-4-neon-xhigh", "display_name": "Gemini 4 Neon"},
        "quota": {
            "3p-5h": {"remaining_fraction": 0.7270, "reset_time": "2026-12-07T20:10:47Z", "reset_in_seconds": 7000},
            "3p-weekly": {"remaining_fraction": 0.8635, "reset_time": "2026-12-14T15:10:47Z", "reset_in_seconds": 590000},
            "gemini-5h": {"remaining_fraction": 1.0, "reset_time": "1970-01-01T00:00:00Z", "reset_in_seconds": 0},
            "gemini-weekly": {"remaining_fraction": 0.5559, "reset_time": "2026-12-12T21:48:02Z", "reset_in_seconds": 440000}
        }
    }));
    assert_eq!(rc, 0);
    let visible = strip_ansi(&out);
    assert!(
        visible.contains("[Gem 5h 100% · 7d 56% ↺"),
        "got: {visible}"
    );
    assert!(!visible.contains("1970"));

    // Disabled buckets omitted.
    let (rc, out, _) = h.run_agy(&json!({
        "version": "1.5.25",
        "conversation_id": "c",
        "model": {"id": "gemini-4-neon-xhigh", "display_name": "Gemini 4 Neon"},
        "quota": {
            "gemini-5h": {"remaining_fraction": 0.87, "disabled": true, "reset_time": "2026-12-07T20:21:02Z", "reset_in_seconds": 7500},
            "3p-weekly": {"remaining_fraction": 0.86, "disabled": true, "reset_time": "2026-12-14T15:10:47Z", "reset_in_seconds": 590000}
        }
    }));
    assert_eq!(rc, 0);
    assert!(!strip_ansi(&out).contains('['));
}

#[test]
fn context_gauge_colors_and_empty_inputs() {
    let h = Harness::new();
    for (pct, text, color) in [
        (0, "ctx ▫▫▫▫▫ 0%", "\x1b[38;5;117m"),
        (18, "ctx ▪▫▫▫▫ 18%", "\x1b[38;5;117m"),
        (50, "ctx ▪▪▪▫▫ 50%", "\x1b[38;5;117m"),
        (68, "ctx ▪▪▪▫▫ 68%", "\x1b[38;5;215m"),
        (92, "ctx ▪▪▪▪▪ 92%", "\x1b[1;38;5;203m"),
    ] {
        let (rc, out, _) = h.run_agy(&json!({
            "version": "1.5.25",
            "model": {"id": "gemini-4-neon-xhigh", "display_name": "Gemini 4 Neon"},
            "context_window": {"used_percentage": pct}
        }));
        assert_eq!(rc, 0);
        assert!(strip_ansi(&out).contains(text));
        assert!(out.contains(&format!("{color}{pct}%")));
    }

    for invalid in ["", "not json", "[]", "null", "123", "\"text\""] {
        let (rc, out, err) = h.run_bin(&["--agy"], invalid, &[], Duration::from_secs(5));
        assert_eq!(rc, 0);
        assert!(out.is_empty());
        assert!(err.is_empty());
    }
}

#[test]
fn claude_mode_formats_reset_times_and_session_registry() {
    let h = Harness::new();
    let sessions = h.config.join("sessions");
    fs::create_dir_all(&sessions).expect("mkdir sessions");
    fs::write(
        sessions.join("1.json"),
        json!({"pid": 1, "sessionId": "claude-s1", "name": "demo-name"}).to_string(),
    )
    .expect("write session");

    let ts_five = 1_738_425_600_i64;
    let ts_seven = 1_738_857_600_i64;
    let exp_five = DateTime::<Utc>::from_timestamp(ts_five, 0)
        .unwrap()
        .with_timezone(&Local)
        .format("%H:%M")
        .to_string();
    let exp_seven = DateTime::<Utc>::from_timestamp(ts_seven, 0)
        .unwrap()
        .with_timezone(&Local)
        .format("%m-%d %H:%M")
        .to_string();

    let (rc, out, err) = h.run_claude(&json!({
        "version": "2.1.0",
        "session_id": "claude-s1",
        "model": {"display_name": "Opus 4.8 (1M context)"},
        "workspace": {"current_dir": h.work},
        "context_window": {"used_percentage": 1, "total_input_tokens": 1000, "context_window_size": 1000000},
        "rate_limits": {
            "five_hour": {"used_percentage": 0, "resets_at": ts_five},
            "seven_day": {"used_percentage": 25, "resets_at": ts_seven}
        }
    }));
    assert_eq!(rc, 0);
    assert!(err.is_empty());
    let visible = strip_ansi(&out);
    assert!(visible.contains("CC v2.1.0"));
    assert!(visible.contains("Opus 4.8(1M)"));
    assert!(visible.contains("claude-s1 (demo-name)"));
    assert!(
        visible.contains(&format!("[5h 100% ↺{exp_five} · 7d 75% ↺{exp_seven}]")),
        "got: {visible}"
    );

    // agy disables session registry name lookup
    let (rc2, out2, _) = h.run_agy(&json!({
        "version": "1.5.20",
        "session_id": "claude-s1"
    }));
    assert_eq!(rc2, 0);
    assert!(out2.contains("claude-s1"));
    assert!(!out2.contains("demo-name"));
}

#[test]
fn slow_cold_git_fallback_and_double_timeout_head_fallback() {
    let h = Harness::new();
    let repo = h.work.join("slow-repo");
    fs::create_dir_all(&repo).expect("mkdir");
    let fakebin = h.make_fake_git(
        "fakebin-slow",
        concat!(
            "import sys, time\n",
            "if '--untracked-files=no' in sys.argv:\n",
            "    sys.stdout.write('# branch.head slow-main\\n1 .M N... 100644 100644 100644 0 0 tracked.txt\\n')\n",
            "    sys.exit(0)\n",
            "time.sleep(5)\n",
        ),
    );
    let path_env = prepend_path(&fakebin);
    let (rc, out, err) = h.run_bin(
        &["--agy"],
        &json!({"version": "1.5.25", "model": "Gemini", "workspace": {"current_dir": repo}})
            .to_string(),
        &[("PATH", &path_env)],
        Duration::from_secs(4),
    );
    assert_eq!(rc, 0);
    assert!(err.is_empty());
    assert!(out.contains("slow-main"), "got: {out}");
    assert!(out.contains("●1"), "got: {out}");

    // Double timeout -> instant .git/HEAD fallback for normal repo + linked worktree
    let barrier = h.work.join("hang-release");
    let escaped_barrier = serde_json::to_string(&barrier.to_string_lossy()).unwrap();
    let fakebin_hang = h.make_fake_git(
        "fakebin-hang",
        &format!(
            concat!(
                "import os, time\n",
                "barrier = {escaped_barrier}\n",
                "for _ in range(100):\n",
                "    if os.path.exists(barrier):\n",
                "        break\n",
                "    time.sleep(0.05)\n",
                "print('# branch.head bg-updated')\n",
            ),
            escaped_barrier = escaped_barrier,
        ),
    );
    let path_hang = prepend_path(&fakebin_hang);

    let stalled = h.work.join("stalled-repo");
    fs::create_dir_all(stalled.join(".git")).expect("mkdir .git");
    fs::write(stalled.join(".git/HEAD"), "ref: refs/heads/feat/fast\n").expect("write HEAD");

    let wt = h.work.join("stalled-wt");
    let wt_meta = h.work.join("wt-meta");
    fs::create_dir_all(&wt).expect("mkdir wt");
    fs::create_dir_all(&wt_meta).expect("mkdir wt-meta");
    fs::write(wt_meta.join("HEAD"), "ref: refs/heads/wt-branch\n").expect("write wt HEAD");
    fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_meta.display())).expect("write .git");

    for (dir, expected) in [(&stalled, "feat/fast"), (&wt, "wt-branch")] {
        let t0 = Instant::now();
        let (rc, out, err) = h.run_bin(
            &["--agy"],
            &json!({"version": "1.5.30", "model": "Gemini", "workspace": {"current_dir": dir}})
                .to_string(),
            &[("PATH", &path_hang)],
            Duration::from_secs(4),
        );
        assert_eq!(rc, 0);
        assert!(err.is_empty());
        assert!(t0.elapsed() < Duration::from_secs(3));
        assert!(out.contains(expected), "expected {expected} in {out}");
    }
    let _ = fs::write(&barrier, "go\n");
}

#[test]
fn stale_cache_returns_immediately_and_refreshes_in_background() {
    let h = Harness::new();
    let repo = h.work.join("bg-repo");
    fs::create_dir_all(&repo).expect("mkdir");
    let barrier = h.work.join("release");
    let started = h.work.join("started");
    let esc_started = serde_json::to_string(&started.to_string_lossy()).unwrap();
    let esc_barrier = serde_json::to_string(&barrier.to_string_lossy()).unwrap();
    let fakebin = h.make_fake_git(
        "fakebin-bg",
        &format!(
            concat!(
                "import os, sys, time\n",
                "if os.environ.get('STALE_PHASE') == '1':\n",
                "    open({esc_started}, 'w').close()\n",
                "    barrier = {esc_barrier}\n",
                "    for _ in range(100):\n",
                "        if os.path.exists(barrier):\n",
                "            break\n",
                "        time.sleep(0.05)\n",
                "    sys.stdout.write('# branch.head fresh-branch\\n1 .M N... 100644 100644 100644 0 0 a\\n1 .M N... 100644 100644 100644 0 0 b\\n')\n",
                "    sys.exit(0)\n",
                "sys.stdout.write('# branch.head seed-branch\\n')\n",
            ),
            esc_started = esc_started,
            esc_barrier = esc_barrier,
        ),
    );
    let path_env = prepend_path(&fakebin);
    let payload =
        json!({"version": "1.5.25", "model": "Gemini", "workspace": {"current_dir": repo}})
            .to_string();

    let (rc, out, _) = h.run_bin(
        &["--agy"],
        &payload,
        &[("PATH", &path_env)],
        Duration::from_secs(5),
    );
    assert_eq!(rc, 0);
    assert!(out.contains("seed-branch"));

    let key = fnv1a_32(&repo.to_string_lossy().replace('\\', "/"));
    let cache_file = h.config.join("state/statusline/git").join(key);
    fs::write(&cache_file, "v2\t9\t1000\t2\tstale-branch\n").expect("seed stale");

    let t0 = Instant::now();
    let (rc, out, err) = h.run_bin(
        &["--agy"],
        &payload,
        &[("PATH", &path_env), ("STALE_PHASE", "1")],
        Duration::from_secs(3),
    );
    assert_eq!(rc, 0);
    assert!(err.is_empty());
    assert!(t0.elapsed() < Duration::from_secs(2));
    assert!(out.contains("stale-branch"));
    assert!(out.contains("●9"));
    assert!(!barrier.exists());

    fs::write(&barrier, "go\n").expect("release barrier");
    let lock_dir = PathBuf::from(format!("{}.lock", cache_file.display()));
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        if let Ok(text) = fs::read_to_string(&cache_file)
            && text.contains("fresh-branch")
            && !lock_dir.exists()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(started.exists(), "background git refresh never started");
    let final_text = fs::read_to_string(&cache_file).expect("read cache");
    let fields: Vec<&str> = final_text.trim_end().split('\t').collect();
    assert_eq!(fields[0], "v2");
    assert_eq!(fields[1], "2");
    assert_eq!(fields[4], "fresh-branch");
    assert!(!lock_dir.exists());
}

#[test]
fn atomic_cache_write_and_head_reader_are_resilient() {
    let tmp = TempDir::new().expect("tempdir");
    let cache_file = tmp.path().join("12345");
    atomic_write(&cache_file, b"v2\t0\t1797349272\t2\tmain\n");

    let stop = Arc::new(AtomicBool::new(false));
    let stop_w = Arc::clone(&stop);
    let cf_w = cache_file.clone();
    let writer = std::thread::spawn(move || {
        let mut n: u64 = 0;
        while !stop_w.load(Ordering::Relaxed) {
            n += 1;
            let line = format!("v2\t{}\t1797349272\t2\tmain\n", n % 5);
            atomic_write(&cf_w, line.as_bytes());
        }
    });

    let deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < deadline {
        match read_cache(&cache_file) {
            CacheRead::Hit(c) => assert_eq!(c.branch, "main"),
            CacheRead::Locked => {} // transient Windows lock is explicitly non-fatal
            CacheRead::Miss => panic!("observed truncated or missing cache during atomic write"),
        }
    }
    stop.store(true, Ordering::Relaxed);
    writer.join().expect("join");

    // Detached HEAD SHA returns "HEAD"
    let det = tmp.path().join("detached");
    fs::create_dir_all(det.join(".git")).expect("mkdir");
    fs::write(
        det.join(".git/HEAD"),
        "0123456789abcdef0123456789abcdef01234567\n",
    )
    .expect("write");
    assert_eq!(read_git_head_branch(&det.to_string_lossy()), "HEAD");
}

#[test]
fn wezterm_live_model_effort_sync_updates_and_dedups() {
    let h = Harness::new();
    let log_path = h.work.join("wezterm-sync.jsonl");
    let fake_wt = h.make_fake_wezterm("fake-wezterm-bin", &log_path);
    let panes_dir = h.work.join("agent-panes");
    let tabs_dir = h.work.join("wezterm-tabs");
    let sock = "/run/user/1000/wezterm/gui-sock-4242";

    let agy_rec_dir = panes_dir.join("gui-sock-4242");
    fs::create_dir_all(&agy_rec_dir).expect("mkdir");
    fs::write(
        agy_rec_dir.join("7.json"),
        json!({
            "version": 1,
            "harness": "agy",
            "pane_id": "7",
            "wezterm_socket": sock,
            "session_id": "conv-live-1",
            "launch_argv": ["agy", "--dangerously-skip-permissions", "--mode", "auto"],
            "workspace_vars": true
        })
        .to_string(),
    )
    .expect("write pane record");

    let wt_str = fake_wt.to_string_lossy().into_owned();
    let tabs_str = tabs_dir.to_string_lossy().into_owned();
    let panes_str = panes_dir.to_string_lossy().into_owned();
    let base_env = [
        ("WEZTERM_PANE", "7"),
        ("WEZTERM_UNIX_SOCKET", sock),
        ("WEZTERM_TABS_WEZTERM", wt_str.as_str()),
        ("WEZTERM_TABS_STATE_DIR", tabs_str.as_str()),
        ("WEZTERM_TABS_ZSH", "/usr/bin/zsh"),
        ("AGENT_PANES_DIR", panes_str.as_str()),
        ("SL_WEZTERM_SYNC_INLINE", "1"),
    ];

    // Foreign session must NOT publish.
    let (rc, _, _) = h.run_bin(
        &["--agy"],
        &json!({
            "version": "1.6.1",
            "conversation_id": "conv-other",
            "model": {"id": "gemini-4-neon-low", "display_name": "Gemini Neon"},
            "effort": {"level": "low"}
        })
        .to_string(),
        &base_env,
        Duration::from_secs(5),
    );
    assert_eq!(rc, 0);
    assert!(!log_path.exists());

    // Owning agy session publishes once, dedups on repeat.
    let payload_agy = json!({
        "version": "1.6.1",
        "conversation_id": "conv-live-1",
        "model": {"id": "gemini-4-neon-xhigh", "display_name": "Gemini Neon (XHigh)"},
        "effort": {"level": "xhigh"}
    })
    .to_string();
    let (rc1, _, _) = h.run_bin(&["--agy"], &payload_agy, &base_env, Duration::from_secs(5));
    assert_eq!(rc1, 0);
    let (rc2, _, _) = h.run_bin(&["--agy"], &payload_agy, &base_env, Duration::from_secs(5));
    assert_eq!(rc2, 0);

    let log_text = fs::read_to_string(&log_path).expect("read sync log");
    let lines: Vec<Vec<String>> = log_text
        .lines()
        .map(|l| serde_json::from_str(l).expect("parse args"))
        .collect();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains(&"agent.model=Gemini Neon(XHigh)".to_string()));
    assert!(lines[0].contains(&"agent.model_id=gemini-4-neon-xhigh".to_string()));
    assert!(lines[0].contains(&"agent.effort=xhigh".to_string()));
    let restore_arg = lines[0]
        .iter()
        .find(|a| a.starts_with("agent.restore_argv="))
        .expect("restore_argv");
    let restore: Vec<String> =
        serde_json::from_str(restore_arg.strip_prefix("agent.restore_argv=").unwrap()).unwrap();
    assert_eq!(
        restore,
        vec![
            "agy",
            "--dangerously-skip-permissions",
            "--mode",
            "auto",
            "--model",
            "gemini-4-neon-xhigh",
            "--effort",
            "xhigh",
            "--conversation",
            "conv-live-1"
        ]
    );

    // Claude session on pane 8 preserves --settings and updates --model/--effort.
    let claude_rec_dir = tabs_dir.join("sessions").join("gui-sock-4242");
    fs::create_dir_all(&claude_rec_dir).expect("mkdir");
    let settings_file = h.work.join("deepseek.json");
    fs::write(&settings_file, "{}").expect("write settings");
    fs::write(
        claude_rec_dir.join("8.json"),
        json!({
            "version": 1,
            "session_id": "claude-live-9",
            "settings_path": settings_file,
            "launch_argv": ["claude", "--settings", settings_file, "--model", "old-m", "--effort", "low"]
        })
        .to_string(),
    )
    .expect("write claude record");

    let claude_env = [
        ("WEZTERM_PANE", "8"),
        ("WEZTERM_UNIX_SOCKET", sock),
        ("WEZTERM_TABS_WEZTERM", wt_str.as_str()),
        ("WEZTERM_TABS_STATE_DIR", tabs_str.as_str()),
        ("WEZTERM_TABS_ZSH", "/usr/bin/zsh"),
        ("AGENT_PANES_DIR", panes_str.as_str()),
        ("SL_WEZTERM_SYNC_INLINE", "1"),
    ];
    let (rc3, _, _) = h.run_bin(
        &[],
        &json!({
            "version": "2.1.353",
            "session_id": "claude-live-9",
            "model": {"id": "claude-opus-5-5[1m]", "display_name": "Opus 5.5 (1M context)"},
            "effort": {"level": "max"},
            "workspace": {"current_dir": h.work}
        })
        .to_string(),
        &claude_env,
        Duration::from_secs(5),
    );
    assert_eq!(rc3, 0);
    let log_text2 = fs::read_to_string(&log_path).expect("read sync log");
    let lines2: Vec<Vec<String>> = log_text2
        .lines()
        .map(|l| serde_json::from_str(l).expect("parse args"))
        .collect();
    assert_eq!(lines2.len(), 2);
    assert!(lines2[1].contains(&"agent.model=Opus 5.5(1M)".to_string()));
    assert!(lines2[1].contains(&"agent.model_id=claude-opus-5-5[1m]".to_string()));
    assert!(lines2[1].contains(&"agent.effort=max".to_string()));
    let c_restore_arg = lines2[1]
        .iter()
        .find(|a| a.starts_with("agent.restore_argv="))
        .expect("claude restore_argv");
    let c_restore: Vec<String> =
        serde_json::from_str(c_restore_arg.strip_prefix("agent.restore_argv=").unwrap()).unwrap();
    assert_eq!(&c_restore[..3], &["/usr/bin/zsh", "-i", "-c"]);
    assert!(c_restore[3].contains("--settings"));
    assert!(c_restore[3].contains("--model"));
    assert!(c_restore[3].contains("claude-opus-5-5[1m]"));
    assert!(c_restore[3].contains("'max'"));
    assert!(c_restore[3].contains("--resume 'claude-live-9'"));
}

#[test]
fn legacy_v1_git_cache_is_upgraded_to_v2() {
    let h = Harness::new();
    let repo = h.work.join("legacy-repo");
    fs::create_dir_all(&repo).expect("mkdir");
    let fakebin = h.make_fake_git(
        "fakebin-v1",
        "import sys\nsys.stdout.write('# branch.head v2-main\\n')\n",
    );
    let path_env = prepend_path(&fakebin);
    let key = fnv1a_32(&repo.to_string_lossy().replace('\\', "/"));
    let cache_dir = h.config.join("state/statusline/git");
    fs::create_dir_all(&cache_dir).expect("mkdir cache");
    let cache_file = cache_dir.join(key);
    fs::write(&cache_file, "7\t9999999999\tlegacy-branch\n").expect("seed v1");

    let (rc, out, err) = h.run_bin(
        &["--agy"],
        &json!({"version": "1.5.25", "model": "Gemini", "workspace": {"current_dir": repo}})
            .to_string(),
        &[("PATH", &path_env)],
        Duration::from_secs(5),
    );
    assert_eq!(rc, 0);
    assert!(err.is_empty());
    assert!(out.contains("v2-main"));
    assert!(!out.contains("legacy-branch"));
    let updated = fs::read_to_string(&cache_file).expect("read upgraded cache");
    assert!(updated.starts_with("v2\t"), "got: {updated:?}");
}

#[cfg(windows)]
#[test]
fn windows_cmd_c_releases_pipes_immediately_on_bg_refresh() {
    let h = Harness::new();
    let repo = h.work.join("cmd-bg-repo");
    fs::create_dir_all(&repo).expect("mkdir");
    let barrier = h.work.join("cmd-release");
    let esc_barrier = serde_json::to_string(&barrier.to_string_lossy()).unwrap();
    let fakebin = h.make_fake_git(
        "fakebin-cmd",
        &format!(
            concat!(
                "import os, sys, time\n",
                "if os.environ.get('STALE_PHASE') == '1':\n",
                "    barrier = {esc_barrier}\n",
                "    for _ in range(100):\n",
                "        if os.path.exists(barrier):\n",
                "            break\n",
                "        time.sleep(0.05)\n",
                "    sys.stdout.write('# branch.head cmd-fresh\\n')\n",
                "    sys.exit(0)\n",
                "sys.stdout.write('# branch.head cmd-seed\\n')\n",
            ),
            esc_barrier = esc_barrier,
        ),
    );
    let path_env = prepend_path(&fakebin);
    let key = fnv1a_32(&repo.to_string_lossy().replace('\\', "/"));
    let cache_dir = h.config.join("state/statusline/git");
    fs::create_dir_all(&cache_dir).expect("mkdir cache");
    let cache_file = cache_dir.join(key);
    fs::write(&cache_file, "v2\t4\t1000\t2\tcmd-stale\n").expect("seed stale");

    let payload =
        json!({"version": "1.6.4", "model": "Gemini", "workspace": {"current_dir": repo}})
            .to_string();
    let t0 = Instant::now();
    let mut cmd = Command::new("cmd.exe");
    cmd.args(["/c", &format!("{} --agy", bin_path())])
        .current_dir(&h.work)
        .env("CLAUDE_CONFIG_DIR", &h.config)
        .env("PATH", &path_env)
        .env("STALE_PHASE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn cmd /c");
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.as_bytes());
    }
    let out = child.wait_with_output().expect("wait_with_output");
    let elapsed = t0.elapsed();
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("cmd-stale"), "got: {stdout}");
    assert!(stdout.contains("●4"), "got: {stdout}");
    assert!(
        elapsed < Duration::from_secs(2),
        "cmd /c blocked on bg refresh: {elapsed:?}"
    );
    assert!(!barrier.exists());

    fs::write(&barrier, "go\n").expect("release barrier");
    let lock_dir = PathBuf::from(format!("{}.lock", cache_file.display()));
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        if let Ok(text) = fs::read_to_string(&cache_file)
            && text.contains("cmd-fresh")
            && !lock_dir.exists()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        fs::read_to_string(&cache_file)
            .unwrap_or_default()
            .contains("cmd-fresh")
    );
    assert!(!lock_dir.exists());
}

#[test]
fn read_cache_strips_crlf_branch_name() {
    let tmp = TempDir::new().expect("tempdir");
    let cache_file = tmp.path().join("crlf-cache");
    fs::write(&cache_file, b"v2\t3\t1797349272\t5\tfeat/crlf-branch\r\n").expect("write crlf");
    match read_cache(&cache_file) {
        CacheRead::Hit(cached) => {
            assert_eq!(cached.dirty, 3);
            assert_eq!(cached.updated, 1_797_349_272);
            assert_eq!(cached.ttl, 5);
            assert_eq!(cached.branch, "feat/crlf-branch");
        }
        other => panic!("expected CacheRead::Hit, got {other:?}"),
    }
}

#[cfg(windows)]
#[test]
fn windows_sharing_violation_returns_locked_and_skips_sync_git() {
    use std::os::windows::fs::OpenOptionsExt;

    let h = Harness::new();
    let repo = h.work.join("locked-cache-repo");
    fs::create_dir_all(repo.join(".git")).expect("mkdir .git");
    fs::write(repo.join(".git/HEAD"), "ref: refs/heads/head-fallback\n").expect("write HEAD");

    let barrier = h.work.join("locked-bg-release");
    let esc_barrier = serde_json::to_string(&barrier.to_string_lossy()).unwrap();
    let fakebin = h.make_fake_git(
        "fakebin-locked",
        &format!(
            concat!(
                "import os, sys, time\n",
                "barrier = {esc_barrier}\n",
                "for _ in range(100):\n",
                "    if os.path.exists(barrier):\n",
                "        break\n",
                "    time.sleep(0.05)\n",
                "sys.stdout.write('# branch.head slow-git\\n')\n",
            ),
            esc_barrier = esc_barrier,
        ),
    );
    let path_env = prepend_path(&fakebin);

    let key = fnv1a_32(&repo.to_string_lossy().replace('\\', "/"));
    let cache_dir = h.config.join("state/statusline/git");
    fs::create_dir_all(&cache_dir).expect("mkdir cache");
    let cache_file = cache_dir.join(key);
    fs::write(&cache_file, "v2\t0\t1797349272\t5\tcached-branch\n").expect("seed cache");

    // Hold an exclusive handle (dwShareMode = 0) to reproduce ERROR_SHARING_VIOLATION (32).
    let lock_handle = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(&cache_file)
        .expect("open exclusive");

    assert_eq!(read_cache(&cache_file), CacheRead::Locked);

    let t0 = Instant::now();
    let (rc, out, err) = h.run_bin(
        &["--agy"],
        &json!({"version": "1.6.4", "model": "Gemini", "workspace": {"current_dir": repo}})
            .to_string(),
        &[("PATH", &path_env)],
        Duration::from_secs(3),
    );
    let elapsed = t0.elapsed();
    drop(lock_handle);
    let _ = fs::write(&barrier, "go\n");

    assert_eq!(rc, 0);
    assert!(err.is_empty());
    assert!(
        elapsed < Duration::from_secs(1),
        "locked cache fell into slow sync git: {elapsed:?}"
    );
    assert!(out.contains("head-fallback"), "got: {out}");
    assert!(!out.contains("slow-git"), "got: {out}");
}

#[cfg(windows)]
#[test]
fn windows_atomic_write_retries_on_sharing_violation() {
    use std::os::windows::fs::OpenOptionsExt;

    let tmp = TempDir::new().expect("tempdir");
    let dest = tmp.path().join("cache");
    fs::write(&dest, b"old\n").expect("seed");

    let lock_handle = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&dest)
        .expect("open exclusive");

    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(25));
        drop(lock_handle);
    });

    atomic_write(&dest, b"new-content\n");
    releaser.join().expect("join releaser");

    assert_eq!(fs::read_to_string(&dest).expect("read"), "new-content\n");
}

#[cfg(windows)]
#[test]
fn windows_cold_git_does_not_hang_on_grandchild_inheriting_pipes() {
    let h = Harness::new();
    let repo = h.work.join("cold repo with spaces");
    fs::create_dir_all(&repo).expect("mkdir");

    let fakebin = h.make_fake_git(
        "fakebin-grandchild",
        concat!(
            "import subprocess, sys\n",
            "subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(3)'], close_fds=False)\n",
            "sys.stdout.write('# branch.head isolated-main\\n1 .M N... 100644 100644 100644 0 0 dirty.txt\\n')\n",
            "sys.stdout.flush()\n",
        ),
    );
    let path_env = prepend_path(&fakebin);
    let payload =
        json!({"version": "1.6.4", "model": "Gemini", "workspace": {"current_dir": repo}})
            .to_string();

    let t0 = Instant::now();
    let mut cmd = Command::new("cmd.exe");
    cmd.args(["/c", &format!("{} --agy", bin_path())])
        .current_dir(&h.work)
        .env("CLAUDE_CONFIG_DIR", &h.config)
        .env("PATH", &path_env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn cmd /c");
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.as_bytes());
    }
    let out = child.wait_with_output().expect("wait_with_output");
    let elapsed = t0.elapsed();

    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("isolated-main"), "got: {stdout}");
    assert!(stdout.contains("●1"), "got: {stdout}");
    assert!(
        elapsed < Duration::from_secs(2),
        "cold git hung on grandchild inheriting pipes: {elapsed:?}"
    );
}
