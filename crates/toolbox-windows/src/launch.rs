use std::borrow::Cow;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use toolbox_core::{AppProfile, LaunchCommand};

pub(crate) const WEZTERM_QUAKE_CLASS_PREFIX: &str = "org.sean2077.sean-toolbox.quake.";

/// The persisted profile remains the user's launch configuration. Instance
/// isolation is applied only to Windows WezTerm Quake requests at runtime.
pub(crate) fn prepare_profile(profile: &AppProfile) -> Result<Cow<'_, AppProfile>, String> {
    if !profile.quake.enabled || !profile.is_windows_wezterm() {
        return Ok(Cow::Borrowed(profile));
    }
    let class = format!(
        "{WEZTERM_QUAKE_CLASS_PREFIX}{}",
        profile.id.to_ascii_lowercase()
    );
    let mut prepared = profile.clone();
    prepared.matcher = format!("class:{class}");
    for command in &mut prepared.launch {
        command.args = wezterm_arguments(&command.args, &class)?;
        // Use the GUI executable next to an explicitly configured CLI path;
        // bare names still use the normal installation/PATH resolver.
        let basename = command.executable.rfind(['/', '\\']).map_or(0, |i| i + 1);
        command
            .executable
            .replace_range(basename.., "wezterm-gui.exe");
    }
    Ok(Cow::Owned(prepared))
}

fn wezterm_arguments(args: &[String], class: &str) -> Result<Vec<String>, String> {
    let invalid = || {
        "WezTerm 下拉模式使用 start 启动终端；请检查启动参数 / WezTerm dropdown requires the start command".to_owned()
    };
    let mut globals = Vec::new();
    let mut start_args = Vec::new();
    let mut cursor = 0;
    // Global options belong before `start`. Preserve user configuration files
    // and unrelated overrides, including their original token boundaries.
    while let Some(arg) = args.get(cursor) {
        match arg.as_str() {
            "start" | "-e" => {
                cursor += 1;
                break;
            }
            "--" => {
                // `wezterm-gui -- <prog>` implies `start`; keep `--` and program args.
                break;
            }
            "--config" | "--config-file" => {
                let value = args.get(cursor + 1).ok_or_else(invalid)?;
                if arg != "--config" || !managed_wezterm_override(value) {
                    globals.extend([arg.clone(), value.clone()]);
                }
                cursor += 2;
            }
            "--skip-config" | "-n" => {
                globals.push(arg.clone());
                cursor += 1;
            }
            _ if arg.starts_with("--config=") => {
                if !managed_wezterm_override(&arg[9..]) {
                    globals.push(arg.clone());
                }
                cursor += 1;
            }
            _ if arg.starts_with("--config-file=") => {
                globals.push(arg.clone());
                cursor += 1;
            }
            _ => return Err(invalid()),
        }
    }
    // Only interpret start options (plus clap global options that WezTerm also
    // accepts after `start`). After `--` or the first program argument, shell
    // arguments (including --class or --new-tab) pass through unchanged.
    while let Some(arg) = args.get(cursor) {
        match arg.as_str() {
            "--class" => {
                args.get(cursor + 1).ok_or_else(invalid)?;
                cursor += 2;
            }
            "--always-new-process" | "--new-tab" => cursor += 1,
            _ if arg.starts_with("--class=") => cursor += 1,
            "--config" | "--config-file" => {
                let value = args.get(cursor + 1).ok_or_else(invalid)?;
                if arg != "--config" || !managed_wezterm_override(value) {
                    globals.extend([arg.clone(), value.clone()]);
                }
                cursor += 2;
            }
            "--skip-config" | "-n" => {
                globals.push(arg.clone());
                cursor += 1;
            }
            _ if arg.starts_with("--config=") => {
                if !managed_wezterm_override(&arg[9..]) {
                    globals.push(arg.clone());
                }
                cursor += 1;
            }
            _ if arg.starts_with("--config-file=") => {
                globals.push(arg.clone());
                cursor += 1;
            }
            "--cwd" | "--position" | "--workspace" | "--domain" => {
                let value = args.get(cursor + 1).ok_or_else(invalid)?;
                start_args.extend([arg.clone(), value.clone()]);
                cursor += 2;
            }
            "--" => {
                start_args.extend_from_slice(&args[cursor..]);
                break;
            }
            _ if !arg.starts_with('-') => {
                start_args.extend_from_slice(&args[cursor..]);
                break;
            }
            _ => {
                start_args.push(arg.clone());
                cursor += 1;
            }
        }
    }
    let mut result = globals;
    result.extend([
        "--config".into(),
        "window_decorations='RESIZE'".into(),
        "--config".into(),
        "adjust_window_size_when_changing_font_size=false".into(),
        "start".into(),
        "--always-new-process".into(),
        "--class".into(),
        class.into(),
    ]);
    result.extend(start_args);
    Ok(result)
}

