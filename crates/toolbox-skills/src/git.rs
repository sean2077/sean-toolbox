use crate::files;
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use toolbox_core::skills::SkillRepository;

const MAX_ARCHIVE: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 20_000;
const MAX_CHECKOUT_BYTES: u64 = 256 * 1024 * 1024;
const MAX_GIT_STDOUT: u64 = 4 * 1024 * 1024;
const MAX_GIT_STDERR: u64 = 1024 * 1024;
const STDERR_REPORT_BYTES: u64 = 64 * 1024;
const GIT_COMMAND_TIMEOUT: Duration = Duration::from_secs(90);
const CLONE_STALL_TIMEOUT: Duration = Duration::from_secs(20);
const CLONE_MAX_ATTEMPTS: usize = 3;
const CLONE_RETRY_BASE_BACKOFF: Duration = Duration::from_millis(500);
const MIN_RETRY_REMAINING: Duration = Duration::from_secs(5);

/// Wrapper around `tempfile::TempDir` whose `Drop` falls back to
/// `files::remove_dir_all_writable` when `TempDir::close` fails (e.g., on
/// Windows when Git sets `FILE_ATTRIBUTE_READONLY` on `.git/objects/` packfiles).
pub(crate) struct WritableTempDir(Option<tempfile::TempDir>);

impl WritableTempDir {
    fn new(temp: tempfile::TempDir) -> Self {
        Self(Some(temp))
    }

    pub(crate) fn path(&self) -> &Path {
        self.0
            .as_ref()
            .expect("temporary directory lives until drop")
            .path()
    }
}

impl Drop for WritableTempDir {
    fn drop(&mut self) {
        if let Some(temp) = self.0.take() {
            let path = temp.path().to_path_buf();
            if temp.close().is_err() {
                let _ = files::remove_dir_all_writable(&path);
            }
        }
    }
}

pub(crate) struct Checkout {
    pub _temporary: WritableTempDir,
    pub tree: PathBuf,
    pub revision: String,
    pub blocked: Vec<String>,
}

pub(crate) trait Fetcher: Send {
    fn fetch(
        &self,
        repository: &SkillRepository,
        root: &Path,
        cancel: &AtomicBool,
    ) -> Result<Checkout, String>;
}

pub(crate) struct GitFetcher;

impl Fetcher for GitFetcher {
    fn fetch(
        &self,
        repository: &SkillRepository,
        root: &Path,
        cancel: &AtomicBool,
    ) -> Result<Checkout, String> {
        let temporary = WritableTempDir::new(
            tempfile::Builder::new()
                .prefix("checkout-")
                .tempdir_in(root)
                .map_err(|e| e.to_string())?,
        );
        // Git for Windows does not accept verbatim Win32 paths consistently.
        // Keep Git's paths relative to this controlled temporary working
        // directory; Rust can retain canonical paths for filesystem access.
        let bare = PathBuf::from("repository.git");
        let mut args: Vec<OsString> = [
            "clone",
            "--bare",
            "--depth=1",
            "--single-branch",
            "--no-tags",
            "--progress",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        if let Some(branch) = &repository.branch {
            args.extend([OsString::from("--branch"), OsString::from(branch)]);
        }
        args.extend([
            OsString::from("--"),
            OsString::from(&repository.url),
            bare.clone().into_os_string(),
        ]);
        clone_with_retry(temporary.path(), &bare, &args, cancel)?;
        let revision = run(
            temporary.path(),
            [
                OsString::from("--git-dir"),
                bare.clone().into_os_string(),
                OsString::from("rev-parse"),
                OsString::from("HEAD"),
            ],
            cancel,
            None,
        )?;
        let revision = revision.trim().to_owned();
        if !(revision.len() == 40 || revision.len() == 64)
            || !revision.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err("Git returned an invalid commit identifier".into());
        }
        archive_repository(temporary, &bare, revision, cancel)
    }
}

