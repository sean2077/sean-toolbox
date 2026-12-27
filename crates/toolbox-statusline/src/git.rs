#[cfg(windows)]
use std::ffi::OsStr;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

#[cfg(not(windows))]
use crate::util::command_for_binary;
use crate::util::{
    atomic_write, find_in_path, fnv1a_32, is_hex_sha, is_transient_lock_error, normalize_fs_path,
    rm_tree_quiet, spawn_detached_self, unix_now_secs,
};
#[cfg(windows)]
use crate::util::{quote_win32_arg, to_wide_null};

#[cfg(windows)]
pub const GIT_CACHE_SECS: i64 = 5;
#[cfg(not(windows))]
pub const GIT_CACHE_SECS: i64 = 2;

pub const GIT_MAX_CACHE_SECS: i64 = 30;
pub const GIT_SYNC_TIMEOUT_MS: u64 = 800;
pub const GIT_SYNC_FALLBACK_MS: u64 = 500;
pub const GIT_BG_TIMEOUT_MS: u64 = 15_000;
pub const GIT_BG_FALLBACK_MS: u64 = 2_000;
pub const GIT_LOCK_STALE_SECS: i64 = 30;
const POST_KILL_WAIT_MS: u64 = 150;
const PIPE_DRAIN_TIMEOUT_MS: u64 = 150;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedGit {
    pub dirty: u64,
    pub updated: i64,
    pub ttl: i64,
    pub branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheRead {
    Hit(CachedGit),
    /// The cache file exists on disk, but could not be read due to transient
    /// sharing/AV locking (e.g. ERROR_SHARING_VIOLATION / PermissionDenied on
    /// Windows). Callers must NOT drop into a slow synchronous `git status`.
    Locked,
    Miss,
}

#[derive(Debug, Clone)]
pub struct BgRefreshTask {
    pub cwd_fwd: String,
    pub cache_path: PathBuf,
}

/// Resolve the current git branch directly from `.git/HEAD` in <1ms without
/// spawning any subprocess. Supports linked worktrees via `gitdir:` files.
pub fn read_git_head_branch(cwd: &str) -> String {
    let norm = normalize_fs_path(cwd);
    let mut cur = PathBuf::from(&norm);
    if !cur.is_dir() {
        return String::new();
    }

    let mut head_file: Option<PathBuf> = None;
    loop {
        let dot_git = cur.join(".git");
        if dot_git.is_dir() {
            let cand = dot_git.join("HEAD");
            if cand.is_file() {
                head_file = Some(cand);
                break;
            }
        } else if dot_git.is_file() {
            let Ok(text) = fs::read_to_string(&dot_git) else {
                return String::new();
            };
            let first = text.lines().next().unwrap_or("").trim();
            if let Some(rest) = first.strip_prefix("gitdir:") {
                let raw_dir = normalize_fs_path(rest.trim());
                let raw_path = PathBuf::from(&raw_dir);
                let gd = if raw_path.is_absolute() {
                    raw_path
                } else {
                    cur.join(raw_path)
                };
                let cand = gd.join("HEAD");
                if cand.is_file() {
                    head_file = Some(cand);
                    break;
                }
            }
        }
        if !cur.pop() {
            break;
        }
    }

    let Some(hf) = head_file else {
        return String::new();
    };
    let Ok(bytes) = fs::read(&hf) else {
        return String::new();
    };
    let head = String::from_utf8_lossy(&bytes);
    let head = head.trim();
    if let Some(branch) = head.strip_prefix("ref: refs/heads/") {
        return branch.to_string();
    }
    if let Some(other_ref) = head.strip_prefix("ref: ") {
        return other_ref.to_string();
    }
    if is_hex_sha(head) {
        return "HEAD".to_string();
    }
    String::new()
}

#[cfg(windows)]
struct OwnedWinHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl OwnedWinHandle {
    fn is_valid(&self) -> bool {
        !self.0.is_null() && self.0 != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE
    }

    fn into_raw(self) -> windows_sys::Win32::Foundation::HANDLE {
        let raw = self.0;
        std::mem::forget(self);
        raw
    }
}

#[cfg(windows)]
impl Drop for OwnedWinHandle {
    fn drop(&mut self) {
        if self.is_valid() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
struct ProcThreadAttrListGuard(windows_sys::Win32::System::Threading::LPPROC_THREAD_ATTRIBUTE_LIST);

#[cfg(windows)]
impl Drop for ProcThreadAttrListGuard {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Threading::DeleteProcThreadAttributeList(self.0);
        }
    }
}

#[cfg(windows)]
struct WinJob(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl WinJob {
    fn attach_handle(process: windows_sys::Win32::Foundation::HANDLE) -> Option<Self> {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            },
        };
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let _ = SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
            );
            if AssignProcessToJobObject(handle, process) == 0 {
                CloseHandle(handle);
                return None;
            }
            Some(Self(handle))
        }
    }

    fn terminate(&self) {
        unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0, 1);
        }
    }
}

