#[cfg(windows)]
use crate::focus_watch::{FocusQueue, FocusWatch};
use crate::{
    autostart,
    hotkeys::{Binding, Hotkeys},
    link_worker::LinkWorker,
    memos_worker::MemosWorker,
    shortcut_capture::ShortcutCapture,
    skills_worker::SkillsWorker,
    ui_process::UiProcess,
};
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use toolbox_core::{
    AppProfile, Config, HostCommand, HostStatus, LinkCommand, LinkTarget, PROTOCOL_VERSION,
    Platform, Request, Response, UiPage, storage::ConfigStore,
};
use toolbox_i18n::{Locale, messages};
use toolbox_windows::{WindowCapabilities, WindowService};
use tray_icon::{
    TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    window::WindowId,
};

const MAX_IPC_CLIENTS: usize = 8;
const MAX_CONSECUTIVE_ACCEPT_ERRORS: u32 = 10;

type Reply = mpsc::Sender<Response>;
pub enum Event {
    Command(Request, Reply),
    Hotkey(GlobalHotKeyEvent),
    Menu(MenuEvent),
    Tray(TrayIconEvent),
    WindowDone(String, Result<String, String>, Option<Reply>),
    LaunchDone(Result<String, String>, Option<Reply>),
    Capabilities(WindowCapabilities, Option<Reply>),
    Ui(Result<(), String>),
    Warning(String),
    #[cfg(target_os = "linux")]
    WaylandScreenshot,
    #[cfg(windows)]
    ForegroundChanged(u64),
    #[cfg(windows)]
    ForegroundChecked(Result<(), String>),
}
enum WindowTask {
    Toggle(AppProfile, u64, Option<Reply>),
    Launch(AppProfile, Option<Reply>),
    Reset,
    Probe(Option<Reply>),
    #[cfg(windows)]
    ForegroundChanged,
    Shutdown,
}

struct ClientSlotGuard(Arc<AtomicUsize>);
impl ClientSlotGuard {
    fn try_acquire(counter: &Arc<AtomicUsize>, limit: usize) -> Option<Self> {
        let mut current = counter.load(Ordering::Acquire);
        loop {
            if current >= limit {
                return None;
            }
            match counter.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self(counter.clone())),
                Err(observed) => current = observed,
            }
        }
    }
}
impl Drop for ClientSlotGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn handle_ipc_connection(
    mut connection: toolbox_ipc::PipeConnection,
    sender: EventLoopProxy<Event>,
    stopping: Arc<AtomicBool>,
    shutdown_ipc: toolbox_ipc::ShutdownHandle,
    _slot: ClientSlotGuard,
) {
    if stopping.load(Ordering::Acquire) {
        let _ = connection.send(&Response::error("Host is shutting down"));
        return;
    }
    let request = match connection.receive::<Request>() {
        Ok(r) => r,
        Err(e) => {
            let _ = connection.send(&Response::error(e.to_string()));
            return;
        }
    };
    if stopping.load(Ordering::Acquire) {
        let _ = connection.send(&Response::error("Host is shutting down"));
        return;
    }
    let quitting =
        matches!(request.command, HostCommand::Quit) && request.version == PROTOCOL_VERSION;
    let reply_timeout = toolbox_ipc::command_timeout(&request.command);
    let (tx, rx) = mpsc::channel();
    if sender.send_event(Event::Command(request, tx)).is_err() {
        let _ = connection.send(&Response::error("Host is shutting down"));
        return;
    }
    let response = rx
        .recv_timeout(reply_timeout)
        .unwrap_or_else(|_| Response::error("Host operation timed out"));
    connection.set_timeout(toolbox_ipc::DEFAULT_RPC_TIMEOUT);
    let _ = connection.send(&response);
    if quitting && response.ok {
        stopping.store(true, Ordering::Release);
        shutdown_ipc.trigger();
    }
}

