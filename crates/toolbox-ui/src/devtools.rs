//! Controller logic for the independent Developer Tools (`DevToolsWindow`) surface.

use crate::{
    CodeToken, Controller, DevCodeLine, DevDiffLineRow, DevKvRow, DevRegexMatchRow, DevToolRow,
    DevToolShortcutRow, with_controller,
};
use slint::{
    Color, ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString,
    Timer, VecModel, winit_030::WinitWindowAccessor,
};
use std::{collections::HashSet, rc::Rc, time::Duration};
use toolbox_core::UiPage;
use toolbox_devtools::{
    ToolId, codec, color, crypto_hash, detect, diff, fold, generator, json_tool, jwt, network,
    qrcode_tool, radix, regex_tool, text_tool, time_tool,
};
use toolbox_i18n::{Locale, messages};
use toolbox_memos::{TokenKind, highlight_code};

pub(crate) const DEVTOOLS_TOOL_SHORTCUT_TARGET_BASE: i32 = 100;
const MAX_AUTO_PASTE_BYTES: usize = 1024 * 1024;
const MAX_HIGHLIGHT_LINES: usize = 800;

pub(crate) fn devtools_tool_target_index(target: i32) -> Option<usize> {
    if target >= DEVTOOLS_TOOL_SHORTCUT_TARGET_BASE {
        let index = (target - DEVTOOLS_TOOL_SHORTCUT_TARGET_BASE) as usize;
        if index < ToolId::ALL.len() {
            return Some(index);
        }
    }
    None
}

#[derive(Default)]
pub(crate) struct CodePanelState {
    pub text: String,
    pub lang: Option<&'static str>,
    pub regions: Vec<fold::FoldRegion>,
    pub collapsed: HashSet<usize>,
}

impl CodePanelState {
    fn set(&mut self, text: String, lang: Option<&'static str>) {
        if self.text == text && self.lang == lang {
            return;
        }
        self.regions = fold::find_fold_regions(&text, lang);
        self.collapsed.clear();
        self.text = text;
        self.lang = lang;
    }

    fn clear(&mut self) {
        self.text.clear();
        self.lang = None;
        self.regions.clear();
        self.collapsed.clear();
    }
}

#[derive(Default)]
pub(crate) struct DevToolsState {
    pub visible: bool,
    pub detected_payload: Option<(ToolId, String)>,
    pub last_qr: Option<qrcode_tool::QrImage>,
    pub last_unified_diff: String,
    pub last_gen_values: Vec<String>,
    pub json_panel: CodePanelState,
    pub codec_panel: CodePanelState,
    pub jwt_header_panel: CodePanelState,
    pub jwt_payload_panel: CodePanelState,
}

impl Controller {
    pub(crate) fn bind_devtools_window(&self) {
        let win = self.devtools_window();
        win.window().on_close_requested(|| {
            with_controller(Controller::close_devtools_explicit);
            slint::CloseRequestResponse::KeepWindowShown
        });
        win.on_close_requested(|| with_controller(Controller::close_devtools_explicit));
        win.on_search_changed(|query| {
            with_controller(|c| c.refresh_devtools_catalog(query.as_str()));
        });
        win.on_select_tool(|id| {
            with_controller(|c| {
                if let Some(tool) = ToolId::parse(id.as_str()) {
                    c.select_devtools_tool(tool);
                }
            });
        });
        win.on_accept_detected(|| with_controller(Controller::accept_detected_clipboard));
        win.on_dismiss_detected(|| {
            with_controller(|c| {
                c.state.borrow_mut().devtools.detected_payload = None;
                c.devtools_window().set_detect_visible(false);
            });
        });
        win.on_copy_text(|text| with_controller(|c| c.devtools_copy_text(text.as_str())));
        win.on_copy_code_line(|panel, line_idx| {
            with_controller(|c| c.devtools_copy_code_line(panel, line_idx));
        });
        win.on_toggle_code_fold(|panel, line_idx| {
            with_controller(|c| c.devtools_toggle_code_fold(panel, line_idx));
        });
        win.on_toggle_code_fold_all(|panel| {
            with_controller(|c| c.devtools_toggle_code_fold_all(panel));
        });
        win.on_paste_clipboard(|| with_controller(Controller::devtools_paste_clipboard));
        win.on_clear_active(|| with_controller(Controller::devtools_clear_active));
        win.on_open_settings(|| with_controller(Controller::open_devtools_settings));
        win.on_json_input_changed(|| with_controller(Controller::devtools_json_input_changed));
        win.on_json_action(|action| with_controller(|c| c.devtools_json_action(action)));
        win.on_codec_action(|action| with_controller(|c| c.devtools_codec_action(action)));
        win.on_hash_changed(|| with_controller(Controller::devtools_eval_hash));
        win.on_jwt_changed(|| with_controller(Controller::devtools_eval_jwt));
        win.on_time_changed(|| with_controller(Controller::devtools_eval_time));
        win.on_time_use_now(|| with_controller(Controller::devtools_time_use_now));
        win.on_regex_changed(|| with_controller(Controller::devtools_eval_regex));
        win.on_diff_changed(|| with_controller(Controller::devtools_eval_diff));
        win.on_diff_copy_unified(|| {
            with_controller(|c| {
                let unified = c.state.borrow().devtools.last_unified_diff.clone();
                c.devtools_copy_text(&unified);
            });
        });
        win.on_gen_run(|| with_controller(Controller::devtools_eval_generator));
        win.on_gen_copy_all(|| {
            with_controller(|c| {
                let joined = c.state.borrow().devtools.last_gen_values.join("\n");
                c.devtools_copy_text(&joined);
            });
        });
        win.on_text_changed(|| with_controller(Controller::devtools_eval_text));
        win.on_text_line_op(|op| with_controller(|c| c.devtools_text_line_op(op)));
        win.on_radix_changed(|| with_controller(Controller::devtools_eval_radix));
        win.on_net_changed(|| with_controller(Controller::devtools_eval_network));
        win.on_color_changed(|| with_controller(Controller::devtools_eval_color));
        win.on_qr_changed(|| with_controller(Controller::devtools_eval_qr));
        win.on_qr_copy_png(|| with_controller(Controller::devtools_qr_copy_png));
        win.on_qr_save_png(|| with_controller(Controller::devtools_qr_save_png));

        self.refresh_devtools_catalog("");
        self.select_devtools_tool(ToolId::Json);
    }

    pub(crate) fn show_devtools(&self) -> Result<(), String> {
        self.show_devtools_inner(None, false)
    }

    pub(crate) fn open_devtools_settings(&self) {
        if let Err(err) = self.show_manager_page(UiPage::DevTools, false) {
            self.error(err);
            return;
        }
        self.ui().invoke_focus_settings_problem(13);
    }

    pub(crate) fn show_devtools_tool(
        &self,
        tool: ToolId,
        paste_clipboard: bool,
    ) -> Result<(), String> {
        self.show_devtools_inner(Some(tool), paste_clipboard)
    }

