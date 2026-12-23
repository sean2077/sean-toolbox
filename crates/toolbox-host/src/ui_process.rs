use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use toolbox_core::{Response, UiPage, UiRequest};

const WARM_CONNECT_BUDGET: Duration = Duration::from_secs(2);
const WARM_CONNECT_SLICE_MS: u32 = 100;
const EXIT_GRACE_DEFAULT: Duration = Duration::from_millis(200);
const EXIT_GRACE_CLOSING: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiLaunch {
    pub page: UiPage,
    pub devtools_tool: Option<String>,
    pub paste_clipboard: bool,
}

impl UiLaunch {
    pub fn page(page: UiPage) -> Self {
        Self {
            page,
            devtools_tool: None,
            paste_clipboard: false,
        }
    }

    pub fn devtools_tool(tool: String, paste_clipboard: bool) -> Self {
        Self {
            page: UiPage::DevTools,
            devtools_tool: Some(tool),
            paste_clipboard,
        }
    }
}

pub struct UiProcess {
    tx: mpsc::Sender<Option<UiLaunch>>,
    stopping: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl UiProcess {
    pub fn new(executable: PathBuf, notify: impl Fn(Result<(), String>) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        let stopping_worker = stopping.clone();
        let worker = thread::spawn(move || {
            let mut child: Option<Child> = None;
            let mut endpoint = String::new();
            let mut generation = 0u64;
            loop {
                let message = if child.is_some() {
                    rx.recv_timeout(Duration::from_secs(1))
                } else {
                    rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                };
                let initial_launch = match message {
                    Ok(Some(launch)) => launch,
                    Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if child
                            .as_mut()
                            .is_some_and(|c| matches!(c.try_wait(), Ok(Some(_))))
                        {
                            child = None;
                            cleanup_endpoint(&endpoint);
                        }
                        continue;
                    }
                };
                // Coalesce burst Show requests so stale presses during slow
                // startup or shutdown do not replay after the UI is up.
                let Some(launch) = drain_latest_show(&rx, initial_launch) else {
                    break;
                };
                if stopping_worker.load(Ordering::Acquire) {
                    break;
                }
                let alive = match child.as_mut().map(Child::try_wait) {
                    Some(Ok(None)) => true,
                    Some(Err(error)) => {
                        notify(Err(format!("Cannot inspect the UI process: {error}")));
                        continue;
                    }
                    Some(Ok(Some(_))) => {
                        child = None;
                        cleanup_endpoint(&endpoint);
                        false
                    }
                    None => false,
                };
                if alive {
                    #[cfg(windows)]
                    if let Some(child) = &child {
                        unsafe {
                            windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
                                child.id(),
                            );
                        }
                    }
                    let outcome = activate_warm_ui(
                        &endpoint,
                        &launch,
                        child.as_mut().expect("alive child checked above"),
                        &stopping_worker,
                    );
                    match outcome {
                        WarmOutcome::Activated => {
                            notify(Ok(()));
                            continue;
                        }
                        WarmOutcome::Exited => {
                            child = None;
                            cleanup_endpoint(&endpoint);
                        }
                        WarmOutcome::Stopping => break,
                        WarmOutcome::Failed { message, closing } => {
                            let grace = if closing {
                                EXIT_GRACE_CLOSING
                            } else {
                                EXIT_GRACE_DEFAULT
                            };
                            // Closing the last surface can end the UI between the
                            // initial try_wait and this request. Only a confirmed exit
                            // permits replacement; a live, unresponsive child is never
                            // killed or duplicated to satisfy another Show request.
                            match wait_for_exit(
                                child.as_mut().expect("alive child checked above"),
                                &stopping_worker,
                                grace,
                            ) {
                                Ok(true) => {
                                    child = None;
                                    cleanup_endpoint(&endpoint);
                                }
                                Ok(false) => {
                                    if stopping_worker.load(Ordering::Acquire) {
                                        break;
                                    }
                                    notify(Err(message));
                                    continue;
                                }
                                Err(error) => {
                                    notify(Err(format!("Cannot inspect the UI process: {error}")));
                                    continue;
                                }
                            }
                        }
                    }
                }
                if stopping_worker.load(Ordering::Acquire) {
                    break;
                }
                generation = generation.wrapping_add(1);
                let id = format!("sean-toolbox-ui-{}-{generation}", std::process::id());
                endpoint = match toolbox_ipc::current_user_endpoint(&id) {
                    Ok(x) => x,
                    Err(e) => {
                        notify(Err(e.to_string()));
                        continue;
                    }
                };
                let page_name = match launch.page {
                    UiPage::Overview => "overview",
                    UiPage::Projects => "projects",
                    UiPage::Windows => "windows",
                    UiPage::Settings => "settings",
                    UiPage::Diagnostics => "diagnostics",
                    UiPage::Skills => "skills",
                    UiPage::Link => "link",
                    UiPage::Screenshot => "screenshot",
                    UiPage::Emoji => "emoji",
                    UiPage::Memos => "memos",
                    UiPage::MemosManager => "memos-manager",
                    UiPage::DevTools => "devtools",
                };
                let mut command = Command::new(&executable);
                command
                    .args(["--page", page_name, "--endpoint", &id])
                    .stdin(Stdio::null());
                if let Some(tool) = &launch.devtools_tool {
                    command.args(["--tool", tool]);
                    if launch.paste_clipboard {
                        command.arg("--paste-clipboard");
                    }
                }
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    command.creation_flags(0x08000000);
                }
                match command.spawn() {
                    Ok(process) => {
                        #[cfg(windows)]
                        unsafe {
                            windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
                                process.id(),
                            );
                        }
                        child = Some(process);
                    }
                    Err(e) => {
                        notify(Err(format!("Cannot start {}: {e}", executable.display())));
                        continue;
                    }
                }
                let started = Instant::now();
                loop {
                    if stopping_worker.load(Ordering::Acquire) {
                        break;
                    }
                    if child
                        .as_mut()
                        .is_some_and(|c| matches!(c.try_wait(), Ok(Some(_))))
                    {
                        child = None;
                        cleanup_endpoint(&endpoint);
                        notify(Err(
                            "界面进程提前退出 / UI process exited during startup".into()
                        ));
                        break;
                    }
                    // --page already presented the initial surface. Retried readiness
                    // probes must not clear a query the user has started typing.
                    if toolbox_ipc::request::<_, Response>(
                        &endpoint,
                        &UiRequest {
                            page: launch.page,
                            readiness_only: true,
                            devtools_tool: None,
                            paste_clipboard: false,
                        },
                        150,
                    )
                    .is_ok_and(|r| r.ok)
                    {
                        notify(Ok(()));
                        break;
                    }
                    if started.elapsed() > Duration::from_secs(8) {
                        notify(Err("界面启动超时 / UI startup timed out".into()));
                        break;
                    }
                    thread::sleep(Duration::from_millis(50));
                }
            }
            // Only our own child is stopped when the user explicitly exits the host.
            if let Some(mut child) = child {
                let _ = child.kill();
                let _ = child.wait();
                cleanup_endpoint(&endpoint);
            }
        });
        Self {
            tx,
            stopping,
            worker: Some(worker),
        }
    }

    pub fn show(&self, page: UiPage) -> Result<(), String> {
        self.tx
            .send(Some(UiLaunch::page(page)))
            .map_err(|_| "UI supervisor stopped".into())
    }

    pub fn show_devtools_tool(&self, tool: String, paste_clipboard: bool) -> Result<(), String> {
        self.tx
            .send(Some(UiLaunch::devtools_tool(tool, paste_clipboard)))
            .map_err(|_| "UI supervisor stopped".into())
    }

    pub fn stop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        let _ = self.tx.send(None);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

