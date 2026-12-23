//! Settings draft, validation, save/import/export, confirmations, and async file dialogs.
use crate::{
    ConfirmAction, Controller,
    i18n::UiText,
    link::{LinkValidationError, format_transfer_limit_mib, validate_link_inputs},
    model::{
        accent_from_index, accent_index, density_from_index, density_index, page_index,
        shortcut_problem, theme_from_index, theme_index,
    },
    with_controller,
    worker::{self, DialogKind, Event, SaveKind, Work},
};
use slint::{ComponentHandle, winit_030::WinitWindowAccessor};
use toolbox_core::{Config, ConfigError, UiPage};
use toolbox_i18n::{Locale, Message, messages};

fn convert_dialog_path(
    handle: Option<rfd::FileHandle>,
) -> Result<Option<std::path::PathBuf>, UiText> {
    if let Some(handle) = handle {
        return Ok(Some(handle.path().to_path_buf()));
    }
    if let Some(error) = worker::take_dialog_error() {
        return Err(messages::file_dialog_failed(error).into());
    }
    Ok(None)
}

fn path_to_utf8(path: Option<std::path::PathBuf>) -> Result<Option<String>, UiText> {
    path.map(|path| {
        path.into_os_string()
            .into_string()
            .map_err(|_| UiText::from(messages::path_invalid_unicode()))
    })
    .transpose()
}

impl Controller {
    pub(crate) fn sync_settings(&self) {
        let ui = self.ui();
        let state = self.state.borrow();
        let config = &state.config;
        ui.set_setting_language(Locale::from_tag(&config.general.language).index());
        ui.set_setting_theme(theme_index(config.general.theme));
        ui.set_setting_accent(accent_index(config.general.accent));
        ui.set_setting_density(density_index(config.general.density));
        self.apply_theme();
        ui.set_setting_hotkey(config.projects.hotkey.clone().into());
        ui.set_setting_autostart(config.general.autostart);
        ui.set_setting_projects(config.projects.enabled);
        ui.set_setting_windows(config.windows.enabled);
        ui.set_setting_idle(config.ui.idle_seconds.to_string().into());
        ui.set_setting_link_enabled(config.link.enabled);
        ui.set_setting_link_role(
            if matches!(config.link.role, toolbox_core::LinkRole::Client) {
                1
            } else {
                0
            },
        );
        ui.set_setting_link_device_id(config.link.device_id.clone().into());
        ui.set_setting_link_device_name(config.link.device_name.clone().into());
        ui.set_setting_link_listen_host(config.link.listen_host.clone().into());
        ui.set_setting_link_hub_address(config.link.hub_address.clone().into());
        ui.set_setting_link_clipboard_port(config.link.clipboard_port.to_string().into());
        ui.set_setting_link_kvm_port(config.link.kvm_port.to_string().into());
        ui.set_setting_link_discovery_enabled(config.link.discovery.enabled);
        ui.set_setting_link_clipboard_enabled(config.link.clipboard.enabled);
        ui.set_setting_link_kvm_enabled(config.link.kvm.enabled);
        ui.set_setting_link_limit(
            format_transfer_limit_mib(config.link.clipboard.max_transfer_bytes).into(),
        );
        ui.set_setting_link_prevent_sleep(config.link.kvm.prevent_sleep);
        ui.set_setting_link_wake_on_enter(config.link.kvm.wake_on_enter);
        ui.set_setting_link_switch_delay(config.link.kvm.switch_delay_ms.to_string().into());
        ui.set_setting_link_double_tap(config.link.kvm.double_tap_ms.to_string().into());
        ui.set_setting_link_corner_dead_zone(
            config.link.kvm.corner_dead_zone_px.to_string().into(),
        );
        ui.set_setting_link_windows_elevated(config.link.kvm.windows_elevated_service);
        ui.set_setting_link_auto_suspend(config.link.suspend.auto);
        ui.set_setting_link_lock_hotkey(config.link.kvm.hotkeys.lock_to_screen.clone().into());
        ui.set_setting_link_cycle_hotkey(config.link.kvm.hotkeys.cycle_screen.clone().into());
        ui.set_setting_link_emergency_hotkey(
            config.link.kvm.hotkeys.emergency_release.clone().into(),
        );
        ui.set_link_error("".into());
        ui.set_setting_code_path(
            config
                .projects
                .vscode_path
                .clone()
                .unwrap_or_default()
                .into(),
        );
        ui.set_setting_screenshot_enabled(config.screenshot.enabled);
        ui.set_setting_screenshot_hotkey(config.screenshot.hotkey.clone().into());
        ui.set_setting_screenshot_hotkey_error("".into());
        ui.set_setting_screenshot_save_dir(
            config
                .screenshot
                .quick_save_dir
                .clone()
                .unwrap_or_default()
                .into(),
        );
        ui.set_setting_screenshot_format(match config.screenshot.quick_save_format {
            toolbox_core::ScreenshotFormat::Png => 0,
            toolbox_core::ScreenshotFormat::Jpeg => 1,
        });
        ui.set_setting_screenshot_ocr_model(config.screenshot.ocr_model.id().into());
        ui.set_setting_screenshot_ocr_doc_ori(config.screenshot.ocr_doc_orientation);
        ui.set_setting_screenshot_ocr_textline_ori(config.screenshot.ocr_textline_orientation);
        let sys_lang_idx = config
            .screenshot
            .ocr_system_language
            .as_deref()
            .and_then(|tag| {
                state
                    .screenshot
                    .system_languages
                    .iter()
                    .position(|lang| lang.tag.eq_ignore_ascii_case(tag))
                    .map(|idx| (idx + 1) as i32)
            })
            .unwrap_or(0);
        ui.set_setting_screenshot_ocr_system_lang_index(sys_lang_idx);
        ui.set_setting_screenshot_ocr_mirror(
            config
                .screenshot
                .ocr_mirror
                .clone()
                .unwrap_or_default()
                .into(),
        );
        ui.set_setting_screenshot_ocr_mirror_error("".into());
        ui.set_setting_emoji_enabled(config.emoji.enabled);
        ui.set_setting_emoji_hotkey(config.emoji.hotkey.clone().into());
        ui.set_setting_emoji_hotkey_error("".into());
        ui.set_setting_emoji_output_mode(match config.emoji.output_mode {
            toolbox_core::EmojiOutputMode::AutoPaste => 0,
            toolbox_core::EmojiOutputMode::CopyOnly => 1,
        });
        ui.set_setting_emoji_skin_tone(match config.emoji.skin_tone {
            toolbox_core::EmojiSkinTone::Default => 0,
            toolbox_core::EmojiSkinTone::Light => 1,
            toolbox_core::EmojiSkinTone::MediumLight => 2,
            toolbox_core::EmojiSkinTone::Medium => 3,
            toolbox_core::EmojiSkinTone::MediumDark => 4,
            toolbox_core::EmojiSkinTone::Dark => 5,
        });
        ui.set_setting_emoji_idle_minutes(config.emoji.semantic_idle_minutes.to_string().into());
        ui.set_setting_emoji_idle_minutes_error("".into());
        ui.set_setting_emoji_semantic_model(config.emoji.semantic_model.id().into());
        ui.set_setting_emoji_semantic_mirror(
            config
                .emoji
                .semantic_mirror
                .clone()
                .unwrap_or_default()
                .into(),
        );
        ui.set_setting_emoji_semantic_mirror_error("".into());
        ui.set_setting_memos_enabled(config.memos.enabled);
        ui.set_setting_memos_hotkey(config.memos.hotkey.clone().into());
        ui.set_setting_memos_hotkey_error("".into());
        ui.set_setting_memos_data_dir(config.memos.data_dir.clone().unwrap_or_default().into());
        ui.set_setting_memos_sync_repo(
            config
                .memos
                .sync_repo_url
                .clone()
                .unwrap_or_default()
                .into(),
        );
        ui.set_setting_memos_sync_branch(config.memos.sync_branch.clone().into());
        ui.set_setting_memos_sync_interval(config.memos.sync_interval_minutes.to_string().into());
        ui.set_setting_memos_sync_error("".into());
        ui.set_setting_devtools_enabled(config.devtools.enabled);
        ui.set_setting_devtools_hotkey(config.devtools.hotkey.clone().into());
        ui.set_setting_devtools_hotkey_error("".into());
        ui.set_setting_devtools_auto_detect(config.devtools.auto_detect_clipboard);
        ui.set_setting_devtools_auto_paste(config.devtools.auto_paste_on_tool_hotkey);
        let tool_hotkeys = config.devtools.tool_hotkeys.clone();
        ui.set_settings_dirty(false);
        ui.set_settings_error("".into());
        drop(state);
        self.state.borrow_mut().devtools_tool_hotkeys_draft = tool_hotkeys;
        self.sync_devtools_tool_shortcuts_ui(&[]);
        self.sync_link_topology_draft();
        self.apply_language();
        self.sync_ocr_model_ui();
        self.sync_emoji_settings_extras();
    }