    fn show_devtools_inner(
        &self,
        explicit_tool: Option<ToolId>,
        paste_clipboard: bool,
    ) -> Result<(), String> {
        let win = self.devtools_window();
        self.idle_timer.stop();
        let was_visible = {
            let mut state = self.state.borrow_mut();
            let prev = state.devtools.visible;
            state.devtools.visible = true;
            state.release_requested = false;
            prev
        };

        self.refresh_devtools_catalog(win.get_tool_query().as_str());
        if let Some(tool) = explicit_tool {
            self.select_devtools_tool(tool);
        }
        self.devtools_refresh_clock();
        if explicit_tool.is_none() && self.state.borrow().config.devtools.auto_detect_clipboard {
            self.devtools_probe_clipboard();
        } else {
            win.set_detect_visible(false);
            self.state.borrow_mut().devtools.detected_payload = None;
            if paste_clipboard && let Some(tool) = explicit_tool {
                self.devtools_auto_paste_clipboard(tool);
            }
        }

        if win
            .window()
            .with_winit_window(|w| w.is_minimized().unwrap_or(false))
            .unwrap_or(false)
        {
            win.window().set_minimized(false);
        }
        if let Err(error) = win.show() {
            self.state.borrow_mut().devtools.visible = was_visible;
            self.schedule_unload();
            return Err(error.to_string());
        }
        self.apply_native_theme();
        Timer::single_shot(Duration::ZERO, move || {
            with_controller(|controller| {
                if !controller.state.borrow().devtools.visible {
                    return;
                }
                let win = controller.devtools_window();
                win.window().request_redraw();
                win.window().with_winit_window(|w| w.focus_window());
            });
        });
        win.window().with_winit_window(|w| w.focus_window());
        Ok(())
    }

    pub(crate) fn close_devtools_explicit(&self) {
        let last_surface = {
            let mut state = self.state.borrow_mut();
            state.devtools.visible = false;
            let last = !state.visible
                && !state.launcher_visible
                && !state.emoji.visible
                && !state.memos.panel_visible
                && state.pins.pins.is_empty();
            if last {
                state.release_requested = true;
            }
            last
        };
        let _ = self.devtools_window().hide();
        let _ = last_surface;
        self.schedule_unload();
    }

    pub(crate) fn refresh_devtools_locale(&self) {
        let query = self.devtools_window().get_tool_query();
        self.refresh_devtools_catalog(query.as_str());
        let current = ToolId::parse(self.devtools_window().get_active_tool().as_str())
            .unwrap_or(ToolId::Json);
        self.sync_active_tool_header(current);
        for panel in 0..=3 {
            self.render_code_panel(panel);
        }
    }

    fn is_zh(&self) -> bool {
        self.locale() == Locale::ZhCn
    }

    fn refresh_devtools_catalog(&self, query: &str) {
        let items = build_devtools_rows(query, self.is_zh());
        self.devtools_window()
            .set_tools(ModelRc::from(Rc::new(VecModel::from(items))));
    }

    fn sync_active_tool_header(&self, tool: ToolId) {
        let zh = self.is_zh();
        let spec = toolbox_devtools::tool_spec(tool);
        let hotkey = {
            let state = self.state.borrow();
            if state.config.devtools.enabled {
                state
                    .config
                    .devtools
                    .tool_hotkeys
                    .get(tool.as_str())
                    .cloned()
                    .unwrap_or_default()
            } else {
                String::new()
            }
        };
        let win = self.devtools_window();
        win.set_active_tool(tool.as_str().into());
        win.set_active_title(if zh { spec.name_zh } else { spec.name_en }.into());
        win.set_active_subtitle(
            if zh {
                spec.subtitle_zh
            } else {
                spec.subtitle_en
            }
            .into(),
        );
        win.set_active_hotkey(hotkey.into());
    }

    pub(crate) fn devtools_tool_hotkey_edited(&self, tool_id: &str, value: &str) {
        let Some(canonical) = toolbox_core::canonical_devtools_tool_id(tool_id) else {
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            if value.is_empty() {
                state.devtools_tool_hotkeys_draft.remove(canonical);
            } else {
                state
                    .devtools_tool_hotkeys_draft
                    .insert(canonical.to_owned(), value.to_owned());
            }
        }
        self.settings_changed();
    }

    pub(crate) fn set_devtools_tool_hotkey_from_recorder(&self, index: usize, shortcut: String) {
        let Some(&tool) = ToolId::ALL.get(index) else {
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            if shortcut.is_empty() {
                state.devtools_tool_hotkeys_draft.remove(tool.as_str());
            } else {
                state
                    .devtools_tool_hotkeys_draft
                    .insert(tool.as_str().to_owned(), shortcut);
            }
        }
        self.settings_changed();
    }

    pub(crate) fn set_devtools_tool_hotkey_error(&self, index: usize, error: SharedString) {
        if let Some(mut row) = self.devtools_tool_shortcuts_model.row_data(index) {
            row.error = error;
            self.devtools_tool_shortcuts_model.set_row_data(index, row);
        }
    }

    pub(crate) fn sync_devtools_tool_shortcuts_ui(&self, errors: &[String]) {
        let zh = self.is_zh();
        let draft = self.state.borrow().devtools_tool_hotkeys_draft.clone();
        let mut bound_parts = Vec::new();
        for (idx, &tool) in ToolId::ALL.iter().enumerate() {
            let spec = toolbox_devtools::tool_spec(tool);
            let name = if zh { spec.name_zh } else { spec.name_en };
            let subtitle = if zh {
                spec.subtitle_zh
            } else {
                spec.subtitle_en
            };
            let hotkey = draft.get(tool.as_str()).cloned().unwrap_or_default();
            if !hotkey.trim().is_empty() {
                bound_parts.push(format!("{name}: {}", hotkey.trim()));
            }
            let error = errors.get(idx).cloned().unwrap_or_default();
            let row = DevToolShortcutRow {
                id: tool.as_str().into(),
                name: name.into(),
                subtitle: subtitle.into(),
                hotkey: hotkey.into(),
                error: error.into(),
                target: DEVTOOLS_TOOL_SHORTCUT_TARGET_BASE + idx as i32,
            };
            if idx < self.devtools_tool_shortcuts_model.row_count() {
                if self.devtools_tool_shortcuts_model.row_data(idx) != Some(row.clone()) {
                    self.devtools_tool_shortcuts_model.set_row_data(idx, row);
                }
            } else {
                self.devtools_tool_shortcuts_model.push(row);
            }
        }
        let ui = self.ui();
        ui.set_devtools_tool_hotkeys_count(bound_parts.len() as i32);
        let summary = if bound_parts.is_empty() {
            if zh {
                "尚未绑定单项工具快捷键。可为任意工具（如 JSON）绑定热键，按下即打开并自动粘贴剪贴板。".to_owned()
            } else {
                "No per-tool shortcuts bound yet. Bind a shortcut to open any tool directly and auto-paste clipboard text.".to_owned()
            }
        } else {
            bound_parts.join(" · ")
        };
        ui.set_devtools_tool_hotkeys_summary(summary.into());
        let current = ToolId::parse(self.devtools_window().get_active_tool().as_str())
            .unwrap_or(ToolId::Json);
        self.sync_active_tool_header(current);
    }

    fn select_devtools_tool(&self, tool: ToolId) {
        self.sync_active_tool_header(tool);
        self.clear_devtools_status();
        match tool {
            ToolId::Hash => self.devtools_eval_hash(),
            ToolId::Jwt => self.devtools_eval_jwt(),
            ToolId::Time => {
                self.devtools_refresh_clock();
                self.devtools_eval_time();
            }
            ToolId::Regex => self.devtools_eval_regex(),
            ToolId::Diff => self.devtools_eval_diff(),
            ToolId::Generator => {
                if self.state.borrow().devtools.last_gen_values.is_empty() {
                    self.devtools_eval_generator();
                }
            }
            ToolId::Text => self.devtools_eval_text(),
            ToolId::Radix => self.devtools_eval_radix(),
            ToolId::Network => self.devtools_eval_network(),
            ToolId::Color => self.devtools_eval_color(),
            ToolId::QrCode => self.devtools_eval_qr(),
            ToolId::Json | ToolId::Codec => {}
        }
    }