pub(crate) fn archive_repository(
    temporary: impl Into<WritableTempDir>,
    bare: &Path,
    revision: String,
    cancel: &AtomicBool,
) -> Result<Checkout, String> {
    let temporary = temporary.into();
    let modes = run(
        temporary.path(),
        [
            OsString::from("--git-dir"),
            bare.as_os_str().to_owned(),
            OsString::from("ls-tree"),
            OsString::from("-r"),
            OsString::from("-z"),
            OsString::from(&revision),
        ],
        cancel,
        None,
    )?;
    let submodules: Vec<_> = modes
        .split('\0')
        .filter_map(|line| line.split_once('\t'))
        .filter(|(mode, _)| mode.starts_with("160000 "))
        .map(|(_, path)| path.to_owned())
        .collect();
    let archive = temporary.path().join("source.tar");
    run(
        temporary.path(),
        [
            OsString::from("--git-dir"),
            bare.as_os_str().to_owned(),
            OsString::from("archive"),
            OsString::from("--format=tar"),
            OsString::from("--output=source.tar"),
            OsString::from(&revision),
        ],
        cancel,
        Some(&archive),
    )?;
    let mut checkout = read_archive(temporary, archive, revision, cancel)?;
    // Only the extracted tree is needed for later installs and updates. Drop
    // the shallow bare repository and archive so cached checkouts do not pin
    // their full clone and archive for the life of the tray host. Use
    // `remove_dir_all_writable` because Windows Git marks `.git` packfiles
    // read-only.
    let _ = files::remove_dir_all_writable(&checkout._temporary.path().join("repository.git"));
    let _ = fs::remove_file(checkout._temporary.path().join("source.tar"));
    checkout.blocked.extend(submodules);
    Ok(checkout)
}

impl From<tempfile::TempDir> for WritableTempDir {
    fn from(temp: tempfile::TempDir) -> Self {
        Self::new(temp)
    }
}