    pub(crate) fn settings_changed(&self) {
        let ui = self.ui();
        ui.set_settings_dirty(true);
        ui.set_settings_error("".into());
        self.apply_theme();
        if self.locale() != self.state.borrow().applied_language {
            // Re-rendering the language also refreshes every field error.
            self.apply_language();
        } else {
            // Keep field errors current while editing, as the app editor does.
            self.validate_settings();
        }
    }

    /// Hybrid Smart Save for standalone preferences (theme, accent, density,
    /// language, autostart, format, output mode, skin tone, clipboard detect).
    /// Applies and persists immediately when no batch draft is pending; falls
    /// back to keeping the floating dirty bar active when batch edits exist.
    pub(crate) fn instant_setting_changed(&self) {
        let ui = self.ui();
        ui.set_settings_error("".into());
        self.apply_theme();
        if self.locale() != self.state.borrow().applied_language {
            self.apply_language();
        }
        if ui.get_settings_dirty() || !ui.get_loaded() || ui.get_saving() {
            self.validate_settings();
            return;
        }
        if !self.validate_settings() {
            ui.set_settings_dirty(true);
            return;
        }
        match self.settings_config_unchecked() {
            Ok(config) => self.save(config, SaveKind::Settings),
            Err(_) => {
                ui.set_settings_dirty(true);
            }
        }
    }

    pub(crate) fn validate_settings(&self) -> bool {
        self.validate_settings_detail().0
    }