    fn set_devtools_status(&self, msg: impl Into<SharedString>, is_error: bool) {
        let win = self.devtools_window();
        win.set_status_message(msg.into());
        win.set_status_is_error(is_error);
    }

    fn clear_devtools_status(&self) {
        let win = self.devtools_window();
        win.set_status_message(SharedString::default());
        win.set_status_is_error(false);
    }

    fn devtools_probe_clipboard(&self) {
        let Some(text) = read_clipboard_text() else {
            return;
        };
        let Some(hit) = detect::detect_clipboard(&text) else {
            self.devtools_window().set_detect_visible(false);
            self.state.borrow_mut().devtools.detected_payload = None;
            return;
        };
        let zh = self.is_zh();
        let spec = toolbox_devtools::tool_spec(hit.tool);
        let win = self.devtools_window();
        win.set_detect_reason(if zh { hit.reason_zh } else { hit.reason_en }.into());
        win.set_detect_preview(hit.preview.into());
        win.set_detect_target_name(if zh { spec.name_zh } else { spec.name_en }.into());
        win.set_detect_visible(true);
        self.state.borrow_mut().devtools.detected_payload = Some((hit.tool, text));
    }

    fn accept_detected_clipboard(&self) {
        let payload = self.state.borrow_mut().devtools.detected_payload.take();
        let win = self.devtools_window();
        win.set_detect_visible(false);
        let Some((tool, text)) = payload else {
            return;
        };
        self.apply_input_to_tool(tool, &text);
    }

    fn apply_input_to_tool(&self, tool: ToolId, text: &str) {
        let win = self.devtools_window();
        self.sync_active_tool_header(tool);
        self.clear_devtools_status();
        match tool {
            ToolId::Json => {
                win.set_json_input(text.into());
                self.clear_json_output();
                win.set_json_active_op(0);
                self.devtools_json_action(0);
            }
            ToolId::Codec => {
                win.set_codec_input(text.into());
                if text.trim().starts_with("http://") || text.trim().starts_with("https://") {
                    win.set_codec_kind(2);
                    self.devtools_codec_action(2);
                } else {
                    win.set_codec_kind(0);
                    self.devtools_codec_action(1);
                }
            }
            ToolId::Hash => {
                win.set_hash_input(text.into());
                self.devtools_eval_hash();
            }
            ToolId::Jwt => {
                win.set_jwt_input(text.into());
                self.devtools_eval_jwt();
            }
            ToolId::Time => {
                win.set_time_input(text.trim().into());
                self.devtools_eval_time();
            }
            ToolId::Regex => {
                win.set_regex_input(text.into());
                self.devtools_eval_regex();
            }
            ToolId::Diff => {
                win.set_diff_left(text.into());
                self.devtools_eval_diff();
            }
            ToolId::Generator => {
                self.devtools_eval_generator();
            }
            ToolId::Text => {
                win.set_text_input(text.into());
                self.devtools_eval_text();
            }
            ToolId::Radix => {
                win.set_radix_input(text.trim().into());
                self.devtools_eval_radix();
            }
            ToolId::Network => {
                win.set_net_input(text.trim().into());
                self.devtools_eval_network();
            }
            ToolId::Color => {
                win.set_color_input(text.trim().into());
                self.devtools_eval_color();
            }
            ToolId::QrCode => {
                win.set_qr_input(text.into());
                self.devtools_eval_qr();
            }
        }
    }

    fn devtools_auto_paste_clipboard(&self, tool: ToolId) {
        let Some(text) = read_clipboard_text() else {
            return;
        };
        if text.trim().is_empty() || text.len() > MAX_AUTO_PASTE_BYTES {
            return;
        }
        self.apply_input_to_tool(tool, &text);
    }

    fn devtools_paste_clipboard(&self) {
        let Some(text) = read_clipboard_text() else {
            self.set_devtools_status("Clipboard has no text", true);
            return;
        };
        let tool = ToolId::parse(self.devtools_window().get_active_tool().as_str())
            .unwrap_or(ToolId::Json);
        self.apply_input_to_tool(tool, &text);
    }

    fn devtools_copy_text(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        match toolbox_screenshot::copy_text_to_clipboard(text) {
            Ok(()) => {
                let msg = messages::devtools_copied().render(self.locale());
                self.set_devtools_status(msg, false);
            }
            Err(err) => self.set_devtools_status(format!("Copy failed: {err}"), true),
        }
    }

    fn devtools_copy_code_line(&self, panel: i32, line_idx: i32) {
        if line_idx < 0 {
            return;
        }
        let copied = {
            let state = self.state.borrow();
            let panel_state = match panel {
                0 => &state.devtools.json_panel,
                1 => &state.devtools.codec_panel,
                2 => &state.devtools.jwt_header_panel,
                3 => &state.devtools.jwt_payload_panel,
                _ => return,
            };
            fold::copy_text_for_line(
                &panel_state.text,
                &panel_state.regions,
                &panel_state.collapsed,
                line_idx as usize,
            )
        };
        if let Some(text) = copied {
            self.devtools_copy_text(&text);
        }
    }

    fn devtools_toggle_code_fold(&self, panel: i32, line_idx: i32) {
        if line_idx < 0 {
            return;
        }
        let target = line_idx as usize;
        {
            let mut state = self.state.borrow_mut();
            let panel_state = match panel {
                0 => &mut state.devtools.json_panel,
                1 => &mut state.devtools.codec_panel,
                2 => &mut state.devtools.jwt_header_panel,
                3 => &mut state.devtools.jwt_payload_panel,
                _ => return,
            };
            if !panel_state.regions.iter().any(|r| r.start_line == target) {
                return;
            }
            if !panel_state.collapsed.remove(&target) {
                panel_state.collapsed.insert(target);
            }
        }
        self.render_code_panel(panel);
    }

    fn devtools_toggle_code_fold_all(&self, panel: i32) {
        {
            let mut state = self.state.borrow_mut();
            let panel_state = match panel {
                0 => &mut state.devtools.json_panel,
                1 => &mut state.devtools.codec_panel,
                2 => &mut state.devtools.jwt_header_panel,
                3 => &mut state.devtools.jwt_payload_panel,
                _ => return,
            };
            if panel_state.regions.is_empty() {
                return;
            }
            if !panel_state.collapsed.is_empty() {
                panel_state.collapsed.clear();
            } else {
                panel_state.collapsed = fold::collapse_all_targets(&panel_state.regions);
            }
        }
        self.render_code_panel(panel);
    }