pub fn run(
    config: Config,
    store: ConfigStore,
    server: toolbox_ipc::PipeServer,
    initial: Option<UiPage>,
) -> Result<(), String> {
    let mut builder = EventLoop::<Event>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        builder
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_default_menu(false)
            .with_activate_ignoring_other_apps(false);
    }
    let event_loop = builder
        .build()
        .map_err(|e| format!("Desktop event loop: {e}"))?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();
    let sender = proxy.clone();
    GlobalHotKeyEvent::set_event_handler(Some(move |e| {
        let _ = sender.send_event(Event::Hotkey(e));
    }));
    let sender = proxy.clone();
    MenuEvent::set_event_handler(Some(move |e| {
        let _ = sender.send_event(Event::Menu(e));
    }));
    let sender = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |e| {
        let _ = sender.send_event(Event::Tray(e));
    }));

    let mut app = App::new(config, store, proxy.clone(), initial)?;
    let sender = proxy.clone();
    let stopping = Arc::new(AtomicBool::new(false));
    let server_stopping = stopping.clone();
    let shutdown_ipc = server.shutdown_handle();
    let listener_shutdown = shutdown_ipc.clone();
    let active_clients = Arc::new(AtomicUsize::new(0));
    let listener = thread::spawn(move || {
        let mut consecutive_errors = 0u32;
        while !server_stopping.load(Ordering::Acquire) {
            let connection = match server.accept() {
                Ok(c) => {
                    consecutive_errors = 0;
                    c
                }
                Err(e) if e.is_shutdown() => break,
                Err(e) if e.is_transient_accept() => {
                    consecutive_errors = 0;
                    continue;
                }
                Err(e) => {
                    consecutive_errors += 1;
                    if consecutive_errors == 1 {
                        let _ = sender.send_event(Event::Warning(format!("IPC accept error: {e}")));
                    }
                    if consecutive_errors >= MAX_CONSECUTIVE_ACCEPT_ERRORS {
                        let _ =
                            sender.send_event(Event::Warning(format!("IPC listener stopped: {e}")));
                        break;
                    }
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
            };
            if server_stopping.load(Ordering::Acquire) {
                break;
            }
            let Some(slot) = ClientSlotGuard::try_acquire(&active_clients, MAX_IPC_CLIENTS) else {
                let _ = connection.send(&Response::error("Host IPC is busy; retry shortly"));
                continue;
            };
            let client_sender = sender.clone();
            let client_stopping = server_stopping.clone();
            let client_shutdown = listener_shutdown.clone();
            let spawn_result = thread::Builder::new()
                .name("ipc-client".into())
                .spawn(move || {
                    handle_ipc_connection(
                        connection,
                        client_sender,
                        client_stopping,
                        client_shutdown,
                        slot,
                    );
                });
            if let Err(error) = spawn_result {
                let _ =
                    sender.send_event(Event::Warning(format!("IPC client worker failed: {error}")));
            }
        }
    });
    let result = event_loop.run_app(&mut app).map_err(|e| e.to_string());
    stopping.store(true, Ordering::Release);
    shutdown_ipc.trigger();
    drop(app);
    let _ = listener.join();
    result
}

struct App {
    config: Config,
    store: ConfigStore,
    revision: u64,
    status: HostStatus,
    hotkeys: Option<Hotkeys>,
    #[cfg(target_os = "linux")]
    _screenshot_dbus: Option<zbus::blocking::Connection>,
    tray: Option<TrayIcon>,
    window_tx: mpsc::SyncSender<WindowTask>,
    window_stopping: Arc<AtomicBool>,
    window_reset_requested: Arc<AtomicBool>,
    window_revision: Arc<AtomicU64>,
    window_worker: Option<thread::JoinHandle<()>>,
    #[cfg(windows)]
    proxy: EventLoopProxy<Event>,
    #[cfg(windows)]
    focus_watch: Option<FocusWatch>,
    #[cfg(windows)]
    focus_queue: FocusQueue,
    busy: HashSet<String>,
    ui: UiProcess,
    skills: SkillsWorker,
    memos: MemosWorker,
    initial: Option<UiPage>,
    executable: PathBuf,
    pressed: HashSet<u32>,
    shortcut_capture: ShortcutCapture,
    link: LinkWorker,
    quit_replies: Vec<Reply>,
}

impl App {
    fn new(
        config: Config,
        store: ConfigStore,
        proxy: EventLoopProxy<Event>,
        initial: Option<UiPage>,
    ) -> Result<Self, String> {
        let executable = std::env::current_exe().map_err(|e| e.to_string())?;
        let revision = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_micros() as u64;
        let ui_executable = executable.with_file_name(if cfg!(windows) {
            "sean-toolbox-ui.exe"
        } else {
            "sean-toolbox-ui"
        });
        let sender = proxy.clone();
        let ui = UiProcess::new(ui_executable, move |result| {
            let _ = sender.send_event(Event::Ui(result));
        });
        let skills = SkillsWorker::new(store.path());
        let (window_tx, rx) = mpsc::sync_channel(16);
        let window_stopping = Arc::new(AtomicBool::new(false));
        let worker_stopping = window_stopping.clone();
        let window_reset_requested = Arc::new(AtomicBool::new(false));
        let worker_reset_requested = window_reset_requested.clone();
        let window_revision = Arc::new(AtomicU64::new(revision));
        let worker_revision = window_revision.clone();
        let worker_proxy = proxy.clone();
        let window_worker = thread::spawn(move || {
            let mut windows = WindowService::with_cancel(worker_stopping.clone());
            let _ = worker_proxy.send_event(Event::Capabilities(windows.capabilities(), None));
            while let Ok(task) = rx.recv() {
                // Quit cancels queued work, then drops the backend on its owner
                // thread so temporary window styles are restored before exit.
                if worker_stopping.load(Ordering::Acquire) {
                    break;
                }
                // A committed configuration change must invalidate retained
                // window state even if the bounded queue was full when saved.
                if worker_reset_requested.swap(false, Ordering::AcqRel)
                    && let Err(error) = windows.reset()
                {
                    let _ = worker_proxy.send_event(Event::Warning(format!("Windows: {error}")));
                }
                match task {
                    WindowTask::Toggle(profile, revision, reply) => {
                        let (mut result, needs_reset) =
                            toggle_at_revision(revision, &worker_revision, || {
                                windows.toggle(&profile)
                            });
                        if needs_reset && let Err(error) = windows.reset() {
                            result = Err(format!(
                                "{}\nWindow cleanup: {error}",
                                result.err().unwrap_or_default()
                            ));
                        }
                        // Even a stale task completes through WindowDone, so
                        // the host clears its busy id and replies to its caller.
                        let _ =
                            worker_proxy.send_event(Event::WindowDone(profile.id, result, reply));
                    }
                    WindowTask::Launch(profile, reply) => {
                        let result = toolbox_windows::launch_profile(&profile)
                            .map(|()| "应用已启动 / Application launched".into());
                        let _ = worker_proxy.send_event(Event::LaunchDone(result, reply));
                    }
                    WindowTask::Reset => {}
                    WindowTask::Probe(reply) => {
                        let _ = worker_proxy
                            .send_event(Event::Capabilities(windows.capabilities(), reply));
                    }
                    #[cfg(windows)]
                    WindowTask::ForegroundChanged => {
                        let result = windows.foreground_changed();
                        let _ = worker_proxy.send_event(Event::ForegroundChecked(result));
                    }
                    WindowTask::Shutdown => break,
                }
            }
            if let Err(error) = windows.reset() {
                eprintln!("Sean Toolbox: window cleanup: {error}");
            }
        });
        let mut link = LinkWorker::new(store.path(), &config.link);
        let memos = MemosWorker::new(store.path(), &config.memos, link.suppressor());
        let link_warnings = link.take_warnings();
        #[cfg(target_os = "linux")]
        let screenshot_dbus = {
            let dbus_proxy = proxy.clone();
            crate::wayland::start_screenshot_dbus_bridge(move || {
                let _ = dbus_proxy.send_event(Event::WaylandScreenshot);
            })
        };
        Ok(Self {
            config,
            store,
            revision,
            status: HostStatus {
                process_id: std::process::id(),
                warnings: link_warnings,
                ..HostStatus::default()
            },
            hotkeys: None,
            #[cfg(target_os = "linux")]
            _screenshot_dbus: screenshot_dbus,
            tray: None,
            window_tx,
            window_stopping,
            window_reset_requested,
            window_revision,
            window_worker: Some(window_worker),
            #[cfg(windows)]
            proxy,
            #[cfg(windows)]
            focus_watch: None,
            #[cfg(windows)]
            focus_queue: FocusQueue::default(),
            busy: HashSet::new(),
            ui,
            skills,
            memos,
            initial,
            executable,
            pressed: HashSet::new(),
            shortcut_capture: ShortcutCapture::default(),
            link,
            quit_replies: Vec::new(),
        })
    }

