//! Isolated background workers keep SQLite, filesystem access, external
//! launchers, dialogs and IPC off the UI thread without head-of-line blocking.
use crate::{
    i18n::UiText,
    model::{ImportedConfig, MAX_IMPORT_BYTES},
};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
};
use toolbox_core::{
    Config, HostCommand, LinkCommand, LinkTarget, MemoCommand, Response, ShortcutCaptureAction,
    UiPage, UiRequest, skills::SkillsCommand,
};
use toolbox_i18n::messages;
use toolbox_projects::ProjectItem;

// rfd exposes Option for both cancel and backend errors. Preserve its actual
// error report so a missing portal/zenity does not look like a successful action.
static DIALOG_ERROR: Mutex<Option<String>> = Mutex::new(None);
struct DialogLogger;
static DIALOG_LOGGER: DialogLogger = DialogLogger;
impl log::Log for DialogLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() == log::Level::Error && metadata.target().starts_with("rfd")
    }
    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata())
            && let Ok(mut error) = DIALOG_ERROR.lock()
        {
            *error = Some(record.args().to_string());
        }
    }
    fn flush(&self) {}
}

pub fn init_dialog_logging() {
    if log::set_logger(&DIALOG_LOGGER).is_ok() {
        log::set_max_level(log::LevelFilter::Error);
    }
}

pub fn clear_dialog_error() {
    if let Ok(mut error) = DIALOG_ERROR.lock() {
        *error = None;
    }
}