fn managed_wezterm_override(value: &str) -> bool {
    matches!(
        value.split_once('=').map(|(key, _)| key.trim()),
        Some("window_decorations" | "adjust_window_size_when_changing_font_size")
    )
}

pub(crate) fn expand_path(value: &str) -> String {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(|v| v.to_string_lossy().into_owned());
    expand_path_with(value, home.as_deref(), |key| std::env::var(key).ok())
}

/// Single-pass expansion of leading `~`, `%NAME%`, and `${NAME}` without
/// cascading re-expansion of already substituted values. On Windows,
/// `std::env::var` resolves variable names case-insensitively.
fn expand_path_with(
    value: &str,
    home: Option<&str>,
    lookup: impl Fn(&str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(value.len());
    let rest = if (value == "~" || value.starts_with("~/") || value.starts_with("~\\"))
        && let Some(home) = home
    {
        out.push_str(home);
        &value[1..]
    } else {
        value
    };
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(rel_end) = rest[i + 1..].find('%')
        {
            let key = &rest[i + 1..i + 1 + rel_end];
            if !key.is_empty()
                && !key.contains(['/', '\\', '\0'])
                && let Some(resolved) = lookup(key)
            {
                out.push_str(&resolved);
                i += rel_end + 2;
                continue;
            }
        } else if bytes[i] == b'$'
            && bytes.get(i + 1) == Some(&b'{')
            && let Some(rel_end) = rest[i + 2..].find('}')
        {
            let key = &rest[i + 2..i + 2 + rel_end];
            if !key.is_empty()
                && !key.contains(['{', '$', '/', '\\', '\0'])
                && let Some(resolved) = lookup(key)
            {
                out.push_str(&resolved);
                i += rel_end + 3;
                continue;
            }
        }
        let ch = rest[i..].chars().next().expect("valid UTF-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_blocked_script_extension(executable: &str) -> bool {
    // Strip trailing dots and spaces so Windows path normalization cannot
    // smuggle script extensions like `run.cmd.` past the check.
    let trimmed = executable.trim_end_matches(['.', ' ']);
    let extension = PathBuf::from(trimmed)
        .extension()
        .map(|s| s.to_string_lossy().to_ascii_lowercase());
    matches!(
        extension.as_deref(),
        Some(
            "cmd"
                | "bat"
                | "ps1"
                | "vbs"
                | "vbe"
                | "js"
                | "jse"
                | "wsf"
                | "wsh"
                | "hta"
                | "com"
                | "pif"
                | "msc"
        )
    )
}

#[cfg(any(target_os = "macos", test))]
fn macos_app_bundle(executable: &str) -> Option<&str> {
    let trimmed = executable.trim_end_matches('/');
    let bytes = trimmed.as_bytes();
    (bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".app")).then_some(trimmed)
}

#[cfg(any(windows, test))]
fn resolve_windows_executable_with(
    executable: &str,
    env_lookup: impl Fn(&str) -> Option<PathBuf>,
    path_dirs: &[PathBuf],
) -> Result<String, String> {
    let trimmed = executable.trim().trim_end_matches(['.', ' ']);
    if is_blocked_script_extension(trimmed) {
        return Err(
            "Use an executable and a separate argument array / 请提供可执行文件及独立参数数组"
                .into(),
        );
    }
    let has_separator = trimmed.contains(['/', '\\']) || trimmed.contains(':');
    let ext = PathBuf::from(trimmed)
        .extension()
        .map(|s| s.to_string_lossy().to_ascii_lowercase());
    // Explicit paths on Windows must name an `.exe` so CreateProcess / Rust's
    // Command never implicitly delegates through cmd.exe / PATHEXT.
    if has_separator {
        if ext.as_deref() != Some("exe") {
            return Err(
                "Use an executable (.exe) and a separate argument array / 请提供 .exe 可执行文件及独立参数数组"
                    .into(),
            );
        }
        return Ok(trimmed.to_owned());
    }
    if let Some(ext) = &ext
        && ext != "exe"
    {
        return Err(
            "Use an executable (.exe) and a separate argument array / 请提供 .exe 可执行文件及独立参数数组"
                .into(),
        );
    }
    let exe_name = if ext.is_none() {
        format!("{trimmed}.exe")
    } else {
        trimmed.to_owned()
    };
    let known: &[(&str, &str)] = match exe_name.to_ascii_lowercase().as_str() {
        "code.exe" => &[
            ("LOCALAPPDATA", "Programs\\Microsoft VS Code\\Code.exe"),
            ("ProgramFiles", "Microsoft VS Code\\Code.exe"),
        ],
        "chrome.exe" => &[
            ("ProgramFiles", "Google\\Chrome\\Application\\chrome.exe"),
            (
                "ProgramFiles(x86)",
                "Google\\Chrome\\Application\\chrome.exe",
            ),
            ("LOCALAPPDATA", "Google\\Chrome\\Application\\chrome.exe"),
        ],
        "wezterm-gui.exe" => &[
            ("ProgramFiles", "WezTerm\\wezterm-gui.exe"),
            ("LOCALAPPDATA", "Programs\\WezTerm\\wezterm-gui.exe"),
        ],
        _ => &[],
    };
    for (variable, relative) in known {
        if let Some(base) = env_lookup(variable) {
            let path = base.join(relative);
            if path.is_file() {
                return Ok(path.to_string_lossy().into_owned());
            }
        }
    }
    // Search PATH strictly for the `.exe` binary so a bare name like `code`
    // can never fall through PATHEXT to `code.cmd`.
    for dir in path_dirs {
        let candidate = dir.join(&exe_name);
        if candidate.is_file() {
            return Ok(candidate.to_string_lossy().into_owned());
        }
    }
    Ok(exe_name)
}

#[cfg(windows)]
fn executable_path(executable: &str) -> Result<String, String> {
    let path_dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|value| std::env::split_paths(&value).collect())
        .unwrap_or_default();
    resolve_windows_executable_with(
        executable,
        |var| std::env::var_os(var).map(PathBuf::from),
        &path_dirs,
    )
}