    fn render_code_panel(&self, panel: i32) {
        let zh = self.is_zh();
        let (lines, has_folds, any_folded, truncated) = {
            let state = self.state.borrow();
            let panel_state = match panel {
                0 => &state.devtools.json_panel,
                1 => &state.devtools.codec_panel,
                2 => &state.devtools.jwt_header_panel,
                3 => &state.devtools.jwt_payload_panel,
                _ => return,
            };
            let (lines, truncated) = build_foldable_code_lines(panel_state, zh);
            (
                lines,
                !panel_state.regions.is_empty(),
                !panel_state.collapsed.is_empty(),
                truncated,
            )
        };
        let win = self.devtools_window();
        match panel {
            0 => {
                win.set_json_output_lines(lines);
                win.set_json_output_has_folds(has_folds);
                win.set_json_output_any_folded(any_folded);
                win.set_json_output_truncated(truncated.into());
            }
            1 => {
                win.set_codec_output_lines(lines);
                win.set_codec_output_has_folds(has_folds);
                win.set_codec_output_any_folded(any_folded);
                win.set_codec_output_truncated(truncated.into());
            }
            2 => {
                win.set_jwt_header_lines(lines);
                win.set_jwt_header_has_folds(has_folds);
                win.set_jwt_header_any_folded(any_folded);
            }
            3 => {
                win.set_jwt_payload_lines(lines);
                win.set_jwt_payload_has_folds(has_folds);
                win.set_jwt_payload_any_folded(any_folded);
            }
            _ => {}
        }
    }

    fn clear_json_output(&self) {
        self.state.borrow_mut().devtools.json_panel.clear();
        let win = self.devtools_window();
        win.set_json_output("".into());
        win.set_json_output_lines(empty_code_lines());
        win.set_json_output_lang("".into());
        win.set_json_output_has_folds(false);
        win.set_json_output_any_folded(false);
        win.set_json_output_truncated("".into());
        win.set_json_stats("".into());
    }

    fn clear_codec_output(&self) {
        self.state.borrow_mut().devtools.codec_panel.clear();
        let win = self.devtools_window();
        win.set_codec_output("".into());
        win.set_codec_output_lines(empty_code_lines());
        win.set_codec_output_lang("".into());
        win.set_codec_output_has_folds(false);
        win.set_codec_output_any_folded(false);
        win.set_codec_output_truncated("".into());
    }

    fn devtools_clear_active(&self) {
        let win = self.devtools_window();
        let tool = ToolId::parse(win.get_active_tool().as_str()).unwrap_or(ToolId::Json);
        self.clear_devtools_status();
        match tool {
            ToolId::Json => {
                win.set_json_input("".into());
                self.clear_json_output();
            }
            ToolId::Codec => {
                win.set_codec_input("".into());
                self.clear_codec_output();
                win.set_codec_url_rows(kv_model(Vec::new()));
            }
            ToolId::Hash => {
                win.set_hash_input("".into());
                win.set_hash_hmac_key("".into());
                self.devtools_eval_hash();
            }
            ToolId::Jwt => {
                win.set_jwt_input("".into());
                self.devtools_eval_jwt();
            }
            ToolId::Time => {
                win.set_time_input("".into());
                self.devtools_eval_time();
            }
            ToolId::Regex => {
                win.set_regex_pattern("".into());
                win.set_regex_replacement("".into());
                win.set_regex_input("".into());
                self.devtools_eval_regex();
            }
            ToolId::Diff => {
                win.set_diff_left("".into());
                win.set_diff_right("".into());
                self.devtools_eval_diff();
            }
            ToolId::Generator => {
                self.state.borrow_mut().devtools.last_gen_values.clear();
                win.set_gen_rows(kv_model(Vec::new()));
            }
            ToolId::Text => {
                win.set_text_input("".into());
                self.devtools_eval_text();
            }
            ToolId::Radix => {
                win.set_radix_input("".into());
                self.devtools_eval_radix();
            }
            ToolId::Network => {
                win.set_net_input("".into());
                self.devtools_eval_network();
            }
            ToolId::Color => {
                win.set_color_input("".into());
                self.devtools_eval_color();
            }
            ToolId::QrCode => {
                win.set_qr_input("".into());
                self.devtools_eval_qr();
            }
        }
    }

    fn devtools_json_input_changed(&self) {
        let win = self.devtools_window();
        let input = win.get_json_input();
        if input.trim().is_empty() {
            self.clear_json_output();
            self.clear_devtools_status();
            return;
        }
        let op = match win.get_json_active_op() {
            1 => json_tool::JsonAction::Format4,
            2 => json_tool::JsonAction::Minify,
            3 => json_tool::JsonAction::SortKeys,
            _ => json_tool::JsonAction::Format2,
        };
        if let Ok(res) = json_tool::run(input.as_str(), op) {
            self.set_json_highlighted_output(&res, Some("json"), "JSON");
            self.clear_devtools_status();
        }
    }

    fn set_json_highlighted_output(
        &self,
        res: &json_tool::JsonResult,
        lang: Option<&'static str>,
        badge: &str,
    ) {
        self.state
            .borrow_mut()
            .devtools
            .json_panel
            .set(res.output.clone(), lang);
        let win = self.devtools_window();
        win.set_json_output(res.output.clone().into());
        win.set_json_output_lang(badge.into());
        win.set_json_stats(
            format!(
                "{} lines · {} chars · {} bytes",
                res.lines, res.chars, res.bytes
            )
            .into(),
        );
        self.render_code_panel(0);
    }

    fn devtools_json_action(&self, action: i32) {
        let win = self.devtools_window();
        if action == 8 {
            let output = win.get_json_output();
            if !output.is_empty() {
                win.set_json_input(output);
                self.clear_json_output();
                self.clear_devtools_status();
            }
            return;
        }
        let (op, lang, badge) = match action {
            0 => (json_tool::JsonAction::Format2, Some("json"), "JSON"),
            1 => (json_tool::JsonAction::Format4, Some("json"), "JSON"),
            2 => (json_tool::JsonAction::Minify, Some("json"), "JSON"),
            3 => (json_tool::JsonAction::SortKeys, Some("json"), "JSON"),
            4 => (json_tool::JsonAction::Escape, Some("json"), "STRING"),
            5 => (json_tool::JsonAction::Unescape, None, "TEXT"),
            6 => (json_tool::JsonAction::JsonToToml, Some("toml"), "TOML"),
            7 => (json_tool::JsonAction::TomlToJson, Some("json"), "JSON"),
            _ => return,
        };
        let input = win.get_json_input();
        if input.trim().is_empty() {
            self.clear_json_output();
            self.clear_devtools_status();
            return;
        }
        match json_tool::run(input.as_str(), op) {
            Ok(res) => {
                let (effective_lang, effective_badge) = if action == 5 {
                    detect_code_language(&res.output)
                } else {
                    (lang, badge)
                };
                self.set_json_highlighted_output(&res, effective_lang, effective_badge);
                self.clear_devtools_status();
            }
            Err(err) => self.set_devtools_status(err, true),
        }
    }

    fn set_codec_highlighted_output(&self, text: &str) {
        let (lang, badge) = detect_code_language(text);
        self.state
            .borrow_mut()
            .devtools
            .codec_panel
            .set(text.to_owned(), lang);
        let win = self.devtools_window();
        win.set_codec_output(text.into());
        win.set_codec_output_lang(badge.into());
        self.render_code_panel(1);
    }

