use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use crate::util::{
    atomic_write, command_for_binary, find_in_path, fnv1a_32, is_hex_sha, normalize_fs_path,
    rm_tree_quiet, spawn_detached_self, unix_now_secs,
};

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
    /// sharing/AV locking (PermissionDenied on Windows). Callers must NOT drop
    /// into a slow synchronous `git status` in this case.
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
struct WinJob(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl WinJob {
    fn attach(child: &Child) -> Option<Self> {
        use std::os::windows::io::AsRawHandle;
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
            if AssignProcessToJobObject(handle, child.as_raw_handle() as _) == 0 {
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

fn kill_child_tree(child: &mut Child, #[cfg(windows)] job: Option<&WinJob>) {
    #[cfg(windows)]
    {
        if let Some(j) = job {
            j.terminate();
        }
    }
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

    let mut cmd = command_for_binary(&git_bin, &args);
    cmd.current_dir(cwd_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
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

    let Ok(mut child) = cmd.spawn() else {
        return (String::new(), 0, false);
    };

    #[cfg(windows)]
    let job = WinJob::attach(&child);

    let stdout_pipe = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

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
                kill_child_tree(
                    &mut child,
                    #[cfg(windows)]
                    job.as_ref(),
                );
                return (String::new(), 0, false);
            }
        }
    }

    if timed_out {
        kill_child_tree(
            &mut child,
            #[cfg(windows)]
            job.as_ref(),
        );
        return (String::new(), 0, true);
    }

    let raw_out = reader.join().unwrap_or_default();
    let text = String::from_utf8_lossy(&raw_out);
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
    (branch, dirty, false)
}

pub fn read_cache(cache_path: &Path) -> CacheRead {
    let mut raw: Option<Vec<u8>> = None;
    for attempt in 0..5 {
        match fs::read(cache_path) {
            Ok(bytes) => {
                raw = Some(bytes);
                break;
            }
            Err(err) if err.kind() == ErrorKind::PermissionDenied => {
                if cfg!(windows) && attempt < 4 {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                return CacheRead::Locked;
            }
            Err(_) => return CacheRead::Miss,
        }
    }
    let Some(bytes) = raw else {
        return CacheRead::Miss;
    };
    let text = String::from_utf8_lossy(&bytes);
    let Some((first_line, _)) = text.split_once('\n') else {
        return CacheRead::Miss;
    };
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
