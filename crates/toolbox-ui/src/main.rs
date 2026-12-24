#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod command_palette;
mod devtools;
mod emoji;
mod i18n;
mod launcher;
mod lifecycle;
mod link;
mod memos;
mod model;
mod pin;
mod profiles;
mod screenshot;
mod settings;
mod shortcut;
mod skills;
mod worker;

use crate::i18n::UiText;
use launcher::DisplayArea;
#[cfg(test)]
use launcher::centered_position;
use model::{
    ImportedConfig, accent_from_index, accent_index, density_from_index, page_index, platform_name,
    project_display_path, text_matches, theme_from_index,
};
#[cfg(test)]
use shortcut::SHORTCUT_CAPTURE_TIMEOUT;
use shortcut::ShortcutSession;
#[cfg(test)]
use slint::Model;
use slint::{
    ComponentHandle, ModelRc, SharedString, Timer, VecModel,
    winit_030::{EventResult, WinitWindowAccessor, winit},
};
#[cfg(test)]
use std::time::Duration;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
};
use toolbox_core::{
    AppProfile, Config, HostStatus, LinkPeerConfig, LinkStatus, Platform, Response,
    ThemePreference as ThemePref, UiPage,
};
#[cfg(test)]
use toolbox_core::{ShortcutCaptureAction, ThemePreference};
use toolbox_i18n::{Locale, Message, messages};
use worker::{DialogKind, Event, SaveKind, Work};

slint::include_modules!();

thread_local! { static APP: RefCell<Option<Rc<Controller>>> = const { RefCell::new(None) }; }

pub(crate) fn with_controller(action: impl FnOnce(&Controller)) {
    let controller = APP.with(|app| app.borrow().clone());
    if let Some(controller) = controller {
        action(&controller);
    }
}

pub(crate) fn post(event: Event) {
    let _ = slint::invoke_from_event_loop(move || {
        with_controller(|controller| controller.handle(event))
    });
}