/// `git archive` does not invoke checkout filters, hooks, or submodule commands.
/// Extract each member ourselves; tar's path/link restoration APIs are not used.
pub(crate) fn read_archive(
    temporary: impl Into<WritableTempDir>,
    archive_path: PathBuf,
    revision: String,
    cancel: &AtomicBool,
) -> Result<Checkout, String> {
    let temporary = temporary.into();
    if fs::metadata(&archive_path)
        .map_err(|e| e.to_string())?
        .len()
        > MAX_ARCHIVE
    {
        return Err("Repository snapshot exceeds 64 MiB".into());
    }
    let tree = temporary.path().join("tree");
    fs::create_dir(&tree).map_err(|e| e.to_string())?;
    let file = fs::File::open(&archive_path).map_err(|e| e.to_string())?;
    let mut archive = tar::Archive::new(file);
    let mut size = 0u64;
    let mut count = 0;
    let mut blocked = Vec::new();
    // Track lowercased paths so case-colliding entries anywhere in a repository
    // become blocked rather than aborting discovery/update on Windows/macOS.
    let mut seen_lower: HashMap<String, String> = HashMap::new();
    for entry in archive.entries().map_err(|e| e.to_string())? {
        if cancel.load(Ordering::Acquire) {
            return Err("Skills operation was cancelled".into());
        }
        let mut entry = entry.map_err(|e| e.to_string())?;
        count += 1;
        if count > MAX_ENTRIES {
            return Err("Repository contains more than 20000 archive entries".into());
        }
        let kind = entry.header().entry_type();
        // `git archive` emits a global pax header for the archive itself. It
        // describes metadata, not a repository file, and must not count as a
        // blocked entry (especially for a skill at the repository root).
        if kind.is_pax_global_extensions()
            || kind.is_pax_local_extensions()
            || kind.is_gnu_longname()
            || kind.is_gnu_longlink()
        {
            continue;
        }
        let path = entry.path().map_err(|e| e.to_string())?;
        let text = path
            .to_str()
            .ok_or("Repository contains a non-Unicode path")?
            .trim_end_matches('/')
            .to_owned();
        if text.is_empty() {
            continue;
        }
        let relative = match files::relative(&text) {
            Ok(path) => path,
            Err(_) => {
                blocked.push(text);
                continue;
            }
        };
        if !kind.is_dir() && !kind.is_file() {
            blocked.push(text);
            continue;
        }
        let lower = text.to_lowercase();
        if let Some(previous) = seen_lower.get(&lower) {
            if previous != &text || !kind.is_dir() {
                blocked.push(previous.clone());
                blocked.push(text);
                continue;
            }
        } else {
            seen_lower.insert(lower, text.clone());
        }
        let destination = tree.join(relative);
        let parent = destination
            .parent()
            .ok_or("Missing archive member parent")?;
        if files::checked_path(&tree, parent, true).is_err() {
            blocked.push(text);
            continue;
        }
        if kind.is_dir() {
            if !destination.exists() {
                fs::create_dir(&destination).map_err(|e| e.to_string())?;
            }
            if !files::metadata(&destination).is_ok_and(|meta| meta.is_dir()) {
                blocked.push(text);
            }
            continue;
        }
        let entry_size = entry.size();
        size = size.saturating_add(entry_size);
        if size > MAX_ARCHIVE {
            return Err("Repository files exceed 64 MiB".into());
        }
        // Large non-skill assets may exist in a catalog; don't materialize them.
        if entry_size > 8 * 1024 * 1024 {
            blocked.push(text);
            continue;
        }
        let mut output = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&destination)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                blocked.push(text);
                continue;
            }
            Err(error) => return Err(error.to_string()),
        };
        let copied = std::io::copy(&mut (&mut entry).take(entry_size + 1), &mut output)
            .map_err(|e| e.to_string())?;
        if copied != entry_size {
            return Err("Truncated repository archive".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let executable = entry.header().mode().map_err(|e| e.to_string())? & 0o111 != 0;
            fs::set_permissions(
                &destination,
                fs::Permissions::from_mode(if executable { 0o755 } else { 0o644 }),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(Checkout {
        _temporary: temporary,
        tree,
        revision,
        blocked,
    })
}

pub(crate) fn is_git_environment(key: &OsStr) -> bool {
    // Windows environment names are case-insensitive; a mixed-case GIT_DIR
    // must not leak a parent repository into the controlled checkout.
    key.to_string_lossy()
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("GIT_"))
}

#[derive(Debug)]
pub(crate) enum GitRunError {
    Cancelled,
    Exceeded(&'static str),
    TimedOut,
    Stalled,
    Failed { summary: String, raw: String },
    Other(String),
}

impl GitRunError {
    fn is_retryable(&self) -> bool {
        match self {
            Self::Stalled => true,
            Self::Failed { raw, .. } => is_transient_network_error(raw),
            Self::Cancelled | Self::Exceeded(_) | Self::TimedOut | Self::Other(_) => false,
        }
    }

    pub(crate) fn into_message(self) -> String {
        match self {
            Self::Cancelled => "Skills operation was cancelled".into(),
            Self::Exceeded(message) => message.into(),
            Self::TimedOut => "Git operation timed out after 90 seconds".into(),
            Self::Stalled => "Git operation timed out while waiting for remote response".into(),
            Self::Failed { summary, .. } => {
                format!("Git failed: {}", files::limited(&summary, 500))
            }
            Self::Other(message) => message,
        }
    }
}

fn clone_with_retry(
    directory: &Path,
    bare: &Path,
    args: &[OsString],
    cancel: &AtomicBool,
) -> Result<(), String> {
    let bare_path = directory.join(bare);
    retry_clone(
        CLONE_MAX_ATTEMPTS,
        GIT_COMMAND_TIMEOUT,
        CLONE_RETRY_BASE_BACKOFF,
        cancel,
        |remaining| {
            run_once(
                directory,
                args,
                cancel,
                None,
                remaining,
                Some(CLONE_STALL_TIMEOUT),
            )
            .map(|_| ())
        },
        || {
            if bare_path.exists() {
                let _ = files::remove_dir_all_writable(&bare_path);
            }
        },
    )
    .map_err(GitRunError::into_message)
}

/// Retry transient clone failures and stalled TCP/TLS handshakes within a
/// bounded overall wall-clock budget. Non-retryable errors (404, auth failure,
/// cancellation, size-limit violations) return immediately.
pub(crate) fn retry_clone<F, C>(
    max_attempts: usize,
    total_timeout: Duration,
    base_backoff: Duration,
    cancel: &AtomicBool,
    mut attempt_fn: F,
    mut cleanup_fn: C,
) -> Result<(), GitRunError>
where
    F: FnMut(Duration) -> Result<(), GitRunError>,
    C: FnMut(),
{
    let deadline = Instant::now() + total_timeout;
    let max_attempts = max_attempts.max(1);
    for attempt in 1..=max_attempts {
        if cancel.load(Ordering::Acquire) {
            return Err(GitRunError::Cancelled);
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(GitRunError::TimedOut);
        };
        if remaining.is_zero() {
            return Err(GitRunError::TimedOut);
        }
        match attempt_fn(remaining) {
            Ok(()) => return Ok(()),
            Err(error) => {
                if attempt == max_attempts || !error.is_retryable() {
                    return Err(error);
                }
                cleanup_fn();
                let backoff = base_backoff.saturating_mul(attempt as u32);
                let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                    return Err(GitRunError::TimedOut);
                };
                if left <= backoff.saturating_add(MIN_RETRY_REMAINING) && !base_backoff.is_zero() {
                    return Err(error);
                }
                cancellable_sleep(backoff, cancel, deadline)?;
            }
        }
    }
    Err(GitRunError::TimedOut)
}

fn cancellable_sleep(
    duration: Duration,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<(), GitRunError> {
    let target = (Instant::now() + duration).min(deadline);
    while Instant::now() < target {
        if cancel.load(Ordering::Acquire) {
            return Err(GitRunError::Cancelled);
        }
        let step = target
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(40));
        if !step.is_zero() {
            thread::sleep(step);
        }
    }
    if cancel.load(Ordering::Acquire) {
        return Err(GitRunError::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(GitRunError::TimedOut);
    }
    Ok(())
}

pub(crate) fn run<I, S>(
    directory: &Path,
    args: I,
    cancel: &AtomicBool,
    archive: Option<&Path>,
) -> Result<String, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_once(directory, args, cancel, archive, GIT_COMMAND_TIMEOUT, None)
        .map_err(GitRunError::into_message)
}

fn run_once<I, S>(
    directory: &Path,
    args: I,
    cancel: &AtomicBool,
    archive: Option<&Path>,
    timeout: Duration,
    idle_timeout: Option<Duration>,
) -> Result<String, GitRunError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    if cancel.load(Ordering::Acquire) {
        return Err(GitRunError::Cancelled);
    }
    let log = tempfile::NamedTempFile::new_in(directory)
        .map_err(|e| GitRunError::Other(e.to_string()))?;
    let errors = tempfile::NamedTempFile::new_in(directory)
        .map_err(|e| GitRunError::Other(e.to_string()))?;
    let hooks = directory.join("empty-hooks");
    fs::create_dir_all(&hooks).map_err(|e| GitRunError::Other(e.to_string()))?;
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if is_git_environment(&key) {
            command.env_remove(key);
        }
    }
    command
        .current_dir(directory)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .args([
            "-c",
            "core.hooksPath=empty-hooks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "submodule.recurse=false",
            "-c",
            "credential.interactive=false",
            "-c",
            "http.lowSpeedLimit=1",
            "-c",
            "http.lowSpeedTime=20",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(
            log.reopen()
                .map_err(|e| GitRunError::Other(e.to_string()))?,
        )
        .stderr(
            errors
                .reopen()
                .map_err(|e| GitRunError::Other(e.to_string()))?,
        );
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Suspend before attaching the job: even a short-lived Git command or
        // an immediately spawned credential/HTTPS helper stays in the job.
        command.creation_flags(0x0800_0000 | 0x0000_0004);
    }
    let mut child = command.spawn().map_err(|e| {
        GitRunError::Other(format!(
            "Cannot start Git; install Git and ensure it is on PATH: {e}"
        ))
    })?;
    #[cfg(windows)]
    let job = match Job::attach(&child) {
        Ok(job) => {
            if let Err(error) = resume(&child) {
                job.terminate();
                let _ = child.kill();
                let _ = child.wait();
                return Err(GitRunError::Other(error));
            }
            job
        }
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(GitRunError::Other(error));
        }
    };
    let start = Instant::now();
    let mut last_size_check = Instant::now();
    let mut last_activity = start;
    let mut last_stdout = 0u64;
    let mut last_stderr = 0u64;
    let mut last_usage: Option<(u64, usize)> = None;
    let status = loop {
        let now = Instant::now();
        let stdout_len = log.as_file().metadata().map(|m| m.len()).unwrap_or(0);
        let stderr_len = errors.as_file().metadata().map(|m| m.len()).unwrap_or(0);
        if stdout_len != last_stdout || stderr_len != last_stderr {
            last_stdout = stdout_len;
            last_stderr = stderr_len;
            last_activity = now;
        }
        let check_size =
            now.saturating_duration_since(last_size_check) >= Duration::from_millis(400);
        let checkout_exceeded = if check_size {
            last_size_check = now;
            match checkout_usage(directory) {
                Some(usage) => {
                    if last_usage != Some(usage) {
                        last_usage = Some(usage);
                        last_activity = now;
                    }
                    false
                }
                None => true,
            }
        } else {
            false
        };
        let exceeded = checkout_exceeded
            || stdout_len > MAX_GIT_STDOUT
            || stderr_len > MAX_GIT_STDERR
            || archive.is_some_and(|p| fs::metadata(p).is_ok_and(|m| m.len() > MAX_ARCHIVE));
        let cancelled = cancel.load(Ordering::Acquire);
        let timed_out = now.saturating_duration_since(start) > timeout;
        let stalled =
            idle_timeout.is_some_and(|limit| now.saturating_duration_since(last_activity) > limit);
        if exceeded || cancelled || timed_out || stalled {
            #[cfg(windows)]
            job.terminate();
            terminate(&mut child);
            return Err(if exceeded {
                GitRunError::Exceeded("Git output exceeded the repository size limit")
            } else if cancelled {
                GitRunError::Cancelled
            } else if timed_out {
                GitRunError::TimedOut
            } else {
                GitRunError::Stalled
            });
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(Duration::from_millis(40)),
            Err(error) => {
                #[cfg(windows)]
                job.terminate();
                terminate(&mut child);
                return Err(GitRunError::Other(format!("Cannot wait for Git: {error}")));
            }
        }
    };
    if checkout_usage(directory).is_none() {
        return Err(GitRunError::Exceeded(
            "Git working files exceed the 256 MiB checkout budget",
        ));
    }
    let output = files::read_limited(log.path(), MAX_GIT_STDOUT).map_err(GitRunError::Other)?;
    if !status.success() {
        let stderr_bytes =
            read_tail(errors.path(), STDERR_REPORT_BYTES).map_err(GitRunError::Other)?;
        let raw = String::from_utf8_lossy(&stderr_bytes).into_owned();
        let summary = summarize_stderr(&raw);
        return Err(GitRunError::Failed { summary, raw });
    }
    String::from_utf8(output).map_err(|_| GitRunError::Other("Git returned invalid UTF-8".into()))
}