    fn validate_settings_detail(&self) -> (bool, Option<LinkValidationError>) {
        let ui = self.ui();
        let locale = self.locale();
        let state = self.state.borrow();
        // A module toggle in this settings draft changes its own registration set.
        let mut config = state.config.clone();
        config.projects.enabled = ui.get_setting_projects();
        config.projects.hotkey = ui.get_setting_hotkey().trim().to_owned();
        config.windows.enabled = ui.get_setting_windows();
        config.screenshot.enabled = ui.get_setting_screenshot_enabled();
        config.screenshot.hotkey = ui.get_setting_screenshot_hotkey().trim().to_owned();
        config.emoji.enabled = ui.get_setting_emoji_enabled();
        config.emoji.hotkey = ui.get_setting_emoji_hotkey().trim().to_owned();
        config.memos.enabled = ui.get_setting_memos_enabled();
        config.memos.hotkey = ui.get_setting_memos_hotkey().trim().to_owned();
        config.devtools.enabled = ui.get_setting_devtools_enabled();
        config.devtools.hotkey = ui.get_setting_devtools_hotkey().trim().to_owned();
        config.devtools.tool_hotkeys = state
            .devtools_tool_hotkeys_draft
            .iter()
            .filter_map(|(k, v)| {
                let trimmed = v.trim();
                (!trimmed.is_empty()).then(|| (k.clone(), trimmed.to_owned()))
            })
            .collect();
        let shortcut = shortcut_problem(
            &ui.get_setting_hotkey(),
            &config,
            None,
            config.projects.enabled,
            true,
        );
        let screenshot_shortcut = crate::model::screenshot_shortcut_problem(
            &ui.get_setting_screenshot_hotkey(),
            &config,
            config.screenshot.enabled,
        );
        let emoji_shortcut = crate::model::emoji_shortcut_problem(
            &ui.get_setting_emoji_hotkey(),
            &config,
            config.emoji.enabled,
        );
        let memos_shortcut = crate::model::memos_shortcut_problem(
            &ui.get_setting_memos_hotkey(),
            &config,
            config.memos.enabled,
        );
        let devtools_shortcut = crate::model::devtools_shortcut_problem(
            &ui.get_setting_devtools_hotkey(),
            &config,
            config.devtools.enabled,
        );
        let devtools_tool_errors: Vec<String> = toolbox_devtools::ToolId::ALL
            .iter()
            .map(|tool| {
                let value = state
                    .devtools_tool_hotkeys_draft
                    .get(tool.as_str())
                    .map(String::as_str)
                    .unwrap_or_default();
                crate::model::devtools_tool_shortcut_problem(
                    tool.as_str(),
                    value,
                    &config,
                    config.devtools.enabled,
                )
                .map(|message| message.render(locale))
                .unwrap_or_default()
            })
            .collect();
        let devtools_tools_valid = devtools_tool_errors.iter().all(String::is_empty);
        let memos_branch = ui.get_setting_memos_sync_branch();
        let memos_branch_trimmed = memos_branch.trim();
        let memos_interval_valid = ui
            .get_setting_memos_sync_interval()
            .trim()
            .parse::<u32>()
            .is_ok_and(|v| v <= 1440);
        let memos_sync_err = if memos_branch_trimmed.is_empty()
            || memos_branch_trimmed.contains("..")
            || memos_branch_trimmed.contains(' ')
            || memos_branch_trimmed.starts_with('-')
        {
            if matches!(locale, Locale::ZhCn) {
                "同步分支名称无效".to_owned()
            } else {
                "Invalid sync branch name".to_owned()
            }
        } else if !memos_interval_valid {
            if matches!(locale, Locale::ZhCn) {
                "自动拉取间隔须为 0–1440 分钟".to_owned()
            } else {
                "Auto-pull interval must be 0–1440 minutes".to_owned()
            }
        } else {
            String::new()
        };
        let mirror_raw = ui.get_setting_screenshot_ocr_mirror();
        let mirror_trimmed = mirror_raw.trim();
        let mirror_valid = mirror_trimmed.is_empty()
            || ((mirror_trimmed.starts_with("https://") || mirror_trimmed.starts_with("http://"))
                && mirror_trimmed.len() <= 512
                && !mirror_trimmed
                    .bytes()
                    .any(|b| b == 0 || b.is_ascii_control()));
        let emoji_mirror_raw = ui.get_setting_emoji_semantic_mirror();
        let emoji_mirror_trimmed = emoji_mirror_raw.trim();
        let emoji_mirror_valid = emoji_mirror_trimmed.is_empty()
            || ((emoji_mirror_trimmed.starts_with("https://")
                || emoji_mirror_trimmed.starts_with("http://"))
                && emoji_mirror_trimmed.len() <= 512
                && !emoji_mirror_trimmed
                    .bytes()
                    .any(|b| b == 0 || b.is_ascii_control()));
        let emoji_idle_valid = ui
            .get_setting_emoji_idle_minutes()
            .trim()
            .parse::<u32>()
            .is_ok_and(|value| value <= 120);
        let idle_valid = ui
            .get_setting_idle()
            .trim()
            .parse::<u32>()
            .is_ok_and(|value| value <= 3600);
        let link = validate_link_inputs(
            ui.get_setting_link_enabled(),
            ui.get_setting_link_role(),
            &ui.get_setting_link_device_id(),
            &ui.get_setting_link_listen_host(),
            &ui.get_setting_link_hub_address(),
            &ui.get_setting_link_clipboard_port(),
            &ui.get_setting_link_kvm_port(),
            ui.get_setting_link_discovery_enabled(),
            &ui.get_setting_link_limit(),
        );
        drop(state);
        let link_error = link.err();
        ui.set_link_error(
            link_error
                .map(|error| error.message(locale))
                .unwrap_or_default()
                .into(),
        );
        ui.set_setting_hotkey_error(
            shortcut
                .as_ref()
                .map(|message| message.render(locale))
                .unwrap_or_default()
                .into(),
        );
        ui.set_setting_screenshot_hotkey_error(
            screenshot_shortcut
                .as_ref()
                .map(|message| message.render(locale))
                .unwrap_or_default()
                .into(),
        );
        ui.set_setting_memos_hotkey_error(
            memos_shortcut
                .as_ref()
                .map(|message| message.render(locale))
                .unwrap_or_default()
                .into(),
        );
        ui.set_setting_devtools_hotkey_error(
            devtools_shortcut
                .as_ref()
                .map(|message| message.render(locale))
                .unwrap_or_default()
                .into(),
        );
        self.sync_devtools_tool_shortcuts_ui(&devtools_tool_errors);
        ui.set_setting_memos_sync_error(memos_sync_err.clone().into());
        ui.set_setting_screenshot_ocr_mirror_error(
            if mirror_valid {
                String::new()
            } else {
                messages::config_error_ocr_mirror().render(locale)
            }
            .into(),
        );
        ui.set_setting_emoji_hotkey_error(
            emoji_shortcut
                .as_ref()
                .map(|message| message.render(locale))
                .unwrap_or_default()
                .into(),
        );
        ui.set_setting_emoji_semantic_mirror_error(
            if emoji_mirror_valid {
                String::new()
            } else {
                messages::config_error_emoji_semantic_mirror().render(locale)
            }
            .into(),
        );
        ui.set_setting_emoji_idle_minutes_error(
            if emoji_idle_valid {
                String::new()
            } else {
                messages::config_error_emoji_idle_minutes().render(locale)
            }
            .into(),
        );
        ui.set_setting_idle_error(
            if idle_valid {
                String::new()
            } else {
                messages::invalid_idle_timeout().render(locale)
            }
            .into(),
        );
        let ok = shortcut.is_none()
            && screenshot_shortcut.is_none()
            && emoji_shortcut.is_none()
            && memos_shortcut.is_none()
            && devtools_shortcut.is_none()
            && devtools_tools_valid
            && memos_sync_err.is_empty()
            && mirror_valid
            && emoji_mirror_valid
            && emoji_idle_valid
            && idle_valid
            && link_error.is_none();
        (ok, link_error)
    }