    fn show(&mut self, page: UiPage) -> Result<(), String> {
        if page == UiPage::Screenshot {
            return self.trigger_screenshot(true);
        }
        self.ui.show(page)
    }

    fn show_devtools_tool(
        &mut self,
        tool: &str,
        paste_clipboard: Option<bool>,
    ) -> Result<(), String> {
        let canonical = toolbox_core::canonical_devtools_tool_id(tool)
            .ok_or_else(|| format!("Unknown DevTools tool: {tool}"))?;
        let paste = paste_clipboard.unwrap_or(self.config.devtools.auto_paste_on_tool_hotkey);
        self.ui.show_devtools_tool(canonical.to_owned(), paste)
    }

    fn trigger_screenshot(&mut self, allow_kwin_snapshot: bool) -> Result<(), String> {
        if !self.config.screenshot.enabled {
            return Err("截图模块已停用 / Screenshot module is disabled".into());
        }
        #[cfg(target_os = "linux")]
        if allow_kwin_snapshot
            && self._screenshot_dbus.is_some()
            && self
                .hotkeys
                .as_ref()
                .is_some_and(|h| h.is_wayland() && h.available())
            && self
                .hotkeys
                .as_ref()
                .expect("checked above")
                .invoke_screenshot()
                .is_ok()
        {
            return Ok(());
        }
        let _ = allow_kwin_snapshot;
        self.ui.show(UiPage::Screenshot)
    }

    fn launch(&mut self, id: &str, reply: Option<Reply>) {
        let result: Result<(), String> = (|| {
            if !self.config.windows.enabled {
                return Err("窗口模块已停用 / Window module is disabled".into());
            }
            let profile = self
                .config
                .windows
                .profiles
                .iter()
                .find(|p| p.id == id)
                .ok_or("Unknown profile")?;
            if !profile.enabled {
                return Err("此应用配置已停用 / Profile is disabled".into());
            }
            if profile.platform != Platform::current() {
                return Err("此配置属于其他操作系统 / Profile belongs to another platform".into());
            }
            self.window_tx
                .try_send(WindowTask::Launch(profile.clone(), reply.clone()))
                .map_err(|_| "Window worker is busy".to_string())
        })();
        if let Err(error) = result {
            self.status.last_action = error.clone();
            if let Some(reply) = reply {
                let _ = reply.send(Response::error(error));
            }
        }
    }

