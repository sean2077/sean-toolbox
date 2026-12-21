//! Memo quick-paste UI controller: floating `MemoPanelWindow`, `AppWindow`
//! management page, clipboard quick-capture banner, code syntax highlighting,
//! thumbnail caching, inline editor, and GitHub sync status.

use crate::{
    CodeLine, CodeToken, Controller, MemoListRow, MemoState, MemoTagChip,
    launcher::{DisplayArea, centered_position},
    with_controller,
    worker::Work,
};
use slint::{
    ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, VecModel,
    winit_030::{EventResult, WinitWindowAccessor, winit},
};
use std::{
    collections::HashMap,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    time::Duration,
};
use toolbox_core::{
    MemoCommand, MemoDraft, MemoItem, MemoKind, MemoPasteMode, MemoSortMode, MemoStatus, Response,
    UiPage,
};
use toolbox_i18n::Locale;
use toolbox_memos::{
    CODE_LANGUAGES, MemoCatalog, MemoQuery, TokenKind, collect_tag_counts, highlight_code,
    normalize_png_bytes, query_memos, read_catalog, resolve_image_path, text_content_hash,
    unix_now,
};

#[derive(Debug, Clone)]
pub(crate) enum ClipboardCandidate {
    Text {
        text: String,
        hash: String,
    },
    Image {
        png: Vec<u8>,
        width: u32,
        height: u32,
        hash: String,
    },
}

impl ClipboardCandidate {
    pub fn hash(&self) -> &str {
        match self {
            Self::Text { hash, .. } | Self::Image { hash, .. } => hash,
        }
    }
}