    pub(crate) fn reset_settings(&self) {
        if self.ui().get_saving() || self.state.borrow().dialog_open {
            return;
        }
        if self.ui().get_settings_dirty() {
            self.ask(
                ConfirmAction::ResetSettings,
                messages::confirm_discard_settings_changes(),
                messages::confirm_restore_saved_settings_application_profile_edits_will_be_kept(),
            );
        }
    }

    fn settings_config_unchecked(&self) -> Result<Config, UiText> {
        let ui = self.ui();
        let mut config = self.state.borrow().config.clone();
        config.general.language = self.locale().tag().into();
        config.general.theme = theme_from_index(ui.get_setting_theme());
        config.general.accent = accent_from_index(ui.get_setting_accent());
        config.general.density = density_from_index(ui.get_setting_density());
        config.projects.hotkey = ui.get_setting_hotkey().trim().to_owned();
        config.general.autostart = ui.get_setting_autostart();
        config.projects.enabled = ui.get_setting_projects();
        config.windows.enabled = ui.get_setting_windows();
        config.ui.idle_seconds = ui
            .get_setting_idle()
            .trim()
            .parse()
            .map_err(|_| UiText::from(messages::invalid_idle_timeout()))?;
        let code = ui.get_setting_code_path().trim().to_owned();
        config.projects.vscode_path = (!code.is_empty()).then_some(code);
        config.link.enabled = ui.get_setting_link_enabled();
        config.link.role = if ui.get_setting_link_role() == 1 {
            toolbox_core::LinkRole::Client
        } else {
            toolbox_core::LinkRole::Hub
        };
        config.link.device_id = ui.get_setting_link_device_id().trim().to_owned();
        config.link.device_name = ui.get_setting_link_device_name().trim().to_owned();
        config.link.listen_host = ui.get_setting_link_listen_host().trim().to_owned();
        config.link.hub_address = ui.get_setting_link_hub_address().trim().to_owned();
        config.link.clipboard_port = ui
            .get_setting_link_clipboard_port()
            .trim()
            .parse::<u16>()
            .unwrap_or(toolbox_core::DEFAULT_CLIPBOARD_PORT);
        config.link.kvm_port = ui
            .get_setting_link_kvm_port()
            .trim()
            .parse::<u16>()
            .unwrap_or(toolbox_core::DEFAULT_KVM_PORT);
        config.link.discovery.enabled = ui.get_setting_link_discovery_enabled();
        config.link.clipboard.enabled = ui.get_setting_link_clipboard_enabled();
        config.link.kvm.enabled = ui.get_setting_link_kvm_enabled();
        let limit_text = ui.get_setting_link_limit();
        let limit_trimmed = limit_text.trim();
        let current_bytes = config.link.clipboard.max_transfer_bytes;
        if (1..=1024 * 1024 * 1024).contains(&current_bytes)
            && limit_trimmed == format_transfer_limit_mib(current_bytes)
        {
            // Preserve valid sub-1 MiB or non-whole-MiB byte limits when unchanged.
        } else {
            let limit_mib = limit_trimmed
                .parse::<u64>()
                .map_err(|_| UiText::Raw("Invalid max transfer size".into()))?;
            config.link.clipboard.max_transfer_bytes = limit_mib.saturating_mul(1024 * 1024);
        }
        config.link.kvm.prevent_sleep = ui.get_setting_link_prevent_sleep();
        config.link.kvm.wake_on_enter = ui.get_setting_link_wake_on_enter();
        config.link.kvm.switch_delay_ms = ui
            .get_setting_link_switch_delay()
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        config.link.kvm.double_tap_ms = ui
            .get_setting_link_double_tap()
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        config.link.kvm.corner_dead_zone_px = ui
            .get_setting_link_corner_dead_zone()
            .trim()
            .parse::<u16>()
            .unwrap_or(16);
        config.link.kvm.windows_elevated_service = ui.get_setting_link_windows_elevated();
        config.link.suspend.auto = ui.get_setting_link_auto_suspend();
        config.link.kvm.hotkeys.lock_to_screen =
            ui.get_setting_link_lock_hotkey().trim().to_owned();
        config.link.kvm.hotkeys.cycle_screen = ui.get_setting_link_cycle_hotkey().trim().to_owned();
        config.link.kvm.hotkeys.emergency_release =
            ui.get_setting_link_emergency_hotkey().trim().to_owned();
        config.link.topology.peers = self.state.borrow().link_peers_draft.clone();
        config.screenshot.enabled = ui.get_setting_screenshot_enabled();
        config.screenshot.hotkey = ui.get_setting_screenshot_hotkey().trim().to_owned();
        let save_dir = ui.get_setting_screenshot_save_dir().trim().to_owned();
        config.screenshot.quick_save_dir = (!save_dir.is_empty()).then_some(save_dir);
        config.screenshot.quick_save_format = if ui.get_setting_screenshot_format() == 1 {
            toolbox_core::ScreenshotFormat::Jpeg
        } else {
            toolbox_core::ScreenshotFormat::Png
        };
        config.screenshot.ocr_model =
            toolbox_core::OcrModel::from_id(&ui.get_setting_screenshot_ocr_model())
                .unwrap_or_default();
        config.screenshot.ocr_doc_orientation = ui.get_setting_screenshot_ocr_doc_ori();
        config.screenshot.ocr_textline_orientation = ui.get_setting_screenshot_ocr_textline_ori();
        let lang_idx = ui.get_setting_screenshot_ocr_system_lang_index();
        config.screenshot.ocr_system_language = if lang_idx <= 0 {
            None
        } else {
            self.state
                .borrow()
                .screenshot
                .system_languages
                .get((lang_idx - 1) as usize)
                .map(|lang| lang.tag.clone())
        };
        let mirror = ui.get_setting_screenshot_ocr_mirror().trim().to_owned();
        config.screenshot.ocr_mirror = (!mirror.is_empty()).then_some(mirror);
        config.emoji.enabled = ui.get_setting_emoji_enabled();
        config.emoji.hotkey = ui.get_setting_emoji_hotkey().trim().to_owned();
        config.emoji.output_mode = if ui.get_setting_emoji_output_mode() == 1 {
            toolbox_core::EmojiOutputMode::CopyOnly
        } else {
            toolbox_core::EmojiOutputMode::AutoPaste
        };
        config.emoji.skin_tone = match ui.get_setting_emoji_skin_tone() {
            1 => toolbox_core::EmojiSkinTone::Light,
            2 => toolbox_core::EmojiSkinTone::MediumLight,
            3 => toolbox_core::EmojiSkinTone::Medium,
            4 => toolbox_core::EmojiSkinTone::MediumDark,
            5 => toolbox_core::EmojiSkinTone::Dark,
            _ => toolbox_core::EmojiSkinTone::Default,
        };
        config.emoji.semantic_model =
            toolbox_core::EmojiSemanticModel::from_id(&ui.get_setting_emoji_semantic_model())
                .unwrap_or_default();
        config.emoji.semantic_idle_minutes = ui
            .get_setting_emoji_idle_minutes()
            .trim()
            .parse()
            .map_err(|_| UiText::from(messages::config_error_emoji_idle_minutes()))?;
        let emoji_mirror = ui.get_setting_emoji_semantic_mirror().trim().to_owned();
        config.emoji.semantic_mirror = (!emoji_mirror.is_empty()).then_some(emoji_mirror);
        config.memos.enabled = ui.get_setting_memos_enabled();
        config.memos.hotkey = ui.get_setting_memos_hotkey().trim().to_owned();
        let memos_dir = ui.get_setting_memos_data_dir().trim().to_owned();
        config.memos.data_dir = (!memos_dir.is_empty()).then_some(memos_dir);
        let memos_repo = ui.get_setting_memos_sync_repo().trim().to_owned();
        config.memos.sync_repo_url = (!memos_repo.is_empty()).then_some(memos_repo);
        config.memos.sync_branch = ui.get_setting_memos_sync_branch().trim().to_owned();
        config.memos.sync_interval_minutes = ui
            .get_setting_memos_sync_interval()
            .trim()
            .parse()
            .map_err(|_| UiText::Raw("Invalid memos sync interval".into()))?;
        config.devtools.enabled = ui.get_setting_devtools_enabled();
        config.devtools.hotkey = ui.get_setting_devtools_hotkey().trim().to_owned();
        config.devtools.auto_detect_clipboard = ui.get_setting_devtools_auto_detect();
        config.devtools.auto_paste_on_tool_hotkey = ui.get_setting_devtools_auto_paste();
        config.devtools.tool_hotkeys = self
            .state
            .borrow()
            .devtools_tool_hotkeys_draft
            .iter()
            .filter_map(|(tool_id, hotkey)| {
                let trimmed = hotkey.trim();
                (!trimmed.is_empty()).then(|| (tool_id.clone(), trimmed.to_owned()))
            })
            .collect();
        Ok(config)
    }

