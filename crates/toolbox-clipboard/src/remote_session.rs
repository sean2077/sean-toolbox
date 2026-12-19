//! Remote-control session detection for automatic clipboard suspension.
//!
//! A second clipboard synchronizer on the same desktop (UU Remote, ToDesk,
//! AnyDesk, RustDesk, a VNC server) overwrites the same Wayland selection this
//! bridge uses. When one is active, the bridge stops reading and writing the
//! clipboard so the two do not keep replaying each other's content. Detection
//! is deliberately simple and configurable: a process name list, plus an extra
//! child-process check for UU Remote, whose host process is long-lived even
//! when nobody is connected.

use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// Names matched case-insensitively against the executable basename (`comm`
/// on Linux, `szExeFile` on Windows). Only host-side processes belong here:
/// viewer executables such as `uuremote-viewer` and `GameViewer.exe` are
/// deliberately absent, because a machine used as a viewer still needs this
/// bridge (for example w11 controlling u26). When the role is ambiguous — a
/// Windows UU host keeps its service running even when nobody is connected —
/// pause manually from the tray or with `clipboard pause`.
///
/// Deskflow, Synergy and KDE Connect are also absent: they are long-lived
/// local tools, and their clipboard feature should be switched off directly
/// instead of pausing this bridge.
pub const DEFAULT_REMOTE_PROCESSES: &[&str] = &[
    "uuremote-server",
    "todesk",
    "anydesk",
    "rustdesk",
    "sunshine",
    "teamviewer",
    "wayvnc",
    "krfb",
    "x11vnc",
    "parsecd.exe",
];

/// Automatic suspension settings. The library default keeps detection off;
/// the application enables it from `config.json` so tests and embedders are
/// not affected by remote-control processes on the build machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuspendSettings {
    pub auto: bool,
    pub processes: Vec<String>,
    /// Child processes that make a long-lived host count as an active session.
    /// UU Remote starts `ffmpeg` only while a viewer is connected.
    pub uu_child: Vec<String>,
    /// Wait this long after the session disappears, so a process restart or a
    /// codec switch does not resume the bridge in the middle of a session.
    pub recover_delay: Duration,
}

impl Default for SuspendSettings {
    fn default() -> Self {
        Self {
            auto: false,
            processes: DEFAULT_REMOTE_PROCESSES
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            uu_child: vec!["ffmpeg".into()],
            recover_delay: Duration::from_secs(3),
        }
    }
}

/// Detect a session synchronously, so the service can start paused before the
/// backend's initial clipboard event reaches the worker.
pub fn detect_now(settings: &SuspendSettings) -> Option<String> {
    if !settings.auto {
        return None;
    }
    detect(settings, &processes(settings))
}

/// Watch for an active remote-control session until `stop` is set.
///
/// `on_change` is called only when the detected process changes; it receives
/// the configured process name, or `None` when no session remains.
pub fn watch(
    settings: SuspendSettings,
    stop: Arc<AtomicBool>,
    on_change: impl Fn(Option<String>) + Send + 'static,
) {
    let _ = thread::Builder::new()
        .name("toolbox-clipboard-remote".into())
        .spawn(move || {
            let mut last: Option<String> = None;
            loop {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                let current = detect(&settings, &processes(&settings));
                if current != last {
                    last = current.clone();
                    on_change(current);
                }
                // Sleep in short steps so stopping stays responsive.
                let until = Instant::now() + Duration::from_secs(2);
                while Instant::now() < until && !stop.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(200));
                }
            }
        });
}

/// Same as [`watch`], but wakes immediately via `stop_signal` instead of
/// polling every 200 ms and returns the thread handle so `Handle::stop` can
/// join it cleanly.
pub(crate) fn watch_stoppable(
    settings: SuspendSettings,
    stop: Arc<AtomicBool>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    on_change: impl Fn(Option<String>) + Send + 'static,
) -> Option<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("toolbox-clipboard-remote".into())
        .spawn(move || {
            let mut last: Option<String> = None;
            loop {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                let current = detect(&settings, &processes(&settings));
                if current != last {
                    last = current.clone();
                    on_change(current);
                }
                let (lock, cvar) = &*stop_signal;
                let guard = lock.lock().unwrap();
                if *guard || stop.load(Ordering::Acquire) {
                    return;
                }
                let _ = cvar.wait_timeout(guard, Duration::from_secs(2)).unwrap();
            }
        })
        .ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcessInfo {
    pid: u32,
    parent: u32,
    name: String,
}