#[derive(Clone)]
pub(crate) enum ConfirmAction {
    Close,
    Edit(i32),
    New,
    CancelEdit,
    ResetSettings,
    Delete,
    Reload,
    Import,
    UninstallSkill(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProjectOpenTarget {
    Manager,
    Launcher(u64),
}

pub(crate) struct State {
    pub config: Config,
    pub revision: u64,
    pub editor: Option<AppProfile>,
    pub editor_index: Option<usize>,
    pub candidate: usize,
    pub imported: Option<ImportedConfig>,
    pub confirmation: Option<ConfirmAction>,
    pub dialog_open: bool,
    pub visible: bool,
    pub release_requested: bool,
    pub exit_requested: bool,
    pub launcher_visible: bool,
    pub launcher_had_focus: bool,
    pub launcher_session: u64,
    pub launcher_placement_pending: bool,
    pub launcher_placement_attempts: u8,
    pub launcher_display: Option<DisplayArea>,
    pub launcher_query: SharedString,
    pub launcher_status_error: bool,
    pub launcher_status_message: Option<UiText>,
    pub launcher_revealed: (i32, u64),
    pub project_open_target: Option<ProjectOpenTarget>,
    pub toggling: bool,
    pub rendered_generation: u64,
    pub host_pid: u32,
    pub host_status: Option<HostStatus>,
    pub link_status: Option<LinkStatus>,
    pub link_checked: bool,
    pub link_peers_draft: Vec<LinkPeerConfig>,
    pub link_selected_peer: Option<usize>,
    pub devtools_tool_hotkeys_draft: std::collections::BTreeMap<String, String>,
    pub last_error: UiText,
    pub status_text: Option<UiText>,
    pub confirmation_text: Option<(Message, Message)>,
    pub shortcut_capture: Option<ShortcutSession>,
    pub shortcut_ending: Option<u64>,
    pub applied_language: Locale,
    pub skills: skills::SkillsUiState,
    pub memos: memos::MemosUiState,
    pub screenshot: screenshot::ScreenshotUiState,
    pub pins: pin::PinsUiState,
    pub emoji: emoji::EmojiUiState,
    pub devtools: devtools::DevToolsState,
}

impl State {
    fn new(revision: u64, visible: bool) -> Self {
        Self {
            config: Config::default(),
            revision,
            editor: None,
            editor_index: None,
            candidate: 0,
            imported: None,
            confirmation: None,
            dialog_open: false,
            visible,
            release_requested: false,
            exit_requested: false,
            launcher_visible: false,
            launcher_had_focus: false,
            launcher_session: 0,
            launcher_placement_pending: false,
            launcher_placement_attempts: 0,
            launcher_display: None,
            launcher_query: SharedString::new(),
            launcher_status_error: false,
            launcher_status_message: None,
            launcher_revealed: (-1, 0),
            project_open_target: None,
            toggling: false,
            rendered_generation: 0,
            host_pid: 0,
            host_status: None,
            link_status: None,
            link_checked: false,
            link_peers_draft: Vec::new(),
            link_selected_peer: None,
            devtools_tool_hotkeys_draft: std::collections::BTreeMap::new(),
            last_error: UiText::default(),
            status_text: None,
            confirmation_text: None,
            shortcut_capture: None,
            shortcut_ending: None,
            applied_language: Locale::ZhCn,
            skills: skills::SkillsUiState::default(),
            memos: memos::MemosUiState::default(),
            screenshot: screenshot::ScreenshotUiState::default(),
            pins: pin::PinsUiState::default(),
            emoji: emoji::EmojiUiState::default(),
            devtools: devtools::DevToolsState::default(),
        }
    }
}

pub(crate) struct Controller {
    ui: slint::Weak<AppWindow>,
    launcher: slint::Weak<LauncherWindow>,
    emoji_win: slint::Weak<EmojiWindow>,
    memo_panel: slint::Weak<MemoPanelWindow>,
    devtools_win: slint::Weak<DevToolsWindow>,
    pub(crate) state: RefCell<State>,
    work: mpsc::Sender<Work>,
    pub(crate) query_generation: Arc<AtomicU64>,
    pub(crate) idle_timer: Timer,
    pub(crate) skills_timer: Timer,
    pub(crate) link_timer: Timer,
    pub(crate) shortcut_timer: Timer,
    pub(crate) toast_timer: Timer,
    pub(crate) emoji_debounce_timer: Timer,
    pub(crate) emoji_semantic_idle_timer: Timer,
    pub(crate) profiles_model: Rc<VecModel<ProfileRow>>,
    pub(crate) skills_rows_model: Rc<VecModel<SkillListRow>>,
    pub(crate) skills_apps_model: Rc<VecModel<SkillAppRow>>,
    pub(crate) memo_rows_model: Rc<VecModel<MemoListRow>>,
    pub(crate) memo_tags_model: Rc<VecModel<MemoTagChip>>,
    pub(crate) memo_code_model: Rc<VecModel<CodeLine>>,
    pub(crate) memo_text_lines_model: Rc<VecModel<MemoPreviewLine>>,
    pub(crate) devtools_tool_shortcuts_model: Rc<VecModel<DevToolShortcutRow>>,
}

impl Controller {
    #[allow(clippy::too_many_arguments)]
    fn new(
        ui: &AppWindow,
        launcher: &LauncherWindow,
        emoji_win: &EmojiWindow,
        memo_panel: &MemoPanelWindow,
        devtools_win: &DevToolsWindow,
        work: mpsc::Sender<Work>,
        query_generation: Arc<AtomicU64>,
        revision: u64,
        visible: bool,
    ) -> Self {
        let profiles_model = Rc::new(VecModel::<ProfileRow>::default());
        let skills_rows_model = Rc::new(VecModel::<SkillListRow>::default());
        let skills_apps_model = Rc::new(VecModel::<SkillAppRow>::default());
        let memo_rows_model = Rc::new(VecModel::<MemoListRow>::default());
        let memo_tags_model = Rc::new(VecModel::<MemoTagChip>::default());
        let memo_code_model = Rc::new(VecModel::<CodeLine>::default());
        let memo_text_lines_model = Rc::new(VecModel::<MemoPreviewLine>::default());
        let devtools_tool_shortcuts_model = Rc::new(VecModel::<DevToolShortcutRow>::default());
        ui.set_profiles(profiles_model.clone().into());
        ui.set_devtools_tool_shortcuts(devtools_tool_shortcuts_model.clone().into());
        let skills = ui.global::<SkillsState>();
        skills.set_rows(skills_rows_model.clone().into());
        skills.set_apps(skills_apps_model.clone().into());
        Self {
            ui: ui.as_weak(),
            launcher: launcher.as_weak(),
            emoji_win: emoji_win.as_weak(),
            memo_panel: memo_panel.as_weak(),
            devtools_win: devtools_win.as_weak(),
            state: RefCell::new(State::new(revision, visible)),
            work,
            query_generation,
            idle_timer: Timer::default(),
            skills_timer: Timer::default(),
            link_timer: Timer::default(),
            shortcut_timer: Timer::default(),
            toast_timer: Timer::default(),
            emoji_debounce_timer: Timer::default(),
            emoji_semantic_idle_timer: Timer::default(),
            profiles_model,
            skills_rows_model,
            skills_apps_model,
            memo_rows_model,
            memo_tags_model,
            memo_code_model,
            memo_text_lines_model,
            devtools_tool_shortcuts_model,
        }
    }

    pub(crate) fn ui(&self) -> AppWindow {
        self.ui
            .upgrade()
            .expect("UI exists while controller is installed")
    }

    pub(crate) fn launcher(&self) -> LauncherWindow {
        self.launcher
            .upgrade()
            .expect("Launcher exists while controller is installed")
    }

    pub(crate) fn emoji_window(&self) -> EmojiWindow {
        self.emoji_win
            .upgrade()
            .expect("Emoji window exists while controller is installed")
    }

    pub(crate) fn memo_panel(&self) -> MemoPanelWindow {
        self.memo_panel
            .upgrade()
            .expect("MemoPanel exists while controller is installed")
    }

    pub(crate) fn devtools_window(&self) -> DevToolsWindow {
        self.devtools_win
            .upgrade()
            .expect("DevTools window exists while controller is installed")
    }

    pub(crate) fn send(&self, work: Work) {
        if self.work.send(work).is_err() {
            let ui = self.ui();
            ui.set_loaded(false);
            ui.set_saving(false);
            ui.set_project_loading(false);
            ui.set_project_opening(false);
            ui.set_dialog_busy(false);
            ui.set_diagnostic_loading(false);
            ui.set_diagnostic_loaded(false);
            ui.global::<SkillsState>().set_submitting(false);
            ui.global::<SkillsState>().set_loading(false);
            ui.global::<SkillsState>().set_loaded(false);
            self.shortcut_timer.stop();
            self.link_timer.stop();
            ui.set_shortcut_recording(0);
            ui.set_shortcut_pending(0);
            {
                let mut state = self.state.borrow_mut();
                state.dialog_open = false;
                state.toggling = false;
                state.skills.submitting = false;
                state.skills.loading = false;
                state.shortcut_capture = None;
                state.shortcut_ending = None;
            }
            self.error(messages::error_background_worker_stopped_reopen_the_toolbox());
            self.sync_launcher();
        }
    }

    pub(crate) fn locale(&self) -> Locale {
        Locale::from_index(self.ui().get_setting_language())
    }

    pub(crate) fn say(&self, message: Message) {
        self.status(message, false);
    }

    pub(crate) fn status(&self, message: impl Into<UiText>, error: bool) {
        let message = message.into();
        let rendered = message.render(self.locale());
        self.ui().set_status_message(rendered.clone().into());
        self.ui().set_status_error(error);
        self.state.borrow_mut().status_text = Some(message);
        if error {
            self.show_toast(rendered, 3, false);
        }
    }

    pub(crate) fn show_toast(&self, text: impl Into<SharedString>, tone: i32, auto_hide: bool) {
        let ui = self.ui();
        ui.set_toast_message(text.into());
        ui.set_toast_tone(tone);
        ui.set_toast_visible(true);
        self.toast_timer.stop();
        if auto_hide {
            self.toast_timer.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_millis(3200),
                || {
                    with_controller(Controller::dismiss_toast);
                },
            );
        }
    }

    pub(crate) fn dismiss_toast(&self) {
        self.toast_timer.stop();
        self.ui().set_toast_visible(false);
    }

    pub(crate) fn error(&self, message: impl Into<UiText>) {
        let message = message.into();
        self.state.borrow_mut().last_error = message.clone();
        self.status(message, true);
        self.sync_diagnostics();
    }

    /// Change the presentation locale without changing the saved host settings.
    /// Slint invalidates @tr bindings; Rust messages retain their ID and arguments.
    pub(crate) fn apply_language(&self) {
        let locale = self.locale();
        self.state.borrow_mut().applied_language = locale;
        slint::select_bundled_translation(locale.tag()).expect("supported bundled locale");
        let ui = self.ui();
        let state = self.state.borrow();
        if let Some(message) = &state.status_text {
            let rendered = message.render(locale);
            ui.set_status_message(rendered.clone().into());
            if ui.get_toast_visible() {
                ui.set_toast_message(rendered.into());
            }
        }
        if let Some((title, message)) = &state.confirmation_text {
            ui.set_confirm_title(title.render(locale).into());
            ui.set_confirm_message(message.render(locale).into());
        }
        if let Some(imported) = &state.imported {
            ui.set_import_summary(imported.summary(locale).into());
        }
        drop(state);
        self.update_match_help();
        self.sync_candidate_labels();
        self.sync_profiles();
        self.sync_confirmation_labels();
        self.validate_profile(false);
        self.validate_settings();
        self.sync_project_message();
        self.sync_link_status();
        self.sync_ocr_model_ui();
        self.sync_emoji_language();
        self.refresh_devtools_locale();
        if ui.get_palette_visible() {
            let q = ui.get_palette_query();
            self.update_palette_results(q.as_str());
        }
        self.sync_diagnostics();
        self.render_skills();
        self.sync_launcher();
    }

    pub(crate) fn apply_theme(&self) {
        let scheme = match theme_from_index(self.ui().get_setting_theme()) {
            ThemePref::System => slint::language::ColorScheme::Unknown,
            ThemePref::Light => slint::language::ColorScheme::Light,
            ThemePref::Dark => slint::language::ColorScheme::Dark,
        };
        let accent = accent_index(accent_from_index(self.ui().get_setting_accent()));
        let compact =
            density_from_index(self.ui().get_setting_density()) == toolbox_core::UiDensity::Compact;
        let flat = floating_flat_mode();
        let apply_globals = |palette: Palette<'_>, theme: Theme<'_>| {
            palette.set_color_scheme(scheme);
            theme.set_accent_preset(accent);
            theme.set_compact(compact);
            theme.set_floating_flat(flat);
        };
        apply_globals(self.ui().global::<Palette>(), self.ui().global::<Theme>());
        apply_globals(
            self.launcher().global::<Palette>(),
            self.launcher().global::<Theme>(),
        );
        apply_globals(
            self.emoji_window().global::<Palette>(),
            self.emoji_window().global::<Theme>(),
        );
        apply_globals(
            self.memo_panel().global::<Palette>(),
            self.memo_panel().global::<Theme>(),
        );
        apply_globals(
            self.devtools_window().global::<Palette>(),
            self.devtools_window().global::<Theme>(),
        );
        {
            let state = self.state.borrow();
            if let Some(popup) = state.screenshot.ocr_popup.as_ref() {
                apply_globals(
                    popup.window.global::<Palette>(),
                    popup.window.global::<Theme>(),
                );
            }
            if let Some(session) = state.screenshot.session.as_ref() {
                for surface in &session.surfaces {
                    apply_globals(
                        surface.window.global::<Palette>(),
                        surface.window.global::<Theme>(),
                    );
                }
            }
            for pin in &state.pins.pins {
                apply_globals(pin.window.global::<Palette>(), pin.window.global::<Theme>());
            }
        }
        self.apply_native_theme();
    }

    pub(crate) fn apply_theme_to_ocr_popup(&self, popup: &OcrResultWindow) {
        let scheme = match theme_from_index(self.ui().get_setting_theme()) {
            ThemePref::System => slint::language::ColorScheme::Unknown,
            ThemePref::Light => slint::language::ColorScheme::Light,
            ThemePref::Dark => slint::language::ColorScheme::Dark,
        };
        let accent = accent_index(accent_from_index(self.ui().get_setting_accent()));
        let compact =
            density_from_index(self.ui().get_setting_density()) == toolbox_core::UiDensity::Compact;
        popup.global::<Palette>().set_color_scheme(scheme);
        let theme = popup.global::<Theme>();
        theme.set_accent_preset(accent);
        theme.set_compact(compact);
        theme.set_floating_flat(floating_flat_mode());
        if cfg!(target_os = "macos") {
            theme.set_command_key("⌘".into());
        }
    }

    pub(crate) fn apply_theme_to_overlay(&self, overlay: &ScreenshotOverlayWindow) {
        let accent = accent_index(accent_from_index(self.ui().get_setting_accent()));
        let compact =
            density_from_index(self.ui().get_setting_density()) == toolbox_core::UiDensity::Compact;
        let theme = overlay.global::<Theme>();
        theme.set_accent_preset(accent);
        theme.set_compact(compact);
        if cfg!(target_os = "macos") {
            theme.set_command_key("⌘".into());
        }
    }

    pub(crate) fn apply_theme_to_pin(&self, pin: &PinWindow) {
        let accent = accent_index(accent_from_index(self.ui().get_setting_accent()));
        let compact =
            density_from_index(self.ui().get_setting_density()) == toolbox_core::UiDensity::Compact;
        let theme = pin.global::<Theme>();
        theme.set_accent_preset(accent);
        theme.set_compact(compact);
        if cfg!(target_os = "macos") {
            theme.set_command_key("⌘".into());
        }
    }

    pub(crate) fn apply_native_theme(&self) {
        let native = match theme_from_index(self.ui().get_setting_theme()) {
            ThemePref::System => None,
            ThemePref::Light => Some(winit::window::Theme::Light),
            ThemePref::Dark => Some(winit::window::Theme::Dark),
        };
        for window in [
            self.ui().window(),
            self.launcher().window(),
            self.emoji_window().window(),
            self.memo_panel().window(),
            self.devtools_window().window(),
        ] {
            window.with_winit_window(|window| window.set_theme(native));
        }
    }

    pub(crate) fn refresh_status(&self) {
        if self.ui().get_diagnostic_loading() {
            return;
        }
        self.ui().set_diagnostic_loading(true);
        self.send(Work::Status);
    }

    fn receive_status(&self, status: HostStatus) {
        {
            let mut state = self.state.borrow_mut();
            state.host_pid = status.process_id;
            state.host_status = Some(status);
        }
        self.ui().set_diagnostic_loaded(true);
        self.sync_diagnostics();
    }

    pub(crate) fn sync_diagnostics(&self) {
        let ui = self.ui();
        let state = self.state.borrow();
        let locale = self.locale();
        let last_error = state.last_error.render(locale);
        ui.set_diagnostic_error(last_error.clone().into());
        let Some(status) = &state.host_status else {
            return;
        };
        ui.set_diagnostic_window_control(status.window_control);
        ui.set_diagnostic_hotkeys(status.hotkeys);
        ui.set_diagnostic_tray(status.tray);
        ui.set_diagnostic_backend(status.backend.clone().into());
        ui.set_diagnostic_platform(platform_name(Platform::current()).into());
        ui.set_diagnostic_last_action(status.last_action.clone().into());
        let mut warnings = status.warnings.clone();
        if let Some(skills) = &state.skills.snapshot {
            warnings.extend(
                skills
                    .warnings
                    .iter()
                    .map(|warning| format!("Skills: {warning}")),
            );
        }
        let warnings = warnings.join("\n");
        let availability = |value| {
            if value {
                messages::common_available()
            } else {
                messages::common_unavailable()
            }
            .render(locale)
        };
        let text = messages::diagnostics_summary(messages::DiagnosticsSummaryArgs {
            action: status.last_action.clone(),
            backend: status.backend.clone(),
            error: last_error,
            hotkeys: availability(status.hotkeys),
            notes: warnings.clone(),
            pid: state.host_pid.to_string(),
            platform: platform_name(Platform::current()).to_owned(),
            revision: state.revision.to_string(),
            tray: availability(status.tray),
            windows: availability(status.window_control),
        })
        .render(locale);
        ui.set_diagnostic_warnings(warnings.into());
        ui.set_diagnostics(text.into());
    }

    pub(crate) fn handle(&self, event: Event) {
        let ui = self.ui();
        match event {
            Event::ShortcutCapture {
                token,
                action,
                response,
            } => {
                self.receive_shortcut_capture(token, action, response);
            }
            Event::Loaded { response, force } => match response {
                Ok(response) => {
                    if let Some(status) = response.status {
                        self.receive_status(status);
                    }
                    let Some(config) = response.config else {
                        self.error(messages::error_host_returned_no_configuration());
                        return;
                    };
                    if ui.get_saving() {
                        // A launcher activation relies on Event::Loaded to kick
                        // off discovery; still refresh projects when visible.
                        if ui.get_page() == 0 || self.state.borrow().launcher_visible {
                            self.refresh_projects();
                        }
                        return;
                    }
                    // A forced reload discards the old draft before dispatch.
                    // Never discard a new draft entered while IPC was in flight.
                    if self.dirty() {
                        if let Some(link) = response.link {
                            self.receive_link_status(link);
                        } else {
                            self.clear_link_status();
                        }
                        if response.revision != self.state.borrow().revision {
                            self.error(
                                messages::error_configuration_changed_externally_reload_before_saving(
                                ),
                            );
                        }
                        if ui.get_page() == 0 || self.state.borrow().launcher_visible {
                            self.refresh_projects();
                        }
                        if self.state.borrow().launcher_visible {
                            self.sync_launcher();
                        }
                        return;
                    }
                    let changed = response.revision != self.state.borrow().revision;
                    {
                        let mut state = self.state.borrow_mut();
                        state.config = config;
                        state.revision = response.revision;
                    }
                    if let Some(link) = response.link {
                        self.receive_link_status(link);
                    } else {
                        self.clear_link_status();
                    }
                    ui.set_loaded(true);
                    self.sync_settings();
                    self.sync_profiles();
                    if force || changed {
                        self.cancel_editor();
                    }
                    self.say(messages::status_connected_to_the_resident_host());
                    if ui.get_page() == 0 || self.state.borrow().launcher_visible {
                        self.refresh_projects();
                    }
                    if self.state.borrow().launcher_visible {
                        self.sync_launcher();
                        self.launcher().invoke_focus_search();
                    }
                    self.schedule_unload();
                }
                Err(error) => {
                    let message = UiText::from(messages::host_connection_failed(error));
                    let launcher_visible = self.state.borrow().launcher_visible;
                    if launcher_visible {
                        let mut state = self.state.borrow_mut();
                        state.launcher_status_error = true;
                        state.launcher_status_message = Some(message.clone());
                    }
                    self.error(message);
                    if launcher_visible {
                        self.sync_launcher();
                    }
                }
            },
            Event::Saved {
                response,
                config,
                kind,
            } => {
                let config = *config;
                ui.set_saving(false);
                match response {
                    Ok(response) => {
                        {
                            let mut state = self.state.borrow_mut();
                            state.config = response.config.unwrap_or(config);
                            state.revision = response.revision;
                        }
                        if let Some(link) = response.link {
                            self.receive_link_status(link);
                        } else {
                            self.clear_link_status();
                        }
                        if let Some(status) = response.status {
                            self.receive_status(status);
                        }
                        if matches!(kind, SaveKind::Settings | SaveKind::Import)
                            || !ui.get_settings_dirty()
                        {
                            self.sync_settings();
                        } else {
                            // Re-check pending settings draft against the new profile set.
                            self.validate_settings();
                        }
                        self.sync_profiles();
                        if kind == SaveKind::Profile {
                            self.retain_saved_editor();
                        } else if matches!(kind, SaveKind::Delete | SaveKind::Import) {
                            self.cancel_editor();
                        } else if ui.get_editing() {
                            // Re-check pending profile draft against updated settings.
                            self.validate_profile(false);
                        }
                        if kind == SaveKind::Import {
                            self.cancel_import();
                        }
                        let saved_msg = messages::status_configuration_saved_and_applied();
                        self.show_toast(saved_msg.render(self.locale()), 1, true);
                        self.say(saved_msg);
                        if kind == SaveKind::Settings || kind == SaveKind::Import {
                            self.refresh_projects();
                        }
                    }
                    Err(error) => {
                        if kind == SaveKind::Profile {
                            ui.set_profile_error(error.clone().into());
                        } else if kind == SaveKind::Settings {
                            ui.set_settings_error(error.clone().into());
                            if ui.get_page() == page_index(UiPage::Link) {
                                ui.set_link_error(error.clone().into());
                            }
                        }
                        self.error(error);
                    }
                }
                self.schedule_unload();
            }
            Event::Projects {
                generation,
                result,
                total,
            } => {
                if generation != self.query_generation.load(Ordering::Relaxed) {
                    return;
                }
                self.state.borrow_mut().rendered_generation = generation;
                ui.set_project_loading(false);
                ui.set_project_total(total.min(i32::MAX as usize) as i32);
                match result {
                    Ok(items) => {
                        ui.set_project_error(false);
                        let count = items.len();
                        let rows = items
                            .into_iter()
                            .map(|item| ProjectRow {
                                id: item.id.into(),
                                name: item.name.into(),
                                display_location: project_display_path(&item.location).into(),
                                remote: item.location.starts_with("vscode-remote://"),
                                location: item.location.into(),
                                source: item.source.into(),
                            })
                            .collect::<Vec<_>>();
                        ui.set_projects(ModelRc::new(VecModel::from(rows)));
                        ui.set_selected_project(if count == 0 { -1 } else { 0 });
                        ui.invoke_reveal_selection();
                        self.sync_project_message();
                    }
                    Err(error) => {
                        ui.set_project_error(true);
                        ui.set_projects(ModelRc::default());
                        ui.set_selected_project(-1);
                        ui.set_project_message(error.clone().into());
                        self.error(error);
                    }
                }
                self.sync_launcher();
            }
            Event::Opened(result) => {
                ui.set_project_opening(false);
                let target = self.state.borrow_mut().project_open_target.take();
                match result {
                    Ok(()) => {
                        self.say(messages::status_project_open_request_sent());
                        // Opening may be slow. Do not hide a different page or
                        // a newer launcher session, or unload management drafts.
                        if let Some(ProjectOpenTarget::Launcher(session)) = target {
                            let state = self.state.borrow();
                            let current =
                                state.launcher_visible && state.launcher_session == session;
                            drop(state);
                            if current {
                                self.hide_launcher();
                            }
                        } else if target == Some(ProjectOpenTarget::Manager)
                            && ui.get_page() == 0
                            && !self.dirty()
                            && !ui.get_confirm_visible()
                            && !ui.get_import_visible()
                            && !ui.get_dialog_busy()
                            && !ui.get_saving()
                        {
                            self.hide();
                        }
                    }
                    Err(error) => {
                        if matches!(target, Some(ProjectOpenTarget::Launcher(_))) {
                            let mut state = self.state.borrow_mut();
                            state.launcher_status_error = true;
                            state.launcher_status_message = Some(error.clone());
                        }
                        self.error(error);
                    }
                }
                if self.state.borrow().launcher_visible {
                    self.sync_launcher();
                }
                self.schedule_unload();
            }
            Event::Toggled(result) => {
                self.state.borrow_mut().toggling = false;
                match result {
                    Ok(response) => {
                        self.status(response.message, false);
                        self.schedule_unload();
                    }
                    Err(error) => {
                        let _ = self.show(UiPage::Windows, false);
                        self.error(error);
                    }
                }
            }
            Event::Status(result) => {
                ui.set_diagnostic_loading(false);
                match result {
                    Ok(response) => {
                        if let Some(link) = response.link {
                            self.receive_link_status(link);
                        } else {
                            self.clear_link_status();
                        }
                        if let Some(status) = response.status {
                            self.receive_status(status);
                        } else {
                            ui.set_diagnostic_loaded(false);
                            self.error(messages::error_host_returned_no_status());
                        }
                    }
                    Err(error) => {
                        ui.set_diagnostic_loaded(false);
                        self.error(error);
                    }
                }
            }
            Event::PathPicked { kind, path } => {
                self.state.borrow_mut().dialog_open = false;
                ui.set_dialog_busy(false);
                match path {
                    Ok(Some(path)) => match kind {
                        0 => {
                            ui.set_launch_executable(path.into());
                            self.suggest_program_fields();
                            self.profile_changed();
                        }
                        1 => {
                            ui.set_launch_cwd(path.into());
                            self.profile_changed();
                        }
                        3 => {
                            ui.set_setting_screenshot_save_dir(path.into());
                            self.settings_changed();
                        }
                        4 => {
                            ui.set_setting_memos_data_dir(path.into());
                            self.settings_changed();
                        }
                        _ => {
                            ui.set_setting_code_path(path.into());
                            self.settings_changed();
                        }
                    },
                    Ok(None) => {}
                    Err(error) => self.error(error),
                }
                self.schedule_unload();
            }
            Event::Imported(result) => {
                self.state.borrow_mut().dialog_open = false;
                ui.set_dialog_busy(false);
                match result {
                    Ok(Some(imported)) => {
                        self.say(messages::status_configuration_loaded_review_before_applying());
                        ui.set_import_summary(imported.summary(self.locale()).into());
                        self.state.borrow_mut().imported = Some(imported);
                        ui.set_import_visible(true);
                        ui.invoke_focus_import_actions();
                    }
                    Ok(None) => {}
                    Err(error) => self.error(error),
                }
                self.schedule_unload();
            }
            Event::Exported(result) => {
                self.state.borrow_mut().dialog_open = false;
                ui.set_dialog_busy(false);
                match result {
                    Ok(Some(path)) => self.say(messages::config_exported(path.display())),
                    Ok(None) => {}
                    Err(error) => self.error(error),
                }
                self.schedule_unload();
            }
            Event::LinkOpened(result) => {
                if let Err(error) = result {
                    self.error(error);
                }
            }
            Event::OcrDownloadProgress {
                pack,
                percent,
                file,
            } => {
                self.receive_ocr_download_progress(pack, percent, file);
            }
            Event::OcrDownloadDone { packs, result } => {
                self.receive_ocr_download_done(packs, result);
            }
            Event::OcrResult { request_id, result } => {
                self.receive_ocr_result(request_id, result);
            }
            Event::EmojiSemanticReady(ready) => {
                self.handle_emoji_semantic_ready(ready);
            }
            Event::EmojiSemanticResults { generation, result } => {
                self.handle_emoji_semantic_results(generation, result);
            }
            Event::EmojiSemanticDownloadProgress {
                model,
                percent,
                file,
            } => {
                self.handle_emoji_semantic_download_progress(model, percent, file);
            }
            Event::EmojiSemanticDownloadDone { model, result } => {
                self.handle_emoji_semantic_download_done(model, result);
            }
            Event::EmojiEmitted {
                text,
                keep_open,
                result,
            } => {
                self.handle_emoji_emitted(text, keep_open, result);
            }
            Event::ScreenshotRequested { request_id, result } => {
                self.receive_screenshot_request_result(request_id, result);
            }
            Event::SkillsLoaded(result) => self.receive_skills(result, false),
            Event::SkillsSubmitted(result) => self.receive_skills(result, true),
            Event::MemosResponse(result) => self.receive_memos_response(result),
            Event::ClipboardCandidate(cand) => self.receive_clipboard_candidate(cand),
            Event::MemoImagePicked(path) => self.receive_memo_image_picked(path),
            Event::MemoBackupPathPicked { path, action } => {
                self.receive_memo_backup_path_picked(path, action);
            }
            Event::SkillFolderPicked(path) => self.import_skill_folder(path),
            Event::ServerError(error) => self.error(messages::activation_failed(error)),
            Event::Ready { reply } => {
                let response = if self.state.borrow().exit_requested {
                    Response::error("UI is closing")
                } else {
                    Response::success("ready")
                };
                let _ = reply.send(response);
            }
            Event::Show {
                page,
                devtools_tool,
                paste_clipboard,
                reply,
            } => {
                let response = match self.show_request(
                    page,
                    devtools_tool.as_deref(),
                    paste_clipboard,
                    true,
                ) {
                    Ok(()) => Response::success("shown"),
                    Err(error) => Response::error(error),
                };
                let _ = reply.send(response);
            }
        }
    }
}

struct LaunchArgs {
    page: UiPage,
    endpoint: String,
    devtools_tool: Option<String>,
    paste_clipboard: bool,
}

fn arguments() -> Result<LaunchArgs, String> {
    let mut page = UiPage::Overview;
    let mut endpoint = "sean-toolbox-ui-v1".to_owned();
    let mut devtools_tool = None;
    let mut paste_clipboard = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--page" => {
                page = match args.next().as_deref() {
                    Some("overview") => UiPage::Overview,
                    Some("projects") => UiPage::Projects,
                    Some("windows") => UiPage::Windows,
                    Some("settings") => UiPage::Settings,
                    Some("diagnostics") => UiPage::Diagnostics,
                    Some("skills") => UiPage::Skills,
                    Some("link") => UiPage::Link,
                    Some("screenshot") => UiPage::Screenshot,
                    Some("emoji") => UiPage::Emoji,
                    Some("memos") => UiPage::Memos,
                    Some("memos-manager") => UiPage::MemosManager,
                    Some("devtools") => UiPage::DevTools,
                    _ => {
                        return Err(
                            "--page expects projects/windows/settings/diagnostics/skills/link/screenshot/emoji/memos/memos-manager/devtools"
                                .into(),
                        );
                    }
                }
            }
            "--endpoint" => endpoint = args.next().ok_or("--endpoint expects an identifier")?,
            "--tool" => devtools_tool = Some(args.next().ok_or("--tool expects a tool id")?),
            "--paste-clipboard" => paste_clipboard = true,
            "--help" | "-h" => {
                println!(
                    "sean-toolbox-ui [--page projects|windows|settings|diagnostics|skills|link|devtools] [--tool ID] [--paste-clipboard] [--endpoint ID]\nDefaults to the management window's window-switcher page (windows).\nStart sean-toolbox to launch the resident host first."
                );
                std::process::exit(0);
            }
            _ => return Err(format!("Unknown argument: {arg}")),
        }
    }
    Ok(LaunchArgs {
        page,
        endpoint,
        devtools_tool,
        paste_clipboard,
    })
}