pub fn take_dialog_error() -> Option<String> {
    DIALOG_ERROR.lock().ok().and_then(|mut error| error.take())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveKind {
    Profile,
    Settings,
    Delete,
    Import,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Browse(i32),
    Import,
    Export,
    SkillImport,
}

pub enum Work {
    Load {
        force: bool,
    },
    Save {
        config: Box<Config>,
        revision: u64,
        kind: SaveKind,
    },
    Discover {
        generation: u64,
        query: String,
        code_path: Option<String>,
    },
    Search {
        generation: u64,
        query: String,
    },
    Open {
        id: String,
        code_path: Option<String>,
    },
    Toggle(String),
    Status,
    ClearLinkCache,
    SetLinkSuspended(LinkTarget, bool),
    SwitchLinkKvm(String),
    GetSkills,
    Skills(SkillsCommand),
    GetMemos,
    Memo(MemoCommand),
    InspectClipboardForMemo,
    ShortcutCapture {
        token: u64,
        action: ShortcutCaptureAction,
    },
    ImportFile(PathBuf),
    ExportFile(PathBuf),
    Link(i32),
    /// Opens a skill source: an HTTPS page in the browser or a local folder.
    OpenTarget(String),
    RunOcr {
        request_id: u64,
        image: image::RgbaImage,
        options: toolbox_screenshot::OcrRunOptions,
    },
    DownloadOcrPacks {
        packs: Vec<toolbox_screenshot::OcrPackId>,
        mirror: Option<String>,
        cancel: Arc<AtomicBool>,
    },
    UnloadOcrEngine(Option<toolbox_screenshot::OcrPackId>),
    /// Pre-warm the offline emoji semantic engine in the background.
    WarmEmojiSemantic(toolbox_core::EmojiSemanticModel),
    /// Run offline semantic search for an emoji query on the dedicated worker lane.
    EmojiSemanticSearch {
        generation: u64,
        model: toolbox_core::EmojiSemanticModel,
        query: String,
    },
    /// Unload the offline emoji semantic engine to reclaim RAM after idle timeout.
    UnloadEmojiSemantic,
    /// Download and index the offline emoji semantic model pack.
    DownloadEmojiSemanticModel {
        model: toolbox_core::EmojiSemanticModel,
        mirror: Option<String>,
        cancel: Arc<AtomicBool>,
    },
    /// Copy (and optionally auto-paste) a picked emoji off the UI thread.
    EmitEmoji {
        text: String,
        auto_paste: bool,
        keep_open: bool,
    },
    /// Ask the host to trigger a screenshot (refreshes the KWin window snapshot on Wayland).
    RequestScreenshot(u64),
}

pub enum Event {
    Loaded {
        response: Result<Response, String>,
        force: bool,
    },
    Saved {
        response: Result<Response, String>,
        // Boxed: a full Config makes this the enum's largest variant.
        config: Box<Config>,
        kind: SaveKind,
    },
    Projects {
        generation: u64,
        result: Result<Vec<ProjectItem>, String>,
        total: usize,
    },
    Opened(Result<(), UiText>),
    Toggled(Result<Response, String>),
    Status(Result<Response, String>),
    SkillsLoaded(Result<Response, String>),
    SkillsSubmitted(Result<Response, String>),
    MemosResponse(Result<Response, String>),
    ClipboardCandidate(Option<crate::memos::ClipboardCandidate>),
    MemoImagePicked(Option<String>),
    MemoBackupPathPicked {
        path: Option<String>,
        action: crate::memos::MemoBackupAction,
    },
    ShortcutCapture {
        token: u64,
        action: ShortcutCaptureAction,
        response: Result<Response, String>,
    },
    SkillFolderPicked(Result<Option<String>, UiText>),
    PathPicked {
        kind: i32,
        path: Result<Option<String>, UiText>,
    },
    Imported(Result<Option<ImportedConfig>, UiText>),
    Exported(Result<Option<PathBuf>, UiText>),
    LinkOpened(Result<(), UiText>),
    OcrDownloadProgress {
        pack: toolbox_screenshot::OcrPackId,
        percent: i32,
        file: String,
    },
    OcrDownloadDone {
        packs: Vec<toolbox_screenshot::OcrPackId>,
        result: Result<Vec<toolbox_screenshot::OcrPackStatus>, String>,
    },
    OcrResult {
        request_id: u64,
        result: Result<toolbox_screenshot::OcrOutput, String>,
    },
    EmojiSemanticReady(bool),
    EmojiSemanticResults {
        generation: u64,
        result: Result<Vec<(usize, f32)>, String>,
    },
    EmojiSemanticDownloadProgress {
        model: toolbox_core::EmojiSemanticModel,
        percent: i32,
        file: String,
    },
    EmojiSemanticDownloadDone {
        model: toolbox_core::EmojiSemanticModel,
        result: Result<toolbox_emoji::SemanticModelInfo, String>,
    },
    EmojiEmitted {
        text: String,
        keep_open: bool,
        result: Result<toolbox_emoji::OutputOutcome, String>,
    },
    ScreenshotRequested {
        request_id: u64,
        result: Result<Response, String>,
    },
    ServerError(String),
    Ready {
        reply: mpsc::Sender<Response>,
    },
    Show {
        page: UiPage,
        devtools_tool: Option<String>,
        paste_clipboard: bool,
        reply: mpsc::Sender<Response>,
    },
}

enum ProjectWork {
    Discover {
        generation: u64,
        query: String,
        code_path: Option<String>,
    },
    Search {
        generation: u64,
        query: String,
    },
    Open {
        id: String,
        code_path: Option<String>,
    },
}

struct ShortcutWork {
    token: u64,
    action: ShortcutCaptureAction,
}

enum OcrWork {
    Recognize {
        request_id: u64,
        image: image::RgbaImage,
        options: toolbox_screenshot::OcrRunOptions,
    },
    Unload(Option<toolbox_screenshot::OcrPackId>),
}

enum EmojiWork {
    Warm(toolbox_core::EmojiSemanticModel),
    Search {
        generation: u64,
        model: toolbox_core::EmojiSemanticModel,
        query: String,
    },
    Unload,
}

fn successful(response: Response) -> Result<Response, String> {
    if response.ok {
        Ok(response)
    } else {
        Err(response.message)
    }
}

/// Dispatch work across isolated lanes so slow SQLite discovery, external
/// launchers (`xdg-open`), or 5s IPC timeouts cannot starve latency-sensitive
/// shortcut capture (2s lease) or interactive project search.
pub fn run(receiver: Receiver<Work>, latest_query: Arc<AtomicU64>) {
    let (project_tx, project_rx) = mpsc::channel::<ProjectWork>();
    let project_query = latest_query.clone();
    let _ = thread::Builder::new()
        .name("toolbox-ui-projects".into())
        .spawn(move || run_projects(project_rx, project_query));

    let (shortcut_tx, shortcut_rx) = mpsc::channel::<ShortcutWork>();
    let _ = thread::Builder::new()
        .name("toolbox-ui-shortcut".into())
        .spawn(move || run_shortcuts(shortcut_rx));

    let (ocr_tx, ocr_rx) = mpsc::channel::<OcrWork>();
    let _ = thread::Builder::new()
        .name("toolbox-ui-ocr".into())
        .spawn(move || run_ocr(ocr_rx));

    let (emoji_tx, emoji_rx) = mpsc::channel::<EmojiWork>();
    let _ = thread::Builder::new()
        .name("toolbox-ui-emoji".into())
        .spawn(move || run_emoji(emoji_rx));

    while let Ok(work) = receiver.recv() {
        let event = match work {
            Work::Discover {
                generation,
                query,
                code_path,
            } => {
                let _ = project_tx.send(ProjectWork::Discover {
                    generation,
                    query,
                    code_path,
                });
                continue;
            }
            Work::Search { generation, query } => {
                let _ = project_tx.send(ProjectWork::Search { generation, query });
                continue;
            }
            Work::Open { id, code_path } => {
                let _ = project_tx.send(ProjectWork::Open { id, code_path });
                continue;
            }
            Work::ShortcutCapture { token, action } => {
                let _ = shortcut_tx.send(ShortcutWork { token, action });
                continue;
            }
            Work::Link(index) => {
                // External openers like xdg-open can stay alive until a freshly
                // launched browser exits; never block any worker lane on them.
                let _ = thread::Builder::new()
                    .name("toolbox-ui-open".into())
                    .spawn(move || crate::post(Event::LinkOpened(open_link(index))));
                continue;
            }
            Work::OpenTarget(target) => {
                let _ = thread::Builder::new()
                    .name("toolbox-ui-open".into())
                    .spawn(move || crate::post(Event::LinkOpened(open_target(&target))));
                continue;
            }
            Work::RunOcr {
                request_id,
                image,
                options,
            } => {
                let _ = ocr_tx.send(OcrWork::Recognize {
                    request_id,
                    image,
                    options,
                });
                continue;
            }
            Work::UnloadOcrEngine(pack) => {
                let _ = ocr_tx.send(OcrWork::Unload(pack));
                continue;
            }
            Work::WarmEmojiSemantic(model) => {
                let _ = emoji_tx.send(EmojiWork::Warm(model));
                continue;
            }
            Work::EmojiSemanticSearch {
                generation,
                model,
                query,
            } => {
                let _ = emoji_tx.send(EmojiWork::Search {
                    generation,
                    model,
                    query,
                });
                continue;
            }
            Work::UnloadEmojiSemantic => {
                let _ = emoji_tx.send(EmojiWork::Unload);
                continue;
            }
            Work::DownloadEmojiSemanticModel {
                model,
                mirror,
                cancel,
            } => {
                let _ = thread::Builder::new()
                    .name("toolbox-ui-emoji-download".into())
                    .spawn(move || {
                        let root = toolbox_emoji::default_models_root();
                        let mut last_pct = -1i32;
                        let result = toolbox_emoji::download_and_index(
                            &root,
                            model,
                            mirror.as_deref(),
                            &cancel,
                            |progress| {
                                let pct = i32::from(progress.percent);
                                if pct != last_pct {
                                    last_pct = pct;
                                    crate::post(Event::EmojiSemanticDownloadProgress {
                                        model,
                                        percent: pct,
                                        file: progress.current_file,
                                    });
                                }
                            },
                        );
                        crate::post(Event::EmojiSemanticDownloadDone { model, result });
                    });
                continue;
            }
            Work::EmitEmoji {
                text,
                auto_paste,
                keep_open,
            } => {
                let _ = thread::Builder::new()
                    .name("toolbox-ui-emoji-emit".into())
                    .spawn(move || {
                        // Prefer the resident host's clipboard + AutoPaster (uses `wl-copy` and
                        // the shared Wayland RemoteDesktop portal / X11 XTest / Win32 / macOS
                        // injector, and outlives the on-demand UI process).
                        let result = match toolbox_ipc::call(HostCommand::PasteText {
                            text: text.clone(),
                            auto_paste,
                        }) {
                            Ok(response) if response.ok => match response.message.as_str() {
                                "Pasted" => Ok(toolbox_emoji::OutputOutcome::Pasted),
                                "Copied" => Ok(toolbox_emoji::OutputOutcome::Copied),
                                _ => Ok(toolbox_emoji::OutputOutcome::CopiedFallback),
                            },
                            Ok(response) => Err(response.message),
                            Err(_) => toolbox_emoji::emit_emoji(&text, auto_paste),
                        };
                        crate::post(Event::EmojiEmitted {
                            text,
                            keep_open,
                            result,
                        });
                    });
                continue;
            }
            Work::DownloadOcrPacks {
                packs,
                mirror,
                cancel,
            } => {
                let _ = thread::Builder::new()
                    .name("toolbox-ui-ocr-download".into())
                    .spawn(move || {
                        let root = toolbox_screenshot::default_models_root();
                        let mut last_pct = -1i32;
                        let mut last_pack = None;
                        let result = toolbox_screenshot::download_packs(
                            &root,
                            &packs,
                            mirror.as_deref(),
                            &cancel,
                            |progress| {
                                let pct = (progress.downloaded_bytes.saturating_mul(100))
                                    .checked_div(progress.total_bytes)
                                    .map_or(0, |v| v.min(100) as i32);
                                if pct != last_pct || last_pack != Some(progress.current_pack) {
                                    last_pct = pct;
                                    last_pack = Some(progress.current_pack);
                                    crate::post(Event::OcrDownloadProgress {
                                        pack: progress.current_pack,
                                        percent: pct,
                                        file: progress.current_file,
                                    });
                                }
                            },
                        );
                        crate::post(Event::OcrDownloadDone { packs, result });
                    });
                continue;
            }
            Work::Load { force } => Event::Loaded {
                response: toolbox_ipc::call(HostCommand::GetConfig).and_then(successful),
                force,
            },
            Work::Save {
                config,
                revision,
                kind,
            } => Event::Saved {
                response: toolbox_ipc::call(HostCommand::SaveConfig {
                    config: config.clone(),
                    expected_revision: revision,
                })
                .and_then(successful),
                config,
                kind,
            },
            Work::Toggle(id) => {
                Event::Toggled(toolbox_ipc::call(HostCommand::Toggle { id }).and_then(successful))
            }
            Work::Status => {
                Event::Status(toolbox_ipc::call(HostCommand::Status).and_then(successful))
            }
            Work::ClearLinkCache => Event::Status(
                toolbox_ipc::call(HostCommand::Link(LinkCommand::ClearCache)).and_then(successful),
            ),
            Work::SetLinkSuspended(target, paused) => Event::Status(
                toolbox_ipc::call(HostCommand::Link(if paused {
                    LinkCommand::Pause(target)
                } else {
                    LinkCommand::Resume(target)
                }))
                .and_then(successful),
            ),
            Work::SwitchLinkKvm(target) => Event::Status(
                toolbox_ipc::call(HostCommand::Link(LinkCommand::Switch { target }))
                    .and_then(successful),
            ),
            Work::GetSkills => {
                Event::SkillsLoaded(toolbox_ipc::call(HostCommand::GetSkills).and_then(successful))
            }
            Work::Skills(command) => Event::SkillsSubmitted(
                toolbox_ipc::call(HostCommand::Skills(command)).and_then(successful),
            ),
            Work::GetMemos => {
                Event::MemosResponse(toolbox_ipc::call(HostCommand::GetMemos).and_then(successful))
            }
            Work::Memo(command) => {
                // Memo commands like Git sync or Wayland portal auth may take several
                // seconds; run them on a short-lived thread so main IPC stays responsive.
                let _ = thread::Builder::new()
                    .name("toolbox-ui-memo".into())
                    .spawn(move || {
                        let res =
                            toolbox_ipc::call(HostCommand::Memo(command)).and_then(successful);
                        crate::post(Event::MemosResponse(res));
                    });
                continue;
            }
            Work::InspectClipboardForMemo => {
                let _ = thread::Builder::new()
                    .name("toolbox-ui-memo-clip".into())
                    .spawn(move || {
                        let candidate = crate::memos::read_clipboard_candidate();
                        crate::post(Event::ClipboardCandidate(candidate));
                    });
                continue;
            }
            Work::ImportFile(path) => Event::Imported(import_file_at(&path).map(Some)),
            Work::ExportFile(path) => Event::Exported(export_file_at(path).map(Some)),
            Work::RequestScreenshot(request_id) => Event::ScreenshotRequested {
                request_id,
                result: toolbox_ipc::call(HostCommand::Show(UiPage::Screenshot))
                    .and_then(successful),
            },
        };
        crate::post(event);
    }
}

fn run_projects(receiver: Receiver<ProjectWork>, latest_query: Arc<AtomicU64>) {
    let mut projects = Vec::<ProjectItem>::new();
    let mut discovery_error = None::<String>;
    while let Ok(work) = receiver.recv() {
        let event = match work {
            ProjectWork::Discover {
                generation,
                query,
                code_path,
            } => {
                let result = toolbox_projects::discover(code_path.as_deref());
                match result {
                    Ok(items) => {
                        discovery_error = None;
                        projects = items;
                        if latest_query.load(Ordering::Relaxed) != generation {
                            continue;
                        }
                        let result = toolbox_projects::search(&projects, &query)
                            .into_iter()
                            .take(500)
                            .collect();
                        Event::Projects {
                            generation,
                            result: Ok(result),
                            total: projects.len(),
                        }
                    }
                    Err(error) => {
                        discovery_error = Some(error.clone());
                        projects.clear();
                        if latest_query.load(Ordering::Relaxed) != generation {
                            continue;
                        }
                        Event::Projects {
                            generation,
                            result: Err(error),
                            total: 0,
                        }
                    }
                }
            }
            ProjectWork::Search { generation, query } => {
                if latest_query.load(Ordering::Relaxed) != generation {
                    continue;
                }
                let result = discovery_error.clone().map_or_else(
                    || {
                        Ok(toolbox_projects::search(&projects, &query)
                            .into_iter()
                            .take(500)
                            .collect())
                    },
                    Err,
                );
                Event::Projects {
                    generation,
                    result,
                    total: projects.len(),
                }
            }
            ProjectWork::Open { id, code_path } => {
                let result = projects
                    .iter()
                    .find(|item| item.id == id)
                    .ok_or_else(|| UiText::from(messages::project_list_changed()))
                    .and_then(|item| {
                        toolbox_projects::open(item, code_path.as_deref()).map_err(UiText::from)
                    });
                Event::Opened(result)
            }
        };
        crate::post(event);
    }
}

fn run_shortcuts(receiver: Receiver<ShortcutWork>) {
    while let Ok(work) = receiver.recv() {
        let response = toolbox_ipc::call(HostCommand::ShortcutCapture {
            token: work.token,
            action: work.action,
        })
        .and_then(successful);
        crate::post(Event::ShortcutCapture {
            token: work.token,
            action: work.action,
            response,
        });
    }
}

fn run_ocr(receiver: Receiver<OcrWork>) {
    let runner = toolbox_screenshot::OcrRunner::new(toolbox_screenshot::default_models_root());
    while let Ok(work) = receiver.recv() {
        match work {
            OcrWork::Recognize {
                request_id,
                image,
                options,
            } => {
                let result = runner.recognize(&image, &options);
                crate::post(Event::OcrResult { request_id, result });
            }
            OcrWork::Unload(Some(pack)) => runner.unload_if_pack(pack),
            OcrWork::Unload(None) => runner.unload(),
        }
    }
}

fn run_emoji(receiver: Receiver<EmojiWork>) {
    let mut engine: Option<toolbox_emoji::SemanticEngine> = None;
    let models_root = toolbox_emoji::default_models_root();
    while let Ok(work) = receiver.recv() {
        match work {
            EmojiWork::Warm(model) => {
                if engine.as_ref().is_some_and(|e| e.model() != model) {
                    engine = None;
                }
                if engine.is_none() {
                    let catalog = toolbox_emoji::Catalog::global();
                    if let Ok(loaded) =
                        toolbox_emoji::SemanticEngine::load(&models_root, model, catalog)
                    {
                        engine = Some(loaded);
                        crate::post(Event::EmojiSemanticReady(true));
                    }
                } else {
                    crate::post(Event::EmojiSemanticReady(true));
                }
            }
            EmojiWork::Search {
                generation,
                model,
                query,
            } => {
                if engine.as_ref().is_some_and(|e| e.model() != model) {
                    engine = None;
                }
                if engine.is_none() {
                    let catalog = toolbox_emoji::Catalog::global();
                    match toolbox_emoji::SemanticEngine::load(&models_root, model, catalog) {
                        Ok(loaded) => engine = Some(loaded),
                        Err(err) => {
                            crate::post(Event::EmojiSemanticResults {
                                generation,
                                result: Err(err),
                            });
                            continue;
                        }
                    }
                }
                let result = match engine.as_ref() {
                    Some(eng) => eng.search(&query, 30),
                    None => Err("Offline semantic model is not loaded".into()),
                };
                crate::post(Event::EmojiSemanticResults { generation, result });
            }
            EmojiWork::Unload => {
                engine = None;
            }
        }
    }
}

fn import_file_at(path: &Path) -> Result<ImportedConfig, UiText> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|e| e.to_string())?
        .take((MAX_IMPORT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err(messages::config_too_large().into());
    }
    let text = String::from_utf8(bytes).map_err(|_| messages::config_invalid_encoding())?;
    ImportedConfig::parse(
        &text,
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    )
}