enum WarmOutcome {
    Activated,
    Exited,
    Stopping,
    Failed { message: String, closing: bool },
}

/// Connect in bounded slices while checking `child.try_wait()` between retries
/// so an exiting UI never stalls `Show` for the full 2s timeout.
fn activate_warm_ui(
    endpoint: &str,
    launch: &UiLaunch,
    child: &mut Child,
    stopping: &AtomicBool,
) -> WarmOutcome {
    let deadline = Instant::now() + WARM_CONNECT_BUDGET;
    let mut connection = loop {
        if stopping.load(Ordering::Acquire) {
            return WarmOutcome::Stopping;
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            return WarmOutcome::Exited;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return WarmOutcome::Failed {
                message: "界面未响应，请关闭界面后重试 / The existing UI is not responding".into(),
                closing: false,
            };
        }
        let slice_ms = remaining
            .as_millis()
            .min(u128::from(WARM_CONNECT_SLICE_MS))
            .max(1) as u32;
        match toolbox_ipc::connect(endpoint, slice_ms) {
            Ok(conn) => break conn,
            Err(error) if error.is_connect_retryable() => continue,
            Err(_) => {
                return WarmOutcome::Failed {
                    message: "界面未响应，请关闭界面后重试 / The existing UI is not responding"
                        .into(),
                    closing: false,
                };
            }
        }
    };
    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(250));
    connection.set_timeout(remaining);
    let result = connection
        .send(&UiRequest {
            page: launch.page,
            readiness_only: false,
            devtools_tool: launch.devtools_tool.clone(),
            paste_clipboard: launch.paste_clipboard,
        })
        .and_then(|()| connection.receive::<Response>());
    match result {
        Ok(response) if response.ok => WarmOutcome::Activated,
        Ok(response) => WarmOutcome::Failed {
            closing: is_closing_message(&response.message),
            message: response.message,
        },
        Err(_) => {
            if matches!(child.try_wait(), Ok(Some(_))) {
                WarmOutcome::Exited
            } else {
                WarmOutcome::Failed {
                    message: "界面未响应，请关闭界面后重试 / The existing UI is not responding"
                        .into(),
                    closing: false,
                }
            }
        }
    }
}

fn is_closing_message(message: &str) -> bool {
    message.eq_ignore_ascii_case("UI is closing")
}