fn detect(settings: &SuspendSettings, processes: &[ProcessInfo]) -> Option<String> {
    if !settings.auto {
        return None;
    }
    for wanted in &settings.processes {
        let matching: Vec<&ProcessInfo> = processes
            .iter()
            .filter(|process| process.name.eq_ignore_ascii_case(wanted))
            .collect();
        if matching.is_empty() {
            continue;
        }
        if wanted.eq_ignore_ascii_case("uuremote-server") && !settings.uu_child.is_empty() {
            let active = matching.iter().any(|parent| {
                processes.iter().any(|child| {
                    child.parent == parent.pid
                        && settings
                            .uu_child
                            .iter()
                            .any(|name| child.name.eq_ignore_ascii_case(name))
                })
            });
            if active {
                return Some(wanted.clone());
            }
            continue;
        }
        return Some(wanted.clone());
    }
    None
}

fn processes(settings: &SuspendSettings) -> Vec<ProcessInfo> {
    #[cfg(target_os = "linux")]
    {
        linux_processes(settings)
    }
    #[cfg(windows)]
    {
        let _ = settings;
        windows_processes()
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = settings;
        Vec::new()
    }
}

/// Extract the executable basename from a Linux `/proc/<pid>/cmdline` buffer
/// (`argv[0]` before the first NUL).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn extract_cmdline_basename(cmdline: &[u8]) -> Option<String> {
    let first = cmdline.split(|&b| b == 0).next()?;
    let text = std::str::from_utf8(first).ok()?.trim();
    if text.is_empty() {
        return None;
    }
    let base = text.rsplit('/').next().unwrap_or(text);
    (!base.is_empty()).then(|| base.to_owned())
}

#[cfg(target_os = "linux")]
fn resolve_long_name(proc_dir: &std::path::Path) -> Option<String> {
    if let Ok(exe) = std::fs::read_link(proc_dir.join("exe"))
        && let Some(name) = exe.file_name().and_then(|n| n.to_str())
    {
        let name = name.strip_suffix(" (deleted)").unwrap_or(name);
        if !name.is_empty() {
            return Some(name.to_owned());
        }
    }
    std::fs::read(proc_dir.join("cmdline"))
        .ok()
        .and_then(|bytes| extract_cmdline_basename(&bytes))
}

/// Decide whether `/proc/<pid>/comm` should be resolved to its full executable
/// basename. Skip resolution when `comm` is shorter than Linux's 15-byte
/// `TASK_COMM_LEN - 1` limit, when no configured name exceeds 15 bytes, or when
/// `comm` already matches a configured name (such as built-in `uuremote-server`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn should_resolve_long_name(comm: &str, settings: &SuspendSettings) -> bool {
    if comm.len() < 15 {
        return false;
    }
    let has_long_configured = settings
        .processes
        .iter()
        .chain(&settings.uu_child)
        .any(|wanted| wanted.len() > 15);
    if !has_long_configured {
        return false;
    }
    let already_matched = settings
        .processes
        .iter()
        .chain(&settings.uu_child)
        .any(|wanted| comm.eq_ignore_ascii_case(wanted));
    !already_matched
}

#[cfg(target_os = "linux")]
fn linux_processes(settings: &SuspendSettings) -> Vec<ProcessInfo> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let proc_dir = entry.path();
        let Ok(comm) = std::fs::read_to_string(proc_dir.join("comm")) else {
            continue;
        };
        let mut name = comm.trim_end().to_owned();
        if name.is_empty() {
            continue;
        }
        // Linux `/proc/<pid>/comm` truncates names at 15 bytes (TASK_COMM_LEN-1).
        // Resolve the full executable basename only when a configured name is
        // longer than 15 bytes and `comm` does not already match a configured name.
        if should_resolve_long_name(&name, settings)
            && let Some(full) = resolve_long_name(&proc_dir)
            && settings
                .processes
                .iter()
                .chain(&settings.uu_child)
                .any(|wanted| wanted.len() > 15 && full.eq_ignore_ascii_case(wanted))
        {
            name = full;
        }
        // Only read `/proc/<pid>/stat` (for parent PID) when the process
        // matches a `uu_child` name; avoids hundreds of stat opens every 2 s.
        let need_parent = settings
            .uu_child
            .iter()
            .any(|child| name.eq_ignore_ascii_case(child));
        let parent = if need_parent {
            std::fs::read_to_string(proc_dir.join("stat"))
                .ok()
                .and_then(|stat| parse_parent(&stat))
                .unwrap_or(0)
        } else {
            0
        };
        result.push(ProcessInfo { pid, parent, name });
    }
    result
}