fn export_file_at(path: PathBuf) -> Result<PathBuf, UiText> {
    // Ask the host right before writing so an export reflects the latest saved
    // configuration rather than a stale UI draft or pre-dialog snapshot.
    let response = toolbox_ipc::call(HostCommand::GetConfig).and_then(successful)?;
    let config = response
        .config
        .ok_or_else(messages::error_host_returned_no_configuration)?;
    let parent = path
        .parent()
        .ok_or_else(messages::invalid_export_directory)?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(&mut file, &config).map_err(|e| e.to_string())?;
    file.write_all(b"\n").map_err(|e| e.to_string())?;
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    file.persist(&path).map_err(|e| e.to_string())?;
    Ok(path)
}

fn open_link(index: i32) -> Result<(), UiText> {
    let url = if index == 1 {
        "https://slint.dev"
    } else {
        "https://github.com/sean2077/sean-toolbox"
    };
    open_with_system(url.as_ref())
}

fn open_target(target: &str) -> Result<(), UiText> {
    if target.starts_with("https://") {
        return open_with_system(target.as_ref());
    }
    let path = Path::new(target);
    if !path.is_absolute() || !path.is_dir() {
        return Err(messages::folder_not_found(target).into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer reports a non-zero status even on success, so only a
        // failure to start counts as an error.
        Command::new("explorer.exe")
            .arg(path)
            .creation_flags(0x0800_0000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| UiText::from(e.to_string()))
    }
    #[cfg(not(windows))]
    open_with_system(path.as_os_str())
}

fn open_with_system(target: &std::ffi::OsStr) -> Result<(), UiText> {
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let mut command = Command::new("rundll32.exe");
        command
            .arg("url.dll,FileProtocolHandler")
            .creation_flags(0x0800_0000);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = Command::new("xdg-open");
    let status = command
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(messages::open_failed(status).into())
    }
}