/// Inspect the current OS clipboard off the UI thread for the quick-capture banner.
pub(crate) fn read_clipboard_candidate() -> Option<ClipboardCandidate> {
    #[cfg(target_os = "linux")]
    if is_wayland_display()
        && let Some(cand) = read_wayland_clipboard_candidate()
    {
        return Some(cand);
    }

    let mut cb = arboard::Clipboard::new().ok()?;
    if let Ok(text) = cb.get_text()
        && !text.trim().is_empty()
        && text.len() <= toolbox_core::MAX_MEMO_TEXT_BYTES
    {
        let hash = text_content_hash(&text);
        return Some(ClipboardCandidate::Text { text, hash });
    }
    if let Ok(img) = cb.get_image() {
        let rgba = image::RgbaImage::from_raw(
            img.width as u32,
            img.height as u32,
            img.bytes.into_owned(),
        )?;
        let mut buf = Cursor::new(Vec::new());
        if rgba.write_to(&mut buf, image::ImageFormat::Png).is_ok() {
            let png = buf.into_inner();
            if let Ok((png, hash, width, height)) = normalize_png_bytes(&png) {
                return Some(ClipboardCandidate::Image {
                    png,
                    width,
                    height,
                    hash,
                });
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn is_wayland_display() -> bool {
    std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
        || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

#[cfg(target_os = "linux")]
fn read_wayland_clipboard_candidate() -> Option<ClipboardCandidate> {
    use std::process::{Command, Stdio};
    let types_out = Command::new("wl-paste")
        .arg("--list-types")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !types_out.status.success() {
        return None;
    }
    let types = String::from_utf8_lossy(&types_out.stdout);
    let has_png = types.lines().any(|l| l.trim() == "image/png");
    let has_text = types.lines().any(|l| {
        matches!(
            l.trim(),
            "text/plain;charset=utf-8" | "text/plain" | "UTF8_STRING"
        )
    });

    if has_png && !has_text {
        let out = Command::new("wl-paste")
            .args(["--type", "image/png"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if out.status.success()
            && let Ok((png, hash, width, height)) = normalize_png_bytes(&out.stdout)
        {
            return Some(ClipboardCandidate::Image {
                png,
                width,
                height,
                hash,
            });
        }
    }
    if has_text {
        let out = Command::new("wl-paste")
            .arg("--no-newline")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if out.status.success()
            && let Ok(text) = String::from_utf8(out.stdout)
            && !text.trim().is_empty()
            && text.len() <= toolbox_core::MAX_MEMO_TEXT_BYTES
        {
            let hash = text_content_hash(&text);
            return Some(ClipboardCandidate::Text { text, hash });
        }
    }
    if has_png {
        let out = Command::new("wl-paste")
            .args(["--type", "image/png"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if out.status.success()
            && let Ok((png, hash, width, height)) = normalize_png_bytes(&out.stdout)
        {
            return Some(ClipboardCandidate::Image {
                png,
                width,
                height,
                hash,
            });
        }
    }
    None
}

pub(crate) struct MemosUiState {
    pub panel_visible: bool,
    pub panel_had_focus: bool,
    pub panel_session: u64,
    pub panel_placement_pending: bool,
    pub panel_placement_attempts: u8,
    pub panel_display: Option<DisplayArea>,
    pub status: MemoStatus,
    pub catalog: MemoCatalog,
    pub loaded_generation: u64,
    pub filtered_ids: Vec<String>,
    pub query: String,
    pub filter_kind: i32,
    pub filter_tag: String,
    pub view_trash: bool,
    pub sort_mode: MemoSortMode,
    pub selected_index: i32,
    pub revealed_id: Option<String>,
    pub editing: bool,
    pub thumbnail_cache: HashMap<String, Image>,
    pub preview_image_cache: HashMap<String, Image>,
    pub clipboard_candidate: Option<ClipboardCandidate>,
    pub dismissed_clipboard_hash: Option<String>,
    pub temp_files_to_clean: Vec<PathBuf>,
    pub undo_gen: u64,
    pub fill_editor_on_clip: bool,
}

impl Default for MemosUiState {
    fn default() -> Self {
        Self {
            panel_visible: false,
            panel_had_focus: false,
            panel_session: 0,
            panel_placement_pending: false,
            panel_placement_attempts: 0,
            panel_display: None,
            status: MemoStatus::default(),
            catalog: MemoCatalog::default(),
            loaded_generation: 0,
            filtered_ids: Vec::new(),
            query: String::new(),
            filter_kind: 0,
            filter_tag: String::new(),
            view_trash: false,
            sort_mode: MemoSortMode::Frecency,
            selected_index: -1,
            revealed_id: None,
            editing: false,
            thumbnail_cache: HashMap::new(),
            preview_image_cache: HashMap::new(),
            clipboard_candidate: None,
            dismissed_clipboard_hash: None,
            temp_files_to_clean: Vec::new(),
            undo_gen: 0,
            fill_editor_on_clip: false,
        }
    }
}

fn rgba_to_image(rgba: &image::RgbaImage) -> Image {
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(rgba.width(), rgba.height());
    buf.make_mut_bytes().copy_from_slice(rgba.as_raw());
    Image::from_rgba8(buf)
}

fn decode_thumbnail(bytes: &[u8]) -> Option<Image> {
    let img = image::load_from_memory(bytes).ok()?;
    let thumb = img.thumbnail(96, 96).into_rgba8();
    Some(rgba_to_image(&thumb))
}

fn decode_preview_image(bytes: &[u8]) -> Option<Image> {
    let img = image::load_from_memory(bytes).ok()?;
    let rgba = if img.width() > 1400 || img.height() > 1000 {
        img.thumbnail(1400, 1000).into_rgba8()
    } else {
        img.into_rgba8()
    };
    Some(rgba_to_image(&rgba))
}

fn token_kind_code(kind: TokenKind) -> i32 {
    match kind {
        TokenKind::Plain => 0,
        TokenKind::Keyword => 1,
        TokenKind::Type => 2,
        TokenKind::String => 3,
        TokenKind::Number => 4,
        TokenKind::Comment => 5,
        TokenKind::Property => 6,
        TokenKind::Operator => 7,
    }
}

fn language_index_for(lang: Option<&str>) -> i32 {
    let norm = lang.unwrap_or("plain").trim().to_ascii_lowercase();
    CODE_LANGUAGES
        .iter()
        .position(|&candidate| candidate == norm)
        .unwrap_or(0) as i32
}

fn parse_tags_input(raw: &str) -> Vec<String> {
    raw.split([',', '，', ';', '；', '\n', ' '])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn single_line_snippet(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(t);
        if out.chars().count() >= 100 {
            break;
        }
    }
    out.chars().take(120).collect()
}

fn write_temp_png(png_bytes: &[u8]) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join("sean-toolbox-memos");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = format!(
        "memo-{}-{}.png",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    );
    let path = dir.join(name);
    fs::write(&path, png_bytes).map_err(|e| e.to_string())?;
    Ok(path)
}

impl Controller {
    pub(crate) fn for_each_memo_state(&self, mut f: impl FnMut(&MemoState<'_>)) {
        let ui = self.ui();
        let ui_global = ui.global::<MemoState>();
        f(&ui_global);
        let panel = self.memo_panel();
        let panel_global = panel.global::<MemoState>();
        f(&panel_global);
    }

    pub(crate) fn init_memo_ui(&self) {
        let langs: Vec<SharedString> = CODE_LANGUAGES.iter().map(|&s| s.into()).collect();
        let lang_model = ModelRc::new(VecModel::from(langs));
        #[cfg(target_os = "linux")]
        let is_wayland = is_wayland_display();
        #[cfg(not(target_os = "linux"))]
        let is_wayland = false;

        self.for_each_memo_state(|m| {
            m.set_rows(self.memo_rows_model.clone().into());
            m.set_tags(self.memo_tags_model.clone().into());
            m.set_preview_code_lines(self.memo_code_model.clone().into());
            m.set_language_options(lang_model.clone());
            m.set_is_wayland(is_wayland);
        });

        let wire = |m: &MemoState<'_>| {
            m.on_query_changed(|q| with_controller(|c| c.memo_query_changed(q.into())));
            m.on_set_filter_kind(|k| with_controller(|c| c.memo_set_filter_kind(k)));
            m.on_select_tag(|t| with_controller(|c| c.memo_select_tag(t.into())));
            m.on_set_view_trash(|v| with_controller(|c| c.memo_set_view_trash(v)));
            m.on_set_sort_mode(|s| with_controller(|c| c.memo_set_sort_mode(s)));
            m.on_select_index(|idx| with_controller(|c| c.memo_select_index(idx)));
            m.on_move_selection(|delta| with_controller(|c| c.memo_move_selection(delta)));
            m.on_paste_selected(|mode| with_controller(|c| c.memo_paste_selected(mode)));
            m.on_paste_by_index(|idx, mode| with_controller(|c| c.memo_paste_by_index(idx, mode)));
            m.on_toggle_reveal(|| with_controller(Controller::memo_toggle_reveal));
            m.on_toggle_pin_selected(|| with_controller(Controller::memo_toggle_pin_selected));
            m.on_delete_selected(|| with_controller(Controller::memo_delete_selected));
            m.on_undo_delete(|| with_controller(Controller::memo_undo_delete));
            m.on_restore_selected(|| with_controller(Controller::memo_restore_selected));
            m.on_purge_selected(|| with_controller(Controller::memo_purge_selected));
            m.on_empty_trash(|| with_controller(Controller::memo_empty_trash));
            m.on_start_new(|| with_controller(Controller::memo_start_new));
            m.on_start_edit_selected(|| with_controller(Controller::memo_start_edit_selected));
            m.on_cancel_edit(|| with_controller(Controller::memo_cancel_edit));
            m.on_save_edit(|| with_controller(Controller::memo_save_edit));
            m.on_fill_editor_from_clipboard(|| {
                with_controller(Controller::memo_fill_editor_from_clipboard)
            });
            m.on_pick_editor_image(|| with_controller(Controller::memo_pick_editor_image));
            m.on_quick_save_clipboard(|| with_controller(Controller::memo_quick_save_clipboard));
            m.on_edit_clipboard(|| with_controller(Controller::memo_edit_clipboard));
            m.on_dismiss_clip_banner(|| with_controller(Controller::memo_dismiss_clip_banner));
            m.on_search_paste_intercept(|| {
                with_controller(Controller::memo_search_paste_intercept)
            });
            m.on_sync_now(|| with_controller(Controller::memo_sync_now));
            m.on_import_backup(|| with_controller(Controller::memo_import_backup));
            m.on_export_zip(|| with_controller(|c| c.memo_export_backup(true)));
            m.on_export_json(|| with_controller(|c| c.memo_export_backup(false)));
            m.on_authorize_auto_paste(|| with_controller(Controller::memo_authorize_auto_paste));
            m.on_open_manager(|| with_controller(Controller::memo_open_manager));
            m.on_dismiss_panel(|| with_controller(Controller::dismiss_memo_panel));
        };
        let ui = self.ui();
        wire(&ui.global::<MemoState>());
        let panel = self.memo_panel();
        wire(&panel.global::<MemoState>());

        panel.window().on_close_requested(|| {
            with_controller(Controller::dismiss_memo_panel);
            slint::CloseRequestResponse::KeepWindowShown
        });
        panel.window().on_winit_window_event(|_, event| {
            match event {
                winit::event::WindowEvent::Focused(focused) => {
                    with_controller(|c| c.memo_panel_focus_changed(*focused));
                }
                winit::event::WindowEvent::Resized(_)
                | winit::event::WindowEvent::ScaleFactorChanged { .. } => {
                    with_controller(Controller::place_memo_panel_if_ready);
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }

    pub(crate) fn show_memo_panel(&self) -> Result<(), String> {
        let panel = self.memo_panel();
        self.idle_timer.stop();
        self.hide_launcher();

        {
            let mut state = self.state.borrow_mut();
            state.release_requested = false;
            state.memos.panel_visible = true;
            state.memos.panel_had_focus = false;
            state.memos.panel_session = state.memos.panel_session.wrapping_add(1);
            state.memos.panel_placement_pending = true;
            state.memos.panel_placement_attempts = 0;
            state.memos.panel_display = None;
            state.memos.view_trash = false;
            state.memos.editing = false;
            state.memos.query.clear();
            state.memos.revealed_id = None;
        }
        self.for_each_memo_state(|m| {
            m.set_view_trash(false);
            m.set_editing(false);
            m.set_query("".into());
            m.set_status_message("".into());
            m.set_status_error(false);
        });
        self.apply_native_theme();
        if let Err(err) = panel.show() {
            self.state.borrow_mut().memos.panel_visible = false;
            self.schedule_unload();
            return Err(err.to_string());
        }
        self.place_memo_panel_if_ready();
        panel
            .window()
            .with_winit_window(|window| window.focus_window());
        panel.invoke_focus_search();
        Timer::single_shot(Duration::ZERO, || {
            with_controller(|c| {
                if !c.state.borrow().memos.panel_visible {
                    return;
                }
                let panel = c.memo_panel();
                panel.window().request_redraw();
                panel.window().with_winit_window(|w| w.focus_window());
                panel.invoke_focus_search();
            });
        });

        self.refresh_memos();
        self.send(Work::InspectClipboardForMemo);
        Ok(())
    }

    pub(crate) fn hide_memo_panel(&self) {
        let was_visible = {
            let mut state = self.state.borrow_mut();
            let prev = state.memos.panel_visible;
            state.memos.panel_visible = false;
            state.memos.panel_had_focus = false;
            state.memos.panel_placement_pending = false;
            state.memos.editing = false;
            prev
        };
        if was_visible {
            self.for_each_memo_state(|m| m.set_editing(false));
            let _ = self.memo_panel().hide();
        }
    }

    pub(crate) fn dismiss_memo_panel(&self) {
        self.hide_memo_panel();
        self.state.borrow_mut().release_requested = true;
        self.schedule_unload();
    }

    fn memo_panel_focus_changed(&self, focused: bool) {
        let (visible, editing, dialog_open, session) = {
            let mut state = self.state.borrow_mut();
            if !state.memos.panel_visible {
                return;
            }
            if focused {
                state.memos.panel_had_focus = true;
                return;
            }
            if !state.memos.panel_had_focus {
                return;
            }
            (
                state.memos.panel_visible,
                state.memos.editing,
                state.dialog_open,
                state.memos.panel_session,
            )
        };
        if !visible || editing || dialog_open {
            return;
        }
        Timer::single_shot(Duration::from_millis(90), move || {
            with_controller(|c| {
                let st = c.state.borrow();
                if !st.memos.panel_visible
                    || st.memos.panel_session != session
                    || st.memos.editing
                    || st.dialog_open
                {
                    return;
                }
                drop(st);
                let still_focused = c
                    .memo_panel()
                    .window()
                    .with_winit_window(|w| w.has_focus())
                    .unwrap_or(false);
                if !still_focused {
                    c.hide_memo_panel();
                    c.schedule_unload();
                }
            });
        });
    }

    fn place_memo_panel_if_ready(&self) {
        let pending = self.state.borrow().memos.panel_placement_pending;
        if !pending {
            return;
        }
        let panel = self.memo_panel();
        let positioned = panel.window().with_winit_window(|win| {
            let Some(monitor) = win.current_monitor().or_else(|| win.primary_monitor()) else {
                return false;
            };
            let pos = monitor.position();
            let size = monitor.size();
            let area = DisplayArea {
                x: pos.x,
                y: pos.y,
                width: size.width,
                height: size.height,
                monitor_origin: (pos.x, pos.y),
            };
            let win_size = win.outer_size();
            if win_size.width == 0 || win_size.height == 0 {
                return false;
            }
            let (x, y) = centered_position(area, win_size.width, win_size.height);
            win.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
            true
        });
        if positioned.unwrap_or(false) {
            self.state.borrow_mut().memos.panel_placement_pending = false;
        } else {
            let mut st = self.state.borrow_mut();
            st.memos.panel_placement_attempts = st.memos.panel_placement_attempts.saturating_add(1);
            if st.memos.panel_placement_attempts >= 8 {
                st.memos.panel_placement_pending = false;
            }
        }
    }

    pub(crate) fn refresh_memos(&self) {
        self.send(Work::GetMemos);
    }

    pub(crate) fn receive_memos_response(&self, result: Result<Response, String>) {
        self.for_each_memo_state(|m| m.set_busy(false));
        self.cleanup_temp_memo_files();

        match result {
            Ok(response) if response.ok => {
                if let Some(status) = response.memos {
                    self.apply_memo_status(status, false);
                }
            }
            Ok(response) => {
                self.for_each_memo_state(|m| {
                    m.set_status_message(response.message.clone().into());
                    m.set_status_error(true);
                    if m.get_editing() {
                        m.set_edit_error(response.message.clone().into());
                    }
                });
            }
            Err(err) => {
                self.for_each_memo_state(|m| {
                    m.set_status_message(err.clone().into());
                    m.set_status_error(true);
                    if m.get_editing() {
                        m.set_edit_error(err.clone().into());
                    }
                });
            }
        }
    }

    pub(crate) fn apply_memo_status(&self, status: MemoStatus, silent: bool) {
        let locale = self.locale();
        let data_dir = PathBuf::from(&status.data_dir);
        let need_reload = {
            let st = self.state.borrow();
            st.memos.loaded_generation != status.generation || st.memos.catalog.items.is_empty()
        };
        if need_reload
            && !status.data_dir.is_empty()
            && let Ok(catalog) = read_catalog(&data_dir)
        {
            let mut st = self.state.borrow_mut();
            st.memos.catalog = catalog;
            st.memos.loaded_generation = status.generation;
        }

        let sync_text = format_sync_status(&status, locale);
        let msg = if silent || status.message == "ok" || status.message == "Ready" {
            String::new()
        } else {
            status.message.clone()
        };
        let has_err = status.last_error.is_some();
        let display_msg = status.last_error.clone().unwrap_or(msg);

        {
            let mut st = self.state.borrow_mut();
            st.memos.status = status.clone();
        }

        self.for_each_memo_state(|m| {
            m.set_loaded(true);
            m.set_enabled(status.enabled);
            m.set_total_count(status.item_count as i32);
            m.set_trash_count(status.trash_count as i32);
            m.set_sync_configured(status.sync_configured);
            m.set_syncing(status.syncing);
            m.set_pending_push(status.pending_push);
            m.set_sync_status_text(sync_text.clone().into());
            m.set_wayland_portal_ready(status.wayland_portal_ready);
            if !display_msg.is_empty() {
                m.set_status_message(display_msg.clone().into());
                m.set_status_error(has_err);
            }
        });

        self.rebuild_memo_list();
        self.update_clipboard_banner_ui();
    }

    pub(crate) fn receive_clipboard_candidate(&self, candidate: Option<ClipboardCandidate>) {
        let fill_editor = {
            let mut st = self.state.borrow_mut();
            st.memos.clipboard_candidate = candidate.clone();
            let fill = st.memos.fill_editor_on_clip;
            st.memos.fill_editor_on_clip = false;
            fill
        };
        self.update_clipboard_banner_ui();
        if fill_editor {
            if let Some(cand) = candidate {
                self.apply_candidate_to_editor(&cand);
            } else {
                let msg = if matches!(self.locale(), Locale::ZhCn) {
                    "当前剪贴板为空或不支持的内容类型"
                } else {
                    "Clipboard is empty or unsupported"
                };
                self.for_each_memo_state(|m| m.set_edit_error(msg.into()));
            }
        }
    }

    fn update_clipboard_banner_ui(&self) {
        let locale = self.locale();
        let (visible, summary, is_image) = {
            let st = self.state.borrow();
            match &st.memos.clipboard_candidate {
                None => (false, String::new(), false),
                Some(cand) => {
                    let already_saved = st
                        .memos
                        .catalog
                        .items
                        .iter()
                        .any(|item| item.is_live() && item.content_hash == cand.hash());
                    let dismissed = st
                        .memos
                        .dismissed_clipboard_hash
                        .as_deref()
                        .is_some_and(|h| h == cand.hash());
                    if already_saved || dismissed {
                        (false, String::new(), false)
                    } else {
                        match cand {
                            ClipboardCandidate::Text { text, .. } => {
                                let snippet = single_line_snippet(text);
                                let label = if matches!(locale, Locale::ZhCn) {
                                    format!("剪贴板文本：{snippet}")
                                } else {
                                    format!("Clipboard text: {snippet}")
                                };
                                (true, label, false)
                            }
                            ClipboardCandidate::Image { width, height, .. } => {
                                let label = if matches!(locale, Locale::ZhCn) {
                                    format!("剪贴板图片：{width} × {height}")
                                } else {
                                    format!("Clipboard image: {width} × {height}")
                                };
                                (true, label, true)
                            }
                        }
                    }
                }
            }
        };

        self.for_each_memo_state(|m| {
            m.set_clip_banner_visible(visible);
            m.set_clip_banner_summary(summary.clone().into());
            m.set_clip_banner_is_image(is_image);
        });
    }

    pub(crate) fn rebuild_memo_list(&self) {
        let locale = self.locale();
        let (rows, tag_chips, filtered_ids, selected_index) = {
            let mut st = self.state.borrow_mut();
            let data_dir = PathBuf::from(&st.memos.status.data_dir);
            let query = MemoQuery {
                text: st.memos.query.clone(),
                kind: match st.memos.filter_kind {
                    1 => Some(MemoKind::Text),
                    2 => Some(MemoKind::Code),
                    3 => Some(MemoKind::Image),
                    _ => None,
                },
                tag: (!st.memos.filter_tag.is_empty()).then(|| st.memos.filter_tag.clone()),
                trash: st.memos.view_trash,
                sort: st.memos.sort_mode,
            };
            let now = unix_now();
            let matched: Vec<MemoItem> = query_memos(
                &st.memos.catalog.items,
                &st.memos.catalog.usage,
                &query,
                now,
            )
            .into_iter()
            .cloned()
            .collect();

            let tag_counts = collect_tag_counts(&st.memos.catalog.items);
            let untagged_count = st
                .memos
                .catalog
                .items
                .iter()
                .filter(|i| i.is_live() && i.tags.is_empty())
                .count();
            let active_tag = st.memos.filter_tag.clone();

            let mut chips = Vec::new();
            chips.push(MemoTagChip {
                key: "".into(),
                label: if matches!(locale, Locale::ZhCn) {
                    format!("全部 ({})", st.memos.status.item_count)
                } else {
                    format!("All ({})", st.memos.status.item_count)
                }
                .into(),
                selected: active_tag.is_empty(),
            });
            if untagged_count > 0 {
                chips.push(MemoTagChip {
                    key: "__untagged__".into(),
                    label: if matches!(locale, Locale::ZhCn) {
                        format!("未分类 ({untagged_count})")
                    } else {
                        format!("Untagged ({untagged_count})")
                    }
                    .into(),
                    selected: active_tag == "__untagged__",
                });
            }
            for (tag, count) in tag_counts.into_iter().take(24) {
                chips.push(MemoTagChip {
                    key: tag.clone().into(),
                    label: format!("#{tag} ({count})").into(),
                    selected: active_tag.eq_ignore_ascii_case(&tag),
                });
            }

            let mut rows = Vec::with_capacity(matched.len());
            let mut ids = Vec::with_capacity(matched.len());
            for (idx, item) in matched.iter().enumerate() {
                ids.push(item.id.clone());
                let (has_thumb, thumb) = if item.kind == MemoKind::Image
                    && let Some(hash) = &item.image_hash
                {
                    if let Some(cached) = st.memos.thumbnail_cache.get(hash) {
                        (true, cached.clone())
                    } else if let Some(path) = resolve_image_path(&data_dir, hash, item.local_only)
                        && let Ok(bytes) = fs::read(&path)
                        && let Some(img) = decode_thumbnail(&bytes)
                    {
                        if st.memos.thumbnail_cache.len() > 256 {
                            st.memos.thumbnail_cache.clear();
                        }
                        st.memos.thumbnail_cache.insert(hash.clone(), img.clone());
                        (true, img)
                    } else {
                        (false, Image::default())
                    }
                } else {
                    (false, Image::default())
                };

                let snippet = if item.kind == MemoKind::Image {
                    match (item.image_width, item.image_height) {
                        (Some(w), Some(h)) => format!("{w} × {h}"),
                        _ => String::new(),
                    }
                } else {
                    single_line_snippet(&item.content)
                };
                let tags_text = item
                    .tags
                    .iter()
                    .take(3)
                    .map(|t| format!("#{t}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                let shortcut_hint = if !item.is_trashed() && idx < 9 {
                    format!("Alt+{}", idx + 1)
                } else {
                    String::new()
                };

                rows.push(MemoListRow {
                    id: item.id.clone().into(),
                    title: item.title.clone().into(),
                    snippet: snippet.into(),
                    kind: match item.kind {
                        MemoKind::Text => 0,
                        MemoKind::Code => 1,
                        MemoKind::Image => 2,
                    },
                    language: item.language.clone().unwrap_or_default().into(),
                    tags_text: tags_text.into(),
                    pinned: item.pinned,
                    sensitive: item.sensitive,
                    local_only: item.local_only,
                    expand_template: item.expand_template,
                    has_thumbnail: has_thumb,
                    thumbnail: thumb,
                    shortcut_hint: shortcut_hint.into(),
                    trashed: item.is_trashed(),
                });
            }

            let prev_id = st
                .memos
                .filtered_ids
                .get(st.memos.selected_index.max(0) as usize)
                .cloned();
            let next_sel = if ids.is_empty() {
                -1
            } else if let Some(prev) = prev_id
                && let Some(pos) = ids.iter().position(|id| id == &prev)
            {
                pos as i32
            } else {
                0
            };
            st.memos.filtered_ids = ids.clone();
            st.memos.selected_index = next_sel;
            (rows, chips, ids, next_sel)
        };

        self.memo_rows_model.set_vec(rows);
        self.memo_tags_model.set_vec(tag_chips);
        let _ = filtered_ids;
        self.for_each_memo_state(|m| m.set_selected_index(selected_index));
        self.update_selected_preview();
    }

    fn update_selected_preview(&self) {
        let locale = self.locale();
        let selected_item = {
            let st = self.state.borrow();
            let idx = st.memos.selected_index;
            if idx < 0 {
                None
            } else {
                st.memos
                    .filtered_ids
                    .get(idx as usize)
                    .and_then(|id| st.memos.catalog.items.iter().find(|i| &i.id == id))
                    .cloned()
            }
        };

        let Some(item) = selected_item else {
            self.memo_code_model.set_vec(Vec::new());
            self.for_each_memo_state(|m| {
                m.set_selected_id("".into());
                m.set_preview_title("".into());
                m.set_preview_text("".into());
                m.set_preview_has_image(false);
                m.set_preview_usage("".into());
            });
            return;
        };

        let (revealed, usage_text, img_opt) = {
            let mut st = self.state.borrow_mut();
            let revealed = st.memos.revealed_id.as_deref() == Some(item.id.as_str());
            let usage = st.memos.catalog.usage.get(&item.id).copied();
            let usage_text = match usage {
                Some(u) if u.use_count > 0 => {
                    if matches!(locale, Locale::ZhCn) {
                        format!("已快贴 {} 次", u.use_count)
                    } else {
                        format!("Used {} time(s)", u.use_count)
                    }
                }
                _ => String::new(),
            };
            let img_opt = if item.kind == MemoKind::Image
                && let Some(hash) = &item.image_hash
            {
                if let Some(cached) = st.memos.preview_image_cache.get(hash) {
                    Some(cached.clone())
                } else {
                    let data_dir = PathBuf::from(&st.memos.status.data_dir);
                    if let Some(path) = resolve_image_path(&data_dir, hash, item.local_only)
                        && let Ok(bytes) = fs::read(&path)
                        && let Some(img) = decode_preview_image(&bytes)
                    {
                        if st.memos.preview_image_cache.len() >= 16 {
                            st.memos.preview_image_cache.clear();
                        }
                        st.memos
                            .preview_image_cache
                            .insert(hash.clone(), img.clone());
                        Some(img)
                    } else {
                        None
                    }
                }
            } else {
                None
            };
            (revealed, usage_text, img_opt)
        };

        if item.kind == MemoKind::Code {
            let highlighted = highlight_code(&item.content, item.language.as_deref(), 200);
            let lines: Vec<CodeLine> = highlighted
                .into_iter()
                .map(|line| {
                    let tokens: Vec<CodeToken> = line
                        .spans
                        .into_iter()
                        .map(|s| CodeToken {
                            text: s.text.into(),
                            kind: token_kind_code(s.kind),
                        })
                        .collect();
                    CodeLine {
                        tokens: ModelRc::new(VecModel::from(tokens)),
                    }
                })
                .collect();
            self.memo_code_model.set_vec(lines);
        } else {
            self.memo_code_model.set_vec(Vec::new());
        }

        let tags_display = item
            .tags
            .iter()
            .map(|t| format!("#{t}"))
            .collect::<Vec<_>>()
            .join(" ");
        let img_meta = match (item.image_width, item.image_height) {
            (Some(w), Some(h)) => format!("{w} × {h} px"),
            _ => String::new(),
        };

        self.for_each_memo_state(|m| {
            m.set_selected_id(item.id.clone().into());
            m.set_preview_title(item.title.clone().into());
            m.set_preview_kind(match item.kind {
                MemoKind::Text => 0,
                MemoKind::Code => 1,
                MemoKind::Image => 2,
            });
            m.set_preview_language(item.language.clone().unwrap_or_default().into());
            m.set_preview_text(item.content.clone().into());
            m.set_preview_has_image(img_opt.is_some());
            if let Some(img) = &img_opt {
                m.set_preview_image(img.clone());
            }
            m.set_preview_image_meta(img_meta.clone().into());
            m.set_preview_tags(tags_display.clone().into());
            m.set_preview_pinned(item.pinned);
            m.set_preview_sensitive(item.sensitive);
            m.set_preview_revealed(revealed);
            m.set_preview_local_only(item.local_only);
            m.set_preview_expand_template(item.expand_template);
            m.set_preview_trashed(item.is_trashed());
            m.set_preview_usage(usage_text.clone().into());
        });
    }

    fn memo_query_changed(&self, query: String) {
        self.state.borrow_mut().memos.query = query.clone();
        self.for_each_memo_state(|m| {
            if m.get_query().as_str() != query {
                m.set_query(query.clone().into());
            }
        });
        self.rebuild_memo_list();
    }

    fn memo_set_filter_kind(&self, kind: i32) {
        self.state.borrow_mut().memos.filter_kind = kind;
        self.for_each_memo_state(|m| m.set_filter_kind(kind));
        self.rebuild_memo_list();
    }

    fn memo_select_tag(&self, tag: String) {
        self.state.borrow_mut().memos.filter_tag = tag.clone();
        self.for_each_memo_state(|m| m.set_filter_tag(tag.clone().into()));
        self.rebuild_memo_list();
    }

    fn memo_set_view_trash(&self, trash: bool) {
        {
            let mut st = self.state.borrow_mut();
            st.memos.view_trash = trash;
            st.memos.editing = false;
        }
        self.for_each_memo_state(|m| {
            m.set_view_trash(trash);
            m.set_editing(false);
        });
        self.rebuild_memo_list();
    }

    fn memo_set_sort_mode(&self, mode: i32) {
        self.state.borrow_mut().memos.sort_mode = if mode == 1 {
            MemoSortMode::Updated
        } else {
            MemoSortMode::Frecency
        };
        self.for_each_memo_state(|m| m.set_sort_mode(mode));
        self.rebuild_memo_list();
    }

    fn memo_select_index(&self, idx: i32) {
        {
            let mut st = self.state.borrow_mut();
            if idx < 0 || (idx as usize) >= st.memos.filtered_ids.len() {
                return;
            }
            st.memos.selected_index = idx;
            st.memos.revealed_id = None;
        }
        self.for_each_memo_state(|m| m.set_selected_index(idx));
        self.update_selected_preview();
    }

    fn memo_move_selection(&self, delta: i32) {
        let len = self.state.borrow().memos.filtered_ids.len() as i32;
        if len == 0 {
            return;
        }
        let current = self.state.borrow().memos.selected_index;
        let next = (current + delta).clamp(0, len - 1);
        self.memo_select_index(next);
    }

    fn memo_paste_selected(&self, mode: i32) {
        let idx = self.state.borrow().memos.selected_index;
        self.memo_paste_by_index(idx, mode);
    }

    fn memo_paste_by_index(&self, idx: i32, mode: i32) {
        let id = {
            let st = self.state.borrow();
            if idx < 0 {
                return;
            }
            let Some(id) = st.memos.filtered_ids.get(idx as usize).cloned() else {
                return;
            };
            if st
                .memos
                .catalog
                .items
                .iter()
                .find(|i| i.id == id)
                .is_none_or(|i| !i.is_live())
            {
                return;
            }
            id
        };
        let paste_mode = match mode {
            1 => MemoPasteMode::ShiftPaste,
            2 => MemoPasteMode::CopyOnly,
            _ => MemoPasteMode::AutoPaste,
        };
        // Hide the floating panel FIRST so the previous window regains focus before
        // the host injects Ctrl+V / Cmd+V.
        if self.state.borrow().memos.panel_visible {
            self.hide_memo_panel();
            self.schedule_unload();
        }
        self.send(Work::Memo(MemoCommand::Paste {
            id,
            mode: paste_mode,
        }));
    }

    fn memo_toggle_reveal(&self) {
        let selected = self
            .ui()
            .global::<MemoState>()
            .get_selected_id()
            .to_string();
        if selected.is_empty() {
            return;
        }
        {
            let mut st = self.state.borrow_mut();
            if st.memos.revealed_id.as_deref() == Some(selected.as_str()) {
                st.memos.revealed_id = None;
            } else {
                st.memos.revealed_id = Some(selected);
            }
        }
        self.update_selected_preview();
    }

    fn memo_toggle_pin_selected(&self) {
        let id = self
            .ui()
            .global::<MemoState>()
            .get_selected_id()
            .to_string();
        if id.is_empty() {
            return;
        }
        self.for_each_memo_state(|m| m.set_busy(true));
        self.send(Work::Memo(MemoCommand::TogglePin { id }));
    }

    fn memo_delete_selected(&self) {
        let id = self
            .ui()
            .global::<MemoState>()
            .get_selected_id()
            .to_string();
        if id.is_empty() {
            return;
        }
        let undo_gen = {
            let mut st = self.state.borrow_mut();
            st.memos.undo_gen = st.memos.undo_gen.wrapping_add(1);
            st.memos.undo_gen
        };
        let undo_msg = if matches!(self.locale(), Locale::ZhCn) {
            "已移至回收站"
        } else {
            "Moved memo to trash"
        };
        self.for_each_memo_state(|m| {
            m.set_busy(true);
            m.set_undo_visible(true);
            m.set_undo_id(id.clone().into());
            m.set_undo_message(undo_msg.into());
        });
        Timer::single_shot(Duration::from_secs(6), move || {
            with_controller(|c| {
                if c.state.borrow().memos.undo_gen == undo_gen {
                    c.for_each_memo_state(|m| m.set_undo_visible(false));
                }
            });
        });
        self.send(Work::Memo(MemoCommand::Delete { id }));
    }

    fn memo_undo_delete(&self) {
        let id = self.ui().global::<MemoState>().get_undo_id().to_string();
        self.for_each_memo_state(|m| m.set_undo_visible(false));
        if id.is_empty() {
            return;
        }
        self.for_each_memo_state(|m| m.set_busy(true));
        self.send(Work::Memo(MemoCommand::Restore { id }));
    }

    fn memo_restore_selected(&self) {
        let id = self
            .ui()
            .global::<MemoState>()
            .get_selected_id()
            .to_string();
        if id.is_empty() {
            return;
        }
        self.for_each_memo_state(|m| m.set_busy(true));
        self.send(Work::Memo(MemoCommand::Restore { id }));
    }

    fn memo_purge_selected(&self) {
        let id = self
            .ui()
            .global::<MemoState>()
            .get_selected_id()
            .to_string();
        if id.is_empty() {
            return;
        }
        self.for_each_memo_state(|m| m.set_busy(true));
        self.send(Work::Memo(MemoCommand::Purge { id }));
    }

    fn memo_empty_trash(&self) {
        self.for_each_memo_state(|m| m.set_busy(true));
        self.send(Work::Memo(MemoCommand::EmptyTrash));
    }

    fn memo_start_new(&self) {
        self.state.borrow_mut().memos.editing = true;
        self.for_each_memo_state(|m| {
            m.set_editing(true);
            m.set_edit_id("".into());
            m.set_edit_kind(0);
            m.set_edit_title("".into());
            m.set_edit_content("".into());
            m.set_edit_language_index(0);
            m.set_edit_tags("".into());
            m.set_edit_pinned(false);
            m.set_edit_sensitive(false);
            m.set_edit_local_only(false);
            m.set_edit_expand_template(false);
            m.set_edit_image_path("".into());
            m.set_edit_has_image(false);
            m.set_edit_error("".into());
        });
    }

    fn memo_start_edit_selected(&self) {
        let item = {
            let st = self.state.borrow();
            let idx = st.memos.selected_index;
            if idx < 0 {
                return;
            }
            let Some(id) = st.memos.filtered_ids.get(idx as usize) else {
                return;
            };
            st.memos
                .catalog
                .items
                .iter()
                .find(|i| &i.id == id && i.is_live())
                .cloned()
        };
        let Some(item) = item else {
            return;
        };
        let img_preview = if item.kind == MemoKind::Image
            && let Some(hash) = &item.image_hash
        {
            let data_dir = PathBuf::from(&self.state.borrow().memos.status.data_dir);
            resolve_image_path(&data_dir, hash, item.local_only)
                .and_then(|p| fs::read(p).ok())
                .and_then(|b| decode_preview_image(&b))
        } else {
            None
        };
        self.state.borrow_mut().memos.editing = true;
        let tags_joined = item.tags.join(", ");
        let lang_idx = language_index_for(item.language.as_deref());
        self.for_each_memo_state(|m| {
            m.set_editing(true);
            m.set_edit_id(item.id.clone().into());
            m.set_edit_kind(match item.kind {
                MemoKind::Text => 0,
                MemoKind::Code => 1,
                MemoKind::Image => 2,
            });
            m.set_edit_title(item.title.clone().into());
            m.set_edit_content(item.content.clone().into());
            m.set_edit_language_index(lang_idx);
            m.set_edit_tags(tags_joined.clone().into());
            m.set_edit_pinned(item.pinned);
            m.set_edit_sensitive(item.sensitive);
            m.set_edit_local_only(item.local_only);
            m.set_edit_expand_template(item.expand_template);
            m.set_edit_image_path("".into());
            m.set_edit_has_image(img_preview.is_some());
            if let Some(img) = &img_preview {
                m.set_edit_image_preview(img.clone());
            }
            m.set_edit_error("".into());
        });
    }

    fn memo_cancel_edit(&self) {
        self.state.borrow_mut().memos.editing = false;
        self.for_each_memo_state(|m| {
            m.set_editing(false);
            m.set_edit_error("".into());
        });
        self.cleanup_temp_memo_files();
        self.schedule_unload();
    }

    fn memo_save_edit(&self) {
        // Read fields from whichever window is actively showing the editor.
        let src_is_panel = self.state.borrow().memos.panel_visible;
        let (
            edit_id,
            kind_idx,
            title,
            content,
            lang_idx,
            tags_raw,
            pinned,
            sensitive,
            local_only,
            expand_template,
            image_path,
        ) = if src_is_panel {
            let p = self.memo_panel();
            let m = p.global::<MemoState>();
            (
                m.get_edit_id().to_string(),
                m.get_edit_kind(),
                m.get_edit_title().to_string(),
                m.get_edit_content().to_string(),
                m.get_edit_language_index(),
                m.get_edit_tags().to_string(),
                m.get_edit_pinned(),
                m.get_edit_sensitive(),
                m.get_edit_local_only(),
                m.get_edit_expand_template(),
                m.get_edit_image_path().to_string(),
            )
        } else {
            let u = self.ui();
            let m = u.global::<MemoState>();
            (
                m.get_edit_id().to_string(),
                m.get_edit_kind(),
                m.get_edit_title().to_string(),
                m.get_edit_content().to_string(),
                m.get_edit_language_index(),
                m.get_edit_tags().to_string(),
                m.get_edit_pinned(),
                m.get_edit_sensitive(),
                m.get_edit_local_only(),
                m.get_edit_expand_template(),
                m.get_edit_image_path().to_string(),
            )
        };

        let kind = match kind_idx {
            1 => MemoKind::Code,
            2 => MemoKind::Image,
            _ => MemoKind::Text,
        };
        if kind != MemoKind::Image && content.is_empty() {
            let msg = if matches!(self.locale(), Locale::ZhCn) {
                "备忘内容不能为空"
            } else {
                "Memo content cannot be empty"
            };
            self.for_each_memo_state(|m| m.set_edit_error(msg.into()));
            return;
        }
        let language = if kind == MemoKind::Code {
            CODE_LANGUAGES
                .get(lang_idx.max(0) as usize)
                .map(|&s| s.to_owned())
        } else {
            None
        };
        let draft = MemoDraft {
            kind,
            title,
            content,
            image_path: (!image_path.trim().is_empty()).then_some(image_path),
            language,
            tags: parse_tags_input(&tags_raw),
            pinned,
            sensitive,
            local_only,
            expand_template: kind != MemoKind::Image && expand_template,
            dedup: edit_id.is_empty(),
        };

        self.state.borrow_mut().memos.editing = false;
        self.for_each_memo_state(|m| {
            m.set_editing(false);
            m.set_busy(true);
            m.set_edit_error("".into());
        });

        let command = if edit_id.is_empty() {
            MemoCommand::Create {
                draft: Box::new(draft),
            }
        } else {
            MemoCommand::Update {
                id: edit_id,
                draft: Box::new(draft),
            }
        };
        self.send(Work::Memo(command));
    }

    fn memo_fill_editor_from_clipboard(&self) {
        self.state.borrow_mut().memos.fill_editor_on_clip = true;
        self.send(Work::InspectClipboardForMemo);
    }

    fn apply_candidate_to_editor(&self, cand: &ClipboardCandidate) {
        match cand {
            ClipboardCandidate::Text { text, .. } => {
                self.for_each_memo_state(|m| {
                    if m.get_edit_kind() == 2 {
                        m.set_edit_kind(0);
                    }
                    m.set_edit_content(text.clone().into());
                    m.set_edit_error("".into());
                });
            }
            ClipboardCandidate::Image { png, .. } => match write_temp_png(png) {
                Ok(path) => {
                    let preview = decode_preview_image(png);
                    self.state
                        .borrow_mut()
                        .memos
                        .temp_files_to_clean
                        .push(path.clone());
                    let path_str = path.to_string_lossy().into_owned();
                    self.for_each_memo_state(|m| {
                        m.set_edit_kind(2);
                        m.set_edit_image_path(path_str.clone().into());
                        m.set_edit_has_image(preview.is_some());
                        if let Some(img) = &preview {
                            m.set_edit_image_preview(img.clone());
                        }
                        m.set_edit_error("".into());
                    });
                }
                Err(err) => {
                    self.for_each_memo_state(|m| m.set_edit_error(err.clone().into()));
                }
            },
        }
    }

    fn memo_quick_save_clipboard(&self) {
        let Some(cand) = self.state.borrow().memos.clipboard_candidate.clone() else {
            return;
        };
        let draft = match cand {
            ClipboardCandidate::Text { text, .. } => MemoDraft {
                kind: MemoKind::Text,
                content: text,
                dedup: true,
                ..Default::default()
            },
            ClipboardCandidate::Image { png, .. } => match write_temp_png(&png) {
                Ok(path) => {
                    self.state
                        .borrow_mut()
                        .memos
                        .temp_files_to_clean
                        .push(path.clone());
                    MemoDraft {
                        kind: MemoKind::Image,
                        image_path: Some(path.to_string_lossy().into_owned()),
                        dedup: true,
                        ..Default::default()
                    }
                }
                Err(err) => {
                    self.for_each_memo_state(|m| {
                        m.set_status_message(err.clone().into());
                        m.set_status_error(true);
                    });
                    return;
                }
            },
        };
        self.for_each_memo_state(|m| {
            m.set_clip_banner_visible(false);
            m.set_busy(true);
        });
        self.send(Work::Memo(MemoCommand::Create {
            draft: Box::new(draft),
        }));
    }

    fn memo_edit_clipboard(&self) {
        let cand = self.state.borrow().memos.clipboard_candidate.clone();
        self.memo_start_new();
        if let Some(cand) = cand {
            self.apply_candidate_to_editor(&cand);
        } else {
            self.memo_fill_editor_from_clipboard();
        }
    }

    fn memo_dismiss_clip_banner(&self) {
        let hash = self
            .state
            .borrow()
            .memos
            .clipboard_candidate
            .as_ref()
            .map(|c| c.hash().to_owned());
        self.state.borrow_mut().memos.dismissed_clipboard_hash = hash;
        self.for_each_memo_state(|m| m.set_clip_banner_visible(false));
    }

    fn memo_search_paste_intercept(&self) {
        let is_img = matches!(
            self.state.borrow().memos.clipboard_candidate,
            Some(ClipboardCandidate::Image { .. })
        );
        if is_img {
            self.memo_edit_clipboard();
        }
    }

    fn memo_pick_editor_image(&self) {
        if self.state.borrow().dialog_open {
            return;
        }
        self.state.borrow_mut().dialog_open = true;
        self.ui().set_dialog_busy(true);
        let locale = self.locale();
        let title = if matches!(locale, Locale::ZhCn) {
            "选择图片文件"
        } else {
            "Choose image file"
        };
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new()
                .set_title(title)
                .add_filter("Image", &["png", "jpg", "jpeg"])
                .pick_file()
                .map(|p| p.to_string_lossy().into_owned());
            crate::post(crate::worker::Event::MemoImagePicked(picked));
        });
    }

    pub(crate) fn receive_memo_image_picked(&self, path: Option<String>) {
        self.state.borrow_mut().dialog_open = false;
        self.ui().set_dialog_busy(false);
        self.schedule_unload();
        let Some(path) = path else {
            return;
        };
        let preview = fs::read(&path).ok().and_then(|b| decode_preview_image(&b));
        self.for_each_memo_state(|m| {
            m.set_edit_kind(2);
            m.set_edit_image_path(path.clone().into());
            m.set_edit_has_image(preview.is_some());
            if let Some(img) = &preview {
                m.set_edit_image_preview(img.clone());
            }
            m.set_edit_error("".into());
        });
    }

    fn memo_sync_now(&self) {
        self.for_each_memo_state(|m| m.set_syncing(true));
        self.send(Work::Memo(MemoCommand::SyncNow));
    }

    fn memo_authorize_auto_paste(&self) {
        self.for_each_memo_state(|m| m.set_busy(true));
        self.send(Work::Memo(MemoCommand::AuthorizeAutoPaste));
    }

    fn memo_import_backup(&self) {
        if self.state.borrow().dialog_open {
            return;
        }
        self.state.borrow_mut().dialog_open = true;
        self.ui().set_dialog_busy(true);
        let locale = self.locale();
        let title = if matches!(locale, Locale::ZhCn) {
            "导入备忘备份（ZIP / JSON）"
        } else {
            "Import memo backup (ZIP / JSON)"
        };
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new()
                .set_title(title)
                .add_filter("Memo backup", &["zip", "json"])
                .pick_file()
                .map(|p| p.to_string_lossy().into_owned());
            crate::post(crate::worker::Event::MemoBackupPathPicked {
                path: picked,
                action: MemoBackupAction::Import,
            });
        });
    }

    fn memo_export_backup(&self, zip: bool) {
        if self.state.borrow().dialog_open {
            return;
        }
        self.state.borrow_mut().dialog_open = true;
        self.ui().set_dialog_busy(true);
        let locale = self.locale();
        let (title, ext, default_name) = if zip {
            (
                if matches!(locale, Locale::ZhCn) {
                    "导出备忘备份（ZIP，含图片）"
                } else {
                    "Export memo backup (ZIP with images)"
                },
                "zip",
                "sean-memos-backup.zip",
            )
        } else {
            (
                if matches!(locale, Locale::ZhCn) {
                    "导出备忘备份（JSON）"
                } else {
                    "Export memo backup (JSON)"
                },
                "json",
                "sean-memos-backup.json",
            )
        };
        let action = if zip {
            MemoBackupAction::ExportZip
        } else {
            MemoBackupAction::ExportJson
        };
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new()
                .set_title(title)
                .set_file_name(default_name)
                .add_filter("Memo backup", &[ext])
                .save_file()
                .map(|p| p.to_string_lossy().into_owned());
            crate::post(crate::worker::Event::MemoBackupPathPicked {
                path: picked,
                action,
            });
        });
    }

    pub(crate) fn receive_memo_backup_path_picked(
        &self,
        path: Option<String>,
        action: MemoBackupAction,
    ) {
        self.state.borrow_mut().dialog_open = false;
        self.ui().set_dialog_busy(false);
        self.schedule_unload();
        let Some(path) = path else {
            return;
        };
        self.for_each_memo_state(|m| m.set_busy(true));
        let cmd = match action {
            MemoBackupAction::Import => MemoCommand::Import { path },
            MemoBackupAction::ExportZip => MemoCommand::Export { path, zip: true },
            MemoBackupAction::ExportJson => MemoCommand::Export { path, zip: false },
        };
        self.send(Work::Memo(cmd));
    }

    fn memo_open_manager(&self) {
        self.hide_memo_panel();
        let _ = self.show(UiPage::MemosManager, true);
    }

    /// Save an in-memory RGBA screenshot / pin capture directly as an image memo.
    pub(crate) fn save_rgba_to_memo(
        &self,
        rgba: &image::RgbaImage,
        title: String,
        tags: Vec<String>,
    ) -> Result<(), String> {
        let mut buf = Cursor::new(Vec::new());
        rgba.write_to(&mut buf, image::ImageFormat::Png)
            .map_err(|e| format!("Failed to encode screenshot PNG: {e}"))?;
        let png = buf.into_inner();
        let path = write_temp_png(&png)?;
        self.state
            .borrow_mut()
            .memos
            .temp_files_to_clean
            .push(path.clone());
        let draft = MemoDraft {
            kind: MemoKind::Image,
            title,
            image_path: Some(path.to_string_lossy().into_owned()),
            tags,
            dedup: true,
            ..Default::default()
        };
        self.send(Work::Memo(MemoCommand::Create {
            draft: Box::new(draft),
        }));
        Ok(())
    }

    fn cleanup_temp_memo_files(&self) {
        let files: Vec<PathBuf> = {
            let mut st = self.state.borrow_mut();
            if st.memos.editing {
                return;
            }
            std::mem::take(&mut st.memos.temp_files_to_clean)
        };
        for path in files {
            let _ = fs::remove_file(path);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MemoBackupAction {
    Import,
    ExportZip,
    ExportJson,
}

fn format_sync_status(status: &MemoStatus, locale: Locale) -> String {
    if !status.sync_configured {
        return if matches!(locale, Locale::ZhCn) {
            format!("本机存储 · 共 {} 条", status.item_count)
        } else {
            format!("Local storage · {} memo(s)", status.item_count)
        };
    }
    if status.syncing {
        return if matches!(locale, Locale::ZhCn) {
            "正在与 GitHub 同步…".into()
        } else {
            "Syncing with GitHub…".into()
        };
    }
    if let Some(err) = &status.last_sync_error {
        return if matches!(locale, Locale::ZhCn) {
            format!("同步失败：{err}")
        } else {
            format!("Sync failed: {err}")
        };
    }
    if status.pending_push {
        return if matches!(locale, Locale::ZhCn) {
            format!("GitHub 同步 · 待推送（共 {} 条）", status.item_count)
        } else {
            format!("GitHub sync · Pending push ({} memo(s))", status.item_count)
        };
    }
    if let Some(ts) = status.last_sync_at {
        let age = unix_now().saturating_sub(ts);
        let ago = if age < 60 {
            if matches!(locale, Locale::ZhCn) {
                "刚刚".into()
            } else {
                "just now".into()
            }
        } else if age < 3600 {
            let mins = age / 60;
            if matches!(locale, Locale::ZhCn) {
                format!("{mins} 分钟前")
            } else {
                format!("{mins}m ago")
            }
        } else {
            let hours = age / 3600;
            if matches!(locale, Locale::ZhCn) {
                format!("{hours} 小时前")
            } else {
                format!("{hours}h ago")
            }
        };
        return if matches!(locale, Locale::ZhCn) {
            format!("GitHub 已同步（{ago}）· 共 {} 条", status.item_count)
        } else {
            format!("GitHub synced ({ago}) · {} memo(s)", status.item_count)
        };
    }
    if matches!(locale, Locale::ZhCn) {
        format!("GitHub 同步已配置 · 共 {} 条", status.item_count)
    } else {
        format!("GitHub sync configured · {} memo(s)", status.item_count)
    }
}

#[allow(dead_code)]
fn _keep_path_import(_: &Path) {}