fn read_tail(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    if !files::metadata(path)?.is_file() {
        return Err(format!("Not a regular file: {}", path.display()));
    }
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    let mut sought = false;
    if len > max {
        file.seek(SeekFrom::End(-(max as i64)))
            .map_err(|e| e.to_string())?;
        sought = true;
    }
    let mut bytes = Vec::new();
    file.take(max)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if sought {
        // Avoid splitting a multi-byte UTF-8 sequence when seeking near the tail.
        let skip = bytes
            .iter()
            .take(4)
            .take_while(|&&byte| (byte & 0b1100_0000) == 0b1000_0000)
            .count();
        if skip > 0 {
            bytes.drain(..skip);
        }
    }
    Ok(bytes)
}

/// Collapse carriage-return progress updates and prefer diagnostic lines over
/// informational clone progress so real errors at the end of stderr stay visible.
pub(crate) fn summarize_stderr(raw: &str) -> String {
    let mut cleaned = Vec::new();
    for line in raw.split('\n') {
        if let Some(last) = line
            .split('\r')
            .map(str::trim)
            .rfind(|segment| !segment.is_empty())
        {
            cleaned.push(last);
        }
    }
    let diagnostic: Vec<_> = cleaned
        .iter()
        .copied()
        .filter(|line| !is_progress_line(line))
        .collect();
    if !diagnostic.is_empty() {
        diagnostic.join("\n")
    } else {
        cleaned.join("\n")
    }
}