fn activation_reply(receive: &Receiver<Response>, stopping: &AtomicBool) -> Response {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        if stopping.load(Ordering::Acquire) {
            return Response::error("UI is closing");
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Response::error("UI did not acknowledge activation");
        }
        // Only an in-flight request waits here. After the event loop exits its
        // queued reply sender may remain alive, so do not hold process memory
        // until the full activation deadline while shutdown joins this thread.
        match receive.recv_timeout(remaining.min(std::time::Duration::from_millis(20))) {
            Ok(response) => return response,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Response::error("UI did not acknowledge activation");
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

pub struct ActivationServer {
    stopping: Arc<AtomicBool>,
    shutdown: Option<toolbox_ipc::ShutdownHandle>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ActivationServer {
    pub fn start(endpoint_id: &str) -> Self {
        let stopping = Arc::new(AtomicBool::new(false));
        let bind_result = toolbox_ipc::current_user_endpoint(endpoint_id)
            .and_then(|endpoint| toolbox_ipc::PipeServer::bind(&endpoint));
        let server = match bind_result {
            Ok(server) => server,
            Err(error) => {
                crate::post(Event::ServerError(error.to_string()));
                return Self {
                    stopping,
                    shutdown: None,
                    thread: None,
                };
            }
        };
        let shutdown = server.shutdown_handle();
        let serve_stopping = stopping.clone();
        let thread = match std::thread::Builder::new()
            .name("toolbox-ui-activation".into())
            .spawn(move || serve(server, serve_stopping))
        {
            Ok(thread) => Some(thread),
            Err(error) => {
                shutdown.trigger();
                crate::post(Event::ServerError(error.to_string()));
                None
            }
        };
        Self {
            stopping,
            shutdown: Some(shutdown),
            thread,
        }
    }

    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.stopping.store(true, Ordering::Release);
        if let Some(shutdown) = self.shutdown.take() {
            shutdown.trigger();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for ActivationServer {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

fn serve(server: toolbox_ipc::PipeServer, stopping: Arc<AtomicBool>) {
    while !stopping.load(Ordering::Acquire) {
        let connection = match server.accept() {
            Ok(connection) => connection,
            Err(error) if error.is_shutdown() => break,
            Err(error) if error.is_transient_accept() => continue,
            Err(error) => {
                if !stopping.load(Ordering::Acquire) {
                    crate::post(Event::ServerError(error.to_string()));
                }
                break;
            }
        };
        if stopping.load(Ordering::Acquire) {
            break;
        }
        let request = match connection.receive::<UiRequest>() {
            Ok(request) => request,
            Err(error) => {
                let _ = connection.send(&Response::error(error.to_string()));
                continue;
            }
        };
        let (reply, receive) = mpsc::channel();
        if request.readiness_only {
            crate::post(Event::Ready { reply });
        } else {
            crate::post(Event::Show {
                page: request.page,
                devtools_tool: request.devtools_tool,
                paste_clipboard: request.paste_clipboard,
                reply,
            });
        }
        let response = activation_reply(&receive, &stopping);
        let _ = connection.send(&response);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_does_not_wait_for_a_reply_retained_by_a_stopped_ui_loop() {
        let (_retained_sender, receive) = mpsc::channel();
        let stopping = AtomicBool::new(true);
        let response = activation_reply(&receive, &stopping);
        assert!(!response.ok);
        assert_eq!(response.message, "UI is closing");
    }

    #[test]
    fn activation_ack_is_preserved_and_disconnection_is_reported() {
        let (send, receive) = mpsc::channel();
        let stopping = AtomicBool::new(false);
        send.send(Response {
            ok: true,
            revision: 17,
            ..Response::default()
        })
        .unwrap();
        assert_eq!(activation_reply(&receive, &stopping).revision, 17);
        drop(send);
        assert!(!activation_reply(&receive, &stopping).ok);
    }

    #[test]
    fn open_target_rejects_relative_and_missing_folders() {
        assert!(open_target("relative/path").is_err());
        assert!(open_target("/nonexistent/toolbox-ui-test-folder-12345").is_err());
    }

    #[test]
    fn activation_server_shuts_down_promptly_after_connect_and_drop_probes() {
        let endpoint_id = format!("sean-toolbox-ui-activation-test-{}", std::process::id());
        let endpoint = toolbox_ipc::current_user_endpoint(&endpoint_id).unwrap();
        let server = ActivationServer::start(&endpoint_id);
        assert!(server.shutdown.is_some());
        assert!(server.thread.is_some());

        // Simulate transient connect-and-drop probes that used to race shutdown.
        for _ in 0..3 {
            let _ = toolbox_ipc::connect_local(&endpoint, 200);
        }
        let started = std::time::Instant::now();
        server.stop();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "activation server shutdown stalled for {:?}",
            started.elapsed()
        );
        // Socket/pipe is cleanly released on shutdown and can be rebound.
        let rebound = toolbox_ipc::PipeServer::bind(&endpoint).unwrap();
        drop(rebound);
    }
}