/// Coalesce queued `Show` pages to the most recent page while preserving any
/// queued shutdown sentinel (`None`).
fn drain_latest_show(
    rx: &mpsc::Receiver<Option<UiLaunch>>,
    mut latest: UiLaunch,
) -> Option<UiLaunch> {
    loop {
        match rx.try_recv() {
            Ok(Some(next)) => latest = next,
            Ok(None) | Err(mpsc::TryRecvError::Disconnected) => return None,
            Err(mpsc::TryRecvError::Empty) => return Some(latest),
        }
    }
}

fn wait_for_exit(
    child: &mut Child,
    stopping: &AtomicBool,
    grace: Duration,
) -> std::io::Result<bool> {
    let started = Instant::now();
    let mut pause = Duration::from_millis(5);
    loop {
        if child.try_wait()?.is_some() {
            return Ok(true);
        }
        if stopping.load(Ordering::Acquire) || started.elapsed() >= grace {
            return Ok(false);
        }
        // Retry only after failed activation, with a small fixed total budget.
        // Normal warm activation does not pay this delay or start a poller.
        thread::sleep(pause.min(grace.saturating_sub(started.elapsed())));
        pause = (pause * 2).min(Duration::from_millis(40));
    }
}

fn cleanup_endpoint(endpoint: &str) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        if std::fs::symlink_metadata(endpoint)
            .is_ok_and(|m| m.file_type().is_socket() && m.uid() == unsafe { libc::geteuid() })
        {
            let _ = std::fs::remove_file(endpoint);
        }
    }
    #[cfg(not(unix))]
    let _ = endpoint;
}

impl Drop for UiProcess {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Write;

    struct ControlledChild(Child);

    impl ControlledChild {
        fn new() -> Self {
            // A test-owned child blocked on its private stdin, with no desktop
            // connection, user configuration or timing-dependent startup work.
            Self(
                Command::new("/bin/sh")
                    .args(["-c", "read value"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap(),
            )
        }
    }

    impl Drop for ControlledChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn queued_show_requests_coalesce_to_latest_and_preserve_shutdown() {
        let (tx, rx) = mpsc::channel();
        tx.send(Some(UiLaunch::page(UiPage::Windows))).unwrap();
        tx.send(Some(UiLaunch::page(UiPage::Settings))).unwrap();
        tx.send(Some(UiLaunch::devtools_tool("json".into(), true)))
            .unwrap();
        assert_eq!(
            drain_latest_show(&rx, UiLaunch::page(UiPage::Projects)),
            Some(UiLaunch::devtools_tool("json".into(), true))
        );

        tx.send(Some(UiLaunch::page(UiPage::Windows))).unwrap();
        tx.send(None).unwrap();
        tx.send(Some(UiLaunch::page(UiPage::Projects))).unwrap();
        assert_eq!(
            drain_latest_show(&rx, UiLaunch::page(UiPage::Settings)),
            None
        );
    }

    #[test]
    fn exiting_child_aborts_warm_connect_without_waiting_full_timeout() {
        let mut child = ControlledChild::new();
        let endpoint = toolbox_ipc::current_user_endpoint(&format!(
            "sean-toolbox-ui-exit-test-{}",
            std::process::id()
        ))
        .unwrap();
        let stopping = AtomicBool::new(false);
        let mut stdin = child.0.stdin.take().unwrap();
        let closer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            let _ = stdin.write_all(b"close\n");
        });
        let started = Instant::now();
        let outcome = activate_warm_ui(
            &endpoint,
            &UiLaunch::page(UiPage::Windows),
            &mut child.0,
            &stopping,
        );
        closer.join().unwrap();
        assert!(matches!(outcome, WarmOutcome::Exited));
        assert!(
            started.elapsed() < Duration::from_millis(600),
            "expected prompt exit detection, took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn an_exiting_owned_child_is_reaped_before_replacement() {
        let mut child = ControlledChild::new();
        assert!(child.0.try_wait().unwrap().is_none());
        child
            .0
            .stdin
            .as_mut()
            .unwrap()
            .write_all(b"close\n")
            .unwrap();
        assert!(
            wait_for_exit(
                &mut child.0,
                &AtomicBool::new(false),
                Duration::from_secs(2),
            )
            .unwrap()
        );
        assert!(child.0.try_wait().unwrap().unwrap().success());
    }

    #[test]
    fn a_live_unresponsive_child_remains_owned_and_running() {
        let mut child = ControlledChild::new();
        assert!(
            !wait_for_exit(
                &mut child.0,
                &AtomicBool::new(false),
                Duration::from_millis(20),
            )
            .unwrap()
        );
        assert!(child.0.try_wait().unwrap().is_none());
    }

    #[test]
    fn supervisor_shutdown_cancels_the_exit_grace_wait() {
        let mut child = ControlledChild::new();
        assert!(
            !wait_for_exit(&mut child.0, &AtomicBool::new(true), Duration::from_secs(2),).unwrap()
        );
        assert!(child.0.try_wait().unwrap().is_none());
    }
}