fn is_progress_line(line: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "Cloning into ",
        "remote: Enumerating objects:",
        "remote: Counting objects:",
        "remote: Compressing objects:",
        "remote: Total ",
        "Receiving objects:",
        "Resolving deltas:",
        "Updating files:",
    ];
    PREFIXES.iter().any(|prefix| line.starts_with(prefix))
}

/// Classify Git HTTPS stderr to retry transient transport/TLS/5xx failures
/// while failing fast on authentication, missing repository, or invalid branch.
pub(crate) fn is_transient_network_error(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    const NON_RETRYABLE: &[&str] = &[
        "repository not found",
        "authentication failed",
        "could not read username",
        "could not read password",
        "not found in upstream",
        "returned error: 400",
        "returned error: 401",
        "returned error: 403",
        "returned error: 404",
        "returned error: 410",
        "returned error: 422",
    ];
    if NON_RETRYABLE.iter().any(|needle| lower.contains(needle))
        || (lower.contains("remote branch") && lower.contains("not found"))
    {
        return false;
    }
    const RETRYABLE: &[&str] = &[
        "failed to connect",
        "could not connect",
        "connection timed out",
        "operation timed out",
        "timed out",
        "connection reset",
        "connection aborted",
        "connection refused",
        "broken pipe",
        "operation too slow",
        "gnutls",
        "openssl",
        "ssl_connect",
        "schannel",
        "tls connection",
        "rpc failed",
        "early eof",
        "unexpected disconnect",
        "empty reply from server",
        "recv failure",
        "send failure",
        "could not resolve host",
        "temporary failure in name resolution",
        "http/2 stream",
        "returned error: 429",
        "returned error: 500",
        "returned error: 502",
        "returned error: 503",
        "returned error: 504",
        "curl 6 ",
        "curl 7 ",
        "curl 18 ",
        "curl 28 ",
        "curl 35 ",
        "curl 52 ",
        "curl 55 ",
        "curl 56 ",
        "curl 92 ",
    ];
    RETRYABLE.iter().any(|needle| lower.contains(needle))
}