    fn devtools_codec_action(&self, action: i32) {
        let win = self.devtools_window();
        if action == 3 {
            let output = win.get_codec_output();
            if !output.is_empty() {
                win.set_codec_input(output);
                self.clear_codec_output();
                self.clear_devtools_status();
            }
            return;
        }
        let input = win.get_codec_input();
        if action == 2 {
            match codec::parse_url(input.as_str()) {
                Ok(parsed) => {
                    let mut rows = vec![
                        ("Scheme".into(), parsed.scheme),
                        ("Host".into(), parsed.host),
                    ];
                    if !parsed.port.is_empty() {
                        rows.push(("Port".into(), parsed.port));
                    }
                    rows.push(("Path".into(), parsed.path));
                    if !parsed.fragment.is_empty() {
                        rows.push(("Fragment".into(), parsed.fragment));
                    }
                    for (k, v) in parsed.query_params {
                        rows.push((format!("?{k}"), v));
                    }
                    win.set_codec_url_rows(kv_model(rows));
                    if let Ok(decoded) = codec::decode(input.as_str(), codec::CodecKind::Url) {
                        self.set_codec_highlighted_output(&decoded);
                    }
                    self.clear_devtools_status();
                }
                Err(err) => {
                    win.set_codec_url_rows(kv_model(Vec::new()));
                    self.set_devtools_status(err, true);
                }
            }
            return;
        }
        win.set_codec_url_rows(kv_model(Vec::new()));
        let kind = match win.get_codec_kind() {
            0 => codec::CodecKind::Base64,
            1 => codec::CodecKind::Base64Url,
            2 => codec::CodecKind::Url,
            3 => codec::CodecKind::Unicode,
            4 => codec::CodecKind::Html,
            5 => codec::CodecKind::Hex,
            6 => codec::CodecKind::GzipBase64,
            _ => codec::CodecKind::Base64,
        };
        let res = if action == 0 {
            codec::encode(input.as_str(), kind)
        } else {
            codec::decode(input.as_str(), kind)
        };
        match res {
            Ok(out) => {
                self.set_codec_highlighted_output(&out);
                self.clear_devtools_status();
            }
            Err(err) => self.set_devtools_status(err, true),
        }
    }

    fn devtools_eval_hash(&self) {
        let win = self.devtools_window();
        let rows: Vec<(String, String)> = crypto_hash::compute_hashes(
            win.get_hash_input().as_str(),
            win.get_hash_hmac_key().as_str(),
            win.get_hash_uppercase(),
        )
        .into_iter()
        .map(|row| (row.algorithm.into(), row.value))
        .collect();
        win.set_hash_rows(kv_model(rows));
    }

    fn devtools_eval_jwt(&self) {
        let win = self.devtools_window();
        let input = win.get_jwt_input();
        if input.trim().is_empty() {
            {
                let mut state = self.state.borrow_mut();
                state.devtools.jwt_header_panel.clear();
                state.devtools.jwt_payload_panel.clear();
            }
            win.set_jwt_algorithm("".into());
            win.set_jwt_status_kind(0);
            win.set_jwt_status_label("".into());
            win.set_jwt_header("".into());
            win.set_jwt_header_lines(empty_code_lines());
            win.set_jwt_header_has_folds(false);
            win.set_jwt_header_any_folded(false);
            win.set_jwt_payload("".into());
            win.set_jwt_payload_lines(empty_code_lines());
            win.set_jwt_payload_has_folds(false);
            win.set_jwt_payload_any_folded(false);
            win.set_jwt_claims(kv_model(Vec::new()));
            self.clear_devtools_status();
            return;
        }
        match jwt::inspect_jwt(input.as_str()) {
            Ok(info) => {
                win.set_jwt_algorithm(info.algorithm.into());
                let (kind, label) = match info.status {
                    jwt::JwtStatus::NoExpiry => (0, String::new()),
                    jwt::JwtStatus::Valid => {
                        (1, format!("Valid · expires in {}", info.status_detail))
                    }
                    jwt::JwtStatus::Expired => (2, format!("Expired {} ago", info.status_detail)),
                    jwt::JwtStatus::NotYetValid => {
                        (3, format!("Not valid for {}", info.status_detail))
                    }
                };
                win.set_jwt_status_kind(kind);
                win.set_jwt_status_label(label.into());
                {
                    let mut state = self.state.borrow_mut();
                    state
                        .devtools
                        .jwt_header_panel
                        .set(info.header_json.clone(), Some("json"));
                    state
                        .devtools
                        .jwt_payload_panel
                        .set(info.payload_json.clone(), Some("json"));
                }
                win.set_jwt_header(info.header_json.into());
                win.set_jwt_payload(info.payload_json.into());
                self.render_code_panel(2);
                self.render_code_panel(3);
                let claims = info
                    .claims
                    .into_iter()
                    .map(|c| (c.label, c.value))
                    .collect();
                win.set_jwt_claims(kv_model(claims));
                self.clear_devtools_status();
            }
            Err(err) => {
                {
                    let mut state = self.state.borrow_mut();
                    state.devtools.jwt_header_panel.clear();
                    state.devtools.jwt_payload_panel.clear();
                }
                win.set_jwt_algorithm("".into());
                win.set_jwt_status_kind(0);
                win.set_jwt_status_label("".into());
                win.set_jwt_header("".into());
                win.set_jwt_header_lines(empty_code_lines());
                win.set_jwt_header_has_folds(false);
                win.set_jwt_header_any_folded(false);
                win.set_jwt_payload("".into());
                win.set_jwt_payload_lines(empty_code_lines());
                win.set_jwt_payload_has_folds(false);
                win.set_jwt_payload_any_folded(false);
                win.set_jwt_claims(kv_model(Vec::new()));
                self.set_devtools_status(err, true);
            }
        }
    }

    fn devtools_refresh_clock(&self) {
        let now = time_tool::now_conversion();
        let win = self.devtools_window();
        win.set_time_now_seconds(now.unix_seconds.to_string().into());
        win.set_time_now_millis(now.unix_millis.to_string().into());
    }

    fn devtools_time_use_now(&self) {
        self.devtools_refresh_clock();
        let win = self.devtools_window();
        win.set_time_input(win.get_time_now_seconds());
        self.devtools_eval_time();
    }

    fn devtools_eval_time(&self) {
        self.devtools_refresh_clock();
        let win = self.devtools_window();
        match time_tool::parse_timestamp(win.get_time_input().as_str()) {
            Ok(res) => {
                let rows = vec![
                    ("Unix (s)".into(), res.unix_seconds.to_string()),
                    ("Unix (ms)".into(), res.unix_millis.to_string()),
                    ("Unix (µs)".into(), res.unix_micros.to_string()),
                    ("Unix (ns)".into(), res.unix_nanos.to_string()),
                    ("Local".into(), res.local_formatted),
                    ("Local ISO-8601".into(), res.local_iso),
                    ("UTC ISO-8601".into(), res.utc_iso),
                    ("RFC 2822".into(), res.rfc2822),
                    ("Relative".into(), res.relative),
                ];
                win.set_time_rows(kv_model(rows));
                self.clear_devtools_status();
            }
            Err(err) => {
                win.set_time_rows(kv_model(Vec::new()));
                self.set_devtools_status(err, true);
            }
        }
    }

