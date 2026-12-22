//! Single-writer background worker for memo CRUD, template expansion,
//! cross-platform auto-paste, and GitHub private repository sync.

use crate::{
    auto_paste::{AutoPaster, read_clipboard_text, write_clipboard_png, write_clipboard_text},
    link_worker::ClipboardSuppressor,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use toolbox_core::{
    Response,
    memos::{MemoCommand, MemoKind, MemoPasteMode, MemoStatus, MemosConfig},
};
use toolbox_memos::{
    CreateOutcome, MemoStore, SyncState, expand_now, export_json, export_zip, import_file,
    load_sync_state, resolve_image_path, save_sync_state, sync_repository, unix_now,
};

const PUSH_DEBOUNCE: Duration = Duration::from_secs(5);
const PASTE_FOCUS_DELAY: Duration = Duration::from_millis(85);
const POLL_TICK: Duration = Duration::from_secs(1);

enum WorkerMsg {
    Command(MemoCommand, mpsc::Sender<Response>),
    PasteText {
        text: String,
        auto_paste: bool,
        reply: mpsc::Sender<Response>,
    },
    Reconfigure(MemosConfig),
    Shutdown,
}

pub struct MemosWorker {
    tx: mpsc::Sender<WorkerMsg>,
    status: Arc<Mutex<MemoStatus>>,
    stopping: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MemosWorker {
    pub fn new(config_path: &Path, config: &MemosConfig, suppressor: ClipboardSuppressor) -> Self {
        let (tx, rx) = mpsc::channel();
        let data_dir = resolve_data_dir(config_path, config);
        let token_path = config_path.with_file_name("memos-portal.token");
        let initial = MemoStatus {
            enabled: config.enabled,
            data_dir: data_dir.to_string_lossy().into_owned(),
            sync_configured: is_sync_configured(config),
            auto_paste_supported: true,
            ..Default::default()
        };
        let status = Arc::new(Mutex::new(initial));
        let stopping = Arc::new(AtomicBool::new(false));

        let shared_status = status.clone();
        let stop_flag = stopping.clone();
        let cfg_path = config_path.to_owned();
        let initial_cfg = config.clone();

        let handle = thread::Builder::new()
            .name("memos-worker".into())
            .spawn(move || {
                run_worker(
                    cfg_path,
                    token_path,
                    initial_cfg,
                    suppressor,
                    rx,
                    shared_status,
                    stop_flag,
                );
            })
            .ok();

        Self {
            tx,
            status,
            stopping,
            handle,
        }
    }

    pub fn status(&self) -> MemoStatus {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn reconfigure(&self, config: &MemosConfig) {
        let _ = self.tx.send(WorkerMsg::Reconfigure(config.clone()));
    }

    /// Dispatch a memo command asynchronously onto the memos worker thread so
    /// the host's main event loop is never blocked by Git sync or portal dialogs.
    pub fn submit(&self, command: MemoCommand, reply: mpsc::Sender<Response>) {
        if self
            .tx
            .send(WorkerMsg::Command(command, reply.clone()))
            .is_err()
        {
            let _ = reply.send(Response::error("Memos worker is unavailable"));
        }
    }

    /// Copy UTF-8 text via the resident host's clipboard helper (`wl-copy` on Wayland,
    /// persistent clipboard on X11) and optionally auto-paste via the shared `AutoPaster`.
    pub fn paste_text(&self, text: String, auto_paste: bool, reply: mpsc::Sender<Response>) {
        if self
            .tx
            .send(WorkerMsg::PasteText {
                text,
                auto_paste,
                reply: reply.clone(),
            })
            .is_err()
        {
            let _ = reply.send(Response::error("Auto-paste worker is unavailable"));
        }
    }
}

impl Drop for MemosWorker {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        let _ = self.tx.send(WorkerMsg::Shutdown);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn resolve_data_dir(config_path: &Path, config: &MemosConfig) -> PathBuf {
    if let Some(custom) = config
        .data_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return PathBuf::from(custom);
    }
    config_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("memos")
}

fn is_sync_configured(config: &MemosConfig) -> bool {
    config
        .sync_repo_url
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
}

struct WorkerState {
    config_path: PathBuf,
    config: MemosConfig,
    data_dir: PathBuf,
    store: Option<MemoStore>,
    open_error: Option<String>,
    sync_state: SyncState,
    paster: AutoPaster,
    suppressor: ClipboardSuppressor,
    push_deadline: Option<Instant>,
    next_pull_at: Option<Instant>,
    syncing: bool,
}

impl WorkerState {
    fn open_store(&mut self) {
        self.data_dir = resolve_data_dir(&self.config_path, &self.config);
        self.store = None;
        self.open_error = None;
        match MemoStore::open(self.data_dir.clone()) {
            Ok(store) => {
                self.sync_state = load_sync_state(store.root());
                self.store = Some(store);
            }
            Err(err) => {
                self.open_error = Some(err);
            }
        }
        self.schedule_startup_pull();
    }

    fn schedule_startup_pull(&mut self) {
        if self.config.enabled && is_sync_configured(&self.config) {
            // Pull shortly after startup without blocking initial boot.
            self.next_pull_at = Some(Instant::now() + Duration::from_secs(2));
        } else {
            self.next_pull_at = None;
        }
    }

    fn schedule_next_periodic_pull(&mut self) {
        if self.config.enabled
            && is_sync_configured(&self.config)
            && self.config.sync_interval_minutes > 0
        {
            self.next_pull_at = Some(
                Instant::now()
                    + Duration::from_secs(u64::from(self.config.sync_interval_minutes) * 60),
            );
        } else {
            self.next_pull_at = None;
        }
    }

    fn mark_sync_dirty(&mut self) {
        if !is_sync_configured(&self.config) {
            return;
        }
        self.sync_state.pending_push = true;
        if let Some(store) = &self.store {
            let _ = save_sync_state(store.root(), &self.sync_state);
        }
        self.push_deadline = Some(Instant::now() + PUSH_DEBOUNCE);
    }

    fn snapshot(
        &self,
        message: impl Into<String>,
        last_action_id: Option<String>,
        duplicate_of: Option<String>,
        last_error: Option<String>,
    ) -> MemoStatus {
        MemoStatus {
            enabled: self.config.enabled,
            data_dir: self.data_dir.to_string_lossy().into_owned(),
            generation: self.store.as_ref().map_or(0, MemoStore::generation),
            item_count: self.store.as_ref().map_or(0, MemoStore::live_count),
            trash_count: self.store.as_ref().map_or(0, MemoStore::trash_count),
            sync_configured: is_sync_configured(&self.config),
            syncing: self.syncing,
            pending_push: self.sync_state.pending_push,
            last_sync_at: self.sync_state.last_sync_at,
            last_sync_error: self.sync_state.last_sync_error.clone(),
            last_action_id,
            duplicate_of,
            message: message.into(),
            auto_paste_supported: self.paster.supported(),
            wayland_portal_ready: self.paster.wayland_portal_ready(),
            last_error: last_error.or_else(|| self.open_error.clone()),
        }
    }

    fn run_sync(&mut self, shared: &Arc<Mutex<MemoStatus>>) -> Result<String, String> {
        let Some(repo_url) = self
            .config
            .sync_repo_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
        else {
            return Err("GitHub sync repository URL is not configured".into());
        };
        let branch = self.config.sync_branch.clone();
        if self.store.is_none() {
            return Err(self
                .open_error
                .clone()
                .unwrap_or_else(|| "Memo store is unavailable".into()));
        }

        self.syncing = true;
        publish(shared, self.snapshot("Syncing memos...", None, None, None));

        let now = unix_now();
        let (result, root) = {
            let store = self.store.as_mut().expect("store checked above");
            let res = sync_repository(store, &repo_url, &branch, now);
            (res, store.root().to_path_buf())
        };
        self.syncing = false;
        self.push_deadline = None;
        self.schedule_next_periodic_pull();

        match result {
            Ok(report) => {
                self.sync_state.pending_push = false;
                self.sync_state.last_sync_at = Some(now);
                self.sync_state.last_sync_error = None;
                let _ = save_sync_state(&root, &self.sync_state);
                publish(shared, self.snapshot(&report.message, None, None, None));
                Ok(report.message)
            }
            Err(err) => {
                self.sync_state.last_sync_error = Some(err.clone());
                let _ = save_sync_state(&root, &self.sync_state);
                publish(
                    shared,
                    self.snapshot("Sync failed", None, None, Some(err.clone())),
                );
                Err(err)
            }
        }
    }

    fn handle_command(
        &mut self,
        command: MemoCommand,
        shared: &Arc<Mutex<MemoStatus>>,
    ) -> Result<MemoStatus, String> {
        if matches!(command, MemoCommand::Status) {
            let snap = self.snapshot("ok", None, None, None);
            publish(shared, snap.clone());
            return Ok(snap);
        }
        if matches!(command, MemoCommand::AuthorizeAutoPaste) {
            let msg = self.paster.authorize()?;
            let snap = self.snapshot(msg, None, None, None);
            publish(shared, snap.clone());
            return Ok(snap);
        }
        if matches!(command, MemoCommand::SyncNow) {
            let msg = self.run_sync(shared)?;
            return Ok(self.snapshot(msg, None, None, None));
        }

        if self.store.is_none() {
            self.open_store();
        }
        let now = unix_now();

        match command {
            MemoCommand::Create { draft } => {
                let local_only = draft.local_only;
                let store = self.store.as_mut().ok_or_else(|| {
                    self.open_error
                        .clone()
                        .unwrap_or_else(|| "Memo store unavailable".into())
                })?;
                match store.create(*draft, now)? {
                    CreateOutcome::Created(item) => {
                        let id = item.id.clone();
                        if !local_only {
                            self.mark_sync_dirty();
                        }
                        let snap = self.snapshot("Memo saved", Some(id), None, None);
                        publish(shared, snap.clone());
                        Ok(snap)
                    }
                    CreateOutcome::Duplicate(existing) => {
                        let id = existing.id.clone();
                        let snap = self.snapshot(
                            "Duplicate memo already exists; refreshed usage",
                            Some(id.clone()),
                            Some(id),
                            None,
                        );
                        publish(shared, snap.clone());
                        Ok(snap)
                    }
                }
            }
            MemoCommand::Update { id, draft } => {
                let store = self.store.as_mut().ok_or("Memo store unavailable")?;
                let was_synced = store.get(&id).is_some_and(|i| !i.local_only);
                let updated = store.update(&id, *draft, now)?;
                if was_synced || !updated.local_only {
                    self.mark_sync_dirty();
                }
                let snap = self.snapshot("Memo updated", Some(updated.id), None, None);
                publish(shared, snap.clone());
                Ok(snap)
            }
            MemoCommand::Delete { id } => {
                let store = self.store.as_mut().ok_or("Memo store unavailable")?;
                let item = store.soft_delete(&id, now)?;
                if !item.local_only {
                    self.mark_sync_dirty();
                }
                let snap = self.snapshot("Moved memo to trash", Some(item.id), None, None);
                publish(shared, snap.clone());
                Ok(snap)
            }
            MemoCommand::Restore { id } => {
                let store = self.store.as_mut().ok_or("Memo store unavailable")?;
                let item = store.restore(&id, now)?;
                if !item.local_only {
                    self.mark_sync_dirty();
                }
                let snap = self.snapshot("Restored memo", Some(item.id), None, None);
                publish(shared, snap.clone());
                Ok(snap)
            }
            MemoCommand::Purge { id } => {
                let store = self.store.as_mut().ok_or("Memo store unavailable")?;
                let was_synced = store.get(&id).is_some_and(|i| !i.local_only);
                store.purge(&id, now)?;
                if was_synced {
                    self.mark_sync_dirty();
                }
                let snap = self.snapshot("Permanently deleted memo", Some(id), None, None);
                publish(shared, snap.clone());
                Ok(snap)
            }
            MemoCommand::EmptyTrash => {
                let store = self.store.as_mut().ok_or("Memo store unavailable")?;
                let count = store.empty_trash(now)?;
                if count > 0 {
                    self.mark_sync_dirty();
                }
                let snap =
                    self.snapshot(format!("Cleared {count} trashed memo(s)"), None, None, None);
                publish(shared, snap.clone());
                Ok(snap)
            }
            MemoCommand::TogglePin { id } => {
                let store = self.store.as_mut().ok_or("Memo store unavailable")?;
                let item = store.toggle_pin(&id, now)?;
                if !item.local_only {
                    self.mark_sync_dirty();
                }
                let snap = self.snapshot(
                    if item.pinned {
                        "Pinned memo"
                    } else {
                        "Unpinned memo"
                    },
                    Some(item.id),
                    None,
                    None,
                );
                publish(shared, snap.clone());
                Ok(snap)
            }
            MemoCommand::Paste { id, mode } => {
                let (item, image_bytes, image_path) = {
                    let store = self.store.as_mut().ok_or("Memo store unavailable")?;
                    let item = store
                        .get(&id)
                        .filter(|i| i.is_live())
                        .cloned()
                        .ok_or_else(|| format!("Memo not found: {id}"))?;
                    let (img, img_path) = if item.kind == MemoKind::Image {
                        let resolved = item
                            .image_hash
                            .as_deref()
                            .and_then(|h| resolve_image_path(store.root(), h, item.local_only));
                        let bytes = if mode == MemoPasteMode::CopyImagePath {
                            None
                        } else {
                            Some(store.load_item_image_bytes(&item)?)
                        };
                        (bytes, resolved)
                    } else {
                        (None, None)
                    };
                    (item, img, img_path)
                };

                let suppress = item.sensitive || item.local_only;
                let mut copied_label = "Copied to clipboard";
                match (item.kind, mode) {
                    (MemoKind::Image, MemoPasteMode::CopyImagePath) => {
                        let path_str = image_path
                            .ok_or("Memo image file not found")?
                            .to_string_lossy()
                            .into_owned();
                        if suppress {
                            self.suppressor.suppress_text(&path_str);
                        }
                        write_clipboard_text(&path_str)?;
                        copied_label = "Copied image path";
                    }
                    (MemoKind::Image, _) => {
                        let bytes = image_bytes.ok_or("Missing memo image bytes")?;
                        if suppress {
                            self.suppressor.suppress_image_png(&bytes);
                        }
                        write_clipboard_png(&bytes)?;
                    }
                    (MemoKind::Text | MemoKind::Code, _) => {
                        let base = if item.expand_template && mode != MemoPasteMode::CopyRaw {
                            let clip = if item.content.contains("clipboard") {
                                read_clipboard_text()
                            } else {
                                None
                            };
                            expand_now(&item.content, clip.as_deref())
                        } else {
                            item.content.clone()
                        };
                        let payload = match mode {
                            MemoPasteMode::CopyAppend => {
                                copied_label = "Appended to clipboard";
                                append_clipboard_text(read_clipboard_text().as_deref(), &base)
                            }
                            MemoPasteMode::CopySingleLine => {
                                copied_label = "Copied as single line";
                                flatten_single_line(&base)
                            }
                            MemoPasteMode::CopyMarkdown => {
                                copied_label = "Copied as Markdown code block";
                                format_markdown_fence(&base, item.language.as_deref())
                            }
                            MemoPasteMode::CopyRaw => {
                                copied_label = "Copied raw template";
                                base
                            }
                            _ => base,
                        };
                        if suppress {
                            self.suppressor.suppress_text(&payload);
                        }
                        write_clipboard_text(&payload)?;
                    }
                }

                if let Some(store) = self.store.as_mut() {
                    let _ = store.record_use(&id, now);
                }

                let message = match mode {
                    MemoPasteMode::AutoPaste | MemoPasteMode::ShiftPaste => {
                        thread::sleep(PASTE_FOCUS_DELAY);
                        let shift = mode == MemoPasteMode::ShiftPaste;
                        match self.paster.paste(shift) {
                            Ok(()) => "Pasted".to_owned(),
                            Err(err) => format!("Copied to clipboard (auto-paste fallback: {err})"),
                        }
                    }
                    _ => copied_label.to_owned(),
                };

                let snap = self.snapshot(message, Some(id), None, None);
                publish(shared, snap.clone());
                Ok(snap)
            }
            MemoCommand::CopySnippet { id, text } => {
                let suppress = self
                    .store
                    .as_ref()
                    .and_then(|s| s.get(&id))
                    .is_some_and(|i| i.sensitive || i.local_only);
                if suppress {
                    self.suppressor.suppress_text(&text);
                }
                write_clipboard_text(&text)?;
                if let Some(store) = self.store.as_mut()
                    && store.get(&id).is_some_and(toolbox_core::MemoItem::is_live)
                {
                    let _ = store.record_use(&id, now);
                }
                let snap = self.snapshot("Copied line to clipboard", Some(id), None, None);
                publish(shared, snap.clone());
                Ok(snap)
            }
            MemoCommand::Import { path } => {
                let store = self.store.as_mut().ok_or("Memo store unavailable")?;
                let summary = import_file(store, Path::new(&path), now)?;
                if summary.imported > 0 {
                    self.mark_sync_dirty();
                }
                let snap = self.snapshot(
                    format!(
                        "Imported {} memo(s), skipped {} duplicate(s), {} invalid",
                        summary.imported, summary.skipped_duplicates, summary.skipped_invalid
                    ),
                    None,
                    None,
                    None,
                );
                publish(shared, snap.clone());
                Ok(snap)
            }
            MemoCommand::Export { path, zip } => {
                let store = self.store.as_ref().ok_or("Memo store unavailable")?;
                let count = if zip {
                    export_zip(store, Path::new(&path), now)?
                } else {
                    export_json(store, Path::new(&path), now)?
                };
                let snap = self.snapshot(format!("Exported {count} memo(s)"), None, None, None);
                publish(shared, snap.clone());
                Ok(snap)
            }
            MemoCommand::Status | MemoCommand::AuthorizeAutoPaste | MemoCommand::SyncNow => {
                unreachable!()
            }
        }
    }
}

fn publish(shared: &Arc<Mutex<MemoStatus>>, next: MemoStatus) {
    *shared.lock().unwrap_or_else(|e| e.into_inner()) = next;
}

fn run_worker(
    config_path: PathBuf,
    token_path: PathBuf,
    initial_config: MemosConfig,
    suppressor: ClipboardSuppressor,
    rx: mpsc::Receiver<WorkerMsg>,
    shared: Arc<Mutex<MemoStatus>>,
    stopping: Arc<AtomicBool>,
) {
    let mut state = WorkerState {
        config_path,
        config: initial_config,
        data_dir: PathBuf::new(),
        store: None,
        open_error: None,
        sync_state: SyncState::default(),
        paster: AutoPaster::new(token_path),
        suppressor,
        push_deadline: None,
        next_pull_at: None,
        syncing: false,
    };
    state.open_store();
    publish(&shared, state.snapshot("Ready", None, None, None));

    loop {
        if stopping.load(Ordering::Acquire) {
            break;
        }
        let now = Instant::now();
        let next_due = [state.push_deadline, state.next_pull_at]
            .into_iter()
            .flatten()
            .min();
        let wait = next_due
            .map(|due| due.saturating_duration_since(now).min(POLL_TICK))
            .unwrap_or(POLL_TICK);

        match rx.recv_timeout(wait) {
            Ok(WorkerMsg::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(WorkerMsg::Reconfigure(next_cfg)) => {
                let dir_changed = resolve_data_dir(&state.config_path, &next_cfg) != state.data_dir;
                let sync_changed = state.config.sync_repo_url != next_cfg.sync_repo_url
                    || state.config.sync_branch != next_cfg.sync_branch
                    || state.config.sync_interval_minutes != next_cfg.sync_interval_minutes
                    || state.config.enabled != next_cfg.enabled;
                state.config = next_cfg;
                if dir_changed {
                    state.open_store();
                } else if sync_changed {
                    state.schedule_startup_pull();
                }
                publish(&shared, state.snapshot("Configured", None, None, None));
            }
            Ok(WorkerMsg::Command(cmd, reply)) => {
                let response = match state.handle_command(cmd, &shared) {
                    Ok(snap) => {
                        let msg = snap.message.clone();
                        Response {
                            memos: Some(snap),
                            ..Response::success(msg)
                        }
                    }
                    Err(err) => Response::error(err),
                };
                let _ = reply.send(response);
            }
            Ok(WorkerMsg::PasteText {
                text,
                auto_paste,
                reply,
            }) => {
                let response = match write_clipboard_text(&text) {
                    Ok(()) => {
                        if !auto_paste {
                            Response::success("Copied")
                        } else {
                            thread::sleep(PASTE_FOCUS_DELAY);
                            match state.paster.paste(false) {
                                Ok(()) => Response::success("Pasted"),
                                Err(_) => Response::success("CopiedFallback"),
                            }
                        }
                    }
                    Err(err) => Response::error(err),
                };
                let _ = reply.send(response);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let now = Instant::now();
                let push_due = state.push_deadline.is_some_and(|d| now >= d);
                let pull_due = state.next_pull_at.is_some_and(|d| now >= d);
                if (push_due || pull_due)
                    && state.config.enabled
                    && is_sync_configured(&state.config)
                {
                    let _ = state.run_sync(&shared);
                }
            }
        }
    }
}

fn append_clipboard_text(existing: Option<&str>, addition: &str) -> String {
    match existing {
        Some(prev) if !prev.is_empty() => {
            if prev.ends_with('\n') {
                format!("{prev}{addition}")
            } else {
                format!("{prev}\n{addition}")
            }
        }
        _ => addition.to_owned(),
    }
}

fn flatten_single_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_markdown_fence(text: &str, language: Option<&str>) -> String {
    let mut longest_run = 0usize;
    let mut current_run = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            current_run += 1;
            longest_run = longest_run.max(current_run);
        } else {
            current_run = 0;
        }
    }
    let fence = "`".repeat((longest_run + 1).max(3));
    let lang = language
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("plain"))
        .unwrap_or("");
    let body = text.trim_end_matches(['\r', '\n']);
    format!("{fence}{lang}\n{body}\n{fence}")
}

#[cfg(test)]
mod tests {
    use super::{append_clipboard_text, flatten_single_line, format_markdown_fence};

    #[test]
    fn append_clipboard_joins_cleanly() {
        assert_eq!(append_clipboard_text(None, "hello"), "hello");
        assert_eq!(append_clipboard_text(Some(""), "hello"), "hello");
        assert_eq!(append_clipboard_text(Some("a"), "b"), "a\nb");
        assert_eq!(append_clipboard_text(Some("a\n"), "b"), "a\nb");
    }

    #[test]
    fn flatten_single_line_drops_empty_lines() {
        assert_eq!(
            flatten_single_line("  docker run \\\n\n  --rm ubuntu  \n"),
            "docker run \\ --rm ubuntu"
        );
    }

    #[test]
    fn format_markdown_fence_handles_language_and_backticks() {
        assert_eq!(
            format_markdown_fence("echo hi\n", Some("bash")),
            "```bash\necho hi\n```"
        );
        assert_eq!(
            format_markdown_fence("hello", Some("plain")),
            "```\nhello\n```"
        );
        assert_eq!(
            format_markdown_fence("use ```code``` here", None),
            "````\nuse ```code``` here\n````"
        );
    }
}