#[cfg(windows)]
impl Drop for WinJob {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

fn spawn_pipe_reader<R: Read + Send + 'static>(
    mut pipe: R,
) -> (Arc<Mutex<Vec<u8>>>, mpsc::Receiver<()>) {
    let shared = Arc::new(Mutex::new(Vec::new()));
    let buf_ref = Arc::clone(&shared);
    let (tx, rx) = mpsc::sync_channel::<()>(1);
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if let Ok(mut guard) = buf_ref.lock() {
                        guard.extend_from_slice(&chunk[..n]);
                    }
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let _ = tx.send(());
    });
    (shared, rx)
}

fn collect_pipe_output(shared: &Arc<Mutex<Vec<u8>>>, rx: &mpsc::Receiver<()>) -> Vec<u8> {
    let _ = rx.recv_timeout(Duration::from_millis(PIPE_DRAIN_TIMEOUT_MS));
    shared.lock().map(|g| g.clone()).unwrap_or_default()
}

fn parse_git_status_output(raw_out: &[u8]) -> (String, u64) {
    let text = String::from_utf8_lossy(raw_out);
    let mut branch = String::new();
    let mut dirty: u64 = 0;
    for line in text.lines() {
        if let Some(head) = line.strip_prefix("# branch.head ") {
            branch = head.to_string();
        } else if line.starts_with('#') || line.is_empty() {
            continue;
        } else {
            dirty += 1;
        }
    }
    if branch == "(detached)" {
        branch = "HEAD".to_string();
    }
    (branch, dirty)
}

#[cfg(windows)]
fn quote_cmd_arg(arg: &str) -> String {
    if !arg.is_empty()
        && !arg.bytes().any(|b| {
            matches!(
                b,
                b' ' | b'\t' | b'"' | b'&' | b'|' | b'<' | b'>' | b'(' | b')' | b'^'
            )
        })
    {
        return arg.to_string();
    }
    quote_win32_arg(arg)
}

#[cfg(windows)]
fn build_windows_git_command(git_bin: &Path, args: &[String]) -> (Option<Vec<u16>>, Vec<u16>) {
    let is_batch = git_bin
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if is_batch {
        let cmd_exe = std::env::var_os("COMSPEC")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(|| find_in_path("cmd.exe"))
            .unwrap_or_else(|| PathBuf::from("cmd.exe"));
        let app_w = cmd_exe
            .is_absolute()
            .then(|| to_wide_null(cmd_exe.as_os_str()));
        let mut inner = quote_cmd_arg(&git_bin.to_string_lossy());
        for a in args {
            inner.push(' ');
            inner.push_str(&quote_cmd_arg(a));
        }
        let cmdline = format!(
            "{} /d /s /c \"{inner}\"",
            quote_win32_arg(&cmd_exe.to_string_lossy())
        );
        (app_w, to_wide_null(OsStr::new(&cmdline)))
    } else {
        let app_w = Some(to_wide_null(git_bin.as_os_str()));
        let mut cmdline = quote_win32_arg(&git_bin.to_string_lossy());
        for a in args {
            cmdline.push(' ');
            cmdline.push_str(&quote_win32_arg(a));
        }
        (app_w, to_wide_null(OsStr::new(&cmdline)))
    }
}