    fn toggle(&mut self, id: &str, mut reply: Option<Reply>) {
        let result: Result<(), String> = (|| {
            if !self.config.windows.enabled {
                return Err("窗口模块已停用 / Window module is disabled".into());
            }
            let profile = self
                .config
                .windows
                .profiles
                .iter()
                .find(|p| p.id == id)
                .ok_or("Unknown profile")?;
            if !profile.enabled {
                return Err("此应用配置已停用 / Profile is disabled".into());
            }
            if profile.platform != Platform::current() {
                return Err("此配置属于其他操作系统 / Profile belongs to another platform".into());
            }
            #[cfg(windows)]
            if profile.quake.enabled
                && profile.quake.hide_on_focus_loss
                && self.focus_watch.is_none()
            {
                return Err("失焦收起监听未就绪，请重新保存配置或查看运行状态 / Foreground watcher is unavailable".into());
            }
            #[cfg(target_os = "linux")]
            if self.hotkeys.as_ref().is_some_and(Hotkeys::is_wayland) {
                let hotkeys = self
                    .hotkeys
                    .as_ref()
                    .expect("the Wayland backend was checked above");
                let result = if hotkeys.available() {
                    hotkeys.invoke_profile(id)
                } else {
                    Err(
                        "Wayland KWin 脚本未加载，请重新保存配置或检查运行状态 / Wayland KWin script is not loaded"
                            .into(),
                    )
                };
                if let Some(reply) = reply.take() {
                    let _ = reply.send(match &result {
                        Ok(()) => Response::success("应用切换已请求 / Toggle requested"),
                        Err(error) => Response::error(error.clone()),
                    });
                }
                return result;
            }
            if self.busy.contains(id) {
                return Err(
                    "此应用正在处理上一操作 / Application operation is already in progress".into(),
                );
            }
            self.window_tx
                .try_send(WindowTask::Toggle(
                    profile.clone(),
                    self.revision,
                    reply.clone(),
                ))
                .map_err(|_| "Window worker is busy".to_string())?;
            self.busy.insert(id.into());
            Ok(())
        })();
        if let Err(error) = result {
            self.status.last_action = error.clone();
            if let Some(reply) = reply.take() {
                let _ = reply.send(Response::error(error));
            }
        }
    }

    fn save(&mut self, config: Config, expected_revision: u64) -> Result<(), String> {
        if expected_revision != self.revision {
            return Err(
                "配置已更新，请重新载入再保存 / Configuration changed; reload before saving".into(),
            );
        }
        config.validate()?;
        if !self.busy.is_empty() {
            return Err(
                "请等待当前窗口操作完成后保存 / Wait for the current window operation to finish"
                    .into(),
            );
        }
        #[cfg(windows)]
        if self.focus_queue.pending() {
            return Err(
                "请等待当前窗口操作完成后保存 / Wait for the current window operation to finish"
                    .into(),
            );
        }
        // Install a newly requested watcher before touching shortcuts, startup
        // settings or disk. On any later failure this local guard unhooks itself.
        #[cfg(windows)]
        let prepared_watch = if needs_focus_watch(&config) && self.focus_watch.is_none() {
            Some(FocusWatch::new(self.proxy.clone())?)
        } else {
            None
        };
        let hotkeys = self.hotkeys.as_mut().ok_or("Host is still starting")?;
        let prepared = hotkeys.prepare(&config)?;
        let startup_changed = config.general.autostart != self.config.general.autostart;
        if startup_changed
            && let Err(error) = autostart::set(config.general.autostart, &self.executable)
        {
            hotkeys.rollback(prepared);
            return Err(error);
        }
        if let Err(error) = self.store.save(&config) {
            hotkeys.rollback(prepared);
            if startup_changed
                && let Err(rollback) =
                    autostart::set(self.config.general.autostart, &self.executable)
            {
                self.status.warnings.push(rollback);
            }
            return Err(error);
        }
        let warnings = hotkeys.commit(prepared);
        self.status.hotkeys = hotkeys.available();
        self.status.warnings.retain(|s| {
            !s.starts_with("Hotkeys:") && !s.starts_with("Wayland:") && !s.starts_with("Link")
        });
        self.status.warnings.extend(warnings);
        #[cfg(target_os = "linux")]
        if hotkeys.is_wayland() {
            if hotkeys.available() {
                self.status.backend = "Linux / KWin (Wayland)".into();
                self.status.window_control = true;
                self.status.warnings.retain(|w| !w.starts_with("Windows:"));
            } else {
                self.status.window_control = false;
            }
        }
        let language_changed = self.config.general.language != config.general.language;
        self.config = config;
        self.link.apply(&self.config.link);
        self.memos.reconfigure(&self.config.memos);
        self.status.warnings.extend(self.link.take_warnings());
        #[cfg(windows)]
        {
            if !needs_focus_watch(&self.config) {
                self.focus_watch = None;
                self.focus_queue.clear();
            } else if let Some(watch) = prepared_watch {
                self.focus_watch = Some(watch);
            }
            self.status
                .warnings
                .retain(|warning| !warning.starts_with("Quake focus:"));
        }
        self.revision += 1;
        self.window_revision.store(self.revision, Ordering::Release);
        self.pressed.clear();
        self.window_reset_requested.store(true, Ordering::Release);
        let _ = self.window_tx.try_send(WindowTask::Reset);
        if language_changed {
            self.create_tray();
        }
        Ok(())
    }

    #[cfg(windows)]
    fn dispatch_focus_check(&mut self) {
        if self.focus_watch.is_some() {
            self.focus_queue.dispatch(|| {
                self.window_tx
                    .try_send(WindowTask::ForegroundChanged)
                    .is_ok()
            });
        }
    }

    fn stop_window_worker(&mut self) {
        #[cfg(windows)]
        {
            self.focus_watch = None;
        }
        self.window_stopping.store(true, Ordering::Release);
        // A full queue already wakes the receiver; the atomic flag makes it
        // discard those tasks. An empty queue is woken by Shutdown itself.
        let _ = self.window_tx.try_send(WindowTask::Shutdown);
        if let Some(worker) = self.window_worker.take() {
            let _ = worker.join();
        }
    }