    #[cfg(test)]
    pub(crate) fn settings_config(&self) -> Result<Config, UiText> {
        let config = self.settings_config_unchecked()?;
        config.check()?;
        Ok(config)
    }

    pub(crate) fn save(&self, config: Config, kind: SaveKind) {
        if self.ui().get_saving() || !self.ui().get_loaded() {
            return;
        }
        self.end_shortcut_capture();
        if let Err(error) = config.check() {
            let is_link = matches!(error, ConfigError::Link(_));
            let error = UiText::from(error);
            let text = error.render(self.locale());
            if kind == SaveKind::Profile {
                self.ui().set_profile_error(text.into());
                self.ui().set_form_advanced(true);
            } else if kind == SaveKind::Settings {
                self.ui().set_settings_error(text.clone().into());
                if is_link {
                    self.ui().set_link_error(text.into());
                }
            }
            self.error(error);
            return;
        }
        self.ui().set_saving(true);
        let revision = self.state.borrow().revision;
        self.say(messages::status_saving_and_applying());
        self.send(Work::Save {
            config: Box::new(config),
            revision,
            kind,
        });
    }

    pub(crate) fn save_settings(&self) {
        let (valid, link_error) = self.validate_settings_detail();
        if !valid {
            let ui = self.ui();
            let hotkey = !ui.get_setting_hotkey_error().is_empty();
            let idle = !ui.get_setting_idle_error().is_empty();
            let ss_hotkey = !ui.get_setting_screenshot_hotkey_error().is_empty();
            let ss_mirror = !ui.get_setting_screenshot_ocr_mirror_error().is_empty();
            let emoji_hotkey = !ui.get_setting_emoji_hotkey_error().is_empty();
            let emoji_mirror = !ui.get_setting_emoji_semantic_mirror_error().is_empty();
            let emoji_idle = !ui.get_setting_emoji_idle_minutes_error().is_empty();
            let memos_hotkey = !ui.get_setting_memos_hotkey_error().is_empty();
            let devtools_hotkey = !ui.get_setting_devtools_hotkey_error().is_empty();
            let devtools_tool_hotkey =
                (0..slint::Model::row_count(&self.devtools_tool_shortcuts_model)).any(|idx| {
                    slint::Model::row_data(&self.devtools_tool_shortcuts_model, idx)
                        .is_some_and(|row| !row.error.is_empty())
                });
            if hotkey || idle {
                if ui.get_page() != page_index(UiPage::Settings) {
                    ui.set_page(page_index(UiPage::Settings));
                }
                ui.invoke_focus_settings_problem(if hotkey { 0 } else { 1 });
            } else if ss_hotkey || ss_mirror {
                if (!ss_hotkey || ui.get_page() != page_index(UiPage::Settings))
                    && ui.get_page() != page_index(UiPage::Screenshot)
                {
                    ui.set_page(page_index(UiPage::Screenshot));
                }
                ui.invoke_focus_settings_problem(if ss_hotkey { 6 } else { 7 });
            } else if emoji_hotkey || emoji_mirror || emoji_idle {
                if (!emoji_hotkey || ui.get_page() != page_index(UiPage::Settings))
                    && ui.get_page() != page_index(UiPage::Emoji)
                {
                    ui.set_page(page_index(UiPage::Emoji));
                }
                ui.invoke_focus_settings_problem(if emoji_hotkey {
                    8
                } else if emoji_mirror {
                    9
                } else {
                    10
                });
            } else if memos_hotkey {
                ui.invoke_focus_settings_problem(11);
            } else if devtools_hotkey {
                ui.invoke_focus_settings_problem(12);
            } else if devtools_tool_hotkey {
                ui.invoke_focus_settings_problem(13);
            } else if let Some(link_error) = link_error {
                ui.set_settings_error(ui.get_link_error());
                ui.invoke_focus_settings_problem(2 + link_error.focus_field());
            }
            return;
        }
        match self.settings_config_unchecked() {
            Ok(config) => self.save(config, SaveKind::Settings),
            Err(error) => {
                let text = error.render(self.locale());
                self.ui().set_settings_error(text.clone().into());
                if self.ui().get_page() == page_index(UiPage::Link) {
                    self.ui().set_link_error(text.into());
                }
                self.error(error);
            }
        }
    }