/// The second field after the parenthesised command is the parent PID. The
/// command itself may contain spaces or parentheses, so split after the last
/// `)` rather than on the first one.
#[cfg(target_os = "linux")]
fn parse_parent(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let mut fields = rest.split_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse().ok()
}

#[cfg(windows)]
fn windows_processes() -> Vec<ProcessInfo> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    };

    let mut result = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return result;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = Process32FirstW(snapshot, &mut entry) != 0;
        while found {
            let end = entry
                .szExeFile
                .iter()
                .position(|value| *value == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            if !name.is_empty() {
                result.push(ProcessInfo {
                    pid: entry.th32ProcessID,
                    parent: entry.th32ParentProcessID,
                    name,
                });
            }
            found = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, parent: u32, name: &str) -> ProcessInfo {
        ProcessInfo {
            pid,
            parent,
            name: name.into(),
        }
    }

    fn enabled() -> SuspendSettings {
        SuspendSettings {
            auto: true,
            processes: vec!["uuremote-server".into(), "todesk".into()],
            uu_child: vec!["ffmpeg".into()],
            recover_delay: Duration::from_secs(3),
        }
    }

    #[test]
    fn uu_host_needs_a_live_encoder_child() {
        let idle = vec![process(1, 0, "systemd"), process(42, 1, "uuremote-server")];
        assert_eq!(detect(&enabled(), &idle), None);

        let streaming = vec![
            process(1, 0, "systemd"),
            process(42, 1, "uuremote-server"),
            process(43, 42, "ffmpeg"),
        ];
        assert_eq!(
            detect(&enabled(), &streaming),
            Some("uuremote-server".into())
        );
    }

    #[test]
    fn a_plain_remote_process_matches_by_name() {
        let processes = vec![process(7, 1, "ToDesk")];
        assert_eq!(detect(&enabled(), &processes), Some("todesk".into()));
    }

    #[test]
    fn automatic_detection_can_be_turned_off() {
        let mut settings = enabled();
        settings.auto = false;
        assert_eq!(
            detect(
                &settings,
                &[process(42, 1, "uuremote-server"), process(43, 42, "ffmpeg")]
            ),
            None
        );
    }

    #[test]
    fn an_empty_uu_child_list_matches_the_host_itself() {
        let mut settings = enabled();
        settings.uu_child.clear();
        assert_eq!(
            detect(&settings, &[process(42, 1, "uuremote-server")]),
            Some("uuremote-server".into())
        );
    }

    #[test]
    fn default_candidates_exclude_viewer_processes() {
        for viewer in ["uuremote-viewer", "GameViewer.exe"] {
            assert!(
                !DEFAULT_REMOTE_PROCESSES
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(viewer)),
                "{viewer} is a viewer role and must not auto-pause the host bridge"
            );
        }
    }

    #[test]
    fn long_process_names_extract_basename_from_cmdline() {
        assert_eq!(
            extract_cmdline_basename(b"/usr/bin/teamviewer-daemon\0--foreground\0").as_deref(),
            Some("teamviewer-daemon")
        );
        assert_eq!(
            extract_cmdline_basename(b"uuremote-service\0").as_deref(),
            Some("uuremote-service")
        );
        assert_eq!(extract_cmdline_basename(b"\0"), None);
    }

    #[test]
    fn exact_15_byte_configured_comm_is_not_overwritten_by_long_name_lookup() {
        let mut settings = enabled();
        settings.processes.push("teamviewer-daemon".into());
        // `uuremote-server` is exactly 15 bytes and already matches settings:
        // must NOT trigger `/proc/<pid>/exe` overwrite.
        assert!(!should_resolve_long_name("uuremote-server", &settings));
        // A truncated 15-byte prefix of `teamviewer-daemon` DOES resolve.
        assert!(should_resolve_long_name("teamviewer-daem", &settings));
        // Short names never resolve.
        assert!(!should_resolve_long_name("todesk", &settings));
    }
}