    fn response(&self, message: &str, with_config: bool) -> Response {
        Response {
            ok: true,
            message: message.into(),
            config: with_config.then(|| self.config.clone()),
            status: Some(self.status.clone()),
            revision: self.revision,
            skills: None,
            shortcut_capture: None,
            link: Some(self.link.status()),
            memos: Some(self.memos.status()),
        }
    }

    fn command(&mut self, request: Request, reply: Reply, event_loop: &ActiveEventLoop) {
        if request.version != PROTOCOL_VERSION {
            let _ = reply.send(Response::error("Unsupported protocol version"));
            return;
        }
        let response = match request.command {
            HostCommand::Ping => self.response("pong", false),
            HostCommand::GetConfig => self.response("Configuration", true),
            HostCommand::GetSkills => Response {
                skills: Some(self.skills.snapshot()),
                ..Response::success("Skills status")
            },
            HostCommand::GetMemos => Response {
                memos: Some(self.memos.status()),
                ..Response::success("Memo status")
            },
            HostCommand::Memo(command) => {
                self.memos.submit(command, reply);
                return;
            }
            HostCommand::PasteText { text, auto_paste } => {
                self.memos.paste_text(text, auto_paste, reply);
                return;
            }
            HostCommand::Link(command) => match command {
                LinkCommand::Status => self.response("Link status", false),
                LinkCommand::ClearCache => {
                    self.link.clear_cache();
                    self.response("Link clipboard cache cleared", false)
                }
                LinkCommand::Pause(target) => {
                    self.link.set_manual_suspend(target, true);
                    self.response("Link paused", false)
                }
                LinkCommand::Resume(target) => {
                    self.link.set_manual_suspend(target, false);
                    self.response("Link resumed", false)
                }
                LinkCommand::Switch { target } => match self.link.switch_kvm(target) {
                    Ok(()) => self.response("Link KVM switched", false),
                    Err(error) => Response::error(error),
                },
                LinkCommand::Service(action) => match self.link.manage_windows_service(action) {
                    Ok(msg) => self.response(&msg, false),
                    Err(error) => Response::error(error),
                },
            },
            HostCommand::Skills(command) => match self.skills.submit(command) {
                Ok(snapshot) => Response {
                    skills: Some(snapshot),
                    ..Response::success("Skills 操作已接受 / Skills operation accepted")
                },
                Err(error) => Response::error(error),
            },
            HostCommand::ShortcutCapture { token, action } => {
                let state = self.shortcut_capture.request(token, action, Instant::now());
                Response {
                    shortcut_capture: Some(state),
                    ..Response::success("Shortcut capture")
                }
            }
            HostCommand::Status => {
                if self
                    .window_tx
                    .try_send(WindowTask::Probe(Some(reply.clone())))
                    .is_ok()
                {
                    return;
                }
                self.response(
                    "Window worker is busy; showing last known capabilities",
                    false,
                )
            }
            HostCommand::Show(page) => {
                if self.hotkeys.as_ref().is_some_and(Hotkeys::is_wayland) {
                    let shortcut = match page {
                        UiPage::Projects if self.config.projects.enabled => {
                            Some(self.config.projects.hotkey.as_str())
                        }
                        UiPage::Emoji if self.config.emoji.enabled => {
                            Some(self.config.emoji.hotkey.as_str())
                        }
                        UiPage::Memos if self.config.memos.enabled => {
                            Some(self.config.memos.hotkey.as_str())
                        }
                        UiPage::DevTools if self.config.devtools.enabled => {
                            Some(self.config.devtools.hotkey.as_str())
                        }
                        _ => None,
                    }
                    .filter(|s| !s.is_empty());
                    if self.shortcut_capture.intercept(shortcut, Instant::now()) {
                        let _ = reply.send(self.response("Shortcut captured", false));
                        return;
                    }
                }
                match self.show(page) {
                    Ok(()) => self.response("Opening Sean Toolbox", false),
                    Err(e) => Response::error(e),
                }
            }
            HostCommand::ShowDevToolsTool {
                tool,
                paste_clipboard,
            } => {
                let canonical = toolbox_core::canonical_devtools_tool_id(&tool);
                if self.hotkeys.as_ref().is_some_and(Hotkeys::is_wayland)
                    && self.config.devtools.enabled
                    && let Some(id) = canonical
                {
                    let shortcut = self
                        .config
                        .devtools
                        .tool_hotkeys
                        .get(id)
                        .map(String::as_str)
                        .filter(|s| !s.is_empty());
                    if self.shortcut_capture.intercept(shortcut, Instant::now()) {
                        let _ = reply.send(self.response("Shortcut captured", false));
                        return;
                    }
                }
                match self.show_devtools_tool(&tool, paste_clipboard) {
                    Ok(()) => self.response("Opening DevTools tool", false),
                    Err(e) => Response::error(e),
                }
            }
            HostCommand::SaveConfig {
                config,
                expected_revision,
            } => match self.save(*config, expected_revision) {
                Ok(()) => self.response("配置已保存 / Configuration saved", true),
                Err(e) => Response::error(e),
            },
            HostCommand::Toggle { id } => {
                self.toggle(&id, Some(reply));
                return;
            }
            HostCommand::Launch { id } => {
                if self.hotkeys.as_ref().is_some_and(Hotkeys::is_wayland)
                    && self.config.windows.enabled
                {
                    let shortcut = self
                        .config
                        .windows
                        .profiles
                        .iter()
                        .find(|profile| profile.id == id && profile.enabled)
                        .map(|profile| profile.hotkey.as_str())
                        .filter(|s| !s.is_empty());
                    if self.shortcut_capture.intercept(shortcut, Instant::now()) {
                        let _ = reply.send(self.response("Shortcut captured", false));
                        return;
                    }
                }
                self.launch(&id, Some(reply));
                return;
            }
            HostCommand::Quit => {
                self.quit_replies.push(reply);
                event_loop.exit();
                return;
            }
        };
        let _ = reply.send(response);
    }