    pub(crate) fn ask(&self, action: ConfirmAction, title: Message, message: Message) {
        self.end_shortcut_capture();
        let ui = self.ui();
        ui.set_confirm_title(title.render(self.locale()).into());
        ui.set_confirm_message(message.render(self.locale()).into());
        let mut state = self.state.borrow_mut();
        state.confirmation = Some(action);
        state.confirmation_text = Some((title, message));
        drop(state);
        self.sync_confirmation_labels();
        ui.set_confirm_visible(true);
        ui.invoke_focus_confirm_actions();
    }

    pub(crate) fn sync_confirmation_labels(&self) {
        let ui = self.ui();
        let state = self.state.borrow();
        let Some(action) = &state.confirmation else {
            return;
        };
        let accept = match action {
            ConfirmAction::Close => messages::action_discard_and_close(),
            ConfirmAction::Edit(_) | ConfirmAction::New | ConfirmAction::CancelEdit => {
                messages::action_discard_changes()
            }
            ConfirmAction::ResetSettings => messages::action_restore_settings(),
            ConfirmAction::Delete => messages::action_delete_profile(),
            ConfirmAction::Reload => messages::action_reload_configuration(),
            ConfirmAction::Import => messages::action_discard_and_import(),
            ConfirmAction::UninstallSkill(_) => messages::action_uninstall_skill(),
        };
        let cancel = if matches!(
            action,
            ConfirmAction::Close
                | ConfirmAction::Edit(_)
                | ConfirmAction::New
                | ConfirmAction::CancelEdit
        ) {
            messages::action_keep_editing()
        } else {
            messages::action_cancel()
        };
        ui.set_confirm_accept_label(accept.render(self.locale()).into());
        ui.set_confirm_cancel_label(cancel.render(self.locale()).into());
        ui.set_confirm_destructive(matches!(
            action,
            ConfirmAction::Delete | ConfirmAction::UninstallSkill(_)
        ));
    }

    pub(crate) fn confirm(&self, yes: bool) {
        let action = self.state.borrow_mut().confirmation.take();
        self.state.borrow_mut().confirmation_text = None;
        self.ui().set_confirm_visible(false);
        if !yes {
            self.ui().invoke_focus_page();
            self.schedule_unload();
            return;
        }
        match action {
            Some(ConfirmAction::Close) => {
                self.close_skill_details();
                self.sync_settings();
                self.cancel_editor();
                self.close_manager();
            }
            Some(ConfirmAction::Edit(index)) => self.begin_edit(index),
            Some(ConfirmAction::New) => self.begin_edit(-1),
            Some(ConfirmAction::CancelEdit) => self.cancel_editor(),
            Some(ConfirmAction::ResetSettings) => {
                self.sync_settings();
                self.ui().invoke_focus_page();
            }
            Some(ConfirmAction::Delete) => {
                let index = self.state.borrow().editor_index;
                if let Some(index) = index {
                    let mut config = self.state.borrow().config.clone();
                    if index < config.windows.profiles.len() {
                        config.windows.profiles.remove(index);
                        self.save(config, SaveKind::Delete);
                    } else {
                        self.error(messages::error_app_list_changed_reload_configuration());
                    }
                }
            }
            Some(ConfirmAction::Reload) => {
                self.close_skill_details();
                self.cancel_editor();
                self.sync_settings();
                self.send(Work::Load { force: true });
            }
            Some(ConfirmAction::Import) => {
                self.close_skill_details();
                self.sync_settings();
                self.cancel_editor();
                self.start_dialog(DialogKind::Import);
            }
            Some(ConfirmAction::UninstallSkill(skill_id)) => {
                self.submit_skills(toolbox_core::skills::SkillsCommand::Uninstall { skill_id });
            }
            None => {}
        }
    }

    pub(crate) fn reload_config(&self) {
        if self.dirty() {
            self.ask(
                ConfirmAction::Reload,
                messages::confirm_reload_saved_configuration(),
                messages::confirm_unsaved_changes_will_be_discarded(),
            );
        } else {
            self.send(Work::Load { force: true });
        }
    }

    pub(crate) fn start_dialog(&self, kind: DialogKind) {
        let ui = self.ui();
        if self.state.borrow().dialog_open
            || ui.get_saving()
            || ui.get_confirm_visible()
            || ui.get_import_visible()
        {
            return;
        }
        self.end_shortcut_capture();
        self.state.borrow_mut().dialog_open = true;
        ui.set_dialog_busy(true);
        worker::clear_dialog_error();
        let dialog = ui
            .window()
            .with_winit_window(|window| rfd::AsyncFileDialog::new().set_parent(window))
            .unwrap_or_default();
        // Run dialogs asynchronously so neither the background IPC/search
        // workers nor the macOS AppKit main loop block while the picker is open.
        let spawned = slint::spawn_local(async move {
            match kind {
                DialogKind::Browse(browse_kind) => {
                    let handle = if browse_kind == 1 || browse_kind == 3 || browse_kind == 4 {
                        dialog.pick_folder().await
                    } else {
                        dialog.pick_file().await
                    };
                    let path = convert_dialog_path(handle).and_then(path_to_utf8);
                    with_controller(|controller| {
                        controller.handle(Event::PathPicked {
                            kind: browse_kind,
                            path,
                        });
                    });
                }
                DialogKind::SkillImport => {
                    let path =
                        convert_dialog_path(dialog.pick_folder().await).and_then(path_to_utf8);
                    with_controller(|controller| {
                        controller.handle(Event::SkillFolderPicked(path));
                    });
                }
                DialogKind::Import => {
                    let selected = convert_dialog_path(
                        dialog
                            .add_filter("Sean Toolbox JSON", &["json"])
                            .pick_file()
                            .await,
                    );
                    with_controller(|controller| match selected {
                        Ok(Some(path)) => controller.send(Work::ImportFile(path)),
                        Ok(None) => controller.handle(Event::Imported(Ok(None))),
                        Err(error) => controller.handle(Event::Imported(Err(error))),
                    });
                }
                DialogKind::Export => {
                    let selected = convert_dialog_path(
                        dialog
                            .add_filter("JSON", &["json"])
                            .set_file_name("sean-toolbox.json")
                            .save_file()
                            .await,
                    );
                    with_controller(|controller| match selected {
                        Ok(Some(path)) => controller.send(Work::ExportFile(path)),
                        Ok(None) => controller.handle(Event::Exported(Ok(None))),
                        Err(error) => controller.handle(Event::Exported(Err(error))),
                    });
                }
            }
        });
        if spawned.is_err() {
            self.state.borrow_mut().dialog_open = false;
            ui.set_dialog_busy(false);
            self.schedule_unload();
        }
    }