    fn devtools_eval_regex(&self) {
        let win = self.devtools_window();
        let flags = regex_tool::RegexFlags {
            case_insensitive: win.get_regex_flag_i(),
            multi_line: win.get_regex_flag_m(),
            dot_matches_new_line: win.get_regex_flag_s(),
            global: win.get_regex_flag_g(),
        };
        match regex_tool::evaluate(
            win.get_regex_pattern().as_str(),
            win.get_regex_input().as_str(),
            win.get_regex_replacement().as_str(),
            flags,
        ) {
            Ok(out) => {
                win.set_regex_summary(format!("{} matches", out.matches.len()).into());
                let rows: Vec<DevRegexMatchRow> = out
                    .matches
                    .into_iter()
                    .map(|m| DevRegexMatchRow {
                        header: format!("#{} [{}..{}]", m.index, m.start, m.end).into(),
                        matched: m.matched.into(),
                        groups: m.groups.join("  |  ").into(),
                    })
                    .collect();
                win.set_regex_matches(ModelRc::from(Rc::new(VecModel::from(rows))));
                win.set_regex_replaced(out.replaced.into());
                self.clear_devtools_status();
            }
            Err(err) => {
                win.set_regex_summary("Invalid pattern".into());
                win.set_regex_matches(ModelRc::from(Rc::new(VecModel::from(Vec::new()))));
                self.set_devtools_status(err, true);
            }
        }
    }

    fn devtools_eval_diff(&self) {
        let win = self.devtools_window();
        let res = diff::compute_diff(
            win.get_diff_left().as_str(),
            win.get_diff_right().as_str(),
            win.get_diff_ignore_ws(),
        );
        win.set_diff_summary(
            format!(
                "+{} added · -{} removed · {} unchanged",
                res.added, res.removed, res.unchanged
            )
            .into(),
        );
        let rows: Vec<DevDiffLineRow> = res
            .lines
            .into_iter()
            .map(|line| {
                let (kind, prefix) = match line.kind {
                    diff::DiffKind::Equal => (0, " "),
                    diff::DiffKind::Insert => (1, "+"),
                    diff::DiffKind::Delete => (2, "-"),
                };
                DevDiffLineRow {
                    kind,
                    old_line: line
                        .old_line
                        .map(|n| n.to_string())
                        .unwrap_or_default()
                        .into(),
                    new_line: line
                        .new_line
                        .map(|n| n.to_string())
                        .unwrap_or_default()
                        .into(),
                    prefix: prefix.into(),
                    text: line.text.into(),
                }
            })
            .collect();
        win.set_diff_lines(ModelRc::from(Rc::new(VecModel::from(rows))));
        self.state.borrow_mut().devtools.last_unified_diff = res.unified;
    }

    fn devtools_eval_generator(&self) {
        let win = self.devtools_window();
        let kind = match win.get_gen_kind() {
            0 => generator::GeneratorKind::UuidV4,
            1 => generator::GeneratorKind::UuidV7,
            2 => generator::GeneratorKind::Password,
            3 => generator::GeneratorKind::HexToken,
            4 => generator::GeneratorKind::UrlSafeToken,
            _ => generator::GeneratorKind::UuidV4,
        };
        let opts = generator::GeneratorOptions {
            kind,
            count: win.get_gen_count().max(1) as usize,
            length: win.get_gen_length().max(4) as usize,
            uppercase: win.get_gen_upper(),
            lowercase: win.get_gen_lower(),
            digits: win.get_gen_digits(),
            symbols: win.get_gen_symbols(),
        };
        match generator::generate(opts) {
            Ok(values) => {
                let rows: Vec<(String, String)> = values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| (format!("#{}", i + 1), v.clone()))
                    .collect();
                win.set_gen_rows(kv_model(rows));
                self.state.borrow_mut().devtools.last_gen_values = values;
                self.clear_devtools_status();
            }
            Err(err) => self.set_devtools_status(err, true),
        }
    }

    fn devtools_eval_text(&self) {
        let win = self.devtools_window();
        let input = win.get_text_input();
        let st = text_tool::stats(input.as_str());
        win.set_text_stats(
            format!(
                "{} chars · {} words · {} lines · {} bytes",
                st.chars, st.words, st.lines, st.bytes
            )
            .into(),
        );
        let rows: Vec<(String, String)> = text_tool::case_variants(input.as_str())
            .into_iter()
            .map(|r| (r.label.into(), r.value))
            .collect();
        win.set_text_case_rows(kv_model(rows));
    }

    fn devtools_text_line_op(&self, op: i32) {
        let transform = match op {
            0 => text_tool::LineTransform::TrimLines,
            1 => text_tool::LineTransform::RemoveEmpty,
            2 => text_tool::LineTransform::Deduplicate,
            3 => text_tool::LineTransform::SortAsc,
            4 => text_tool::LineTransform::SortDesc,
            5 => text_tool::LineTransform::ReverseLines,
            6 => text_tool::LineTransform::JoinComma,
            7 => text_tool::LineTransform::JoinSpace,
            8 => text_tool::LineTransform::NumberLines,
            _ => return,
        };
        let win = self.devtools_window();
        let next = text_tool::transform_lines(win.get_text_input().as_str(), transform);
        win.set_text_input(next.into());
        self.devtools_eval_text();
    }

    fn devtools_eval_radix(&self) {
        let win = self.devtools_window();
        let input = win.get_radix_input();
        if input.trim().is_empty() {
            win.set_radix_rows(kv_model(Vec::new()));
            self.clear_devtools_status();
            return;
        }
        let base = win.get_radix_base().max(0) as u32;
        match radix::convert(input.as_str(), base) {
            Ok(res) => {
                let rows = vec![
                    ("Binary (4-bit)".into(), res.binary_grouped),
                    ("Binary".into(), res.binary),
                    ("Octal".into(), res.octal),
                    ("Decimal".into(), res.decimal),
                    ("Hex (lower)".into(), res.hex_lower),
                    ("Hex (UPPER)".into(), res.hex_upper),
                    ("Base36".into(), res.base36),
                    ("Bit length".into(), format!("{} bits", res.bit_length)),
                ];
                win.set_radix_rows(kv_model(rows));
                self.clear_devtools_status();
            }
            Err(err) => {
                win.set_radix_rows(kv_model(Vec::new()));
                self.set_devtools_status(err, true);
            }
        }
    }

    fn devtools_eval_network(&self) {
        let win = self.devtools_window();
        let input = win.get_net_input();
        if input.trim().is_empty() {
            win.set_net_rows(kv_model(Vec::new()));
            self.clear_devtools_status();
            return;
        }
        match network::calculate_subnet(input.as_str()) {
            Ok(rows) => {
                let kv = rows
                    .into_iter()
                    .map(|r| (r.label.into(), r.value))
                    .collect();
                win.set_net_rows(kv_model(kv));
                self.clear_devtools_status();
            }
            Err(err) => {
                win.set_net_rows(kv_model(Vec::new()));
                self.set_devtools_status(err, true);
            }
        }
    }

    fn devtools_eval_color(&self) {
        let win = self.devtools_window();
        let input = win.get_color_input();
        if input.trim().is_empty() {
            win.set_color_valid(false);
            win.set_color_rows(kv_model(Vec::new()));
            self.clear_devtools_status();
            return;
        }
        match color::parse_color(input.as_str()) {
            Ok(info) => {
                win.set_color_valid(true);
                win.set_color_preview(Color::from_argb_u8(info.a, info.r, info.g, info.b));
                win.set_color_contrast_white(info.contrast_white.clone().into());
                win.set_color_contrast_black(info.contrast_black.clone().into());
                let rows = vec![
                    ("HEX".into(), info.hex),
                    ("HEX8".into(), info.hex8),
                    ("RGB".into(), info.rgb),
                    ("HSL".into(), info.hsl),
                    ("OKLCH".into(), info.oklch),
                    ("Contrast / White".into(), info.contrast_white),
                    ("Contrast / Black".into(), info.contrast_black),
                ];
                win.set_color_rows(kv_model(rows));
                self.clear_devtools_status();
            }
            Err(err) => {
                win.set_color_valid(false);
                win.set_color_rows(kv_model(Vec::new()));
                self.set_devtools_status(err, true);
            }
        }
    }

    fn devtools_eval_qr(&self) {
        let win = self.devtools_window();
        let input = win.get_qr_input();
        if input.is_empty() {
            win.set_qr_has_image(false);
            win.set_qr_meta("".into());
            self.state.borrow_mut().devtools.last_qr = None;
            self.clear_devtools_status();
            return;
        }
        let ec = match win.get_qr_ec() {
            0 => qrcode_tool::QrEcLevel::Low,
            1 => qrcode_tool::QrEcLevel::Medium,
            2 => qrcode_tool::QrEcLevel::Quartile,
            3 => qrcode_tool::QrEcLevel::High,
            _ => qrcode_tool::QrEcLevel::Medium,
        };
        match qrcode_tool::generate_qr(input.as_str(), ec, 256) {
            Ok(qr) => {
                let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                    &qr.rgba, qr.width, qr.height,
                );
                win.set_qr_image(Image::from_rgba8(buf));
                win.set_qr_has_image(true);
                win.set_qr_meta(
                    format!(
                        "{}×{} modules · {}×{} px",
                        qr.modules, qr.modules, qr.width, qr.height
                    )
                    .into(),
                );
                self.state.borrow_mut().devtools.last_qr = Some(qr);
                self.clear_devtools_status();
            }
            Err(err) => {
                win.set_qr_has_image(false);
                win.set_qr_meta("".into());
                self.state.borrow_mut().devtools.last_qr = None;
                self.set_devtools_status(err, true);
            }
        }
    }

    fn devtools_qr_copy_png(&self) {
        let Some(qr) = self.state.borrow().devtools.last_qr.clone() else {
            return;
        };
        let Some(rgba) = image::RgbaImage::from_raw(qr.width, qr.height, qr.rgba) else {
            self.set_devtools_status("Copy PNG failed: invalid image buffer", true);
            return;
        };
        match toolbox_screenshot::copy_image_to_clipboard(&rgba) {
            Ok(()) => {
                let msg = messages::devtools_copied().render(self.locale());
                self.set_devtools_status(msg, false);
            }
            Err(err) => self.set_devtools_status(format!("Copy PNG failed: {err}"), true),
        }
    }

    fn devtools_qr_save_png(&self) {
        let Some(qr) = self.state.borrow().devtools.last_qr.clone() else {
            return;
        };
        let path = rfd::FileDialog::new()
            .set_file_name("qrcode.png")
            .add_filter("PNG Image", &["png"])
            .save_file();
        let Some(path) = path else {
            return;
        };
        let Some(img) = image::RgbaImage::from_raw(qr.width, qr.height, qr.rgba) else {
            self.set_devtools_status("Invalid QR image buffer", true);
            return;
        };
        match img.save(&path) {
            Ok(()) => {
                let msg =
                    messages::devtools_qr_saved(path.display().to_string()).render(self.locale());
                self.set_devtools_status(msg, false);
            }
            Err(err) => self.set_devtools_status(format!("Save PNG failed: {err}"), true),
        }
    }
}