/// Determine whether frameless floating windows should render in crisp opaque flat mode
/// instead of transparent rounded shadow cards (e.g., on non-composited X11/Xvfb or explicit
/// software-renderer fallback).
pub(crate) fn floating_flat_mode() -> bool {
    static FLAT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAT.get_or_init(|| {
        if std::env::var("SLINT_BACKEND")
            .ok()
            .is_some_and(|v| v.to_ascii_lowercase().contains("software"))
        {
            return true;
        }
        #[cfg(target_os = "linux")]
        {
            if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                return false;
            }
            use x11rb::protocol::xproto::ConnectionExt;
            let Ok((conn, screen_num)) = x11rb::connect(None) else {
                return true;
            };
            let atom_name = format!("_NET_WM_CM_S{screen_num}");
            let Ok(atom_cookie) = conn.intern_atom(false, atom_name.as_bytes()) else {
                return true;
            };
            let Ok(atom_reply) = atom_cookie.reply() else {
                return true;
            };
            let Ok(owner_cookie) = conn.get_selection_owner(atom_reply.atom) else {
                return true;
            };
            match owner_cookie.reply() {
                Ok(reply) => reply.owner == 0,
                Err(_) => true,
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let launch = arguments()?;
    worker::init_dialog_logging();
    // Prefer femtovg for native transparent screenshot overlays, automatically
    // falling back to the software renderer when OpenGL/EGL is unavailable (e.g. Xvfb).
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .select()?;
    // Wayland and X11 resolve grouping and the window icon from the app id, so
    // it must match the installed desktop entry name (packaging/linux/sean-toolbox.desktop).
    // Left unset, the compositor falls back to the binary name (sean-toolbox-ui)
    // and shows a generic icon wherever the desktop entry cannot be matched.
    #[cfg(all(unix, not(target_os = "macos")))]
    slint::set_xdg_app_id("sean-toolbox")?;
    let ui = AppWindow::new()?;
    let launcher = LauncherWindow::new()?;
    let emoji_win = EmojiWindow::new()?;
    let memo_panel = MemoPanelWindow::new()?;
    let devtools_win = DevToolsWindow::new()?;
    #[cfg(windows)]
    {
        // The software renderer's default font fallback can omit CJK glyphs.
        ui.set_platform_font_family("Microsoft YaHei UI".into());
        launcher.set_platform_font_family("Microsoft YaHei UI".into());
        emoji_win.set_platform_font_family("Microsoft YaHei UI".into());
        memo_panel.set_platform_font_family("Microsoft YaHei UI".into());
        devtools_win.set_platform_font_family("Microsoft YaHei UI".into());
    }
    // `git describe` of the build, or `v<package version>` without tags.
    ui.set_version_label(env!("SEAN_TOOLBOX_VERSION").into());
    let floating_flat = floating_flat_mode();
    ui.global::<Theme>().set_floating_flat(floating_flat);
    launcher.global::<Theme>().set_floating_flat(floating_flat);
    emoji_win.global::<Theme>().set_floating_flat(floating_flat);
    memo_panel
        .global::<Theme>()
        .set_floating_flat(floating_flat);
    devtools_win
        .global::<Theme>()
        .set_floating_flat(floating_flat);
    if cfg!(target_os = "macos") {
        ui.global::<Theme>().set_command_key("⌘".into());
        launcher.global::<Theme>().set_command_key("⌘".into());
        emoji_win.global::<Theme>().set_command_key("⌘".into());
        memo_panel.global::<Theme>().set_command_key("⌘".into());
        devtools_win.global::<Theme>().set_command_key("⌘".into());
    }
    let (send, receive) = mpsc::channel();
    let query_generation = Arc::new(AtomicU64::new(0));
    let controller = Rc::new(Controller::new(
        &ui,
        &launcher,
        &emoji_win,
        &memo_panel,
        &devtools_win,
        send,
        query_generation.clone(),
        0,
        false,
    ));
    APP.with(|app| *app.borrow_mut() = Some(controller.clone()));
    controller.init_memo_ui();
    controller.bind_devtools_window();
    ui.on_navigate(|page| with_controller(|c| c.navigate(page)));
    ui.on_dismiss(|| with_controller(Controller::dismiss));
    ui.on_dismiss_toast(|| with_controller(Controller::dismiss_toast));
    ui.on_open_command_palette(|| with_controller(Controller::open_command_palette));
    ui.on_close_command_palette(|| with_controller(Controller::close_command_palette));
    ui.on_palette_query_changed(|q| with_controller(|c| c.update_palette_results(q.as_str())));
    ui.on_palette_move(|delta| with_controller(|c| c.move_palette_selection(delta)));
    ui.on_palette_run(|id| with_controller(|c| c.run_palette_command(id.as_str())));
    ui.on_query_changed(|query| with_controller(|c| c.query_changed(query.into())));
    ui.on_refresh_projects(|| with_controller(Controller::refresh_projects));
    ui.on_open_project(|index| with_controller(|c| c.open_project(index)));
    ui.on_move_project(|delta| with_controller(|c| c.move_project(delta)));
    ui.on_edit_profile(|index| with_controller(|c| c.edit_profile(index)));
    ui.on_profile_query_changed(|query| with_controller(|c| c.profile_query_changed(query.into())));
    ui.on_text_matches(|query, text| text_matches(&query, &text));
    ui.on_start_shortcut(|target| with_controller(|c| c.start_shortcut_capture(target)));
    ui.on_shortcut_focus_lost(|| with_controller(Controller::queue_shortcut_focus_loss));
    ui.on_record_shortcut(|text, control, alt, shift, meta| {
        with_controller(|c| c.record_shortcut(&text, control, alt, shift, meta))
    });
    ui.on_program_edited(|| with_controller(Controller::profile_changed));
    ui.on_new_profile(|| with_controller(Controller::new_profile));
    ui.on_delete_profile(|| with_controller(Controller::delete_profile));
    ui.on_save_profile(|| with_controller(Controller::save_profile));
    ui.on_cancel_profile(|| with_controller(Controller::cancel_profile));
    ui.on_profile_changed(|| with_controller(Controller::profile_changed));
    ui.on_toggle_profile(|index| with_controller(|c| c.toggle_profile(index)));
    ui.on_candidate_selected(|index| with_controller(|c| c.select_candidate(index)));
    ui.on_add_candidate(|| with_controller(Controller::add_candidate));
    ui.on_remove_candidate(|| with_controller(Controller::remove_candidate));
    ui.on_browse_path(|kind| with_controller(|c| c.start_dialog(DialogKind::Browse(kind))));
    ui.on_instant_setting_changed(|| with_controller(Controller::instant_setting_changed));
    ui.on_settings_changed(|| with_controller(Controller::settings_changed));
    ui.on_save_settings(|| with_controller(Controller::save_settings));
    ui.on_reset_settings(|| with_controller(Controller::reset_settings));
    ui.on_reload_config(|| with_controller(Controller::reload_config));
    ui.on_import_config(|| with_controller(Controller::import_config));
    ui.on_export_config(|| with_controller(|c| c.start_dialog(DialogKind::Export)));
    ui.on_apply_import(|replace| with_controller(|c| c.apply_import(replace)));
    ui.on_cancel_import(|| with_controller(Controller::cancel_import));
    ui.on_refresh_status(|| with_controller(Controller::refresh_status));
    ui.on_clear_link_cache(|| with_controller(Controller::clear_link_cache));
    ui.on_set_link_suspended(|paused| {
        with_controller(|controller| controller.set_link_suspended(paused))
    });
    ui.on_switch_link_kvm(|target| {
        with_controller(|controller| controller.switch_link_kvm(target.into()))
    });
    ui.on_use_discovered_hub(|addr| {
        with_controller(|controller| controller.use_discovered_hub(addr.into()))
    });
    ui.on_link_grid_cell_clicked(|x, y| {
        with_controller(|controller| controller.link_grid_cell_clicked(x, y))
    });
    ui.on_link_peer_edited(|| with_controller(Controller::link_peer_edited));
    ui.on_link_move_peer(|dx, dy| {
        with_controller(|controller| controller.link_move_selected_peer(dx, dy))
    });
    ui.on_link_remove_peer(|| with_controller(Controller::link_remove_selected_peer));
    ui.on_take_screenshot(|| {
        with_controller(|c| {
            if let Err(err) = c.start_screenshot(true) {
                c.error(err);
            }
        });
    });
    ui.on_open_screenshot_save_dir(|| with_controller(Controller::open_screenshot_save_dir));
    ui.on_select_ocr_model(|id| {
        with_controller(|c| c.select_setting_ocr_model(id.as_str()));
    });
    ui.on_download_ocr_pack(|id| {
        with_controller(|c| c.start_ocr_pack_download_by_id(id.as_str()));
    });
    ui.on_cancel_ocr_download(|| with_controller(Controller::cancel_ocr_model_download));
    ui.on_delete_ocr_pack(|id| {
        with_controller(|c| c.delete_ocr_pack_by_id(id.as_str()));
    });
    ui.on_open_emoji_picker(|| {
        with_controller(|c| {
            if let Err(err) = c.show_emoji() {
                c.error(err);
            }
        });
    });
    ui.on_open_memo_panel(|| {
        with_controller(|c| {
            if let Err(err) = c.show_memo_panel() {
                c.error(err);
            }
        });
    });
    ui.on_open_devtools(|| {
        with_controller(|c| {
            if let Err(err) = c.show_devtools() {
                c.error(err);
            }
        });
    });
    ui.on_open_devtools_tool(|id| {
        with_controller(|c| {
            if let Some(tool) = toolbox_devtools::ToolId::parse(id.as_str())
                && let Err(err) = c.show_devtools_tool(tool, false)
            {
                c.error(err);
            }
        });
    });
    ui.on_devtools_tool_hotkey_edited(|id, text| {
        with_controller(|c| c.devtools_tool_hotkey_edited(id.as_str(), text.as_str()));
    });
    ui.on_select_emoji_semantic_model(|id| {
        with_controller(|c| c.select_setting_emoji_semantic_model(id.as_str()))
    });
    ui.on_download_emoji_semantic_model(|id| {
        with_controller(|c| c.start_emoji_semantic_download(id.as_str()))
    });
    ui.on_cancel_emoji_semantic_download(|| {
        with_controller(Controller::cancel_emoji_semantic_download)
    });
    ui.on_delete_emoji_semantic_model(|id| {
        with_controller(|c| c.delete_emoji_semantic_model(id.as_str()))
    });
    ui.on_add_emoji_custom_alias(|target, aliases| {
        with_controller(|c| c.add_emoji_custom_alias(target.into(), aliases.into()))
    });
    ui.on_remove_emoji_custom_alias(|id| {
        with_controller(|c| c.remove_emoji_custom_alias(id.into()))
    });
    ui.on_clear_emoji_history(|| with_controller(Controller::clear_emoji_history));
    ui.on_confirm_action(|yes| with_controller(|c| c.confirm(yes)));
    ui.on_open_link(|index| with_controller(|c| c.send(Work::Link(index))));
    skills::connect_callbacks(&ui);
    ui.window().on_close_requested(|| {
        with_controller(Controller::dismiss);
        slint::CloseRequestResponse::KeepWindowShown
    });
    ui.window().on_winit_window_event(|_window, event| {
        if let winit::event::WindowEvent::Focused(false) = event {
            with_controller(Controller::queue_manager_focus_loss);
        }
        EventResult::Propagate
    });
    launcher.on_query_changed(|query| with_controller(|c| c.query_changed(query.into())));
    launcher.on_refresh_projects(|| with_controller(Controller::refresh_projects));
    launcher.on_select_project(|index| with_controller(|c| c.select_launcher_project(index)));
    launcher.on_open_project(|index| with_controller(|c| c.open_launcher_project(index)));
    launcher.on_move_project(|delta| with_controller(|c| c.move_project(delta)));
    launcher.on_dismiss(|| with_controller(Controller::close_launcher));
    launcher.on_open_settings(|| with_controller(Controller::open_launcher_settings));
    launcher.window().on_close_requested(|| {
        with_controller(Controller::close_launcher);
        slint::CloseRequestResponse::KeepWindowShown
    });
    launcher.window().on_winit_window_event(|_window, event| {
        match event {
            winit::event::WindowEvent::Focused(focused) => {
                // macOS can report a stale Focused payload (winit#4371).
                // Use the same native state query as Slint's own backend there.
                #[cfg(target_os = "macos")]
                let focused = _window
                    .with_winit_window(|window| window.has_focus())
                    .unwrap_or(*focused);
                #[cfg(not(target_os = "macos"))]
                let focused = *focused;
                if focused {
                    with_controller(|c| c.launcher_focus_changed(true));
                } else {
                    // Let the window manager finish focus/property updates
                    // before distinguishing an X11 shortcut grab from blur.
                    with_controller(Controller::queue_launcher_focus_loss);
                }
            }
            winit::event::WindowEvent::Resized(_) => {
                with_controller(|controller| {
                    if controller.state.borrow().launcher_placement_pending {
                        controller.queue_launcher_placement();
                    }
                });
            }
            winit::event::WindowEvent::ScaleFactorChanged { .. } => {
                with_controller(Controller::queue_launcher_placement);
            }
            _ => {}
        }
        EventResult::Propagate
    });
    emoji_win.on_query_changed(|query| with_controller(|c| c.emoji_query_changed(query.into())));
    emoji_win.on_select_tab(|tab| with_controller(|c| c.emoji_select_tab(tab)));
    emoji_win.on_select_index(|idx| with_controller(|c| c.emoji_select_index(idx)));
    emoji_win.on_move_selection(|dx, dy| with_controller(|c| c.emoji_move_selection(dx, dy)));
    emoji_win.on_pick_emoji(|idx, force_copy, keep_open| {
        with_controller(|c| c.emoji_pick(idx, force_copy, keep_open, None))
    });
    emoji_win.on_open_context(|idx| with_controller(|c| c.emoji_open_context(idx)));
    emoji_win.on_toggle_favorite(|idx| with_controller(|c| c.emoji_toggle_favorite(idx)));
    emoji_win.on_copy_shortcode(|idx| with_controller(|c| c.emoji_copy_shortcode(idx)));
    emoji_win.on_copy_codepoints(|idx| with_controller(|c| c.emoji_copy_codepoints(idx)));
    emoji_win.on_pick_with_skin_tone(|idx, tone| {
        with_controller(|c| {
            let keep = c.state.borrow().emoji.continuous_mode;
            c.emoji_pick(
                idx,
                false,
                keep,
                Some(toolbox_emoji::SkinTone::from_index(tone.max(0) as usize)),
            )
        })
    });
    emoji_win.on_toggle_continuous(|| with_controller(Controller::emoji_toggle_continuous));
    emoji_win.on_open_settings(|| with_controller(Controller::open_emoji_settings));
    emoji_win.on_dismiss(|| with_controller(Controller::close_emoji));
    emoji_win.window().on_close_requested(|| {
        with_controller(Controller::close_emoji);
        slint::CloseRequestResponse::KeepWindowShown
    });
    emoji_win.window().on_winit_window_event(|_window, event| {
        match event {
            winit::event::WindowEvent::Focused(focused) => {
                #[cfg(target_os = "macos")]
                let focused = _window
                    .with_winit_window(|window| window.has_focus())
                    .unwrap_or(*focused);
                #[cfg(not(target_os = "macos"))]
                let focused = *focused;
                if focused {
                    with_controller(|c| c.emoji_focus_changed(true));
                } else {
                    with_controller(Controller::queue_emoji_focus_loss);
                }
            }
            winit::event::WindowEvent::Resized(_) => {
                with_controller(|controller| {
                    if controller.state.borrow().emoji.placement_pending {
                        controller.queue_emoji_placement();
                    }
                });
            }
            winit::event::WindowEvent::ScaleFactorChanged { .. } => {
                with_controller(Controller::queue_emoji_placement);
            }
            _ => {}
        }
        EventResult::Propagate
    });
    controller.sync_settings();
    controller.show_request(
        launch.page,
        launch.devtools_tool.as_deref(),
        launch.paste_clipboard,
        false,
    )?;
    std::thread::Builder::new()
        .name("toolbox-ui-worker".into())
        .spawn(move || worker::run(receive, query_generation))?;
    let activation = worker::ActivationServer::start(&launch.endpoint);
    controller.send(Work::Load { force: false });
    slint::run_event_loop_until_quit()?;
    APP.with(|app| *app.borrow_mut() = None);
    activation.stop();
    Ok(())
}

/// Human-readable byte count for clipboard transfers and the receive cache.
pub(crate) fn format_bytes(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    let value = bytes as f64;
    if value >= 1024.0 * MIB {
        format!("{:.1} GB", value / (1024.0 * MIB))
    } else if value >= MIB {
        format!("{:.1} MB", value / MIB)
    } else if bytes == 0 {
        "0 KB".into()
    } else {
        format!("{:.0} KB", (value / 1024.0).ceil())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};

    thread_local! {
        static TEST_WINDOWS: RefCell<Vec<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(Vec::new()) };
    }

    struct TestPlatform;

    impl slint::platform::Platform for TestPlatform {
        fn create_window_adapter(
            &self,
        ) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
            let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
            TEST_WINDOWS.with(|windows| windows.borrow_mut().push(window.clone()));
            Ok(window)
        }
    }

    pub(crate) fn with_test_ui(
        test: impl FnOnce(&AppWindow, &Controller, &mpsc::Receiver<Work>) + Send + 'static,
    ) {
        // Each test owns a Slint context, software window and disconnected worker.
        // No native desktop, host process, configuration or user data is accessed.
        std::thread::spawn(move || {
            slint::platform::set_platform(Box::new(TestPlatform)).unwrap();
            let ui = AppWindow::new().unwrap();
            let launcher = LauncherWindow::new().unwrap();
            let emoji_win = EmojiWindow::new().unwrap();
            let memo_panel = MemoPanelWindow::new().unwrap();
            let devtools_win = DevToolsWindow::new().unwrap();
            let (send, receive) = mpsc::channel();
            let controller = Controller::new(
                &ui,
                &launcher,
                &emoji_win,
                &memo_panel,
                &devtools_win,
                send,
                Arc::new(AtomicU64::new(0)),
                1,
                true,
            );
            ui.set_loaded(true);
            controller.sync_settings();
            controller.sync_settings();
            controller.sync_profiles();
            test(&ui, &controller, &receive);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn application_search_keeps_original_targets_and_unsaved_editor() {
        with_test_ui(|ui, controller, _| {
            controller.profile_query_changed("chrome F5".into());
            let rows = ui.get_profiles();
            assert_eq!(rows.row_count(), 1);
            let row = rows.row_data(0).unwrap();
            assert_eq!(row.source_index, 2);
            controller.edit_profile(row.source_index);
            assert_eq!(ui.get_form_name(), row.name);
            ui.set_form_name("My browser draft".into());
            controller.profile_changed();
            controller.profile_query_changed("WezTerm".into());
            assert_eq!(ui.get_profiles().row_data(0).unwrap().source_index, 0);
            assert_eq!(ui.get_selected_profile(), 2);
            assert_eq!(ui.get_form_name(), "My browser draft");
            assert!(ui.get_profile_dirty());
        });
    }

    #[test]
    fn selecting_a_program_suggests_only_missing_new_profile_fields() {
        with_test_ui(|ui, controller, _| {
            controller.begin_edit(-1);
            ui.set_form_platform(0);
            controller.handle(Event::PathPicked {
                kind: 0,
                path: Ok(Some(r"C:\Program Files\WezTerm\wezterm-gui.exe".into())),
            });
            assert_eq!(ui.get_form_name(), "WezTerm");
            assert_eq!(ui.get_form_matcher(), "wezterm-gui.exe");
            assert!(ui.get_profile_dirty());
            ui.set_form_name("My terminal".into());
            ui.set_form_matcher("custom.exe".into());
            controller.handle(Event::PathPicked {
                kind: 0,
                path: Ok(Some(r"D:\apps\code.exe".into())),
            });
            assert_eq!(ui.get_form_name(), "My terminal");
            assert_eq!(ui.get_form_matcher(), "custom.exe");

            controller.begin_edit(1);
            let existing_name = ui.get_form_name();
            let existing_matcher = ui.get_form_matcher();
            controller.handle(Event::PathPicked {
                kind: 0,
                path: Ok(Some("/opt/another-editor".into())),
            });
            assert_eq!(ui.get_form_name(), existing_name);
            assert_eq!(ui.get_form_matcher(), existing_matcher);
        });
    }

    #[test]
    fn saving_an_app_keeps_its_editor_and_other_settings_draft() {
        with_test_ui(|ui, controller, receive| {
            controller.begin_edit(0);
            ui.set_form_advanced(true);
            ui.set_form_quake_enabled(true);
            ui.set_form_quake_width(75);
            controller.profile_changed();
            ui.set_setting_theme(2);
            controller.settings_changed();
            controller.save_profile();
            let Work::Save {
                config,
                kind,
                revision,
            } = receive.try_recv().unwrap()
            else {
                panic!("expected an application save");
            };
            assert_eq!(kind, SaveKind::Profile);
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
            assert!(ui.get_editing());
            assert_eq!(ui.get_selected_profile(), 0);
            assert!(ui.get_form_advanced());
            assert_eq!(ui.get_form_quake_width(), 75);
            assert!(!ui.get_profile_dirty());
            assert!(ui.get_settings_dirty());
            assert_eq!(ui.get_setting_theme(), 2);
            assert_eq!(
                controller
                    .state
                    .borrow()
                    .editor
                    .as_ref()
                    .unwrap()
                    .quake
                    .width_percent,
                75
            );
        });
    }

    #[test]
    fn saved_actions_do_not_discard_or_block_unrelated_drafts() {
        with_test_ui(|ui, controller, receive| {
            controller.begin_edit(0);
            ui.set_form_name("Unsaved terminal name".into());
            controller.profile_changed();
            ui.set_setting_theme(2);
            controller.settings_changed();
            receive_project(controller, "test-project");
            ui.set_page(0);
            controller.open_project(0);
            assert!(
                matches!(receive.try_recv().unwrap(), Work::Open { id, .. } if id == "test-project")
            );
            controller.handle(Event::Opened(Ok(())));
            assert!(controller.state.borrow().visible);
            assert!(ui.get_profile_dirty());
            assert!(ui.get_settings_dirty());

            let saved_id = controller.state.borrow().config.windows.profiles[0]
                .id
                .clone();
            controller.toggle_profile(0);
            assert!(matches!(receive.try_recv().unwrap(), Work::Toggle(id) if id == saved_id));
            assert_eq!(ui.get_form_name(), "Unsaved terminal name");
            assert!(ui.get_profile_dirty());
            assert!(ui.get_settings_dirty());
            assert_eq!(controller.unload_delay(), None);
        });
    }

    fn shortcut_response(active: bool, shortcut: Option<&str>) -> Result<Response, String> {
        Ok(Response {
            ok: true,
            shortcut_capture: Some(toolbox_core::ShortcutCaptureState {
                active,
                shortcut: shortcut.map(str::to_owned),
            }),
            ..Response::default()
        })
    }

    fn shortcut_reply(
        token: u64,
        action: ShortcutCaptureAction,
        active: bool,
        shortcut: Option<&str>,
    ) -> Event {
        Event::ShortcutCapture {
            token,
            action,
            response: shortcut_response(active, shortcut),
        }
    }

    fn acknowledge_recorder(
        controller: &Controller,
        receive: &mpsc::Receiver<Work>,
        target: i32,
    ) -> u64 {
        controller.start_shortcut_capture(target);
        let Work::ShortcutCapture {
            token,
            action: ShortcutCaptureAction::Begin,
        } = receive.try_recv().unwrap()
        else {
            panic!("expected a recorder begin request");
        };
        assert_eq!(controller.ui().get_shortcut_recording(), 0);
        assert_eq!(controller.ui().get_shortcut_pending(), target);
        controller.handle(shortcut_reply(
            token,
            ShortcutCaptureAction::Begin,
            true,
            None,
        ));
        assert_eq!(controller.ui().get_shortcut_recording(), target);
        assert_eq!(controller.ui().get_shortcut_pending(), 0);
        token
    }

    #[test]
    fn shortcut_recording_and_validation_never_commit_invalid_drafts() {
        with_test_ui(|ui, controller, receive| {
            ui.set_page(1);
            controller.begin_edit(0);
            let token = acknowledge_recorder(controller, receive, 1);
            controller.record_shortcut(
                &char::from(slint::platform::Key::Control).to_string(),
                true,
                false,
                false,
                false,
            );
            assert_eq!(ui.get_shortcut_recording(), 1);
            assert!(ui.get_form_hotkey().is_empty());
            controller.record_shortcut(
                &char::from(slint::platform::Key::F4).to_string(),
                false,
                false,
                false,
                false,
            );
            assert!(
                matches!(receive.try_recv().unwrap(), Work::ShortcutCapture { token: ended, action: ShortcutCaptureAction::End } if ended == token)
            );
            assert_eq!(ui.get_shortcut_recording(), 0);
            assert!(ui.get_form_hotkey_error().contains("VS Code"));
            controller.save_profile();
            assert!(receive.try_recv().is_err());
            assert_eq!(ui.get_form_hotkey(), "F4");
            assert!(
                controller.state.borrow().config.windows.profiles[0]
                    .hotkey
                    .is_empty()
            );
            assert!(ui.get_profile_dirty());
            acknowledge_recorder(controller, receive, 1);
            controller.record_shortcut(
                &char::from(slint::platform::Key::Backspace).to_string(),
                false,
                false,
                false,
                false,
            );
            assert!(ui.get_form_hotkey().is_empty());
            assert!(ui.get_form_hotkey_error().is_empty());
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ShortcutCapture {
                    action: ShortcutCaptureAction::End,
                    ..
                }
            ));
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn shortcut_recording_works_for_memos_devtools_and_stays_on_settings_page() {
        with_test_ui(|ui, controller, receive| {
            // Recording Screenshot, Emoji, Memos, and DevTools from Settings -> Global Shortcuts
            // must succeed and stay on the Settings page instead of jumping away.
            // On macOS, Slint swaps Control/Meta so Meta represents physical Ctrl.
            let (control, meta) = if Platform::current() == Platform::Macos {
                (false, true)
            } else {
                (true, false)
            };
            ui.set_page(2);
            ui.set_settings_category(1);

            acknowledge_recorder(controller, receive, 3);
            controller.record_shortcut("s", control, true, false, meta);
            let _ = receive.try_recv();
            assert_eq!(ui.get_setting_screenshot_hotkey(), "Ctrl+Alt+S");
            assert_eq!(ui.get_page(), 2);

            acknowledge_recorder(controller, receive, 4);
            controller.record_shortcut("j", control, true, false, meta);
            let _ = receive.try_recv();
            assert_eq!(ui.get_setting_emoji_hotkey(), "Ctrl+Alt+J");
            assert_eq!(ui.get_page(), 2);

            acknowledge_recorder(controller, receive, 5);
            controller.record_shortcut("m", control, true, false, meta);
            let _ = receive.try_recv();
            assert_eq!(ui.get_setting_memos_hotkey(), "Ctrl+Alt+M");
            assert_eq!(ui.get_page(), 2);

            acknowledge_recorder(controller, receive, 6);
            controller.record_shortcut("d", control, true, false, meta);
            let _ = receive.try_recv();
            assert_eq!(ui.get_setting_devtools_hotkey(), "Ctrl+Alt+D");
            assert_eq!(ui.get_page(), 2);

            // Recording directly from Memos (page 8) and DevTools (page 9) workspace pages.
            ui.set_page(8);
            acknowledge_recorder(controller, receive, 5);
            controller.record_shortcut("k", control, true, false, meta);
            let _ = receive.try_recv();
            assert_eq!(ui.get_setting_memos_hotkey(), "Ctrl+Alt+K");
            assert_eq!(ui.get_page(), 8);

            ui.set_page(9);
            acknowledge_recorder(controller, receive, 6);
            controller.record_shortcut("l", control, true, false, meta);
            let _ = receive.try_recv();
            assert_eq!(ui.get_setting_devtools_hotkey(), "Ctrl+Alt+L");
            assert_eq!(ui.get_page(), 9);
        });
    }

    #[test]
    fn registered_shortcuts_wait_for_ack_and_only_one_capture_poll_is_in_flight() {
        with_test_ui(|ui, controller, receive| {
            ui.set_page(1);
            controller.begin_edit(0);
            controller.start_shortcut_capture(1);
            let Work::ShortcutCapture {
                token,
                action: ShortcutCaptureAction::Begin,
            } = receive.try_recv().unwrap()
            else {
                panic!("expected Begin");
            };
            controller.record_shortcut("s", true, false, false, false);
            controller.poll_shortcut_capture();
            assert_eq!(ui.get_shortcut_recording(), 0);
            assert!(ui.get_form_hotkey().is_empty());
            assert!(receive.try_recv().is_err());
            controller.handle(shortcut_reply(
                token,
                ShortcutCaptureAction::Begin,
                true,
                None,
            ));
            controller.poll_shortcut_capture();
            controller.poll_shortcut_capture();
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ShortcutCapture {
                    action: ShortcutCaptureAction::Poll,
                    ..
                }
            ));
            assert!(receive.try_recv().is_err());
            controller.handle(shortcut_reply(
                token,
                ShortcutCaptureAction::Poll,
                true,
                Some("F4"),
            ));
            assert_eq!(ui.get_form_hotkey(), "F4");
            assert!(ui.get_form_hotkey_error().contains("VS Code"));
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ShortcutCapture {
                    action: ShortcutCaptureAction::End,
                    ..
                }
            ));
            assert_eq!(ui.get_shortcut_recording(), 0);
            assert!(controller.state.borrow().shortcut_capture.is_none());
            controller.handle(shortcut_reply(
                token,
                ShortcutCaptureAction::Poll,
                true,
                Some("F5"),
            ));
            assert_eq!(
                ui.get_form_hotkey(),
                "F4",
                "late responses cannot replace the recorded draft"
            );
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn capture_deadline_rejects_a_late_begin_ack_and_expires_a_pending_begin() {
        with_test_ui(|ui, controller, receive| {
            ui.set_page(1);
            controller.begin_edit(0);
            let original = ui.get_form_hotkey();
            controller.start_shortcut_capture(1);
            let session = controller.state.borrow().shortcut_capture.unwrap();
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ShortcutCapture {
                    action: ShortcutCaptureAction::Begin,
                    ..
                }
            ));
            assert_eq!(
                session.deadline,
                session.requested_at + SHORTCUT_CAPTURE_TIMEOUT
            );
            controller.receive_shortcut_capture_at(
                session.token,
                ShortcutCaptureAction::Begin,
                shortcut_response(true, Some("F4")),
                session.deadline,
            );
            assert_eq!(ui.get_shortcut_recording(), 0);
            assert_eq!(ui.get_shortcut_pending(), 0);
            assert_eq!(ui.get_form_hotkey(), original);
            assert!(!ui.get_profile_dirty());
            assert!(controller.state.borrow().shortcut_capture.is_none());
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ShortcutCapture {
                    action: ShortcutCaptureAction::End,
                    ..
                }
            ));

            controller.start_shortcut_capture(1);
            let pending = controller.state.borrow().shortcut_capture.unwrap();
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ShortcutCapture {
                    action: ShortcutCaptureAction::Begin,
                    ..
                }
            ));
            controller.poll_shortcut_capture_at(pending.deadline);
            assert_eq!(ui.get_shortcut_pending(), 0);
            assert!(controller.state.borrow().shortcut_capture.is_none());
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ShortcutCapture {
                    action: ShortcutCaptureAction::End,
                    ..
                }
            ));
            controller.receive_shortcut_capture_at(
                pending.token,
                ShortcutCaptureAction::Begin,
                shortcut_response(true, Some("F5")),
                pending.deadline + Duration::from_millis(1),
            );
            assert_eq!(ui.get_form_hotkey(), original);
            assert_eq!(ui.get_shortcut_recording(), 0);
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn capture_deadline_uses_poll_enqueue_time_and_expires_while_a_reply_is_pending() {
        with_test_ui(|ui, controller, receive| {
            ui.set_page(1);
            controller.begin_edit(0);
            let original = ui.get_form_hotkey();
            let token = acknowledge_recorder(controller, receive, 1);
            let started = controller
                .state
                .borrow()
                .shortcut_capture
                .unwrap()
                .requested_at;
            let sent = started + Duration::from_millis(300);
            controller.poll_shortcut_capture_at(sent);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ShortcutCapture {
                    action: ShortcutCaptureAction::Poll,
                    ..
                }
            ));
            let previous_deadline = controller.state.borrow().shortcut_capture.unwrap().deadline;
            assert_eq!(previous_deadline, started + SHORTCUT_CAPTURE_TIMEOUT);
            controller.receive_shortcut_capture_at(
                token,
                ShortcutCaptureAction::Poll,
                shortcut_response(true, None),
                started + Duration::from_millis(700),
            );
            let renewed_deadline = controller.state.borrow().shortcut_capture.unwrap().deadline;
            assert_eq!(renewed_deadline, sent + SHORTCUT_CAPTURE_TIMEOUT);
            controller.poll_shortcut_capture_at(started + Duration::from_millis(900));
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ShortcutCapture {
                    action: ShortcutCaptureAction::Poll,
                    ..
                }
            ));
            controller.poll_shortcut_capture_at(started + Duration::from_millis(1500));
            assert!(
                receive.try_recv().is_err(),
                "one pending poll must not enqueue more requests"
            );
            controller.poll_shortcut_capture_at(renewed_deadline);
            assert!(controller.state.borrow().shortcut_capture.is_none());
            assert_eq!(ui.get_shortcut_recording(), 0);
            assert_eq!(ui.get_form_hotkey(), original);
            assert!(!ui.get_profile_dirty());
            assert!(!ui.get_form_hotkey_error().is_empty());
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ShortcutCapture {
                    action: ShortcutCaptureAction::End,
                    ..
                }
            ));
            controller.receive_shortcut_capture_at(
                token,
                ShortcutCaptureAction::Poll,
                shortcut_response(true, Some("F4")),
                renewed_deadline + Duration::from_millis(100),
            );
            assert_eq!(ui.get_form_hotkey(), original);
            assert_eq!(ui.get_shortcut_recording(), 0);
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn cancelled_or_failed_capture_keeps_drafts_and_old_responses_cannot_revive_it() {
        with_test_ui(|ui, controller, receive| {
            ui.set_page(1);
            controller.begin_edit(0);
            ui.set_form_hotkey("Ctrl+Alt+T".into());
            controller.profile_changed();
            controller.start_shortcut_capture(1);
            let Work::ShortcutCapture { token: old, .. } = receive.try_recv().unwrap() else {
                panic!("expected Begin");
            };
            controller.navigate(2);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ShortcutCapture {
                    action: ShortcutCaptureAction::End,
                    ..
                }
            ));
            controller.handle(shortcut_reply(
                old,
                ShortcutCaptureAction::Begin,
                true,
                None,
            ));
            assert_eq!(ui.get_shortcut_recording(), 0);
            assert_eq!(ui.get_form_hotkey(), "Ctrl+Alt+T");
            assert!(ui.get_profile_dirty());
            let original = ui.get_setting_hotkey();
            let current = acknowledge_recorder(controller, receive, 2);
            assert_ne!(current, old);
            controller.handle(shortcut_reply(
                old,
                ShortcutCaptureAction::Poll,
                true,
                Some("F8"),
            ));
            assert_eq!(ui.get_shortcut_recording(), 2);
            assert_eq!(ui.get_setting_hotkey(), original);
            controller.handle(shortcut_reply(
                current,
                ShortcutCaptureAction::Poll,
                false,
                None,
            ));
            assert_eq!(ui.get_shortcut_recording(), 0);
            assert_eq!(ui.get_setting_hotkey(), original);
            assert!(!ui.get_setting_hotkey_error().is_empty());
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ShortcutCapture {
                    action: ShortcutCaptureAction::End,
                    ..
                }
            ));
            let current = acknowledge_recorder(controller, receive, 2);
            controller.handle(Event::ShortcutCapture {
                token: current,
                action: ShortcutCaptureAction::Poll,
                response: Err("Host disconnected".into()),
            });
            assert_eq!(ui.get_shortcut_recording(), 0);
            assert_eq!(ui.get_setting_hotkey(), original);
            assert!(ui.get_setting_hotkey_error().contains("Host disconnected"));
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ShortcutCapture {
                    action: ShortcutCaptureAction::End,
                    ..
                }
            ));
            acknowledge_recorder(controller, receive, 2);
            controller.record_shortcut(
                &char::from(slint::platform::Key::Escape).to_string(),
                false,
                false,
                false,
                false,
            );
            assert_eq!(ui.get_setting_hotkey(), original);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::ShortcutCapture {
                    action: ShortcutCaptureAction::End,
                    ..
                }
            ));
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn closing_during_capture_delivers_end_before_releasing_the_ui() {
        with_test_ui(|ui, controller, receive| {
            ui.set_page(2);
            let token = acknowledge_recorder(controller, receive, 2);
            controller.close_manager();
            assert_eq!(ui.get_shortcut_recording(), 0);
            assert!(!controller.state.borrow().visible);
            assert_eq!(controller.unload_delay(), None);
            assert!(
                matches!(receive.try_recv().unwrap(), Work::ShortcutCapture { token: ended, action: ShortcutCaptureAction::End } if ended == token)
            );
            controller.handle(shortcut_reply(
                token,
                ShortcutCaptureAction::End,
                false,
                None,
            ));
            assert_eq!(controller.unload_delay(), Some(Duration::ZERO));
            assert!(!ui.get_settings_dirty());
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn recorder_keyboard_input_precedes_navigation_save_and_escape_close() {
        with_test_ui(|ui, controller, _| {
            use slint::platform::{Key, WindowEvent};
            use std::cell::Cell;
            ui.set_page(1);
            controller.begin_edit(0);
            ui.window().set_size(slint::LogicalSize::new(1120.0, 780.0));
            ui.show().unwrap();
            ui.invoke_focus_shortcut_recorder();
            ui.set_shortcut_recording(1);
            let gestures = Rc::new(RefCell::new(Vec::new()));
            let captured = gestures.clone();
            ui.on_record_shortcut(move |text, control, _, _, meta| {
                captured
                    .borrow_mut()
                    .push((text.to_string(), control || meta))
            });
            let navigation = Rc::new(Cell::new(0));
            let navigated = navigation.clone();
            ui.on_navigate(move |_| navigated.set(navigated.get() + 1));
            let saves = Rc::new(Cell::new(0));
            let saved = saves.clone();
            ui.on_save_profile(move || saved.set(saved.get() + 1));
            let dismissals = Rc::new(Cell::new(0));
            let dismissed = dismissals.clone();
            ui.on_dismiss(move || dismissed.set(dismissed.get() + 1));
            let cancellations = Rc::new(Cell::new(0));
            let cancelled = cancellations.clone();
            ui.on_start_shortcut(move |target| {
                if target == 0 {
                    cancelled.set(cancelled.get() + 1);
                }
            });
            ui.window().dispatch_event(WindowEvent::KeyPressed {
                text: Key::Control.into(),
            });
            for text in ["s", "1"] {
                ui.window()
                    .dispatch_event(WindowEvent::KeyPressed { text: text.into() });
                ui.window()
                    .dispatch_event(WindowEvent::KeyReleased { text: text.into() });
            }
            ui.window().dispatch_event(WindowEvent::KeyReleased {
                text: Key::Control.into(),
            });
            ui.window().dispatch_event(WindowEvent::KeyPressed {
                text: Key::Escape.into(),
            });
            assert!(gestures.borrow().contains(&("s".into(), true)));
            assert!(gestures.borrow().contains(&("1".into(), true)));
            assert_eq!(saves.get(), 0);
            assert_eq!(navigation.get(), 0);
            assert_eq!(dismissals.get(), 0);
            assert_eq!(cancellations.get(), 1);
        });
    }

    #[test]
    fn recorder_distinguishes_window_activation_from_moving_to_another_field() {
        with_test_ui(|ui, controller, _| {
            use slint::platform::WindowEvent;
            use std::cell::Cell;
            ui.set_page(1);
            controller.begin_edit(0);
            ui.window().set_size(slint::LogicalSize::new(1120.0, 780.0));
            ui.show().unwrap();
            ui.window()
                .dispatch_event(WindowEvent::WindowActiveChanged(true));
            ui.invoke_focus_shortcut_recorder();
            ui.set_shortcut_recording(1);
            let losses = Rc::new(Cell::new(0));
            let lost = losses.clone();
            ui.on_shortcut_focus_lost(move || lost.set(lost.get() + 1));
            ui.window()
                .dispatch_event(WindowEvent::WindowActiveChanged(false));
            assert_eq!(
                losses.get(),
                0,
                "native activation must use the real window focus check"
            );
            assert_eq!(ui.get_shortcut_recording(), 1);
            ui.window()
                .dispatch_event(WindowEvent::WindowActiveChanged(true));
            ui.invoke_focus_profile_editor();
            assert_eq!(
                losses.get(),
                1,
                "moving to a form field must cancel recording"
            );
        });
    }

    #[test]
    fn invalid_settings_reveal_and_focus_the_field_after_a_search() {
        with_test_ui(|ui, controller, receive| {
            use slint::platform::WindowEvent;
            ui.set_page(2);
            ui.window().set_size(slint::LogicalSize::new(800.0, 580.0));
            ui.show().unwrap();
            ui.on_text_matches(|query, text| text_matches(&query, &text));
            ui.set_settings_query("appearance".into());
            ui.set_setting_hotkey("F4".into());
            controller.settings_changed();
            controller.save_settings();
            assert!(ui.get_settings_query().is_empty());
            // The shortcut lives in the recent projects category.
            assert_eq!(ui.get_settings_category(), 1);
            assert!(!ui.get_setting_hotkey_error().is_empty());
            assert!(receive.try_recv().is_err());
            ui.window()
                .dispatch_event(WindowEvent::KeyPressed { text: "x".into() });
            assert!(
                ui.get_setting_hotkey().contains('x'),
                "the invalid shortcut field must receive typing"
            );
            assert!(ui.get_settings_query().is_empty());
            ui.set_setting_hotkey("Ctrl+Alt+Space".into());
            ui.set_setting_idle("9999".into());
            ui.set_settings_query("appearance".into());
            controller.save_settings();
            assert!(!ui.get_setting_idle_error().is_empty());
            ui.window()
                .dispatch_event(WindowEvent::KeyPressed { text: "1".into() });
            assert_ne!(
                ui.get_setting_idle(),
                "9999",
                "the invalid timeout field must receive typing"
            );
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn settings_field_errors_follow_each_edit_before_saving() {
        with_test_ui(|ui, controller, receive| {
            ui.set_page(2);
            ui.set_setting_hotkey("F4".into());
            controller.settings_changed();
            assert!(
                !ui.get_setting_hotkey_error().is_empty(),
                "a conflict is reported next to the field while editing"
            );
            ui.set_setting_hotkey("Ctrl+Alt+Space".into());
            controller.settings_changed();
            assert!(ui.get_setting_hotkey_error().is_empty());
            ui.set_setting_idle("abc".into());
            controller.settings_changed();
            assert!(!ui.get_setting_idle_error().is_empty());
            ui.set_setting_idle("60".into());
            controller.settings_changed();
            assert!(ui.get_setting_idle_error().is_empty());
            assert!(receive.try_recv().is_err(), "editing never saves");
        });
    }

    #[test]
    fn launcher_full_path_preview_uses_alt_enter_and_escape_before_dismissal() {
        with_test_ui(|_, controller, _| {
            use slint::platform::{Key, WindowEvent};
            use std::cell::Cell;
            let launcher = controller.launcher();
            launcher.set_loaded(true);
            launcher.set_projects(ModelRc::new(VecModel::from(vec![ProjectRow {
                name: "Remote workspace".into(),
                location: "vscode-remote://ssh-remote+server/home/sean/very/long/project/location"
                    .into(),
                ..ProjectRow::default()
            }])));
            launcher.set_selected_project(0);
            launcher
                .window()
                .set_size(slint::LogicalSize::new(760.0, 432.0));
            launcher.show().unwrap();
            launcher.invoke_focus_search();
            let opens = Rc::new(Cell::new(0));
            let opened = opens.clone();
            launcher.on_open_project(move |_| opened.set(opened.get() + 1));
            let dismissals = Rc::new(Cell::new(0));
            let dismissed = dismissals.clone();
            launcher.on_dismiss(move || dismissed.set(dismissed.get() + 1));
            launcher.window().dispatch_event(WindowEvent::KeyPressed {
                text: Key::Alt.into(),
            });
            launcher.window().dispatch_event(WindowEvent::KeyPressed {
                text: Key::Return.into(),
            });
            launcher.window().dispatch_event(WindowEvent::KeyReleased {
                text: Key::Return.into(),
            });
            launcher.window().dispatch_event(WindowEvent::KeyReleased {
                text: Key::Alt.into(),
            });
            assert!(launcher.get_details_expanded());
            assert_eq!(opens.get(), 0);
            launcher.window().dispatch_event(WindowEvent::KeyPressed {
                text: Key::Escape.into(),
            });
            launcher.window().dispatch_event(WindowEvent::KeyReleased {
                text: Key::Escape.into(),
            });
            assert!(!launcher.get_details_expanded());
            assert_eq!(dismissals.get(), 0);
            launcher.window().dispatch_event(WindowEvent::KeyPressed {
                text: Key::Escape.into(),
            });
            assert_eq!(dismissals.get(), 1);
            launcher.window().dispatch_event(WindowEvent::KeyReleased {
                text: Key::Escape.into(),
            });

            // A search without results hides the details; Esc then dismisses at once.
            launcher.set_details_expanded(true);
            launcher.set_projects(ModelRc::new(VecModel::from(Vec::<ProjectRow>::new())));
            launcher.set_selected_project(-1);
            launcher.window().dispatch_event(WindowEvent::KeyPressed {
                text: Key::Escape.into(),
            });
            assert_eq!(dismissals.get(), 2);
            assert!(!launcher.get_details_expanded());
        });
    }

    #[test]
    fn destructive_confirmations_name_the_action_in_the_current_language() {
        with_test_ui(|ui, controller, _| {
            controller.begin_edit(0);
            controller.delete_profile();
            assert_eq!(ui.get_confirm_accept_label(), "删除应用配置");
            assert!(ui.get_confirm_destructive());
            ui.set_setting_language(1);
            controller.settings_changed();
            assert_eq!(ui.get_confirm_accept_label(), "Delete app configuration");
            assert_eq!(ui.get_confirm_cancel_label(), "Cancel");
        });
    }

    #[test]
    fn bundled_translations_follow_preview_and_discard_on_both_surfaces() {
        with_test_ui(|ui, controller, _| {
            // This default is a compiled Slint @tr binding, not a Rust lookup.
            assert_eq!(ui.get_status_message(), "正在连接…");
            assert_eq!(controller.launcher().get_status_message(), "正在连接…");
            controller.begin_edit(0);
            ui.set_launch_args("[unfinished".into());
            controller.profile_changed();

            ui.set_setting_language(1);
            controller.settings_changed();
            assert_eq!(ui.get_status_message(), "Connecting…");
            assert_eq!(controller.launcher().get_status_message(), "Connecting…");
            assert_eq!(controller.state.borrow().config.general.language, "zh-CN");

            controller.reset_settings();
            assert_eq!(ui.get_confirm_title(), "Discard settings changes?");
            controller.confirm(true);
            assert_eq!(controller.locale(), Locale::ZhCn);
            assert_eq!(ui.get_status_message(), "正在连接…");
            assert_eq!(controller.launcher().get_status_message(), "正在连接…");
            assert_eq!(ui.get_launch_args(), "[unfinished");
            assert!(ui.get_profile_dirty());
        });
    }

    #[test]
    fn language_changes_rerender_existing_messages_projects_and_imports() {
        with_test_ui(|ui, controller, receive| {
            receive_project(controller, "project-{literal}");
            ui.set_project_total(2);
            controller.say(messages::config_exported(r"C:\backup\{literal}.json"));
            ui.set_setting_language(1);
            controller.settings_changed();
            assert_eq!(ui.get_project_message(), "1 shown · 2 recent projects");
            assert_eq!(
                controller.launcher().get_project_message(),
                ui.get_project_message()
            );
            assert_eq!(
                ui.get_status_message(),
                r"Exported: C:\backup\{literal}.json"
            );
            // Re-rendering translations must not dispatch a discovery or host request.
            assert!(receive.try_recv().is_err());

            controller.handle(Event::Imported(Ok(Some(ImportedConfig {
                profiles: Vec::new(),
                config: Config::default(),
                filename: r"C:\backup\{literal}.json".into(),
            }))));
            assert!(ui.get_import_summary().contains("0 application profiles"));
            ui.set_setting_language(0);
            controller.settings_changed();
            assert_eq!(ui.get_project_message(), "显示 1 项 · 共 2 个最近项目");
            assert!(ui.get_import_summary().contains("共 0 个应用配置"));
            assert!(
                ui.get_import_summary()
                    .contains(r"C:\backup\{literal}.json")
            );
            assert_eq!(ui.get_status_message(), "配置已读取，请预览后应用。");
        });
    }

    #[test]
    fn settings_preview_rerenders_language_only_when_it_changes() {
        with_test_ui(|ui, controller, _| {
            assert_eq!(controller.state.borrow().applied_language, Locale::ZhCn);
            ui.set_setting_language(1);
            controller.settings_changed();
            assert_eq!(controller.state.borrow().applied_language, Locale::En);
            ui.set_setting_hotkey("Ctrl+Alt+K".into());
            controller.settings_changed();
            assert_eq!(controller.state.borrow().applied_language, Locale::En);
            ui.set_setting_language(0);
            controller.settings_changed();
            assert_eq!(controller.state.borrow().applied_language, Locale::ZhCn);
        });
    }

    #[test]
    fn worker_messages_use_current_locale_and_external_errors_stay_verbatim() {
        with_test_ui(|ui, controller, _| {
            // Construct the result before switching, as a background worker does.
            let event = Event::PathPicked {
                kind: 0,
                path: Err(messages::file_dialog_failed("portal {literal}").into()),
            };
            ui.set_setting_language(1);
            controller.settings_changed();
            controller.handle(event);
            assert_eq!(
                ui.get_status_message(),
                "File dialog failed: portal {literal}"
            );
            assert!(ui.get_status_error());

            ui.set_setting_language(0);
            controller.settings_changed();
            assert_eq!(ui.get_status_message(), "文件选择器失败：portal {literal}");
            assert_eq!(ui.get_diagnostic_error(), ui.get_status_message());
            assert!(ui.get_status_error());

            controller.error("backend: {path} / OS error 42");
            ui.set_setting_language(1);
            controller.settings_changed();
            assert_eq!(ui.get_status_message(), "backend: {path} / OS error 42");
            assert_eq!(ui.get_diagnostic_error(), ui.get_status_message());
            assert!(ui.get_status_error());
        });
    }

    #[test]
    fn skills_request_errors_survive_language_preview_until_a_successful_refresh() {
        with_test_ui(|ui, controller, _| {
            let skills = ui.global::<SkillsState>();
            controller.receive_skills(Ok(Response::default()), false);
            assert_eq!(skills.get_error_text(), "宿主未返回技能状态");
            ui.set_setting_language(1);
            controller.settings_changed();
            assert_eq!(skills.get_error_text(), "Host returned no skills state");

            controller.receive_skills(Err("backend {literal} / error".into()), false);
            ui.set_setting_language(0);
            controller.settings_changed();
            assert_eq!(skills.get_error_text(), "backend {literal} / error");
            controller.receive_skills(
                Ok(Response {
                    skills: Some(toolbox_core::skills::SkillsSnapshot::default()),
                    ..Response::default()
                }),
                false,
            );
            assert_eq!(skills.get_error_text(), "");
        });
    }

    #[test]
    fn theme_preview_reaches_both_surfaces_and_discard_preserves_app_drafts() {
        with_test_ui(|ui, controller, _| {
            controller.state.borrow_mut().config.general.theme = ThemePreference::Light;
            controller.sync_settings();
            controller.begin_edit(0);
            ui.set_launch_args("[unfinished".into());
            controller.profile_changed();

            ui.set_setting_theme(2);
            controller.settings_changed();
            assert!(ui.global::<Theme>().get_dark());
            assert!(controller.launcher().global::<Theme>().get_dark());
            assert!(ui.get_settings_dirty());
            assert_eq!(
                controller.state.borrow().config.general.theme,
                ThemePreference::Light
            );
            assert_eq!(
                controller.settings_config().unwrap().general.theme,
                ThemePreference::Dark
            );

            controller.reset_settings();
            controller.confirm(true);
            assert_eq!(ui.get_setting_theme(), 1);
            assert!(!ui.global::<Theme>().get_dark());
            assert!(!controller.launcher().global::<Theme>().get_dark());
            assert!(!ui.get_settings_dirty());
            assert!(ui.get_profile_dirty());
            assert_eq!(ui.get_launch_args(), "[unfinished");

            ui.set_setting_theme(0);
            controller.settings_changed();
            assert_eq!(
                ui.global::<Palette>().get_color_scheme(),
                slint::language::ColorScheme::Unknown
            );
            assert_eq!(
                controller.launcher().global::<Palette>().get_color_scheme(),
                slint::language::ColorScheme::Unknown
            );
        });
    }

    #[test]
    fn saving_quake_options_preserves_launch_arguments_and_pending_theme() {
        with_test_ui(|ui, controller, receive| {
            controller.begin_edit(0);
            ui.set_form_platform(0);
            ui.set_form_quake_enabled(true);
            ui.set_form_quake_edge(3);
            ui.set_form_quake_alignment(2);
            ui.set_form_quake_width(40);
            ui.set_form_quake_height(75);
            ui.set_form_quake_monitor(1);
            ui.set_form_quake_topmost(true);
            ui.set_form_quake_auto_hide(true);
            ui.set_launch_args(r#"["literal path with spaces", "$(not-a-shell)"]"#.into());
            controller.profile_changed();
            ui.set_setting_theme(2);
            controller.settings_changed();
            controller.save_profile();

            let Work::Save { config, kind, .. } = receive.try_recv().unwrap() else {
                panic!("Expected a validated app save");
            };
            assert_eq!(kind, SaveKind::Profile);
            assert_eq!(config.general.theme, ThemePreference::System);
            let profile = &config.windows.profiles[0];
            assert!(profile.quake.enabled);
            assert_eq!(profile.quake.edge, toolbox_core::QuakeEdge::Right);
            assert_eq!(profile.quake.alignment, toolbox_core::QuakeAlignment::End);
            assert_eq!(
                (profile.quake.width_percent, profile.quake.height_percent),
                (40, 75)
            );
            assert_eq!(
                profile.quake.monitor,
                toolbox_core::QuakeMonitor::Foreground
            );
            assert!(profile.quake.always_on_top);
            assert!(profile.quake.hide_on_focus_loss);
            assert_eq!(
                profile.launch[0].args,
                ["literal path with spaces", "$(not-a-shell)"]
            );
            controller.handle(Event::Saved {
                response: Ok(Response {
                    ok: true,
                    revision: 2,
                    ..Response::default()
                }),
                config,
                kind,
            });
            assert!(ui.get_settings_dirty());
            assert!(ui.global::<Theme>().get_dark());
            assert_eq!(ui.get_form_quake_width(), 40);
            assert!(!ui.get_profile_dirty());
        });
    }

    #[test]
    fn wezterm_dropdown_hint_tracks_candidate_edits_without_rewriting_launch_settings() {
        with_test_ui(|ui, controller, receive| {
            controller.begin_edit(0);
            ui.set_form_platform(0);
            ui.set_form_hotkey("Ctrl+Alt+T".into());
            ui.set_form_quake_enabled(true);
            ui.set_launch_executable(r"D:\Terminal\wezterm-gui.exe".into());
            ui.set_launch_args(r#"["start", "--", "bash", "-l"]"#.into());
            ui.set_launch_cwd(r"D:\My Projects".into());
            controller.profile_changed();
            assert!(ui.get_form_wezterm_dropdown());

            controller.add_candidate();
            assert!(!ui.get_form_wezterm_dropdown());
            ui.set_launch_executable("wezterm.exe".into());
            controller.profile_changed();
            assert!(ui.get_form_wezterm_dropdown());
            ui.set_launch_executable("pwsh.exe".into());
            controller.profile_changed();
            assert!(!ui.get_form_wezterm_dropdown());
            controller.remove_candidate();
            assert!(ui.get_form_wezterm_dropdown());

            ui.set_form_platform(1);
            controller.profile_changed();
            assert!(!ui.get_form_wezterm_dropdown());
            ui.set_form_platform(0);
            controller.profile_changed();
            assert!(ui.get_form_wezterm_dropdown());
            controller.save_profile();

            let Work::Save { config, .. } = receive.try_recv().unwrap() else {
                panic!("Expected a validated app save");
            };
            let profile = &config.windows.profiles[0];
            assert_eq!(profile.hotkey, "Ctrl+Alt+T");
            assert_eq!(profile.launch[0].executable, r"D:\Terminal\wezterm-gui.exe");
            assert_eq!(profile.launch[0].args, ["start", "--", "bash", "-l"]);
            assert_eq!(profile.launch[0].cwd.as_deref(), Some(r"D:\My Projects"));
            assert_eq!(
                profile.matcher,
                controller.state.borrow().config.windows.profiles[0].matcher
            );
        });
    }

    #[test]
    fn browsing_a_program_refreshes_the_wezterm_dropdown_hint() {
        with_test_ui(|ui, controller, _| {
            controller.begin_edit(0);
            ui.set_form_platform(0);
            controller.handle(Event::PathPicked {
                kind: 0,
                path: Ok(Some(r"C:\WezTerm\wezterm-gui.exe".into())),
            });
            assert!(ui.get_form_wezterm_dropdown());
            controller.handle(Event::PathPicked {
                kind: 0,
                path: Ok(Some(r"C:\Editor\Code.exe".into())),
            });
            assert!(!ui.get_form_wezterm_dropdown());
        });
    }

    #[test]
    fn unsupported_quake_controls_cannot_leak_across_platform_edits() {
        with_test_ui(|ui, controller, receive| {
            controller.begin_edit(0);
            ui.set_form_platform(0);
            ui.set_form_quake_enabled(true);
            ui.set_form_quake_topmost(true);
            ui.set_form_quake_auto_hide(true);
            ui.set_form_platform(1);
            controller.profile_changed();
            assert!(!ui.get_form_quake_topmost());
            assert!(!ui.get_form_quake_auto_hide());
            ui.set_form_quake_width(0);
            controller.save_profile();
            assert!(ui.get_status_error());
            assert!(receive.try_recv().is_err());
            assert!(ui.get_profile_dirty());
        });
    }

    #[test]
    fn explicit_close_bypasses_cache_but_never_unloads_a_visible_or_busy_surface() {
        with_test_ui(|ui, controller, _| {
            controller.state.borrow_mut().config.ui.idle_seconds = 60;
            controller.state.borrow_mut().visible = false;
            controller.state.borrow_mut().launcher_visible = true;
            controller.hide_launcher();
            assert_eq!(controller.unload_delay(), Some(Duration::from_secs(60)));

            controller.state.borrow_mut().launcher_visible = true;
            controller.close_launcher();
            assert_eq!(controller.unload_delay(), Some(Duration::ZERO));
            controller.state.borrow_mut().visible = true;
            assert_eq!(controller.unload_delay(), None);
            controller.state.borrow_mut().visible = false;
            ui.set_project_opening(true);
            assert_eq!(controller.unload_delay(), None);
            ui.set_project_opening(false);
            ui.set_saving(true);
            assert_eq!(controller.unload_delay(), None);
            ui.set_saving(false);
            controller.state.borrow_mut().dialog_open = true;
            assert_eq!(controller.unload_delay(), None);
            controller.state.borrow_mut().dialog_open = false;
            ui.set_profile_dirty(true);
            assert_eq!(controller.unload_delay(), None);
            ui.set_profile_dirty(false);
            assert_eq!(controller.unload_delay(), Some(Duration::ZERO));
            controller.show(UiPage::Settings, false).unwrap();
            assert_eq!(controller.unload_delay(), None);
            assert!(!controller.state.borrow().release_requested);
        });
    }

    #[test]
    fn cancelling_close_keeps_drafts_and_confirming_releases_memory() {
        with_test_ui(|ui, controller, _| {
            controller.state.borrow_mut().config.ui.idle_seconds = 60;
            controller.begin_edit(0);
            ui.set_form_name("Unsaved application".into());
            controller.profile_changed();
            controller.dismiss();
            assert!(ui.get_confirm_visible());
            controller.confirm(false);
            assert!(controller.state.borrow().visible);
            assert!(ui.get_profile_dirty());
            assert_eq!(controller.unload_delay(), None);
            controller.dismiss();
            controller.confirm(true);
            assert!(!ui.get_profile_dirty());
            assert!(!controller.state.borrow().visible);
            assert_eq!(controller.unload_delay(), Some(Duration::ZERO));
        });
    }

    #[test]
    fn committed_exit_rejects_readiness_and_activation_instead_of_losing_a_summon() {
        with_test_ui(|_ui, controller, receive| {
            controller.state.borrow_mut().visible = false;
            controller.state.borrow_mut().exit_requested = true;
            let (reply, ready) = mpsc::channel();
            controller.handle(Event::Ready { reply });
            let response = ready.recv().unwrap();
            assert!(!response.ok);
            assert_eq!(response.message, "UI is closing");
            for page in [UiPage::Projects, UiPage::Settings] {
                let (reply, shown) = mpsc::channel();
                controller.handle(Event::Show {
                    page,
                    devtools_tool: None,
                    paste_clipboard: false,
                    reply,
                });
                let response = shown.recv().unwrap();
                assert!(!response.ok);
                assert_eq!(response.message, "UI is closing");
            }
            assert!(!controller.state.borrow().visible);
            assert!(!controller.state.borrow().launcher_visible);
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn navigating_from_another_start_page_discovers_projects() {
        with_test_ui(|ui, controller, receive| {
            ui.set_page(1);
            controller.navigate(0);
            assert_eq!(ui.get_page(), 0);
            assert!(ui.get_project_loading());
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Discover { generation: 1, query, .. } if query.is_empty()
            ));
            controller.handle(Event::Projects {
                generation: 1,
                result: Ok(vec![]),
                total: 0,
            });
            assert!(!ui.get_project_loading());
            assert!(!ui.get_project_error());
            assert_eq!(ui.get_selected_project(), -1);
        });
    }

    #[test]
    fn late_project_open_does_not_hide_new_drafts_or_other_pages() {
        with_test_ui(|ui, controller, _| {
            ui.set_page(0);
            ui.set_project_opening(true);
            controller.state.borrow_mut().project_open_target = Some(ProjectOpenTarget::Manager);
            ui.set_setting_hotkey("Ctrl+Alt+P".into());
            controller.settings_changed();
            controller.handle(Event::Opened(Ok(())));
            assert!(controller.state.borrow().visible);
            assert!(ui.get_settings_dirty());
            assert_eq!(ui.get_setting_hotkey(), "Ctrl+Alt+P");
            assert!(!ui.get_project_opening());

            controller.sync_settings();
            ui.set_page(1);
            ui.set_project_opening(true);
            controller.state.borrow_mut().project_open_target = Some(ProjectOpenTarget::Manager);
            controller.handle(Event::Opened(Ok(())));
            assert!(controller.state.borrow().visible);
            assert_eq!(ui.get_page(), 1);
        });
    }

    #[test]
    fn reload_does_not_erase_edits_started_while_the_request_is_pending() {
        with_test_ui(|ui, controller, receive| {
            ui.set_page(2);
            controller.reload_config();
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Load { force: true }
            ));
            ui.set_setting_idle("120".into());
            controller.settings_changed();
            controller.handle(Event::Loaded {
                response: Ok(Response {
                    ok: true,
                    config: Some(Config {
                        ui: toolbox_core::UiConfig { idle_seconds: 30 },
                        ..Config::default()
                    }),
                    revision: 2,
                    ..Response::default()
                }),
                force: true,
            });
            assert_eq!(ui.get_setting_idle(), "120");
            assert!(ui.get_settings_dirty());
            assert!(ui.get_status_error());
            assert_eq!(controller.state.borrow().revision, 1);
        });
    }

    #[test]
    fn resetting_settings_preserves_an_application_and_its_unparsed_candidate() {
        with_test_ui(|ui, controller, _| {
            ui.set_page(1);
            controller.begin_edit(0);
            ui.set_form_name("My terminal draft".into());
            ui.set_launch_args("[".into());
            controller.profile_changed();
            ui.set_setting_language(1);
            ui.set_setting_windows(false);
            controller.settings_changed();
            assert!(ui.get_windows_enabled());
            assert!(!ui.get_setting_windows());
            controller.reset_settings();
            assert!(ui.get_confirm_visible());
            controller.confirm(true);
            assert!(!ui.get_settings_dirty());
            assert!(ui.get_setting_windows());
            assert_eq!(controller.locale(), Locale::ZhCn);
            assert!(ui.get_profile_dirty());
            assert_eq!(ui.get_form_name(), "My terminal draft");
            assert_eq!(ui.get_launch_args(), "[");
            assert!(ui.get_editing());

            controller.edit_profile(0);
            assert!(!ui.get_confirm_visible());
            assert_eq!(ui.get_form_name(), "My terminal draft");
        });
    }

    #[test]
    fn failed_status_refresh_invalidates_previous_capabilities() {
        with_test_ui(|ui, controller, receive| {
            controller.receive_status(HostStatus {
                process_id: 42,
                backend: "test backend".into(),
                window_control: true,
                hotkeys: true,
                tray: true,
                ..HostStatus::default()
            });
            assert!(ui.get_diagnostic_loaded());
            assert!(ui.get_diagnostic_hotkeys());
            controller.refresh_status();
            controller.refresh_status();
            assert!(matches!(receive.try_recv().unwrap(), Work::Status));
            assert!(receive.try_recv().is_err());
            assert!(ui.get_diagnostic_loading());
            controller.handle(Event::Status(Err("Host disconnected".into())));
            assert!(!ui.get_diagnostic_loaded());
            assert!(!ui.get_diagnostic_loading());
            assert_eq!(ui.get_diagnostic_error(), "Host disconnected");
        });
    }

    #[test]
    fn diagnostics_summary_uses_shared_labels_and_named_arguments() {
        with_test_ui(|ui, controller, _| {
            controller.error("raw backend detail");
            controller.receive_status(HostStatus {
                process_id: 42,
                backend: "test backend".into(),
                window_control: true,
                hotkeys: false,
                tray: true,
                ..HostStatus::default()
            });
            let chinese = ui.get_diagnostics();
            assert!(chinese.contains("窗口后端：test backend"));
            assert!(chinese.contains("常驻进程：42"));
            assert!(chinese.contains("窗口控制：可用"));
            assert!(chinese.contains("全局快捷键：不可用"));
            assert!(chinese.contains("系统托盘：可用"));
            assert!(chinese.contains("最近的界面错误：\nraw backend detail"));
            assert_eq!(ui.get_diagnostic_error(), "raw backend detail");

            ui.set_setting_language(1);
            controller.settings_changed();
            let english = ui.get_diagnostics();
            assert!(english.contains("Backend: test backend"));
            assert!(english.contains("Host process: 42"));
            assert!(english.contains("Window control: Available"));
            assert!(english.contains("Global shortcuts: Unavailable"));
            assert!(english.contains("System tray: Available"));
            assert!(english.contains("Last UI error:\nraw backend detail"));
        });
    }

    fn receive_project(controller: &Controller, id: &str) {
        use toolbox_projects::{ProjectId, ProjectKind, ProjectTarget, ProviderId, RecentProject};
        controller.handle(Event::Projects {
            generation: controller.query_generation.load(Ordering::Relaxed),
            result: Ok(vec![
                RecentProject {
                    id: ProjectId(id.to_owned()),
                    provider: ProviderId("vscode".into()),
                    kind: ProjectKind::Folder,
                    target: ProjectTarget::Uri(format!("vscode-remote://ssh-remote+dev/{id}")),
                    name: id.to_owned(),
                    detail: format!("dev/{id}"),
                    recent_index: 0,
                }
                .into(),
            ]),
            total: 1,
        });
    }

    #[test]
    fn launcher_opens_projects_without_discarding_management_drafts() {
        with_test_ui(|ui, controller, receive| {
            ui.set_page(1);
            controller.begin_edit(0);
            ui.set_form_name("Keep this application draft".into());
            ui.set_launch_args("[".into());
            controller.profile_changed();
            ui.set_setting_idle("120".into());
            controller.settings_changed();
            ui.set_query("old query".into());

            controller.show(UiPage::Projects, false).unwrap();
            assert!(
                matches!(receive.try_recv().unwrap(), Work::Discover { query, .. } if query.is_empty())
            );
            assert_eq!(ui.get_page(), 1);
            assert_eq!(controller.launcher().get_query(), "");
            assert!(controller.state.borrow().visible);
            assert!(controller.state.borrow().launcher_visible);
            assert!(!ui.get_confirm_visible());

            receive_project(controller, "api-service");
            controller.open_launcher_project(0);
            assert!(
                matches!(receive.try_recv().unwrap(), Work::Open { id, .. } if id == "api-service")
            );
            controller.handle(Event::Opened(Ok(())));
            assert!(!controller.state.borrow().launcher_visible);
            assert!(controller.state.borrow().visible);
            assert!(ui.get_profile_dirty());
            assert!(ui.get_settings_dirty());
            assert_eq!(ui.get_form_name(), "Keep this application draft");
            assert_eq!(ui.get_launch_args(), "[");
            assert_eq!(ui.get_setting_idle(), "120");
            assert_eq!(ui.get_page(), 1);
            assert!(!ui.get_confirm_visible());
        });
    }

    #[test]
    fn cold_typing_and_readiness_acknowledgements_preserve_the_launcher_query() {
        with_test_ui(|ui, controller, receive| {
            ui.set_loaded(false);
            controller.show(UiPage::Projects, false).unwrap();
            let session = controller.state.borrow().launcher_session;
            controller.query_changed("pair room".into());
            assert!(receive.try_recv().is_err());
            let (reply, ready) = mpsc::channel();
            controller.handle(Event::Ready { reply });
            assert!(ready.recv().unwrap().ok);
            assert_eq!(controller.state.borrow().launcher_session, session);
            assert_eq!(controller.launcher().get_query(), "pair room");

            controller.handle(Event::Loaded {
                response: Ok(Response {
                    ok: true,
                    config: Some(Config::default()),
                    revision: 1,
                    ..Response::default()
                }),
                force: false,
            });
            assert!(
                matches!(receive.try_recv().unwrap(), Work::Discover { query, .. } if query == "pair room")
            );
            receive_project(controller, "pair-room");
            let (reply, ready) = mpsc::channel();
            controller.handle(Event::Ready { reply });
            assert!(ready.recv().unwrap().ok);
            assert_eq!(controller.launcher().get_query(), "pair room");
            assert_eq!(controller.launcher().get_selected_project(), 0);

            let (reply, shown) = mpsc::channel();
            controller.handle(Event::Show {
                page: UiPage::Projects,
                devtools_tool: None,
                paste_clipboard: false,
                reply,
            });
            assert!(shown.recv().unwrap().ok);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Load { force: false }
            ));
            assert_eq!(controller.launcher().get_query(), "");
            assert_eq!(controller.state.borrow().launcher_session, session + 1);
        });
    }

    #[test]
    fn launcher_open_failure_remains_visible_and_can_be_retried() {
        with_test_ui(|_, controller, receive| {
            controller.show(UiPage::Projects, false).unwrap();
            let _ = receive.try_recv().unwrap();
            receive_project(controller, "missing-cli");
            controller.open_launcher_project(0);
            assert!(matches!(receive.try_recv().unwrap(), Work::Open { .. }));
            controller.handle(Event::Opened(
                Err("VS Code executable was not found".into()),
            ));
            assert!(controller.state.borrow().launcher_visible);
            assert!(!controller.launcher().get_project_opening());
            assert!(controller.launcher().get_status_error());
            assert_eq!(
                controller.launcher().get_status_message(),
                "VS Code executable was not found"
            );
            controller.open_launcher_project(0);
            assert!(matches!(receive.try_recv().unwrap(), Work::Open { .. }));
        });
    }

    #[test]
    fn old_project_open_completion_cannot_hide_a_new_launcher_session() {
        with_test_ui(|ui, controller, receive| {
            ui.set_page(2);
            controller.show(UiPage::Projects, false).unwrap();
            let _ = receive.try_recv().unwrap();
            receive_project(controller, "first-project");
            controller.open_launcher_project(0);
            assert!(matches!(receive.try_recv().unwrap(), Work::Open { .. }));
            controller.hide_launcher();
            controller.show(UiPage::Projects, false).unwrap();
            assert!(matches!(receive.try_recv().unwrap(), Work::Discover { .. }));
            controller.handle(Event::Opened(Ok(())));
            assert!(controller.state.borrow().launcher_visible);
            assert!(controller.state.borrow().visible);
            assert_eq!(ui.get_page(), 2);
            assert!(!ui.get_project_opening());
        });
    }

    #[test]
    fn launcher_focus_loss_dismisses_only_after_focus_was_acquired() {
        with_test_ui(|ui, controller, _| {
            ui.set_page(2);
            ui.set_setting_idle("180".into());
            controller.settings_changed();
            controller.show(UiPage::Projects, false).unwrap();
            controller.launcher_focus_changed(false);
            assert!(controller.state.borrow().launcher_visible);
            controller.launcher_focus_changed(true);
            controller.launcher_focus_changed(false);
            assert!(!controller.state.borrow().launcher_visible);
            assert!(controller.state.borrow().visible);
            assert!(ui.get_settings_dirty());
            assert_eq!(ui.get_setting_idle(), "180");
            assert!(!ui.get_confirm_visible());
        });
    }

    #[test]
    fn repeating_summon_does_not_disarm_focus_loss_dismissal() {
        with_test_ui(|_, controller, _| {
            controller.show(UiPage::Projects, false).unwrap();
            controller.launcher_focus_changed(true);
            controller.show(UiPage::Projects, false).unwrap();
            assert!(controller.state.borrow().launcher_visible);
            assert!(controller.state.borrow().launcher_had_focus);
            controller.launcher_focus_changed(false);
            assert!(!controller.state.borrow().launcher_visible);
        });
    }

    #[test]
    fn launcher_does_not_open_stale_or_empty_search_results() {
        with_test_ui(|ui, controller, receive| {
            controller.show(UiPage::Projects, false).unwrap();
            let _ = receive.try_recv().unwrap();
            receive_project(controller, "old-project");
            let stale_generation = controller.query_generation.load(Ordering::Relaxed);
            controller.query_changed("nothing matches".into());
            assert!(
                matches!(receive.try_recv().unwrap(), Work::Search { query, .. } if query == "nothing matches")
            );
            controller.open_launcher_project(0);
            assert!(receive.try_recv().is_err());
            controller.handle(Event::Projects {
                generation: stale_generation,
                result: Ok(vec![]),
                total: 0,
            });
            assert!(ui.get_project_loading());
            controller.handle(Event::Projects {
                generation: controller.query_generation.load(Ordering::Relaxed),
                result: Ok(vec![]),
                total: 1,
            });
            assert_eq!(controller.launcher().get_selected_project(), -1);
            assert_eq!(controller.launcher().get_projects().row_count(), 0);
            controller.open_launcher_project(0);
            controller.open_launcher_project(-1);
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn launcher_does_not_replace_an_active_configuration_confirmation() {
        with_test_ui(|ui, controller, receive| {
            ui.set_page(1);
            controller.begin_edit(0);
            controller.profile_changed();
            controller.cancel_profile();
            assert!(ui.get_confirm_visible());
            controller.show(UiPage::Projects, true).unwrap();
            assert!(!controller.state.borrow().launcher_visible);
            assert!(controller.state.borrow().visible);
            assert_eq!(ui.get_page(), 1);
            assert!(ui.get_confirm_visible());
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn launcher_centering_respects_negative_display_coordinates_and_work_area() {
        let area = DisplayArea {
            x: -1920,
            y: 40,
            width: 1920,
            height: 1040,
            monitor_origin: (-1920, 0),
        };
        assert_eq!(centered_position(area, 760, 408), (-1340, 356));
        assert_eq!(centered_position(area, 1920, 1040), (-1920, 40));
        assert_eq!(centered_position(area, 3000, 2000), (-1920, 40));
    }

    fn skills_snapshot() -> toolbox_core::skills::SkillsSnapshot {
        use toolbox_core::skills::{
            InstalledSkill, SkillApp, SkillCandidate, SkillRepository, SkillsSnapshot,
        };
        SkillsSnapshot {
            repositories: vec![SkillRepository {
                id: "source".into(),
                url: "https://github.com/sean2077/skills".into(),
                branch: None,
                revision: Some("0123456789abcdef".into()),
                last_error: None,
            }],
            installed: ["beta", "alpha"]
                .into_iter()
                .map(|name| InstalledSkill {
                    id: format!("source:{name}"),
                    directory: name.into(),
                    name: name.into(),
                    description: format!("{name} description"),
                    repository_id: Some("source".into()),
                    source_path: Some(name.into()),
                    revision: Some("0123456789abcdef".into()),
                    apps: vec![SkillApp::Claude],
                    updated_at: 1,
                    last_error: None,
                    linked: false,
                    target: None,
                })
                .collect(),
            available: vec![SkillCandidate {
                id: "source:gamma".into(),
                repository_id: "source".into(),
                path: "extras/gamma".into(),
                directory: "gamma".into(),
                name: "Gamma".into(),
                description: "Manage documents".into(),
                installed: false,
            }],
            ..SkillsSnapshot::default()
        }
    }

    fn receive_skills_snapshot(
        controller: &Controller,
        snapshot: toolbox_core::skills::SkillsSnapshot,
    ) {
        controller.handle(Event::SkillsLoaded(Ok(Response {
            ok: true,
            skills: Some(snapshot),
            ..Response::default()
        })));
    }

    #[test]
    fn skills_navigation_loads_once_without_discarding_other_drafts() {
        with_test_ui(|ui, controller, receive| {
            controller.begin_edit(0);
            ui.set_form_name("Unfinished application".into());
            controller.profile_changed();
            ui.set_setting_idle("120".into());
            controller.settings_changed();
            controller.navigate(page_index(UiPage::Skills));
            controller.navigate(page_index(UiPage::Skills));
            assert!(matches!(receive.try_recv().unwrap(), Work::GetSkills));
            assert!(receive.try_recv().is_err());
            assert!(ui.global::<SkillsState>().get_loading());
            receive_skills_snapshot(controller, skills_snapshot());
            assert!(ui.global::<SkillsState>().get_loaded());
            assert!(!ui.global::<SkillsState>().get_loading());
            assert!(ui.get_profile_dirty());
            assert!(ui.get_settings_dirty());
            assert_eq!(ui.get_form_name(), "Unfinished application");
            assert_eq!(ui.get_setting_idle(), "120");
        });
    }

    #[test]
    fn skill_selection_survives_snapshot_reordering_and_targets_stable_ids() {
        use toolbox_core::skills::{SkillApp, SkillsCommand};
        with_test_ui(|ui, controller, receive| {
            receive_skills_snapshot(controller, skills_snapshot());
            let skills = ui.global::<SkillsState>();
            assert_eq!(skills.get_rows().row_data(0).unwrap().name, "alpha");
            controller.select_skill("source:beta".into());
            let mut changed = skills_snapshot();
            changed.installed.reverse();
            receive_skills_snapshot(controller, changed);
            assert_eq!(skills.get_selected_id(), "source:beta");
            controller.toggle_skill_app(1, true);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::SetEnabled { skill_id, app: SkillApp::Codex, enabled: true }) if skill_id == "source:beta"
            ));
            controller.toggle_skill_app(0, false);
            controller.refresh_skills();
            assert!(
                receive.try_recv().is_err(),
                "submissions and polls cannot pile up"
            );
        });
    }

    #[test]
    fn skill_discovery_searches_source_and_path_and_installs_selected_apps_only() {
        use toolbox_core::skills::{SkillApp, SkillsCommand};
        with_test_ui(|ui, controller, receive| {
            receive_skills_snapshot(controller, skills_snapshot());
            controller.skills_view(1);
            let skills = ui.global::<SkillsState>();
            skills.set_query("SEAN2077".into());
            controller.render_skills();
            assert_eq!(skills.get_rows().row_count(), 1);
            skills.set_query("extras/gamma".into());
            controller.render_skills();
            assert_eq!(skills.get_selected_id(), "source:gamma");
            controller.toggle_skill_app(1, true);
            controller.toggle_skill_app(2, true);
            controller.toggle_skill_app(2, false);
            assert!(
                receive.try_recv().is_err(),
                "install choices do not write deployments"
            );
            controller.install_selected_skill();
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::Install { candidate_id, apps })
                    if candidate_id == "source:gamma" && apps == [SkillApp::Codex]
            ));
        });
    }

    #[test]
    fn deploy_mode_snapshot_reaches_the_skills_control() {
        use toolbox_core::skills::SkillDeployMode;
        with_test_ui(|ui, controller, _| {
            assert_eq!(ui.global::<SkillsState>().get_deploy_mode(), 0);
            let mut snapshot = skills_snapshot();
            snapshot.deploy_mode = SkillDeployMode::Copy;
            receive_skills_snapshot(controller, snapshot);
            assert_eq!(ui.global::<SkillsState>().get_deploy_mode(), 1);
        });
    }

    #[test]
    fn accepted_skill_jobs_release_the_ui_and_failed_requests_restore_saved_options() {
        use toolbox_core::skills::SkillsCommand;
        with_test_ui(|ui, controller, receive| {
            receive_skills_snapshot(controller, skills_snapshot());
            controller.state.borrow_mut().visible = false;
            ui.global::<SkillsState>().set_daily_update(true);
            controller.submit_skills(SkillsCommand::SetDailyUpdate { enabled: true });
            assert!(matches!(receive.try_recv().unwrap(), Work::Skills(_)));
            assert_eq!(controller.unload_delay(), None);
            controller.handle(Event::SkillsSubmitted(Err("Host disconnected".into())));
            assert!(!ui.global::<SkillsState>().get_daily_update());
            assert!(!ui.global::<SkillsState>().get_submitting());
            assert_eq!(
                ui.global::<SkillsState>().get_error_text(),
                "Host disconnected"
            );
            assert_eq!(controller.unload_delay(), Some(Duration::ZERO));

            controller.submit_skills(SkillsCommand::Update { skill_id: None });
            assert!(matches!(receive.try_recv().unwrap(), Work::Skills(_)));
            controller.handle(Event::SkillsSubmitted(Ok(Response {
                ok: true,
                skills: Some(toolbox_core::skills::SkillsSnapshot {
                    busy: true,
                    ..skills_snapshot()
                }),
                ..Response::default()
            })));
            assert!(ui.global::<SkillsState>().get_busy());
            assert!(!ui.global::<SkillsState>().get_submitting());
            assert_eq!(controller.unload_delay(), Some(Duration::ZERO));
        });
    }

    #[test]
    fn uninstall_confirmation_keeps_the_original_skill_id() {
        use toolbox_core::skills::SkillsCommand;
        with_test_ui(|ui, controller, receive| {
            receive_skills_snapshot(controller, skills_snapshot());
            controller.select_skill("source:beta".into());
            controller.uninstall_selected_skill();
            assert!(ui.get_confirm_visible());
            assert!(receive.try_recv().is_err());
            controller.select_skill("source:alpha".into());
            controller.confirm(true);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::Uninstall { skill_id }) if skill_id == "source:beta"
            ));
        });
    }

    #[test]
    fn skill_folder_import_preserves_other_drafts_and_enables_no_apps_implicitly() {
        use toolbox_core::skills::SkillsCommand;
        with_test_ui(|ui, controller, receive| {
            receive_skills_snapshot(controller, skills_snapshot());
            ui.set_setting_hotkey("Ctrl+Alt+P".into());
            controller.settings_changed();
            controller.state.borrow_mut().dialog_open = true;
            ui.set_dialog_busy(true);
            controller.handle(Event::SkillFolderPicked(Ok(Some(
                "/tmp/selected skill".into(),
            ))));
            assert!(!ui.get_dialog_busy());
            assert!(!controller.state.borrow().dialog_open);
            assert!(ui.get_settings_dirty());
            assert!(ui.global::<SkillsState>().get_details_visible());
            assert!(ui.global::<SkillsState>().get_import_from_folder());
            assert!(receive.try_recv().is_err());
            controller.import_selected_skill(false);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::ImportLocal { path, apps, link: false })
                    if path == "/tmp/selected skill" && apps.is_empty()
            ));
        });
    }

    #[test]
    fn skill_failures_reach_diagnostics_and_partial_lists_are_explicit() {
        with_test_ui(|ui, controller, _| {
            let mut snapshot = skills_snapshot();
            snapshot.last_error =
                Some("A local deployment was edited; nothing was overwritten".into());
            snapshot.truncated = true;
            snapshot.warnings = vec!["Recovery backup preserved".into()];
            receive_skills_snapshot(controller, snapshot);
            assert!(ui.get_status_error());
            assert!(
                ui.get_diagnostic_error()
                    .contains("nothing was overwritten")
            );
            let skills = ui.global::<SkillsState>();
            assert!(skills.get_notice_detail().contains("只显示部分条目"));
            assert!(
                skills
                    .get_notice_detail()
                    .contains("Recovery backup preserved")
            );
        });
    }

    #[test]
    fn discovery_empty_state_starts_from_the_configured_sources() {
        with_test_ui(|ui, controller, _| {
            let mut snapshot = skills_snapshot();
            snapshot.available.clear();
            receive_skills_snapshot(controller, snapshot);
            controller.skills_view(1);
            assert_eq!(
                ui.global::<SkillsState>().get_empty_text(),
                "点击「刷新仓库」从已配置来源发现技能。"
            );

            let mut snapshot = skills_snapshot();
            snapshot.repositories.clear();
            snapshot.available.clear();
            receive_skills_snapshot(controller, snapshot);
            controller.skills_view(0);
            controller.skills_view(1);
            assert_eq!(
                ui.global::<SkillsState>().get_empty_text(),
                "先在「仓库」添加来源，再点击「刷新仓库」发现技能。"
            );
        });
    }

    #[test]
    fn linked_local_folders_can_be_imported_as_links() {
        with_test_ui(|ui, controller, receive| {
            use toolbox_core::skills::{LocalSkill, SkillApp, SkillsCommand};
            let mut snapshot = skills_snapshot();
            snapshot.local = vec![LocalSkill {
                path: "/vault/ob".into(),
                directory: "ob".into(),
                name: "ob".into(),
                description: "Linked folder".into(),
                app: Some(SkillApp::Claude),
                linked: true,
                target: Some("/vault/ob".into()),
            }];
            receive_skills_snapshot(controller, snapshot);
            controller.skills_view(2);
            let skills = ui.global::<SkillsState>();
            assert!(skills.get_selected_linked());
            assert!(skills.get_rows().row_data(0).unwrap().linked);
            controller.import_selected_skill(true);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::ImportLocal { path, apps, link: true })
                    if path == "/vault/ob" && apps.is_empty()
            ));
        });
    }

    #[test]
    fn row_app_toggles_target_their_own_skill() {
        use toolbox_core::skills::{SkillApp, SkillsCommand};
        with_test_ui(|ui, controller, receive| {
            receive_skills_snapshot(controller, skills_snapshot());
            controller.toggle_skill_row_app("source:alpha".into(), 1, true);
            let skills = ui.global::<SkillsState>();
            assert_eq!(skills.get_selected_id(), "source:alpha");
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::SetEnabled {
                    skill_id,
                    app: SkillApp::Codex,
                    enabled: true
                }) if skill_id == "source:alpha"
            ));
        });
    }

    #[test]
    fn installed_filters_hide_rows_and_explain_an_empty_result() {
        with_test_ui(|ui, controller, _| {
            receive_skills_snapshot(controller, skills_snapshot());
            let skills = ui.global::<SkillsState>();
            assert_eq!(skills.get_rows().row_count(), 2);
            skills.set_status_filter(2);
            controller.render_skills();
            assert_eq!(skills.get_rows().row_count(), 0);
            assert_eq!(skills.get_empty_text(), "没有匹配的技能。");
            skills.set_status_filter(0);
            skills.set_source_filter(1);
            controller.render_skills();
            assert_eq!(skills.get_rows().row_count(), 0);
            assert_eq!(skills.get_source_options().row_count(), 4);
            assert_eq!(
                skills.get_source_options().row_data(3).unwrap(),
                "sean2077/skills"
            );
            assert_eq!(skills.get_app_counts_text(), "Claude Code 2");
        });
    }

    #[test]
    fn batch_selection_covers_visible_rows_and_sends_one_command() {
        use toolbox_core::skills::{SkillApp, SkillsCommand};
        with_test_ui(|ui, controller, receive| {
            receive_skills_snapshot(controller, skills_snapshot());
            let skills = ui.global::<SkillsState>();
            controller.toggle_skill_selection("source:alpha".into(), true);
            assert_eq!(skills.get_selected_count(), 1);
            assert!(skills.get_batch_enabled().row_data(0).unwrap());
            assert!(!skills.get_batch_enabled().row_data(1).unwrap());
            controller.toggle_skill_selection_all(true);
            assert_eq!(skills.get_selected_count(), 2);
            assert!(skills.get_all_selected());
            assert!(skills.get_batch_enabled().row_data(0).unwrap());
            assert!(!skills.get_batch_enabled().row_data(1).unwrap());
            controller.toggle_skill_selection_all(false);
            assert_eq!(skills.get_selected_count(), 0);
            assert!(!skills.get_batch_enabled().row_data(0).unwrap());
            controller.toggle_skill_selection("source:beta".into(), true);
            assert!(skills.get_batch_enabled().row_data(0).unwrap());
            controller.batch_set_skill_app(1, true);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::SetEnabledBatch {
                    skill_ids,
                    app: SkillApp::Codex,
                    enabled: true
                }) if skill_ids == vec!["source:beta".to_string()]
            ));
        });
    }

    #[test]
    fn select_all_respects_the_active_query() {
        with_test_ui(|ui, controller, _| {
            receive_skills_snapshot(controller, skills_snapshot());
            let skills = ui.global::<SkillsState>();
            skills.set_query("beta".into());
            controller.render_skills();
            controller.toggle_skill_selection_all(true);
            assert_eq!(skills.get_selected_count(), 1);
            assert!(skills.get_rows().row_data(0).unwrap().selected);
            skills.set_query("".into());
            controller.render_skills();
            assert_eq!(skills.get_selected_count(), 1);
            assert!(!skills.get_rows().row_data(0).unwrap().selected);
            assert!(skills.get_rows().row_data(1).unwrap().selected);
            assert!(!skills.get_all_selected());
        });
    }

    fn render_test_window(ui: &AppWindow) {
        let size = ui.window().size();
        TEST_WINDOWS.with(|windows| {
            let windows = windows.borrow();
            let mut pixels =
                slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(size.width, size.height);
            windows[0].draw_if_needed(|renderer| {
                renderer.render(pixels.make_mut_slice(), size.width as usize);
            });
        });
    }

    fn click_test_window(ui: &AppWindow, position: slint::LogicalPosition) {
        use slint::platform::{PointerEventButton, WindowEvent};
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position,
            button: PointerEventButton::Left,
        });
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position,
            button: PointerEventButton::Left,
        });
    }

    fn scroll_test_window(ui: &AppWindow, position: slint::LogicalPosition, delta_y: f32) {
        use slint::platform::WindowEvent;
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        ui.window().dispatch_event(WindowEvent::PointerScrolled {
            position,
            delta_x: 0.0,
            delta_y,
        });
        render_test_window(ui);
    }

    #[test]
    fn skills_lists_scroll_to_last_row_and_back_over_text_and_controls() {
        use toolbox_core::skills::{LocalSkill, SkillApp, SkillCandidate};
        for view in [0, 1, 2] {
            with_test_ui(move |ui, controller, _| {
                let mut snapshot = skills_snapshot();
                let template = snapshot.installed[0].clone();
                snapshot.installed = (0..40)
                    .map(|index| {
                        let mut skill = template.clone();
                        let name = format!("scroll-{index:02}");
                        skill.id = format!("source:{name}");
                        skill.directory = name.clone();
                        skill.name = name.clone();
                        skill.description = format!("Description for {name}");
                        skill
                    })
                    .collect();
                snapshot.available = (0..40)
                    .map(|index| {
                        let name = format!("scroll-{index:02}");
                        SkillCandidate {
                            id: format!("discovery:{name}"),
                            repository_id: "source".into(),
                            path: name.clone(),
                            directory: name.clone(),
                            name: name.clone(),
                            description: format!("Description for {name}"),
                            installed: false,
                        }
                    })
                    .collect();
                snapshot.local = (0..40)
                    .map(|index| {
                        let name = format!("scroll-{index:02}");
                        LocalSkill {
                            path: format!("/local/{name}"),
                            directory: name.clone(),
                            name: name.clone(),
                            description: format!("Description for {name}"),
                            app: Some(SkillApp::Claude),
                            linked: false,
                            target: None,
                        }
                    })
                    .collect();
                receive_skills_snapshot(controller, snapshot);
                controller.skills_view(view);
                ui.set_setting_language(1);
                controller.settings_changed();
                ui.set_page(4);
                ui.window().set_size(slint::LogicalSize::new(1120.0, 780.0));
                ui.show().unwrap();
                let skills = ui.global::<SkillsState>();
                assert_eq!(skills.get_rows().row_count(), 40);
                let opened = Rc::new(RefCell::new(String::new()));
                let observed = opened.clone();
                skills.on_open_details(move |id| *observed.borrow_mut() = id.to_string());
                render_test_window(ui);

                // This point is inside the last visible row in all three views.
                // Observe the clicked skill, not an internal scroll offset.
                let probe = slint::LogicalPosition::new(320.0, 672.0);
                click_test_window(ui, probe);
                let initial = opened.borrow().clone();
                assert!(
                    !initial.is_empty(),
                    "view {view}: the row probe must hit a skill"
                );
                let last = match view {
                    0 => "source:scroll-39",
                    1 => "discovery:scroll-39",
                    _ => "/local/scroll-39",
                };
                assert_ne!(initial, last, "the fixture must exceed the visible list");

                // Wheel events must propagate through text and through the
                // deployment buttons (or the same right-hand area in other views).
                for pointer in [
                    slint::LogicalPosition::new(320.0, 390.0),
                    slint::LogicalPosition::new(1027.0, 389.0),
                ] {
                    scroll_test_window(ui, pointer, -10_000.0);
                    opened.borrow_mut().clear();
                    click_test_window(ui, probe);
                    assert_eq!(
                        opened.borrow().as_str(),
                        last,
                        "view {view}: scrolling over {pointer:?} must reach the final skill"
                    );
                    scroll_test_window(ui, pointer, 10_000.0);
                    opened.borrow_mut().clear();
                    click_test_window(ui, probe);
                    assert_eq!(
                        *opened.borrow(),
                        initial,
                        "view {view}: reverse scrolling must restore the first page"
                    );
                }
            });
        }
    }

    #[test]
    fn skills_details_and_import_scroll_to_shared_deployment_checkbox() {
        use toolbox_core::skills::{SkillApp, SkillAppPath};
        for import in [false, true] {
            with_test_ui(move |ui, controller, _| {
                let mut snapshot = skills_snapshot();
                snapshot.app_paths = SkillApp::ALL
                    .iter()
                    .map(|app| SkillAppPath {
                        app: *app,
                        path: if *app == SkillApp::SharedAgents {
                            "/home/sean/.agents/skills".into()
                        } else {
                            format!("/apps/{}", app.label())
                        },
                    })
                    .collect();
                receive_skills_snapshot(controller, snapshot);
                ui.set_setting_language(1);
                controller.settings_changed();
                ui.set_page(4);
                if import {
                    controller.import_skill_folder(Ok(Some("/local/import-review".into())));
                } else {
                    controller.open_skill_details("source:alpha".into());
                }
                ui.window().set_size(slint::LogicalSize::new(1120.0, 780.0));
                ui.show().unwrap();
                let skills = ui.global::<SkillsState>();
                let toggled = Rc::new(RefCell::new(Vec::new()));
                let observed = toggled.clone();
                skills.on_toggle_app(move |index, _| observed.borrow_mut().push(index));
                render_test_window(ui);
                scroll_test_window(ui, slint::LogicalPosition::new(600.0, 500.0), -10_000.0);

                // The shared target is below the initial viewport. Click down
                // the real checkbox column after scrolling to the final fields.
                for y in (150..710).step_by(6) {
                    click_test_window(ui, slint::LogicalPosition::new(340.0, y as f32));
                    render_test_window(ui);
                }
                assert!(
                    toggled.borrow().contains(&5),
                    "shared deployment must be reachable in {}",
                    if import {
                        "local import"
                    } else {
                        "installed details"
                    }
                );
            });
        }
    }

    #[test]
    fn skills_tabs_icons_and_source_chips_accept_first_pointer_clicks() {
        with_test_ui(|ui, controller, _| {
            use slint::platform::{PointerEventButton, WindowEvent};
            use toolbox_core::skills::SkillApp;
            ui.set_setting_language(1);
            controller.settings_changed();
            ui.set_page(4);
            ui.window().set_size(slint::LogicalSize::new(1120.0, 780.0));
            ui.show().unwrap();
            let render = || {
                TEST_WINDOWS.with(|windows| {
                    let windows = windows.borrow();
                    let mut pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(1120, 780);
                    windows[0].draw_if_needed(|renderer| {
                        renderer.render(pixels.make_mut_slice(), 1120);
                    });
                });
            };
            let skills = ui.global::<SkillsState>();
            let requested = Rc::new(std::cell::Cell::new(-1));
            let observed = requested.clone();
            skills.on_change_view(move |view| observed.set(view));
            // Tab centers observed in the real layout: Discover, On this device,
            // Repositories, then back to Installed.
            for (x, view) in [(350.0, 1), (445.0, 2), (551.0, 3), (270.0, 0)] {
                render();
                let position = slint::LogicalPosition::new(x, 94.0);
                ui.window()
                    .dispatch_event(WindowEvent::PointerMoved { position });
                ui.window().dispatch_event(WindowEvent::PointerPressed {
                    position,
                    button: PointerEventButton::Left,
                });
                ui.window().dispatch_event(WindowEvent::PointerReleased {
                    position,
                    button: PointerEventButton::Left,
                });
                assert_eq!(
                    requested.get(),
                    view,
                    "a tab click must request its Skills view"
                );
                skills.set_view(view);
            }

            // Each app must act on the first click from the search field, not
            // just after repeated clicks happen to give its FocusScope focus.
            receive_skills_snapshot(controller, skills_snapshot());
            // Probe the first installed row's vertical bounds over its empty
            // middle area (away from chips and AppToggle buttons) so platform
            // font line-height differences never miss the 28px toggle buttons.
            let probed = Rc::new(std::cell::RefCell::new(String::new()));
            let probe_hit = probed.clone();
            skills.on_open_details(move |id| *probe_hit.borrow_mut() = id.to_string());
            let mut row_top = None;
            let mut row_bottom = None;
            for y in (300..=450).step_by(2) {
                probed.borrow_mut().clear();
                render();
                let position = slint::LogicalPosition::new(760.0, y as f32);
                ui.window()
                    .dispatch_event(WindowEvent::PointerMoved { position });
                ui.window().dispatch_event(WindowEvent::PointerPressed {
                    position,
                    button: PointerEventButton::Left,
                });
                ui.window().dispatch_event(WindowEvent::PointerReleased {
                    position,
                    button: PointerEventButton::Left,
                });
                if probed.borrow().as_str() == "source:alpha" {
                    row_top.get_or_insert(y as f32);
                    row_bottom = Some(y as f32);
                } else if row_top.is_some() {
                    break;
                }
            }
            let row_top = row_top.expect("first installed row top must be hittable");
            let row_bottom = row_bottom.expect("first installed row bottom must be hittable");
            let row_center_y = (row_top + row_bottom) * 0.5;
            skills.on_open_details(|_| {});

            let toggled = Rc::new(std::cell::RefCell::new(Vec::new()));
            let toggles = toggled.clone();
            skills.on_toggle_row_app(move |id, app, enabled| {
                toggles.borrow_mut().push((id.to_string(), app, enabled));
            });
            for app in 0..SkillApp::ALL.len() as i32 {
                ui.invoke_focus_page();
                render();
                // First-row centers for the six deployment targets.
                let position = slint::LogicalPosition::new(857.0 + app as f32 * 34.0, row_center_y);
                ui.window()
                    .dispatch_event(WindowEvent::PointerMoved { position });
                ui.window().dispatch_event(WindowEvent::PointerPressed {
                    position,
                    button: PointerEventButton::Left,
                });
                ui.window().dispatch_event(WindowEvent::PointerReleased {
                    position,
                    button: PointerEventButton::Left,
                });
                assert_eq!(
                    *toggled.borrow(),
                    vec![("source:alpha".to_owned(), app, app != 0)],
                    "app {app} must toggle exactly once on its first click"
                );
                toggled.borrow_mut().clear();
            }
            // Clicking still gives the final app keyboard focus.
            ui.window().dispatch_event(WindowEvent::KeyPressed {
                text: slint::platform::Key::Space.into(),
            });
            ui.window().dispatch_event(WindowEvent::KeyReleased {
                text: slint::platform::Key::Space.into(),
            });
            assert_eq!(
                *toggled.borrow(),
                vec![(
                    "source:alpha".to_owned(),
                    SkillApp::ALL.len() as i32 - 1,
                    true,
                )],
                "the clicked app must remain keyboard-operable"
            );

            // The source chip beside the first skill name opens its repository.
            let opened = Rc::new(std::cell::RefCell::new(String::new()));
            let opens = opened.clone();
            skills.on_open_source(move |target| *opens.borrow_mut() = target.to_string());
            'scan: for y in (row_top as i32..=row_bottom as i32).step_by(5) {
                for x in (300..=700).step_by(8) {
                    render();
                    let position = slint::LogicalPosition::new(x as f32, y as f32);
                    ui.window()
                        .dispatch_event(WindowEvent::PointerMoved { position });
                    ui.window().dispatch_event(WindowEvent::PointerPressed {
                        position,
                        button: PointerEventButton::Left,
                    });
                    ui.window().dispatch_event(WindowEvent::PointerReleased {
                        position,
                        button: PointerEventButton::Left,
                    });
                    if !opened.borrow().is_empty() {
                        break 'scan;
                    }
                }
            }
            assert!(
                opened
                    .borrow()
                    .starts_with("https://github.com/sean2077/skills/tree/0123456789abcdef/"),
                "the source chip must open the installed commit: {:?}",
                opened.borrow()
            );
        });
    }

    #[test]
    fn action_and_navigation_buttons_accept_the_first_pointer_click() {
        with_test_ui(|ui, controller, _| {
            use slint::platform::{PointerEventButton, WindowEvent};
            use std::cell::Cell;

            ui.set_setting_language(1);
            controller.settings_changed();
            ui.set_page(1);
            ui.window().set_size(slint::LogicalSize::new(1120.0, 780.0));
            ui.show().unwrap();

            let added = Rc::new(Cell::new(0));
            let additions = added.clone();
            ui.on_new_profile(move || additions.set(additions.get() + 1));
            let edited = Rc::new(Cell::new(-1));
            let edits = edited.clone();
            ui.on_edit_profile(move |index| edits.set(index));
            let navigated = Rc::new(Cell::new(-1));
            let navigation = navigated.clone();
            ui.on_navigate(move |page| navigation.set(page));

            let render = || {
                TEST_WINDOWS.with(|windows| {
                    let windows = windows.borrow();
                    let window = &windows[0];
                    let mut pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(1120, 780);
                    window.draw_if_needed(|renderer| {
                        renderer.render(pixels.make_mut_slice(), 1120);
                    });
                });
            };
            let click = |x, y| {
                let position = slint::LogicalPosition::new(x, y);
                ui.window().dispatch_event(WindowEvent::PointerPressed {
                    position,
                    button: PointerEventButton::Left,
                });
                ui.window().dispatch_event(WindowEvent::PointerReleased {
                    position,
                    button: PointerEventButton::Left,
                });
            };

            // Centers observed in the real Slint layout at the default content size:
            // Add application, first application row, and Settings navigation.
            // Rendering first exercises real hit testing, not direct callback invocation.
            render();
            click(336.0, 93.0);
            assert_eq!(added.get(), 1, "the first mouse click must activate Add");
            click(336.0, 228.0);
            assert_eq!(edited.get(), 0, "the first mouse click must activate Edit");
            click(100.0, 673.0);
            assert_eq!(navigated.get(), 2, "navigation must accept its first click");

            ui.set_saving(true);
            render();
            click(336.0, 93.0);
            assert_eq!(added.get(), 1, "a disabled action must not fire");
        });
    }

    #[test]
    fn shortcuts_support_clipboard_page_caps_lock_and_dirty_guard() {
        with_test_ui(|ui, controller, _| {
            use slint::platform::{Key, WindowEvent};
            use std::cell::Cell;

            ui.window().set_size(slint::LogicalSize::new(1120.0, 780.0));
            ui.show().unwrap();
            let settings_saves = Rc::new(Cell::new(0));
            let s_count = settings_saves.clone();
            ui.on_save_settings(move || s_count.set(s_count.get() + 1));
            let profile_saves = Rc::new(Cell::new(0));
            let p_count = profile_saves.clone();
            ui.on_save_profile(move || p_count.set(p_count.get() + 1));

            let press_ctrl = |key: &str| {
                ui.window().dispatch_event(WindowEvent::KeyPressed {
                    text: Key::Control.into(),
                });
                ui.window()
                    .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
                ui.window()
                    .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
                ui.window().dispatch_event(WindowEvent::KeyReleased {
                    text: Key::Control.into(),
                });
            };

            // Clean profile editor must not fire redundant Ctrl+S saves.
            ui.set_page(1);
            controller.begin_edit(0);
            press_ctrl("s");
            assert_eq!(profile_saves.get(), 0);
            ui.set_form_name("Edited".into());
            controller.profile_changed();
            press_ctrl("S");
            assert_eq!(profile_saves.get(), 1, "Caps Lock Ctrl+S must still save");

            // Link page (page 5) supports Ctrl+S (including Caps Lock) and
            // Ctrl+F without leaking focus to hidden Diagnostics details.
            ui.set_page(page_index(UiPage::Link));
            ui.invoke_focus_page();
            ui.set_settings_dirty(true);
            press_ctrl("S");
            assert_eq!(settings_saves.get(), 1);
            press_ctrl("F");
            assert_eq!(ui.get_page(), page_index(UiPage::Link));
        });
    }

    #[test]
    fn loaded_during_in_flight_save_still_refreshes_visible_launcher() {
        with_test_ui(|ui, controller, receive| {
            controller.show(UiPage::Projects, true).unwrap();
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Load { force: false }
            ));
            ui.set_saving(true);
            controller.handle(Event::Loaded {
                response: Ok(Response {
                    ok: true,
                    config: Some(Config::default()),
                    revision: 2,
                    ..Response::default()
                }),
                force: false,
            });
            assert!(
                matches!(receive.try_recv().unwrap(), Work::Discover { .. }),
                "launcher must still refresh projects when Event::Loaded arrives mid-save"
            );
        });
    }

    #[test]
    fn toggling_skill_selection_updates_rows_in_place_without_replacing_model() {
        with_test_ui(|ui, controller, _| {
            receive_skills_snapshot(controller, skills_snapshot());
            let skills = ui.global::<SkillsState>();
            let initial_rows = skills.get_rows();
            assert_eq!(initial_rows.row_count(), 2);
            assert!(!initial_rows.row_data(0).unwrap().selected);

            controller.toggle_skill_selection("source:alpha".into(), true);
            // The same underlying persistent VecModel reflects the updated row.
            assert!(initial_rows.row_data(0).unwrap().selected);
            assert!(!initial_rows.row_data(1).unwrap().selected);
        });
    }
}
