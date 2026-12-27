use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(not(windows))]
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn unix_now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

pub fn home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(p) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            return PathBuf::from(p);
        }
        if let Some(p) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(p);
        }
        if let (Some(drive), Some(path)) =
            (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH"))
        {
            let mut combined = drive;
            combined.push(path);
            if !combined.is_empty() {
                return PathBuf::from(combined);
            }
        }
        PathBuf::from(".")
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

pub fn normalize_fs_path(path: &str) -> String {
    #[cfg(windows)]
    {
        let bytes = path.as_bytes();
        if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b'/'
        {
            let drive = (bytes[1] as char).to_ascii_uppercase();
            return format!("{drive}:/{}", &path[3..]);
        }
    }
    path.to_string()
}

pub fn config_dir() -> PathBuf {
    if let Ok(raw) = std::env::var("CLAUDE_CONFIG_DIR")
        && !raw.is_empty()
    {
        return PathBuf::from(normalize_fs_path(&raw));
    }
    home_dir().join(".claude")
}

pub fn fnv1a_32(text: &str) -> String {
    let mut h: u32 = 2_166_136_261;
    for b in text.as_bytes() {
        h ^= u32::from(*b);
        h = h.wrapping_mul(16_777_619);
    }
    h.to_string()
}

/// Match Python 3's `round(float(val))` (round half to even) for numeric strings.
pub fn round_int(val: &str) -> i64 {
    match val.trim().parse::<f64>() {
        Ok(f) if f.is_finite() => f.round_ties_even() as i64,
        _ => 0,
    }
}

pub fn humanize_tokens(raw: &str) -> String {
    let head = raw.split('.').next().unwrap_or("");
    if head.is_empty() || !head.bytes().all(|b| b.is_ascii_digit()) {
        return String::new();
    }
    let Ok(n) = head.parse::<u64>() else {
        return String::new();
    };
    if n >= 1000 {
        format!("{}k", (n + 500) / 1000)
    } else {
        n.to_string()
    }
}

pub fn is_safe_session_id(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub fn is_safe_model_id(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'[' | b']' | b'-')
        })
}

pub fn is_safe_effort(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "none" | "low" | "medium" | "high" | "xhigh" | "max"
    )
}

pub fn is_hex_sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_transient_lock_error(err: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        // Windows sharing/lock/AV-scan errors map to ErrorKind::Uncategorized
        // in std::io rather than ErrorKind::PermissionDenied:
        //   5    = ERROR_ACCESS_DENIED
        //   32   = ERROR_SHARING_VIOLATION
        //   33   = ERROR_LOCK_VIOLATION
        //   1224 = ERROR_USER_MAPPED_FILE
        err.kind() == ErrorKind::PermissionDenied
            || matches!(err.raw_os_error(), Some(5 | 32 | 33 | 1224))
    }
    #[cfg(not(windows))]
    {
        err.kind() == ErrorKind::PermissionDenied
    }
}

pub fn atomic_write(dest: &Path, content: &[u8]) {
    let Some(parent) = dest.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let base = dest.file_name().and_then(OsStr::to_str).unwrap_or("cache");
    let tmp = parent.join(format!(
        ".{base}.tmp.{}.{}",
        std::process::id(),
        unix_now_nanos()
    ));

    if fs::write(&tmp, content).is_err() {
        let _ = fs::remove_file(&tmp);
        return;
    }

    let mut replaced = false;
    for attempt in 0..5 {
        match fs::rename(&tmp, dest) {
            Ok(()) => {
                replaced = true;
                break;
            }
            Err(err) if cfg!(windows) && is_transient_lock_error(&err) && attempt < 4 => {
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => break,
        }
    }

    if !replaced {
        let _ = fs::remove_file(&tmp);
    }
}

pub fn rm_tree_quiet(path: &Path) {
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let _ = fs::remove_file(entry.path());
        }
    }
    let _ = fs::remove_dir(path);
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    #[cfg(windows)]
    {
        let has_ext = Path::new(name).extension().is_some();
        let exts: Vec<String> = if has_ext {
            vec![String::new()]
        } else {
            let raw =
                std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
            raw.split(';')
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .collect()
        };
        for dir in std::env::split_paths(&path_var) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            for ext in &exts {
                let candidate = if ext.is_empty() {
                    dir.join(name)
                } else {
                    dir.join(format!("{name}{ext}"))
                };
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        for dir in std::env::split_paths(&path_var) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let candidate = dir.join(name);
            if let Ok(meta) = fs::metadata(&candidate)
                && meta.is_file()
                && (meta.permissions().mode() & 0o111 != 0)
            {
                return Some(candidate);
            }
        }
        None
    }
}

/// Build a `Command` that executes `binary` with `args`, routing Windows `.cmd`/`.bat`
/// scripts explicitly through `cmd.exe /d /c`.
pub fn command_for_binary(binary: &Path, args: &[String]) -> Command {
    #[cfg(windows)]
    {
        let is_batch = binary
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
        if is_batch {
            let mut cmd = Command::new("cmd.exe");
            cmd.arg("/d").arg("/c").arg(binary).args(args);
            return cmd;
        }
    }
    let mut cmd = Command::new(binary);
    cmd.args(args);
    cmd
}

#[cfg(windows)]
pub(crate) fn quote_win32_arg(arg: &str) -> String {
    if !arg.is_empty()
        && !arg
            .bytes()
            .any(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\x0b' | b'"'))
    {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

#[cfg(windows)]
pub(crate) fn to_wide_null(s: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Spawn the current executable detached with zero inherited handles so parent
/// stdout/stderr pipes close immediately and no console window appears on Windows.
pub fn spawn_detached_self(args: &[String], cwd: Option<&Path>) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };

    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::Threading::{
                CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CreateProcessW, PROCESS_INFORMATION,
                STARTUPINFOW,
            },
        };

        // Call CreateProcessW directly with bInheritHandles = FALSE (0) instead of
        // std::process::Command: Rust's Command always passes bInheritHandles = TRUE,
        // which leaks the parent's inheritable stdout/stderr pipe handles into the
        // detached child and forces hosts (e.g. agy's Go exec.Cmd) to wait until the
        // background worker exits.
        //
        // CREATE_NO_WINDOW (without the mutually exclusive DETACHED_PROCESS) gives
        // the worker an invisible console so grandchildren never pop up a visible
        // Windows Terminal window.
        let app_w = to_wide_null(exe.as_os_str());
        let mut cmdline = quote_win32_arg(&exe.to_string_lossy());
        for a in args {
            cmdline.push(' ');
            cmdline.push_str(&quote_win32_arg(a));
        }
        let mut cmdline_w = to_wide_null(OsStr::new(&cmdline));
        let cwd_w = cwd
            .filter(|d| d.is_dir())
            .map(|d| to_wide_null(d.as_os_str()));

        let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

        let ok = unsafe {
            CreateProcessW(
                app_w.as_ptr(),
                cmdline_w.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0, // bInheritHandles = FALSE
                CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP,
                std::ptr::null(),
                cwd_w.as_ref().map_or(std::ptr::null(), Vec::as_ptr),
                &si,
                &mut pi,
            )
        };
        if ok != 0 {
            unsafe {
                if !pi.hThread.is_null() {
                    CloseHandle(pi.hThread);
                }
                if !pi.hProcess.is_null() {
                    CloseHandle(pi.hProcess);
                }
            }
            return true;
        }
        false
    }

    #[cfg(not(windows))]
    {
        let mut cmd = Command::new(exe);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(dir) = cwd
            && dir.is_dir()
        {
            cmd.current_dir(dir);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        cmd.spawn().is_ok()
    }
}