    fn create_tray(&mut self) {
        // Release the existing icon first so the replacement does not collide
        // with the same tray/SNI ID or leave a stale icon on failure.
        self.tray = None;
        self.status
            .warnings
            .retain(|warning| !warning.starts_with("Tray:"));
        let locale = Locale::from_tag(&self.config.general.language);
        let build = || -> Result<TrayIcon, String> {
            let menu = Menu::new();
            for (id, label) in [
                ("screenshot", messages::common_screenshot().render(locale)),
                ("emoji", messages::common_emoji().render(locale)),
                ("memos", messages::common_memos().render(locale)),
                ("devtools", messages::common_devtools().render(locale)),
                (
                    "projects",
                    messages::common_recent_projects().render(locale),
                ),
                ("windows", messages::tray_windows().render(locale)),
                ("skills", messages::common_skills().render(locale)),
                ("link", messages::tray_link().render(locale)),
                ("link_pause", messages::tray_link_pause().render(locale)),
                ("link_resume", messages::tray_link_resume().render(locale)),
                ("settings", messages::common_settings().render(locale)),
                ("diagnostics", messages::tray_diagnostics().render(locale)),
                ("quit", messages::tray_quit().render(locale)),
            ] {
                menu.append(&MenuItem::with_id(id, label, true, None))
                    .map_err(|e| e.to_string())?;
            }
            #[cfg(not(target_os = "linux"))]
            let icon = {
                #[cfg(target_os = "macos")]
                let rgba =
                    include_bytes!("../../../packaging/icons/tray-template-32.rgba").to_vec();
                #[cfg(not(target_os = "macos"))]
                let rgba = include_bytes!("../../../packaging/icons/tray-32.rgba").to_vec();
                tray_icon::Icon::from_rgba(rgba, 32, 32).map_err(|e| e.to_string())?
            };
            let builder = TrayIconBuilder::new()
                .with_id("sean-toolbox")
                .with_title("Sean Toolbox")
                .with_menu(Box::new(menu))
                .with_tooltip(messages::tray_tooltip().render(locale))
                .with_menu_on_left_click(false);
            // ksni only exports IconName when the icon is a theme name rather
            // than an RGBA bitmap; Linux installs the same name as the desktop
            // entry (packaging/sean-toolbox.svg).
            #[cfg(target_os = "linux")]
            let builder =
                builder.with_native_icon(tray_icon::NativeIcon::from_name("sean-toolbox"));
            #[cfg(target_os = "macos")]
            let builder = builder.with_icon_templated(icon);
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let builder = builder.with_icon(icon);
            builder.build().map_err(|e| e.to_string())
        };
        match build() {
            Ok(tray) => {
                self.tray = Some(tray);
                self.status.tray = true;
            }
            Err(error) => {
                self.status.tray = false;
                self.status.warnings.push(format!("Tray: {error}"));
            }
        }
    }
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {
        if self.hotkeys.is_some() {
            return;
        }
        let (hotkeys, warnings) = Hotkeys::new(&self.config, &self.executable);
        self.status.hotkeys = hotkeys.available();
        self.status.warnings.extend(warnings);
        if hotkeys.is_wayland() && hotkeys.available() {
            // The window worker may have reported X11 capabilities before the
            // compositor script was loaded; the script owns window control now.
            self.status.backend = "Linux / KWin (Wayland)".into();
            self.status.window_control = true;
            self.status.warnings.retain(|w| !w.starts_with("Windows:"));
        }
        self.hotkeys = Some(hotkeys);
        self.create_tray();
        #[cfg(windows)]
        if needs_focus_watch(&self.config) {
            match FocusWatch::new(self.proxy.clone()) {
                Ok(watch) => self.focus_watch = Some(watch),
                Err(error) => self.status.warnings.push(format!("Quake focus: {error}")),
            }
        }
        if self.config.general.autostart
            && let Err(e) = autostart::set(true, &self.executable)
        {
            self.status.warnings.push(e);
        }
        if let Some(page) = self.initial.take()
            && let Err(e) = self.show(page)
        {
            self.status.warnings.push(e);
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}

    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(hotkeys) = &mut self.hotkeys {
            hotkeys.shutdown();
        }
        self.skills.stop();
        self.link.stop();
        self.stop_window_worker();
        self.ui.stop();
        let response = self.response("Sean Toolbox stopped", false);
        for reply in self.quit_replies.drain(..) {
            let _ = reply.send(response.clone());
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: Event) {
        match event {
            Event::Command(request, reply) => self.command(request, reply, event_loop),
            Event::Hotkey(event) => {
                if event.state == HotKeyState::Released {
                    self.pressed.remove(&event.id);
                    return;
                }
                if !self.pressed.insert(event.id) {
                    return;
                }
                let binding = self.hotkeys.as_ref().and_then(|h| h.binding(event.id));
                let shortcut = match binding.as_ref() {
                    Some(Binding::Launcher) => Some(self.config.projects.hotkey.as_str()),
                    Some(Binding::Screenshot) => Some(self.config.screenshot.hotkey.as_str()),
                    Some(Binding::Emoji) => Some(self.config.emoji.hotkey.as_str()),
                    Some(Binding::Memos) => Some(self.config.memos.hotkey.as_str()),
                    Some(Binding::DevTools) => Some(self.config.devtools.hotkey.as_str()),
                    Some(Binding::DevToolsTool(tool)) => self
                        .config
                        .devtools
                        .tool_hotkeys
                        .get(tool)
                        .map(String::as_str),
                    Some(Binding::Profile(id)) => self
                        .config
                        .windows
                        .profiles
                        .iter()
                        .find(|profile| &profile.id == id)
                        .map(|profile| profile.hotkey.as_str()),
                    None => None,
                };
                if self.shortcut_capture.intercept(shortcut, Instant::now()) {
                    return;
                }
                match binding {
                    Some(Binding::Launcher) if self.config.projects.enabled => {
                        if let Err(e) = self.show(UiPage::Projects) {
                            self.status.last_action = e;
                        }
                    }
                    Some(Binding::Launcher) => {}
                    Some(Binding::Screenshot) if self.config.screenshot.enabled => {
                        if let Err(e) = self.trigger_screenshot(false) {
                            self.status.last_action = e;
                        }
                    }
                    Some(Binding::Screenshot) => {}
                    Some(Binding::Emoji) if self.config.emoji.enabled => {
                        if let Err(e) = self.show(UiPage::Emoji) {
                            self.status.last_action = e;
                        }
                    }
                    Some(Binding::Emoji) => {}
                    Some(Binding::Memos) if self.config.memos.enabled => {
                        if let Err(e) = self.show(UiPage::Memos) {
                            self.status.last_action = e;
                        }
                    }
                    Some(Binding::Memos) => {}
                    Some(Binding::DevTools) if self.config.devtools.enabled => {
                        if let Err(e) = self.show(UiPage::DevTools) {
                            self.status.last_action = e;
                        }
                    }
                    Some(Binding::DevTools) => {}
                    Some(Binding::DevToolsTool(tool)) if self.config.devtools.enabled => {
                        if let Err(e) = self.show_devtools_tool(&tool, None) {
                            self.status.last_action = e;
                        }
                    }
                    Some(Binding::DevToolsTool(_)) => {}
                    Some(Binding::Profile(id)) => self.toggle(&id, None),
                    None => {}
                }
            }
            #[cfg(target_os = "linux")]
            Event::WaylandScreenshot => {
                let shortcut = self
                    .config
                    .screenshot
                    .enabled
                    .then_some(self.config.screenshot.hotkey.as_str())
                    .filter(|s| !s.is_empty());
                if self.shortcut_capture.intercept(shortcut, Instant::now()) {
                    return;
                }
                if let Err(e) = self.trigger_screenshot(false) {
                    self.status.last_action = e;
                }
            }
            Event::Menu(event) => {
                let locale = Locale::from_tag(&self.config.general.language);
                match event.id.0.as_str() {
                    "link_pause" => {
                        self.link.set_manual_suspend(LinkTarget::All, true);
                        self.status.last_action = messages::tray_link_pause().render(locale);
                        return;
                    }
                    "link_resume" => {
                        self.link.set_manual_suspend(LinkTarget::All, false);
                        self.status.last_action = messages::tray_link_resume().render(locale);
                        return;
                    }
                    _ => {}
                }
                let page = match event.id.0.as_str() {
                    "screenshot" => UiPage::Screenshot,
                    "emoji" => UiPage::Emoji,
                    "memos" => UiPage::Memos,
                    "devtools" => UiPage::DevTools,
                    "projects" => UiPage::Projects,
                    "windows" => UiPage::Windows,
                    "settings" => UiPage::Settings,
                    "diagnostics" => UiPage::Diagnostics,
                    "skills" => UiPage::Skills,
                    "link" => UiPage::Link,
                    "quit" => {
                        event_loop.exit();
                        return;
                    }
                    _ => return,
                };
                if let Err(e) = self.show(page) {
                    self.status.last_action = e;
                }
            }
            Event::Tray(TrayIconEvent::Click {
                button: tray_icon::MouseButton::Left,
                button_state: tray_icon::MouseButtonState::Up,
                ..
            }) => {
                if let Err(e) = self.show(UiPage::Overview) {
                    self.status.last_action = e;
                }
            }
            Event::Tray(_) => {}
            Event::WindowDone(id, result, reply) => {
                self.busy.remove(&id);
                let response = match result {
                    Ok(message) => {
                        self.status.last_action = message.clone();
                        self.response(&message, false)
                    }
                    Err(error) => {
                        self.status.last_action = error.clone();
                        Response::error(error)
                    }
                };
                if let Some(reply) = reply {
                    let _ = reply.send(response);
                }
            }
            Event::LaunchDone(result, reply) => {
                let response = match result {
                    Ok(message) => {
                        self.status.last_action = message.clone();
                        self.response(&message, false)
                    }
                    Err(error) => {
                        self.status.last_action = error.clone();
                        Response::error(error)
                    }
                };
                if let Some(reply) = reply {
                    let _ = reply.send(response);
                }
            }
            Event::Capabilities(capabilities, reply) => {
                let wayland = self
                    .hotkeys
                    .as_ref()
                    .is_some_and(|hotkeys| hotkeys.is_wayland() && hotkeys.available());
                if wayland {
                    self.status.backend = "Linux / KWin (Wayland)".into();
                    self.status.window_control = true;
                } else {
                    self.status.backend = capabilities.backend;
                    self.status.window_control = capabilities.available;
                }
                self.status.warnings.retain(|w| !w.starts_with("Windows:"));
                if let Some(reason) = capabilities.reason
                    && !wayland
                {
                    self.status.warnings.push(format!("Windows: {reason}"));
                }
                if let Some(reply) = reply {
                    let _ = reply.send(self.response("Host status", false));
                }
            }
            Event::Ui(result) => {
                self.status.warnings.retain(|w| !w.starts_with("UI:"));
                if let Err(error) = result {
                    self.status.warnings.push(format!("UI: {error}"));
                }
            }
            Event::Warning(warning) => self.status.warnings.push(warning),
            #[cfg(windows)]
            Event::ForegroundChanged(generation) => {
                if self
                    .focus_watch
                    .as_ref()
                    .is_some_and(|watch| watch.acknowledge(generation))
                {
                    self.focus_queue.changed();
                }
            }
            #[cfg(windows)]
            Event::ForegroundChecked(result) => {
                self.focus_queue.completed();
                self.status
                    .warnings
                    .retain(|warning| !warning.starts_with("Quake focus:"));
                if let Err(error) = result {
                    self.status.warnings.push(format!("Quake focus: {error}"));
                }
            }
        }
        #[cfg(windows)]
        if !event_loop.exiting() {
            self.dispatch_focus_check();
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(hotkeys) = &mut self.hotkeys {
            hotkeys.shutdown();
        }
        self.skills.stop();
        self.link.stop();
        self.stop_window_worker();
        self.ui.stop();
    }
}

#[cfg(windows)]
fn needs_focus_watch(config: &Config) -> bool {
    config.windows.enabled
        && config.windows.profiles.iter().any(|profile| {
            profile.enabled
                && profile.platform == Platform::Windows
                && profile.quake.enabled
                && profile.quake.hide_on_focus_loss
        })
}

/// Validate the queued snapshot again on the window worker. The host already
/// rejects saves while a toggle is busy; this boundary additionally prevents an
/// old queued profile from reapplying styles after a configuration change.
/// The boolean requires immediate cleanup if a change occurred during the call.
fn toggle_at_revision(
    revision: u64,
    current: &AtomicU64,
    toggle: impl FnOnce() -> Result<String, String>,
) -> (Result<String, String>, bool) {
    let changed = || {
        Err("应用配置已更新，请再次使用快捷键 / Application settings changed; trigger the shortcut again".into())
    };
    if current.load(Ordering::Acquire) != revision {
        return (changed(), false);
    }
    let result = toggle();
    if current.load(Ordering::Acquire) != revision {
        (changed(), true)
    } else {
        (result, false)
    }
}

#[cfg(test)]
mod tests {
    use super::{AtomicU64, Ordering, toggle_at_revision};

    #[test]
    fn queued_profile_cannot_run_after_configuration_is_replaced() {
        let revision = AtomicU64::new(8);
        let (result, cleanup) = toggle_at_revision(7, &revision, || {
            panic!("the disabled profile must never reach the desktop")
        });
        assert!(result.is_err());
        assert!(!cleanup, "a rejected task did not change window styles");
    }

    #[test]
    fn configuration_change_during_toggle_requires_cleanup_before_idle() {
        let revision = AtomicU64::new(7);
        let (result, cleanup) = toggle_at_revision(7, &revision, || {
            revision.store(8, Ordering::Release);
            Ok("window shown with the old profile".into())
        });
        assert!(result.is_err());
        assert!(cleanup, "temporary styles must be restored before replying");
    }

    #[test]
    fn unchanged_profile_returns_the_actual_window_error() {
        let revision = AtomicU64::new(7);
        let (result, cleanup) = toggle_at_revision(7, &revision, || Err("focus denied".into()));
        assert_eq!(result, Err("focus denied".into()));
        assert!(!cleanup);
    }

    #[test]
    fn client_slot_guard_bounds_concurrency_and_releases_on_drop() {
        use super::{Arc, AtomicUsize, ClientSlotGuard};
        let active = Arc::new(AtomicUsize::new(0));
        let g1 = ClientSlotGuard::try_acquire(&active, 2).unwrap();
        let g2 = ClientSlotGuard::try_acquire(&active, 2).unwrap();
        assert!(ClientSlotGuard::try_acquire(&active, 2).is_none());
        drop(g1);
        let g3 = ClientSlotGuard::try_acquire(&active, 2).unwrap();
        drop(g2);
        drop(g3);
        assert_eq!(active.load(Ordering::Acquire), 0);
    }

    #[test]
    fn host_reply_timeout_covers_cold_launch_toggle_wait() {
        use std::time::Duration;
        use toolbox_core::HostCommand;

        assert!(
            toolbox_ipc::command_timeout(&HostCommand::Toggle {
                id: "vscode".into()
            }) >= Duration::from_secs(15)
        );
        assert_eq!(
            toolbox_ipc::command_timeout(&HostCommand::Status),
            Duration::from_secs(5)
        );
    }
}