fn empty_code_lines() -> ModelRc<DevCodeLine> {
    ModelRc::from(Rc::new(VecModel::<DevCodeLine>::default()))
}

fn detect_code_language(text: &str) -> (Option<&'static str>, &'static str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return (None, "");
    }
    if ((trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']')))
        && serde_json::from_str::<serde_json::Value>(trimmed).is_ok()
    {
        return (Some("json"), "JSON");
    }
    if trimmed.starts_with('<') && trimmed.ends_with('>') {
        return (Some("html"), "HTML");
    }
    (None, "TEXT")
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

fn build_foldable_code_lines(panel: &CodePanelState, zh: bool) -> (ModelRc<DevCodeLine>, String) {
    if panel.text.is_empty() {
        return (empty_code_lines(), String::new());
    }
    let raw_lines: Vec<&str> = panel.text.lines().collect();
    let total_lines = raw_lines.len();
    let (visible, truncated) = fold::compute_visible_lines(
        total_lines,
        &panel.regions,
        &panel.collapsed,
        MAX_HIGHLIGHT_LINES,
        zh,
    );
    let rows: Vec<DevCodeLine> = visible
        .into_iter()
        .map(|entry| {
            let line_text = raw_lines.get(entry.line_index).copied().unwrap_or_default();
            let highlighted = highlight_code(line_text, panel.lang, 1);
            let spans = highlighted
                .into_iter()
                .next()
                .map(|line| line.spans)
                .unwrap_or_default();
            let empty = spans.iter().all(|s| s.text.trim().is_empty());
            let tokens: Vec<CodeToken> = spans
                .into_iter()
                .map(|span| CodeToken {
                    text: span.text.into(),
                    kind: token_kind_code(span.kind),
                })
                .collect();
            DevCodeLine {
                index: entry.line_index as i32,
                empty,
                foldable: entry.foldable,
                folded: entry.folded,
                fold_summary: entry.fold_summary.into(),
                tokens: ModelRc::from(Rc::new(VecModel::from(tokens))),
            }
        })
        .collect();
    let note = if truncated {
        if zh {
            format!(
                "已渲染前 {} / {} 行 · 可折叠区块、切换「纯文本」或点击「复制」查看完整内容",
                MAX_HIGHLIGHT_LINES, total_lines
            )
        } else {
            format!(
                "Rendered first {} of {} lines · fold blocks, switch to Raw, or Copy for full text",
                MAX_HIGHLIGHT_LINES, total_lines
            )
        }
    } else {
        String::new()
    };
    (ModelRc::from(Rc::new(VecModel::from(rows))), note)
}

fn kv_model(rows: Vec<(String, String)>) -> ModelRc<DevKvRow> {
    let items: Vec<DevKvRow> = rows
        .into_iter()
        .map(|(label, value)| DevKvRow {
            label: label.into(),
            value: value.into(),
        })
        .collect();
    ModelRc::from(Rc::new(VecModel::from(items)))
}

fn devtools_icon_kind(id: ToolId) -> i32 {
    match id {
        ToolId::Json => 0,
        ToolId::Codec => 1,
        ToolId::Hash => 2,
        ToolId::Jwt => 3,
        ToolId::Time => 4,
        ToolId::Regex => 5,
        ToolId::Diff => 6,
        ToolId::Generator => 7,
        ToolId::Text => 8,
        ToolId::Radix => 9,
        ToolId::Network => 10,
        ToolId::Color => 11,
        ToolId::QrCode => 12,
    }
}