pub(crate) fn spawn(command: &LaunchCommand) -> Result<(), String> {
    if command.executable.trim().is_empty()
        || command.executable.contains('\0')
        || command.args.iter().any(|a| a.contains('\0'))
    {
        return Err("Invalid launch command / 启动命令无效".into());
    }
    let executable = expand_path(&command.executable);
    if is_blocked_script_extension(&executable) {
        return Err(
            "Use an executable and a separate argument array / 请提供可执行文件及独立参数数组"
                .into(),
        );
    }
    #[cfg(windows)]
    let executable = executable_path(&executable)?;
    #[cfg(target_os = "macos")]
    let macos_bundle = macos_app_bundle(&executable).map(str::to_owned);
    #[cfg(target_os = "macos")]
    let mut process = {
        if let Some(bundle) = &macos_bundle {
            // Verify explicit bundle paths before spawning `/usr/bin/open` so
            // missing candidates fail immediately and allow fallback entries.
            if bundle.contains('/') && !std::path::Path::new(bundle).exists() {
                return Err(format!("{bundle}: application bundle not found"));
            }
            let mut p = Command::new("/usr/bin/open");
            p.args(["-a", bundle]);
            if !command.args.is_empty() {
                p.arg("--args");
            }
            p
        } else {
            Command::new(&executable)
        }
    };
    #[cfg(not(target_os = "macos"))]
    let mut process = Command::new(&executable);
    process
        .args(&command.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(cwd) = command
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        process.current_dir(expand_path(cwd));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(0x0000_0008); // DETACHED_PROCESS; GUI apps need no inherited console.
    }
    #[cfg(unix)]
    let reaper = {
        // A sleeping wait thread reaps exactly one child with no periodic
        // wakeups. Its small stack avoids both zombie children and an idle
        // application-monitoring loop. Reserve it before spawning so a thread
        // allocation failure cannot leave a running child without a reaper.
        let (sender, receiver) = std::sync::mpsc::channel::<std::process::Child>();
        std::thread::Builder::new()
            .name("toolbox-reap".into())
            .stack_size(64 * 1024)
            .spawn(move || {
                if let Ok(mut child) = receiver.recv() {
                    let _ = child.wait();
                }
            })
            .map_err(|e| format!("Cannot create child reaper: {e}"))?;
        sender
    };
    #[cfg(target_os = "macos")]
    let mut child = process.spawn().map_err(|e| format!("{executable}: {e}"))?;
    #[cfg(not(target_os = "macos"))]
    let child = process.spawn().map_err(|e| format!("{executable}: {e}"))?;
    #[cfg(target_os = "macos")]
    if macos_bundle.is_some() {
        // `/usr/bin/open` hands off to LaunchServices and exits immediately.
        // Wait briefly for its exit code so non-existent bundles return an
        // error and let the engine try the next launch candidate.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(status)) => {
                    return Err(format!("{executable}: /usr/bin/open exited with {status}"));
                }
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
                _ => {
                    let _ = reaper.send(child);
                    return Ok(());
                }
            }
        }
    }
    #[cfg(unix)]
    let _ = reaper.send(child);
    #[cfg(not(unix))]
    drop(child);
    // After successful spawn any later timeout is ambiguous. The engine must
    // not try a fallback executable or it may create a second instance.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use toolbox_core::Platform;

    #[test]
    fn wezterm_dropdown_uses_a_dedicated_gui_without_mutating_saved_settings() {
        let mut profile = AppProfile::wezterm(Platform::Windows);
        profile.id = "My_Terminal".into();
        profile.launch[0].executable = r"D:\Portable Apps\WezTerm\wezterm.exe".into();
        let saved = profile.clone();
        let prepared = prepare_profile(&profile).unwrap();
        assert_eq!(profile, saved);
        assert_eq!(
            prepared.matcher,
            "class:org.sean2077.sean-toolbox.quake.my_terminal"
        );
        assert_eq!(
            prepared.launch[0].executable,
            r"D:\Portable Apps\WezTerm\wezterm-gui.exe"
        );
        assert_eq!(
            prepared.launch[0].args,
            [
                "--config",
                "window_decorations='RESIZE'",
                "--config",
                "adjust_window_size_when_changing_font_size=false",
                "start",
                "--always-new-process",
                "--class",
                "org.sean2077.sean-toolbox.quake.my_terminal",
            ]
        );
        assert_eq!(
            prepare_profile(&prepared).unwrap().as_ref(),
            prepared.as_ref()
        );
    }

    #[test]
    fn wezterm_preserves_custom_config_working_directory_and_shell_argument_boundaries() {
        let mut profile = AppProfile::wezterm(Platform::Windows);
        profile.launch[0].cwd = Some(r"D:\My Work".into());
        profile.launch[0].args = [
            "--config-file",
            r"D:\My Config\wezterm.lua",
            "--config",
            "font_size=13",
            "--config=window_decorations='NONE'",
            "--config",
            "adjust_window_size_when_changing_font_size=true",
            "start",
            "--class",
            "old-class",
            "--new-tab",
            "--always-new-process",
            "--cwd",
            r"D:\My Work",
            "--workspace=agents",
            "--",
            r"C:\Program Files\Git\bin\bash.exe",
            "-lc",
            "printf '%s' '--class --new-tab $HOME'",
            "--class",
            "shell-option",
        ]
        .map(String::from)
        .into();
        let prepared = prepare_profile(&profile).unwrap();
        assert_eq!(prepared.launch[0].cwd, profile.launch[0].cwd);
        assert_eq!(
            prepared.launch[0].args,
            [
                "--config-file",
                r"D:\My Config\wezterm.lua",
                "--config",
                "font_size=13",
                "--config",
                "window_decorations='RESIZE'",
                "--config",
                "adjust_window_size_when_changing_font_size=false",
                "start",
                "--always-new-process",
                "--class",
                "org.sean2077.sean-toolbox.quake.terminal",
                "--cwd",
                r"D:\My Work",
                "--workspace=agents",
                "--",
                r"C:\Program Files\Git\bin\bash.exe",
                "-lc",
                "printf '%s' '--class --new-tab $HOME'",
                "--class",
                "shell-option",
            ]
        );
    }

    #[test]
    fn wezterm_start_alias_and_program_arguments_are_preserved() {
        for start in ["start", "-e"] {
            let args = [start, "bash", "-lc", "echo hi", "--class=not-a-window"].map(String::from);
            let prepared = wezterm_arguments(&args, "dedicated").unwrap();
            assert_eq!(
                &prepared[8..],
                ["bash", "-lc", "echo hi", "--class=not-a-window"]
            );
        }
        let args = ["--skip-config", "--config-file=custom.lua"].map(String::from);
        let prepared = wezterm_arguments(&args, "dedicated").unwrap();
        assert_eq!(&prepared[..2], args);
        assert_eq!(
            &prepared[6..],
            ["start", "--always-new-process", "--class", "dedicated"]
        );
    }

    #[test]
    fn unsupported_wezterm_commands_and_incomplete_options_fail_before_launch() {
        for args in [
            vec!["cli", "list"],
            vec!["ssh", "host"],
            vec!["connect", "remote"],
            vec!["--config"],
            vec!["--config-file"],
            vec!["start", "--class"],
            vec!["start", "--cwd"],
        ] {
            let mut profile = AppProfile::wezterm(Platform::Windows);
            profile.launch[0].args = args.iter().map(|s| (*s).to_owned()).collect();
            assert!(prepare_profile(&profile).is_err(), "{args:?}");
        }
    }

    #[test]
    fn ordinary_and_other_platform_profiles_keep_their_launch_contract() {
        for platform in [Platform::Windows, Platform::Macos, Platform::Linux] {
            let mut profile = AppProfile::wezterm(platform);
            profile.quake.enabled = platform != Platform::Windows;
            assert!(matches!(
                prepare_profile(&profile).unwrap(),
                Cow::Borrowed(_)
            ));
        }
        let mut profile = AppProfile::wezterm(Platform::Windows);
        profile.launch.push(LaunchCommand {
            executable: "other-terminal.exe".into(),
            args: vec![],
            cwd: None,
        });
        assert!(matches!(
            prepare_profile(&profile).unwrap(),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn wezterm_accepts_global_flags_after_start_and_implicit_double_dash() {
        let args = [
            "start",
            "--config",
            "font_size=14",
            "--config",
            "window_decorations='NONE'",
            "--config-file=custom.lua",
            "--skip-config",
            "--class",
            "ignored",
            "--",
            "pwsh.exe",
            "--class",
            "pass-through",
        ]
        .map(String::from);
        let prepared = wezterm_arguments(&args, "dedicated").unwrap();
        assert_eq!(
            prepared,
            [
                "--config",
                "font_size=14",
                "--config-file=custom.lua",
                "--skip-config",
                "--config",
                "window_decorations='RESIZE'",
                "--config",
                "adjust_window_size_when_changing_font_size=false",
                "start",
                "--always-new-process",
                "--class",
                "dedicated",
                "--",
                "pwsh.exe",
                "--class",
                "pass-through",
            ]
        );

        let implicit = ["--", "pwsh.exe", "-NoLogo"].map(String::from);
        let prepared = wezterm_arguments(&implicit, "dedicated").unwrap();
        assert_eq!(&prepared[8..], ["--", "pwsh.exe", "-NoLogo"]);
    }

    #[test]
    fn expand_path_is_single_pass_and_supports_case_insensitive_lookup() {
        let lookup = |key: &str| match key.to_ascii_lowercase().as_str() {
            "programfiles" => Some(r"C:\Program Files".to_owned()),
            "localappdata" => Some(r"C:\Users\me\%OTHER%".to_owned()),
            "other" => Some("MUST_NOT_EXPAND".to_owned()),
            _ => None,
        };
        assert_eq!(
            expand_path_with(r"%programfiles%\WezTerm\wezterm-gui.exe", None, lookup),
            r"C:\Program Files\WezTerm\wezterm-gui.exe"
        );
        // Expanded values containing `%OTHER%` must never be re-expanded.
        assert_eq!(
            expand_path_with(r"%LOCALAPPDATA%\Code.exe", None, lookup),
            r"C:\Users\me\%OTHER%\Code.exe"
        );
        assert_eq!(
            expand_path_with("~/bin/${ProgramFiles}/app", Some("/home/sean"), lookup),
            r"/home/sean/bin/C:\Program Files/app"
        );
        // Unmatched percent does not break later valid tokens.
        assert_eq!(
            expand_path_with("50%/%programfiles%", None, lookup),
            r"50%/C:\Program Files"
        );
    }

    #[test]
    fn windows_executable_validation_blocks_scripts_and_pathext_bypasses() {
        let dir = std::env::temp_dir().join(format!(
            "sean-toolbox-win-launch-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let bin = dir.join("bin");
        let _ = std::fs::create_dir_all(&bin);
        let cmd_script = bin.join("code.cmd");
        std::fs::write(&cmd_script, b"@echo off").unwrap();
        let real_exe = dir.join("mytool.exe");
        std::fs::write(&real_exe, b"").unwrap();

        for blocked in [
            "run.cmd",
            "run.bat.",
            "run.CMD ",
            "script.ps1",
            "script.vbs",
            "script.wsf",
            "app.hta",
            r"C:\tools\launch.bat",
            r"C:\tools\noext",
        ] {
            assert!(
                resolve_windows_executable_with(blocked, |_| None, &[]).is_err(),
                "{blocked} should be rejected"
            );
        }

        // Bare `"code"` must resolve strictly to `code.exe` (never `bin/code.cmd`).
        let resolved =
            resolve_windows_executable_with("code", |_| None, std::slice::from_ref(&bin)).unwrap();
        assert_eq!(resolved, "code.exe");

        // Bare `"mytool"` finds `mytool.exe` on PATH.
        let found = resolve_windows_executable_with("mytool", |_| None, std::slice::from_ref(&dir))
            .unwrap();
        assert_eq!(PathBuf::from(found), real_exe);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn macos_app_bundle_handles_case_and_trailing_slashes() {
        assert_eq!(
            macos_app_bundle("/Applications/WezTerm.app/"),
            Some("/Applications/WezTerm.app")
        );
        assert_eq!(
            macos_app_bundle("/Applications/Visual Studio Code.APP"),
            Some("/Applications/Visual Studio Code.APP")
        );
        assert_eq!(
            macos_app_bundle("/Applications/工具.app/"),
            Some("/Applications/工具.app")
        );
        // Non-ASCII paths whose byte length minus 4 lands inside a multi-byte
        // UTF-8 character must not panic.
        assert_eq!(macos_app_bundle("中文"), None);
        assert_eq!(macos_app_bundle("a中"), None);
        assert_eq!(macos_app_bundle("/usr/local/bin/wezterm"), None);
    }
}