    pub(crate) fn import_config(&self) {
        if self.dirty() {
            self.ask(
                ConfirmAction::Import,
                messages::confirm_discard_unsaved_changes_first(),
                messages::confirm_import_uses_the_saved_configuration_and_discards_unsaved_edits(),
            );
        } else {
            self.start_dialog(DialogKind::Import);
        }
    }

    pub(crate) fn cancel_import(&self) {
        self.state.borrow_mut().imported = None;
        self.ui().set_import_visible(false);
        self.ui().invoke_focus_page();
        self.schedule_unload();
    }

    pub(crate) fn apply_import(&self, replace: bool) {
        let result = {
            let state = self.state.borrow();
            state
                .imported
                .as_ref()
                .map(|imported| imported.apply(&state.config, replace))
        };
        match result {
            Some(Ok(config)) => self.save(config, SaveKind::Import),
            Some(Err(error)) => self.error(error),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::Event;
    use toolbox_core::Response;

    #[test]
    fn saving_from_link_page_reveals_invalid_settings_page_field() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            ui.set_page(page_index(UiPage::Settings));
            ui.set_setting_idle("9999".into());
            controller.settings_changed();
            ui.set_page(page_index(UiPage::Link));
            controller.save_settings();
            assert_eq!(ui.get_page(), page_index(UiPage::Settings));
            assert_eq!(ui.get_settings_category(), 0);
            assert!(!ui.get_setting_idle_error().is_empty());
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn invalid_link_listen_host_reveals_link_category_and_localizes_error() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            ui.set_page(page_index(UiPage::Settings));
            ui.set_settings_category(0);
            ui.set_settings_query("theme".into());
            ui.set_setting_link_enabled(true);
            ui.set_setting_link_role(0);
            ui.set_setting_link_listen_host("not-an-ip".into());
            controller.settings_changed();
            assert!(ui.get_link_error().contains("监听 IP"));
            controller.save_settings();
            assert_eq!(ui.get_page(), page_index(UiPage::Link));
            assert!(ui.get_settings_query().is_empty());
            assert!(receive.try_recv().is_err());

            ui.set_setting_language(1);
            controller.settings_changed();
            assert!(ui.get_link_error().contains("listen IP"));
        });
    }

    #[test]
    fn saving_settings_revalidates_open_profile_draft_against_new_hotkey() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            controller.begin_edit(0);
            ui.set_form_hotkey("Ctrl+Alt+P".into());
            controller.profile_changed();
            assert!(ui.get_form_hotkey_error().is_empty());

            ui.set_setting_hotkey("Ctrl+Alt+P".into());
            controller.settings_changed();
            controller.save_settings();
            let Work::Save {
                config,
                kind,
                revision,
            } = receive.try_recv().unwrap()
            else {
                panic!("expected settings save");
            };
            controller.handle(Event::Saved {
                response: Ok(Response {
                    ok: true,
                    revision: revision + 1,
                    config: Some((*config).clone()),
                    ..Response::default()
                }),
                config,
                kind,
            });
            assert!(
                !ui.get_form_hotkey_error().is_empty(),
                "profile draft must flag conflict with newly saved launcher shortcut"
            );
        });
    }

    #[test]
    fn path_picked_for_cwd_and_vscode_clears_stale_errors() {
        crate::tests::with_test_ui(|ui, controller, _| {
            controller.begin_edit(0);
            ui.set_profile_error("stale error".into());
            controller.handle(Event::PathPicked {
                kind: 1,
                path: Ok(Some("/work".into())),
            });
            assert!(ui.get_profile_dirty());
            assert_eq!(ui.get_launch_cwd(), "/work");
            assert_eq!(ui.get_profile_error(), "");

            ui.set_settings_error("stale settings error".into());
            controller.handle(Event::PathPicked {
                kind: 2,
                path: Ok(Some("/usr/bin/code".into())),
            });
            assert!(ui.get_settings_dirty());
            assert_eq!(ui.get_setting_code_path(), "/usr/bin/code");
            assert_eq!(ui.get_settings_error(), "");
        });
    }

    #[test]
    fn confirmed_reload_clears_pending_skill_import_and_applies_reloaded_config() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            controller.import_skill_folder(Ok(Some("/tmp/pending-skill".into())));
            assert!(controller.dirty());
            controller.reload_config();
            assert!(ui.get_confirm_visible());
            controller.confirm(true);
            assert!(!controller.state.borrow().skills.has_pending_import());
            assert!(!controller.dirty());
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Load { force: true }
            ));

            let mut reloaded = toolbox_core::Config::default();
            reloaded.ui.idle_seconds = 90;
            controller.handle(Event::Loaded {
                response: Ok(Response {
                    ok: true,
                    config: Some(reloaded),
                    revision: 5,
                    ..Response::default()
                }),
                force: true,
            });
            assert_eq!(controller.state.borrow().revision, 5);
            assert_eq!(ui.get_setting_idle(), "90");
        });
    }

    #[test]
    fn disabling_projects_allows_saving_empty_launcher_shortcut_and_profile_reuse() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            let launcher_key = controller.state.borrow().config.projects.hotkey.clone();
            // Assign the launcher shortcut to an existing active profile once projects is disabled.
            ui.set_setting_projects(false);
            ui.set_setting_hotkey("".into());
            controller.settings_changed();
            assert_eq!(ui.get_setting_hotkey_error(), "");
            controller.save_settings();
            let Work::Save { config: saved, .. } = receive.try_recv().unwrap() else {
                panic!("expected settings save");
            };
            assert!(!saved.projects.enabled);
            assert_eq!(saved.projects.hotkey, "");

            // Even if an active profile holds the old launcher shortcut, saving
            // settings with projects disabled must not report a conflict.
            ui.set_saving(false);
            let mut config = saved;
            config.projects.hotkey = launcher_key.clone();
            config.windows.profiles[0].hotkey = launcher_key;
            config.windows.profiles[0].enabled = true;
            controller.state.borrow_mut().config = *config;
            controller.sync_settings();
            ui.set_setting_theme(2);
            controller.settings_changed();
            assert_eq!(ui.get_setting_hotkey_error(), "");
            controller.save_settings();
            assert!(matches!(receive.try_recv().unwrap(), Work::Save { .. }));
        });
    }

    #[test]
    fn invalid_link_hub_and_core_link_errors_populate_link_error_on_settings_page() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            ui.set_page(page_index(UiPage::Settings));
            ui.set_setting_link_enabled(true);
            ui.set_setting_link_role(1);
            ui.set_setting_link_discovery_enabled(false);
            ui.set_setting_link_hub_address("".into());
            controller.settings_changed();
            assert!(
                !ui.get_link_error().is_empty(),
                "empty hub address with discovery disabled must be flagged inline"
            );
            controller.save_settings();
            assert!(receive.try_recv().is_err());
            assert_eq!(ui.get_settings_error(), ui.get_link_error());

            ui.set_setting_link_hub_address("192.168.1.10".into());
            controller
                .state
                .borrow_mut()
                .config
                .link
                .suspend
                .processes
                .push("".into());
            controller.settings_changed();
            assert_eq!(ui.get_link_error(), "");
            controller.save_settings();
            assert!(receive.try_recv().is_err());
            assert!(!ui.get_settings_error().is_empty());
            assert_eq!(ui.get_link_error(), ui.get_settings_error());
        });
    }

    #[test]
    fn selecting_ocr_model_and_orientation_flags_persists_into_saved_config() {
        use slint::Model;
        crate::tests::with_test_ui(|ui, controller, receive| {
            // All 6 built-in OCR models are exposed in Settings; default is ppocrv6-medium.
            let rows = ui.get_ocr_models();
            assert_eq!(rows.row_count(), toolbox_core::OcrModel::ALL.len());
            assert_eq!(ui.get_setting_screenshot_ocr_model(), "ppocrv6-medium");
            assert!(rows.row_data(0).unwrap().selected);

            // Selecting an available PaddleOCR model triggers hybrid instant save cleanly.
            controller.select_setting_ocr_model("ppocrv6-tiny");
            assert_eq!(ui.get_setting_screenshot_ocr_model(), "ppocrv6-tiny");
            let updated_rows = ui.get_ocr_models();
            assert!(
                updated_rows
                    .iter()
                    .any(|r| r.id == "ppocrv6-tiny" && r.selected)
            );
            let Work::Save {
                config: instant_cfg,
                ..
            } = receive.try_recv().unwrap()
            else {
                panic!("expected instant settings save");
            };
            assert_eq!(
                instant_cfg.screenshot.ocr_model,
                toolbox_core::OcrModel::PpOcrV6Tiny
            );
            // Simulate host acknowledging the instant save.
            controller.handle(Event::Saved {
                response: Ok(Response {
                    ok: true,
                    config: Some(*instant_cfg.clone()),
                    revision: 2,
                    ..Default::default()
                }),
                config: instant_cfg,
                kind: SaveKind::Settings,
            });
            assert!(!ui.get_settings_dirty());
            while receive.try_recv().is_ok() {}

            // Toggle orientation flags and save via batch draft.
            ui.set_setting_screenshot_ocr_doc_ori(true);
            ui.set_setting_screenshot_ocr_textline_ori(true);
            controller.settings_changed();
            controller.save_settings();

            let Work::Save { config, .. } = receive.try_recv().unwrap() else {
                panic!("expected settings save");
            };
            assert_eq!(
                config.screenshot.ocr_model,
                toolbox_core::OcrModel::PpOcrV6Tiny
            );
            assert!(config.screenshot.ocr_doc_orientation);
            assert!(config.screenshot.ocr_textline_orientation);

            // On Linux, system-native is marked unavailable and clicking it does not change selection.
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                let native_row = updated_rows
                    .iter()
                    .find(|r| r.id == "system-native")
                    .unwrap();
                assert!(!native_row.available);
                controller.select_setting_ocr_model("system-native");
                assert_eq!(ui.get_setting_screenshot_ocr_model(), "ppocrv6-tiny");
            }
        });
    }

    #[test]
    fn selecting_emoji_semantic_model_persists_into_saved_config() {
        use slint::Model;
        crate::tests::with_test_ui(|ui, controller, receive| {
            let rows = ui.get_emoji_semantic_models();
            assert_eq!(
                rows.row_count(),
                toolbox_core::EmojiSemanticModel::ALL.len()
            );
            assert_eq!(ui.get_setting_emoji_semantic_model(), "arctic-embed-m-v2");
            assert!(rows.row_data(0).unwrap().selected);

            controller.select_setting_emoji_semantic_model("bge-m3");
            assert_eq!(ui.get_setting_emoji_semantic_model(), "bge-m3");
            let updated = ui.get_emoji_semantic_models();
            assert!(updated.iter().any(|r| r.id == "bge-m3" && r.selected));
            let Work::Save {
                config: instant_cfg,
                ..
            } = receive.try_recv().unwrap()
            else {
                panic!("expected instant settings save");
            };
            assert_eq!(
                instant_cfg.emoji.semantic_model,
                toolbox_core::EmojiSemanticModel::BgeM3
            );
        });
    }
}