pub(crate) fn build_devtools_rows(query: &str, zh: bool) -> Vec<DevToolRow> {
    if !query.trim().is_empty() {
        return toolbox_devtools::filter_tools(query)
            .into_iter()
            .map(|spec| DevToolRow {
                id: spec.id.as_str().into(),
                name: if zh { spec.name_zh } else { spec.name_en }.into(),
                subtitle: if zh {
                    spec.subtitle_zh
                } else {
                    spec.subtitle_en
                }
                .into(),
                group_header: "".into(),
                icon_kind: devtools_icon_kind(spec.id),
            })
            .collect();
    }

    const GROUPS: &[(&str, &str, &[ToolId])] = &[
        (
            "FORMAT & TEXT",
            "格式与文本",
            &[ToolId::Json, ToolId::Diff, ToolId::Regex, ToolId::Text],
        ),
        (
            "ENCODING & CRYPTO",
            "编码与安全",
            &[ToolId::Codec, ToolId::Hash, ToolId::Jwt],
        ),
        (
            "TIME, NETWORK & VISUAL",
            "时间、网络与视觉",
            &[ToolId::Time, ToolId::Network, ToolId::Color, ToolId::QrCode],
        ),
        (
            "GENERATORS & RADIX",
            "生成与进制",
            &[ToolId::Generator, ToolId::Radix],
        ),
    ];

    let mut rows = Vec::with_capacity(toolbox_devtools::TOOL_CATALOG.len());
    for &(en_group, zh_group, ids) in GROUPS {
        for (idx, &id) in ids.iter().enumerate() {
            let spec = toolbox_devtools::tool_spec(id);
            rows.push(DevToolRow {
                id: spec.id.as_str().into(),
                name: if zh { spec.name_zh } else { spec.name_en }.into(),
                subtitle: if zh {
                    spec.subtitle_zh
                } else {
                    spec.subtitle_en
                }
                .into(),
                group_header: if idx == 0 {
                    if zh { zh_group } else { en_group }.into()
                } else {
                    "".into()
                },
                icon_kind: devtools_icon_kind(id),
            });
        }
    }
    rows
}

fn read_clipboard_text() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let is_wayland = std::env::var("XDG_SESSION_TYPE")
            .is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
            || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        if is_wayland
            && let Ok(out) = std::process::Command::new("wl-paste")
                .arg("--no-newline")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .output()
            && out.status.success()
            && let Ok(text) = String::from_utf8(out.stdout)
        {
            return Some(text);
        }
    }
    arboard::Clipboard::new()
        .ok()
        .and_then(|mut cb| cb.get_text().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_devtools_catalog_contains_every_tool_with_four_headers() {
        let rows = build_devtools_rows("", true);
        assert_eq!(rows.len(), toolbox_devtools::TOOL_CATALOG.len());
        let headers = rows.iter().filter(|r| !r.group_header.is_empty()).count();
        assert_eq!(headers, 4);
        for spec in toolbox_devtools::TOOL_CATALOG {
            assert!(
                rows.iter().any(|r| r.id.as_str() == spec.id.as_str()),
                "missing tool {} from grouped sidebar",
                spec.id.as_str()
            );
        }
    }

    #[test]
    fn filtered_devtools_catalog_flattens_group_headers() {
        let rows = build_devtools_rows("jwt", false);
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|r| r.group_header.is_empty()));
    }

    #[test]
    fn core_devtools_tool_ids_match_devtools_catalog() {
        let ids: Vec<&str> = ToolId::ALL.iter().map(|id| id.as_str()).collect();
        assert_eq!(ids.as_slice(), &toolbox_core::DEVTOOLS_TOOL_IDS);
    }

    #[test]
    fn apply_input_to_json_tool_formats_valid_json_and_clears_stale_output_on_error() {
        crate::tests::with_test_ui(|_ui, controller, _| {
            let win = controller.devtools_window();
            controller.apply_input_to_tool(ToolId::Json, r#"{"b":2,"a":[1,2,3]}"#);
            assert_eq!(win.get_active_tool(), "json");
            assert_eq!(win.get_json_input(), r#"{"b":2,"a":[1,2,3]}"#);
            assert!(win.get_json_output().contains("\"a\": ["));
            assert_eq!(win.get_json_output_lang(), "JSON");
            let expanded_count = win.get_json_output_lines().row_count();
            assert!(expanded_count >= 7);
            assert!(win.get_json_output_has_folds());
            assert!(!win.get_json_output_any_folded());
            assert!(!win.get_json_stats().is_empty());
            assert!(!win.get_status_is_error());

            // Collapsing nested blocks shrinks visible rows and marks any_folded.
            controller.devtools_toggle_code_fold_all(0);
            assert!(win.get_json_output_any_folded());
            assert!(win.get_json_output_lines().row_count() < expanded_count);

            // Toggling again expands back to full row count.
            controller.devtools_toggle_code_fold_all(0);
            assert!(!win.get_json_output_any_folded());
            assert_eq!(win.get_json_output_lines().row_count(), expanded_count);

            controller.apply_input_to_tool(ToolId::Json, "{invalid");
            assert_eq!(win.get_json_input(), "{invalid");
            assert!(win.get_json_output().is_empty());
            assert_eq!(win.get_json_output_lines().row_count(), 0);
            assert!(!win.get_json_output_has_folds());
            assert!(win.get_json_stats().is_empty());
            assert!(win.get_status_is_error());
        });
    }

    #[test]
    fn devtools_tool_shortcut_editing_validates_conflicts_and_persists_to_config() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            controller.devtools_tool_hotkey_edited("json", "Ctrl+Alt+J");
            assert!(ui.get_settings_dirty());
            assert_eq!(ui.get_devtools_tool_hotkeys_count(), 1);
            assert!(
                controller
                    .devtools_tool_shortcuts_model
                    .row_data(0)
                    .unwrap()
                    .error
                    .is_empty()
            );

            // Duplicate shortcut on another tool reports an inline conflict and blocks save.
            controller.devtools_tool_hotkey_edited("jwt", "ctrl+alt+j");
            assert!(
                !controller
                    .devtools_tool_shortcuts_model
                    .row_data(0)
                    .unwrap()
                    .error
                    .is_empty()
            );
            assert!(
                !controller
                    .devtools_tool_shortcuts_model
                    .row_data(3)
                    .unwrap()
                    .error
                    .is_empty()
            );
            controller.save_settings();
            assert!(receive.try_recv().is_err());

            // Resolving the conflict lets settings save with both tool hotkeys intact.
            controller.devtools_tool_hotkey_edited("jwt", "Ctrl+Alt+T");
            assert!(
                controller
                    .devtools_tool_shortcuts_model
                    .row_data(0)
                    .unwrap()
                    .error
                    .is_empty()
            );
            assert!(
                controller
                    .devtools_tool_shortcuts_model
                    .row_data(3)
                    .unwrap()
                    .error
                    .is_empty()
            );
            controller.save_settings();
            let crate::worker::Work::Save { config, .. } = receive.try_recv().unwrap() else {
                panic!("expected Work::Save");
            };
            assert_eq!(
                config.devtools.tool_hotkeys.get("json").map(String::as_str),
                Some("Ctrl+Alt+J")
            );
            assert_eq!(
                config.devtools.tool_hotkeys.get("jwt").map(String::as_str),
                Some("Ctrl+Alt+T")
            );
            assert!(config.devtools.auto_paste_on_tool_hotkey);
        });
    }

    #[test]
    fn open_devtools_and_emoji_settings_present_manager_window_instead_of_looping() {
        crate::tests::with_test_ui(|ui, controller, _| {
            controller.state.borrow_mut().visible = false;
            ui.set_page(crate::model::page_index(UiPage::Overview));
            controller.open_devtools_settings();
            assert!(controller.state.borrow().visible);
            assert_eq!(ui.get_page(), crate::model::page_index(UiPage::DevTools));

            controller.state.borrow_mut().visible = false;
            ui.set_page(crate::model::page_index(UiPage::Overview));
            controller.open_emoji_settings();
            assert!(controller.state.borrow().visible);
            assert_eq!(ui.get_page(), crate::model::page_index(UiPage::Emoji));
        });
    }
}