fn checkout_usage(root: &Path) -> Option<(u64, usize)> {
    let mut pending = vec![root.to_owned()];
    let mut total = 0u64;
    let mut count = 0;
    while let Some(path) = pending.pop() {
        let Ok(entries) = fs::read_dir(path) else {
            continue;
        };
        for entry in entries.flatten() {
            count += 1;
            if count > MAX_ENTRIES {
                return None;
            }
            let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if metadata.file_attributes() & 0x400 != 0 {
                    return None;
                }
            }
            if metadata.is_file() {
                total = total.saturating_add(metadata.len());
                if total > MAX_CHECKOUT_BYTES {
                    return None;
                }
            } else if metadata.is_dir() && !metadata.file_type().is_symlink() {
                pending.push(entry.path());
            }
        }
    }
    Some((total, count))
}

fn terminate(child: &mut Child) {
    #[cfg(unix)]
    unsafe {
        // Every Git command owns a separate process group, including HTTPS helpers.
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(windows)]
struct Job(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Job {
    fn terminate(&self) {
        unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0, 1);
        }
    }

    fn attach(child: &Child) -> Result<Self, String> {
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
                return Err(format!(
                    "Cannot create Git process job: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of_val(&info) as u32,
            ) == 0
                || AssignProcessToJobObject(handle, child.as_raw_handle() as _) == 0
            {
                let error = std::io::Error::last_os_error();
                CloseHandle(handle);
                return Err(format!("Cannot contain Git process: {error}"));
            }
            Ok(Self(handle))
        }
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// Evaluate `ResumeThread` previous suspend counts observed across threads of
/// the freshly spawned suspended Git process. Injected AV/EDR threads return
/// `0` (already running) and must not abort startup as long as at least one
/// thread was suspended and resumed.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn classify_resume_counts(counts: &[u32]) -> Result<(), String> {
    if counts.contains(&u32::MAX) {
        return Err("Cannot resume Git thread".into());
    }
    if counts.iter().any(|&count| count >= 1) {
        Ok(())
    } else {
        Err("Cannot locate suspended Git thread".into())
    }
}

#[cfg(windows)]
fn resume(child: &Child) -> Result<(), String> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
                Thread32Next,
            },
            Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME},
        },
    };
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(format!(
                "Cannot inspect suspended Git thread: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut found = Thread32First(snapshot, &mut entry) != 0;
        let mut counts = Vec::new();
        let mut open_error = None;
        while found {
            if entry.th32OwnerProcessID == child.id() {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if thread.is_null() {
                    open_error.get_or_insert_with(|| {
                        format!(
                            "Cannot open suspended Git thread: {}",
                            std::io::Error::last_os_error()
                        )
                    });
                } else {
                    let count = ResumeThread(thread);
                    let resume_error = (count == u32::MAX).then(std::io::Error::last_os_error);
                    CloseHandle(thread);
                    counts.push(count);
                    if let Some(error) = resume_error {
                        CloseHandle(snapshot);
                        return Err(format!("Cannot resume Git: {error}"));
                    }
                    if count >= 1 {
                        break;
                    }
                }
            }
            found = Thread32Next(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        match classify_resume_counts(&counts) {
            Ok(()) => Ok(()),
            Err(error) => Err(open_error.unwrap_or(error)),
        }
    }
}

pub fn repository_url(input: &str) -> Result<String, String> {
    let input = input.trim();
    let short = input
        .strip_prefix("https://github.com/")
        .unwrap_or(input)
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let parts: Vec<_> = short.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|part| {
            part.is_empty()
                || part.len() > 100
                || part.starts_with(['.', '-'])
                || !part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
    {
        return Err("Use owner/repo or https://github.com/owner/repo (without credentials, query, or subpath)".into());
    }
    Ok(format!("https://github.com/{}/{}.git", parts[0], parts[1]))
}

pub fn branch(input: Option<String>) -> Result<Option<String>, String> {
    let Some(input) = input
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    if input.len() > 200
        || input.starts_with(['-', '/', '.'])
        || input.ends_with(['/', '.'])
        || input.ends_with(".lock")
        || input.contains("..")
        || input.contains("@{")
        || input.contains("//")
        || input
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c))
        || input
            .split('/')
            .any(|part| part.starts_with('.') || part.ends_with(".lock"))
    {
        return Err("Invalid Git branch name".into());
    }
    Ok(Some(input))
}