#[cfg(windows)]
fn run_git_status_platform(
    git_bin: &Path,
    cwd_path: &Path,
    args: &[String],
    timeout_ms: u64,
) -> (String, u64, bool) {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::{
        Foundation::{
            GENERIC_READ, GENERIC_WRITE, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
            WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Security::SECURITY_ATTRIBUTES,
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        },
        System::{
            Pipes::CreatePipe,
            Threading::{
                CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessW, EXTENDED_STARTUPINFO_PRESENT,
                InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread,
                STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW, TerminateProcess,
                UpdateProcThreadAttribute, WaitForSingleObject,
            },
        },
    };

    // Spawn git via CreateProcessW with PROC_THREAD_ATTRIBUTE_HANDLE_LIST so only
    // our private NUL/stdout-pipe handles are inherited (never the caller's own
    // inheritable stdout/stderr pipes, e.g. agy's Go exec.Cmd). CREATE_SUSPENDED
    // lets us attach WinJob before the child runs its first instruction, closing
    // the race window where git could spawn detached grandchildren outside the job.
    let sa_inherit = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 1,
    };

    let mut stdout_read_raw: HANDLE = std::ptr::null_mut();
    let mut stdout_write_raw: HANDLE = std::ptr::null_mut();
    if unsafe { CreatePipe(&mut stdout_read_raw, &mut stdout_write_raw, &sa_inherit, 0) } == 0 {
        return (String::new(), 0, false);
    }
    let stdout_read = OwnedWinHandle(stdout_read_raw);
    let stdout_write = OwnedWinHandle(stdout_write_raw);
    if unsafe { SetHandleInformation(stdout_read.0, HANDLE_FLAG_INHERIT, 0) } == 0 {
        return (String::new(), 0, false);
    }

    let nul_w = to_wide_null(OsStr::new(r"\\.\NUL"));
    let nul_in = OwnedWinHandle(unsafe {
        CreateFileW(
            nul_w.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &sa_inherit,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    });
    let nul_err = OwnedWinHandle(unsafe {
        CreateFileW(
            nul_w.as_ptr(),
            GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &sa_inherit,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    });
    if !nul_in.is_valid() || !nul_err.is_valid() {
        return (String::new(), 0, false);
    }

    let mut attr_size: usize = 0;
    unsafe {
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut attr_size);
    }
    if attr_size == 0 {
        return (String::new(), 0, false);
    }
    let mut attr_buf = vec![0usize; attr_size.div_ceil(std::mem::size_of::<usize>())];
    let attr_ptr: LPPROC_THREAD_ATTRIBUTE_LIST = attr_buf.as_mut_ptr().cast();
    if unsafe { InitializeProcThreadAttributeList(attr_ptr, 1, 0, &mut attr_size) } == 0 {
        return (String::new(), 0, false);
    }
    let attr_guard = ProcThreadAttrListGuard(attr_ptr);

    let mut inherit_handles: [HANDLE; 3] = [nul_in.0, stdout_write.0, nul_err.0];
    if unsafe {
        UpdateProcThreadAttribute(
            attr_ptr,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            inherit_handles.as_mut_ptr().cast(),
            std::mem::size_of_val(&inherit_handles),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    } == 0
    {
        return (String::new(), 0, false);
    }

    let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = nul_in.0;
    si.StartupInfo.hStdOutput = stdout_write.0;
    si.StartupInfo.hStdError = nul_err.0;
    si.lpAttributeList = attr_ptr;

    let (app_w, mut cmdline_w) = build_windows_git_command(git_bin, args);
    let cwd_w = to_wide_null(cwd_path.as_os_str());
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

    let ok = unsafe {
        CreateProcessW(
            app_w.as_ref().map_or(std::ptr::null(), Vec::as_ptr),
            cmdline_w.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1, // bInheritHandles = TRUE (restricted to PROC_THREAD_ATTRIBUTE_HANDLE_LIST)
            CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED,
            std::ptr::null(),
            cwd_w.as_ptr(),
            (&si as *const STARTUPINFOEXW).cast::<STARTUPINFOW>(),
            &mut pi,
        )
    };
    drop(attr_guard);
    drop(nul_in);
    drop(stdout_write);
    drop(nul_err);
    if ok == 0 {
        return (String::new(), 0, false);
    }

    let proc_handle = OwnedWinHandle(pi.hProcess);
    let thread_handle = OwnedWinHandle(pi.hThread);

    let job = WinJob::attach_handle(proc_handle.0);
    let stdout_file = unsafe { fs::File::from_raw_handle(stdout_read.into_raw()) };
    let (shared_out, rx) = spawn_pipe_reader(stdout_file);

    if unsafe { ResumeThread(thread_handle.0) } == u32::MAX {
        if let Some(j) = job.as_ref() {
            j.terminate();
        }
        unsafe {
            TerminateProcess(proc_handle.0, 1);
            WaitForSingleObject(proc_handle.0, POST_KILL_WAIT_MS as u32);
        }
        return (String::new(), 0, false);
    }
    drop(thread_handle);

    let wait_ms = timeout_ms.min(u64::from(u32::MAX - 1)) as u32;
    let wait_rc = unsafe { WaitForSingleObject(proc_handle.0, wait_ms) };
    if wait_rc == WAIT_TIMEOUT {
        if let Some(j) = job.as_ref() {
            j.terminate();
        }
        unsafe {
            TerminateProcess(proc_handle.0, 1);
            WaitForSingleObject(proc_handle.0, POST_KILL_WAIT_MS as u32);
        }
        return (String::new(), 0, true);
    }
    if wait_rc != WAIT_OBJECT_0 {
        if let Some(j) = job.as_ref() {
            j.terminate();
        }
        unsafe {
            TerminateProcess(proc_handle.0, 1);
            WaitForSingleObject(proc_handle.0, POST_KILL_WAIT_MS as u32);
        }
        return (String::new(), 0, false);
    }

    // Drop the job before draining stdout so any lingering grandchild inside the
    // job releases its inherited write end of the pipe immediately.
    drop(proc_handle);
    drop(job);

    let raw_out = collect_pipe_output(&shared_out, &rx);
    let (branch, dirty) = parse_git_status_output(&raw_out);
    (branch, dirty, false)
}

#[cfg(not(windows))]
fn kill_child_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        let pid = child.id() as libc::pid_t;
        if pid > 0 {
            unsafe {
                let _ = libc::killpg(pid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let deadline = Instant::now() + Duration::from_millis(POST_KILL_WAIT_MS);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => break,
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

#[cfg(not(windows))]
fn run_git_status_platform(
    git_bin: &Path,
    cwd_path: &Path,
    args: &[String],
    timeout_ms: u64,
) -> (String, u64, bool) {
    let mut cmd = command_for_binary(git_bin, args);
    cmd.current_dir(cwd_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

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

    let Ok(mut child) = cmd.spawn() else {
        return (String::new(), 0, false);
    };

    let Some(stdout_pipe) = child.stdout.take() else {
        kill_child_tree(&mut child);
        return (String::new(), 0, false);
    };
    let (shared_out, rx) = spawn_pipe_reader(stdout_pipe);

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                kill_child_tree(&mut child);
                return (String::new(), 0, false);
            }
        }
    }

    if timed_out {
        kill_child_tree(&mut child);
        return (String::new(), 0, true);
    }

    let raw_out = collect_pipe_output(&shared_out, &rx);
    let (branch, dirty) = parse_git_status_output(&raw_out);
    (branch, dirty, false)
}

pub fn run_git_status(cwd: &str, timeout_ms: u64, untracked: bool) -> (String, u64, bool) {
    let fs_cwd = normalize_fs_path(cwd);
    let cwd_path = Path::new(&fs_cwd);
    if !cwd_path.is_dir() {
        return (String::new(), 0, false);
    }
    let Some(git_bin) = find_in_path("git") else {
        return (String::new(), 0, false);
    };

    let mut args = vec![
        "-C".to_string(),
        fs_cwd.clone(),
        "--no-optional-locks".to_string(),
        "status".to_string(),
        "--porcelain=v2".to_string(),
        "--branch".to_string(),
    ];
    if !untracked {
        args.push("--untracked-files=no".to_string());
    }

    run_git_status_platform(&git_bin, cwd_path, &args, timeout_ms)
}

pub fn read_cache(cache_path: &Path) -> CacheRead {
    let mut raw: Option<Vec<u8>> = None;
    for attempt in 0..5 {
        match fs::read(cache_path) {
            Ok(bytes) => {
                raw = Some(bytes);
                break;
            }
            Err(err) if is_transient_lock_error(&err) => {
                if cfg!(windows) && attempt < 4 {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                return CacheRead::Locked;
            }
            Err(err) if err.kind() == ErrorKind::NotFound => return CacheRead::Miss,
            Err(_) => return CacheRead::Locked,
        }
    }
    let Some(bytes) = raw else {
        return CacheRead::Miss;
    };
    let text = String::from_utf8_lossy(&bytes);
    let Some((first_line, _)) = text.split_once('\n') else {
        return CacheRead::Miss;
    };
    let first_line = first_line.trim_end_matches('\r');
    let parts: Vec<&str> = first_line.split('\t').collect();
    if parts.len() < 5 || parts[0] != "v2" {
        return CacheRead::Miss;
    }
    let dirty = parts[1].parse::<u64>().unwrap_or(0);
    let updated = parts[2].parse::<i64>().unwrap_or(0);
    let raw_ttl = parts[3].parse::<i64>().unwrap_or(GIT_CACHE_SECS);
    let ttl = if raw_ttl < 1 { GIT_CACHE_SECS } else { raw_ttl };
    CacheRead::Hit(CachedGit {
        dirty,
        updated,
        ttl,
        branch: parts[4].to_string(),
    })
}

pub fn refresh_git(cwd: &str, cache_path: &Path, is_sync: bool) -> (String, u64, bool) {
    let cap = if is_sync {
        GIT_SYNC_TIMEOUT_MS
    } else {
        GIT_BG_TIMEOUT_MS
    };
    let fallback_cap = if is_sync {
        GIT_SYNC_FALLBACK_MS
    } else {
        GIT_BG_FALLBACK_MS
    };

    let t0 = Instant::now();
    let (mut branch, mut dirty, timed_out) = run_git_status(cwd, cap, true);
    let mut need_bg = false;
    let finished: i64;
    let ttl: i64;

    if timed_out {
        let (fb_branch, fb_dirty, fb_timed_out) = run_git_status(cwd, fallback_cap, false);
        finished = unix_now_secs();
        if fb_timed_out {
            branch = read_git_head_branch(cwd);
            dirty = 0;
            ttl = if is_sync { 5 } else { GIT_MAX_CACHE_SECS };
            need_bg = is_sync;
        } else {
            branch = fb_branch;
            dirty = fb_dirty;
            ttl = if is_sync { 5 } else { GIT_MAX_CACHE_SECS };
        }
    } else {
        let elapsed = t0.elapsed().as_secs_f64();
        finished = unix_now_secs();
        if elapsed >= 0.5 {
            ttl = ((elapsed * 5.0).round_ties_even() as i64)
                .clamp(GIT_CACHE_SECS, GIT_MAX_CACHE_SECS);
        } else {
            ttl = GIT_CACHE_SECS;
        }
    }

    let line = format!("v2\t{dirty}\t{finished}\t{ttl}\t{branch}\n");
    atomic_write(cache_path, line.as_bytes());
    (branch, dirty, need_bg)
}

fn try_acquire_lock(lock_dir: &Path, now: i64) -> bool {
    if let Some(parent) = lock_dir.parent()
        && fs::create_dir_all(parent).is_err()
    {
        return false;
    }

    if lock_dir.is_dir() {
        let ts_file = lock_dir.join("ts");
        let mut lock_ts: i64 = 0;
        match fs::read_to_string(&ts_file) {
            Ok(raw) => {
                if let Ok(parsed) = raw.trim().parse::<i64>() {
                    lock_ts = parsed;
                }
            }
            Err(_) => {
                if let Ok(meta) = fs::metadata(lock_dir)
                    && let Ok(modified) = meta.modified()
                    && let Ok(age) = modified.elapsed()
                    && age < Duration::from_secs(2)
                {
                    return false;
                }
            }
        }
        if lock_ts > 0 && now >= lock_ts && (now - lock_ts) < GIT_LOCK_STALE_SECS {
            return false;
        }
        rm_tree_quiet(lock_dir);
    }

    if fs::create_dir(lock_dir).is_err() {
        return false;
    }
    let _ = fs::write(lock_dir.join("ts"), format!("{now}\n"));
    true
}

pub fn spawn_bg_refresh(task: &BgRefreshTask, now: i64) {
    let lock_dir = PathBuf::from(format!("{}.lock", task.cache_path.display()));
    if !try_acquire_lock(&lock_dir, now) {
        return;
    }
    let args = vec![
        "--refresh-git".to_string(),
        task.cwd_fwd.clone(),
        task.cache_path.to_string_lossy().into_owned(),
        lock_dir.to_string_lossy().into_owned(),
    ];
    if !spawn_detached_self(&args, task.cache_path.parent()) {
        rm_tree_quiet(&lock_dir);
    }
}

pub fn run_refresh_worker(cwd: &str, cache_path: &Path, lock_dir: &Path) -> i32 {
    let _ = refresh_git(cwd, cache_path, false);
    rm_tree_quiet(lock_dir);
    0
}

pub fn git_state(cwd: &str, config_dir: &Path, now: i64) -> (String, u64, Option<BgRefreshTask>) {
    let cwd_fwd = cwd.replace('\\', "/");
    let key = fnv1a_32(&cwd_fwd);
    let cache_path = config_dir
        .join("state")
        .join("statusline")
        .join("git")
        .join(key);

    match read_cache(&cache_path) {
        CacheRead::Hit(cached) => {
            let age = now - cached.updated;
            let bg = if age < 0 || age >= cached.ttl {
                Some(BgRefreshTask {
                    cwd_fwd,
                    cache_path,
                })
            } else {
                None
            };
            (cached.branch, cached.dirty, bg)
        }
        CacheRead::Locked => {
            // Cache file exists but is transiently locked (e.g. concurrent
            // atomic replace or AV scan). Stay non-blocking via .git/HEAD.
            let branch = read_git_head_branch(&cwd_fwd);
            (
                branch,
                0,
                Some(BgRefreshTask {
                    cwd_fwd,
                    cache_path,
                }),
            )
        }
        CacheRead::Miss => {
            let (branch, dirty, need_bg) = refresh_git(&cwd_fwd, &cache_path, true);
            let bg = need_bg.then_some(BgRefreshTask {
                cwd_fwd,
                cache_path,
            });
            (branch, dirty, bg)
        }
    }
}
