//! Application profile list, editor form, launch candidates, and validation.
use crate::{
    ConfirmAction, Controller, ProfileRow,
    i18n::UiText,
    model::{
        launch_command, next_profile_id, platform_from_index, platform_index, platform_name,
        program_suggestion, quake_alignment_from_index, quake_alignment_index,
        quake_edge_from_index, quake_edge_index, quake_monitor_from_index, quake_monitor_index,
        shortcut_problem, text_matches,
    },
    worker::{SaveKind, Work},
};
use slint::{Model, ModelRc, VecModel};
use toolbox_core::{AppProfile, LaunchCommand, Platform, QuakeConfig};
use toolbox_i18n::messages;

/// Update a persistent `VecModel` in place when lengths and identities match,
/// avoiding full widget teardown/focus loss on single-row updates.
pub(crate) fn update_vec_model_in_place<T: Clone + PartialEq + 'static>(
    model: &VecModel<T>,
    next: Vec<T>,
) {
    if model.row_count() == next.len() {
        for (index, row) in next.into_iter().enumerate() {
            if model.row_data(index).as_ref() != Some(&row) {
                model.set_row_data(index, row);
            }
        }
    } else {
        model.set_vec(next);
    }
}

impl Controller {
    pub(crate) fn sync_profiles(&self) {
        let ui = self.ui();
        let state = self.state.borrow();
        ui.set_projects_enabled(state.config.projects.enabled);
        ui.set_windows_enabled(state.config.windows.enabled);
        ui.set_profile_testable(
            state
                .editor_index
                .and_then(|index| state.config.windows.profiles.get(index))
                .is_some_and(|profile| profile.enabled && profile.platform == Platform::current()),
        );
        ui.set_profile_total(state.config.windows.profiles.len() as i32);
        let query = ui.get_profile_query();
        let locale = self.locale();
        let rows = state
            .config
            .windows
            .profiles
            .iter()
            .enumerate()
            .filter(|(_, profile)| {
                text_matches(
                    &query,
                    &format!(
                        "{} {} {} {}",
                        profile.name,
                        profile.matcher,
                        profile.hotkey,
                        platform_name(profile.platform)
                    ),
                )
            })
            .map(|(index, profile)| ProfileRow {
                source_index: index as i32,
                name: profile.name.clone().into(),
                hotkey: profile.hotkey.clone().into(),
                platform: platform_name(profile.platform).into(),
                detail: format!(
                    "{} · {} · {}",
                    platform_name(profile.platform),
                    if profile.quake.enabled {
                        messages::profile_docked()
                    } else {
                        messages::profile_switching()
                    }
                    .render(locale),
                    if profile.platform != Platform::current() {
                        messages::profile_other_platform()
                    } else if profile.enabled {
                        messages::common_enabled()
                    } else {
                        messages::common_disabled()
                    }
                    .render(locale)
                )
                .into(),
                enabled: profile.enabled,
                available: profile.platform == Platform::current(),
                docked: profile.quake.enabled,
            })
            .collect::<Vec<_>>();
        drop(state);
        update_vec_model_in_place(&self.profiles_model, rows);
    }

    pub(crate) fn profile_query_changed(&self, query: String) {
        self.ui().set_profile_query(query.into());
        self.sync_profiles();
    }

    pub(crate) fn update_match_help(&self) {
        let ui = self.ui();
        let platform = platform_from_index(ui.get_form_platform());
        let current_command = LaunchCommand {
            executable: ui.get_launch_executable().trim().into(),
            args: vec![],
            cwd: None,
        };
        let state = self.state.borrow();
        let wezterm = platform == Platform::Windows
            && state.editor.as_ref().is_some_and(|editor| {
                !editor.launch.is_empty()
                    && editor.launch.iter().enumerate().all(|(index, command)| {
                        if index == state.candidate {
                            current_command.is_wezterm()
                        } else {
                            command.is_wezterm()
                        }
                    })
            });
        ui.set_form_wezterm_dropdown(wezterm);
        let message = match platform {
            Platform::Windows if wezterm && ui.get_form_quake_enabled() => {
                messages::match_wezterm()
            }
            Platform::Windows => messages::match_windows(),
            Platform::Macos => messages::match_macos(),
            Platform::Linux => messages::match_linux(),
        };
        ui.set_profile_help(message.render(self.locale()).into());
    }

    pub(crate) fn profile_changed(&self) {
        let ui = self.ui();
        ui.set_profile_dirty(true);
        ui.set_profile_error("".into());
        if ui.get_form_platform() != 0 {
            ui.set_form_quake_auto_hide(false);
        }
        if ui.get_form_platform() == 1 {
            ui.set_form_quake_topmost(false);
        }
        self.update_match_help();
        self.validate_profile(false);
    }

    pub(crate) fn suggest_program_fields(&self) {
        let ui = self.ui();
        let state = self.state.borrow();
        if state.editor_index.is_some()
            || state.candidate != 0
            || ui.get_launch_executable().trim().is_empty()
        {
            return;
        }
        let platform = platform_from_index(ui.get_form_platform());
        let (name, matcher) = program_suggestion(&ui.get_launch_executable(), platform);
        if ui.get_form_name().trim().is_empty() {
            ui.set_form_name(name.into());
        }
        if ui.get_form_matcher().trim().is_empty() {
            if let Some(matcher) = matcher {
                ui.set_form_matcher(matcher.into());
            } else {
                // macOS bundle identity is an explicit advanced setting.
                ui.set_form_advanced(true);
            }
        }
    }

    pub(crate) fn validate_profile(&self, require: bool) -> bool {
        let ui = self.ui();
        if !ui.get_editing() {
            return true;
        }
        if require {
            ui.set_form_validate(true);
        }
        let required = ui.get_form_validate();
        let state = self.state.borrow();
        let locale = self.locale();
        let name = ui.get_form_name();
        let name_valid = !name.trim().is_empty() && name.len() <= 160;
        ui.set_form_name_error(
            if !name_valid && required {
                messages::profile_name_required().render(locale)
            } else {
                String::new()
            }
            .into(),
        );
        let program = ui.get_launch_executable();
        let program_valid =
            !program.trim().is_empty() && program.len() <= 4096 && !program.contains('\0');
        ui.set_form_executable_error(
            if !program_valid && required {
                messages::profile_program_required().render(locale)
            } else {
                String::new()
            }
            .into(),
        );
        let matcher = ui.get_form_matcher();
        let matcher_valid =
            !matcher.trim().is_empty() && matcher.len() <= 1024 && !matcher.contains('\0');
        ui.set_form_matcher_error(
            if !matcher_valid && required {
                messages::profile_matcher_required().render(locale)
            } else {
                String::new()
            }
            .into(),
        );
        let id = ui.get_form_id();
        let id = id.trim();
        let id_valid = !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
            && !state
                .config
                .windows
                .profiles
                .iter()
                .enumerate()
                .any(|(index, profile)| {
                    Some(index) != state.editor_index && profile.id.eq_ignore_ascii_case(id)
                });
        ui.set_form_id_error(
            if !id_valid && required {
                messages::profile_id_invalid().render(locale)
            } else {
                String::new()
            }
            .into(),
        );
        let args = launch_command(&program, &ui.get_launch_args(), &ui.get_launch_cwd());
        ui.set_form_args_error(
            args.as_ref()
                .err()
                .map(|error| error.render(locale))
                .unwrap_or_default()
                .into(),
        );
        let active = state.config.windows.enabled
            && ui.get_form_enabled()
            && platform_from_index(ui.get_form_platform()) == Platform::current();
        let shortcut = shortcut_problem(
            &ui.get_form_hotkey(),
            &state.config,
            state.editor_index,
            active,
            false,
        );
        ui.set_form_hotkey_error(
            shortcut
                .as_ref()
                .map(|message| message.render(locale))
                .unwrap_or_default()
                .into(),
        );
        let valid = name_valid
            && program_valid
            && matcher_valid
            && id_valid
            && args.is_ok()
            && shortcut.is_none();
        drop(state);
        if require && !valid {
            let field = if !program_valid {
                1
            } else if !name_valid {
                0
            } else if shortcut.is_some() {
                2
            } else if !matcher_valid {
                3
            } else if !id_valid {
                4
            } else {
                5
            };
            ui.invoke_focus_profile_problem(field);
        }
        valid
    }

    pub(crate) fn edit_profile(&self, index: i32) {
        if self.ui().get_saving() || self.state.borrow().dialog_open {
            return;
        }
        if self.ui().get_editing() && self.ui().get_selected_profile() == index {
            return;
        }
        if self.ui().get_profile_dirty() {
            self.ask(
                ConfirmAction::Edit(index),
                messages::confirm_discard_app_changes(),
                messages::confirm_the_current_app_has_unsaved_changes(),
            );
        } else {
            self.begin_edit(index);
        }
    }

    pub(crate) fn begin_edit(&self, index: i32) {
        self.end_shortcut_capture();
        let profile = if index < 0 {
            let state = self.state.borrow();
            AppProfile {
                id: next_profile_id(&state.config.windows.profiles),
                name: String::new(),
                platform: Platform::current(),
                matcher: String::new(),
                hotkey: String::new(),
                enabled: true,
                maximize: false,
                cycle_continuous: true,
                quake: QuakeConfig::default(),
                launch: vec![LaunchCommand {
                    executable: String::new(),
                    args: vec![],
                    cwd: None,
                }],
            }
        } else {
            let state = self.state.borrow();
            let Some(profile) = state.config.windows.profiles.get(index as usize) else {
                return;
            };
            profile.clone()
        };
        let ui = self.ui();
        ui.set_editing(true);
        ui.set_form_advanced(false);
        ui.set_form_validate(false);
        ui.set_shortcut_recording(0);
        ui.set_profile_error("".into());
        ui.set_selected_profile(index);
        ui.set_form_id(profile.id.clone().into());
        ui.set_form_name(profile.name.clone().into());
        ui.set_form_platform(platform_index(profile.platform));
        ui.set_form_matcher(profile.matcher.clone().into());
        ui.set_form_hotkey(profile.hotkey.clone().into());
        ui.set_form_enabled(profile.enabled);
        ui.set_profile_testable(
            index >= 0 && profile.enabled && profile.platform == Platform::current(),
        );
        ui.set_form_maximize(profile.maximize);
        ui.set_form_cycle(profile.cycle_continuous);
        ui.set_form_quake_enabled(profile.quake.enabled);
        ui.set_form_quake_edge(quake_edge_index(profile.quake.edge));
        ui.set_form_quake_alignment(quake_alignment_index(profile.quake.alignment));
        ui.set_form_quake_width(i32::from(profile.quake.width_percent));
        ui.set_form_quake_height(i32::from(profile.quake.height_percent));
        ui.set_form_quake_monitor(quake_monitor_index(profile.quake.monitor));
        ui.set_form_quake_topmost(profile.quake.always_on_top);
        ui.set_form_quake_auto_hide(profile.quake.hide_on_focus_loss);
        ui.set_profile_dirty(false);
        {
            let mut state = self.state.borrow_mut();
            state.editor = Some(profile);
            state.editor_index = (index >= 0).then_some(index as usize);
            state.candidate = 0;
        }
        self.sync_candidate();
        self.update_match_help();
        self.validate_profile(false);
        ui.invoke_focus_page();
        if index < 0 {
            ui.invoke_focus_profile_program();
        }
    }

    pub(crate) fn new_profile(&self) {
        if self.ui().get_saving() || self.state.borrow().dialog_open {
            return;
        }
        if self.ui().get_profile_dirty() {
            self.ask(
                ConfirmAction::New,
                messages::confirm_discard_app_changes(),
                messages::confirm_the_current_app_has_unsaved_changes(),
            );
        } else {
            self.begin_edit(-1);
        }
    }

    fn capture_candidate(&self) -> Result<(), UiText> {
        let ui = self.ui();
        let command = launch_command(
            &ui.get_launch_executable(),
            &ui.get_launch_args(),
            &ui.get_launch_cwd(),
        )?;
        let mut state = self.state.borrow_mut();
        let index = state.candidate;
        if let Some(editor) = &mut state.editor
            && index < editor.launch.len()
        {
            editor.launch[index] = command;
        }
        Ok(())
    }

    fn sync_candidate(&self) {
        self.sync_candidate_labels();
        let ui = self.ui();
        let state = self.state.borrow();
        let Some(editor) = &state.editor else {
            return;
        };
        ui.set_candidate_index(state.candidate as i32);
        let Some(command) = editor.launch.get(state.candidate) else {
            return;
        };
        ui.set_launch_executable(command.executable.clone().into());
        ui.set_launch_args(
            serde_json::to_string(&command.args)
                .unwrap_or_else(|_| "[]".into())
                .into(),
        );
        ui.set_launch_cwd(command.cwd.clone().unwrap_or_default().into());
        drop(state);
        self.update_match_help();
    }

    pub(crate) fn sync_candidate_labels(&self) {
        let ui = self.ui();
        let state = self.state.borrow();
        let Some(editor) = &state.editor else {
            return;
        };
        let labels = editor
            .launch
            .iter()
            .enumerate()
            .map(|(index, _)| {
                messages::launch_candidate(index + 1)
                    .render(self.locale())
                    .into()
            })
            .collect::<Vec<_>>();
        drop(state);
        if !ui.get_candidate_labels().iter().eq(labels.iter().cloned()) {
            ui.set_candidate_labels(ModelRc::new(VecModel::from(labels)));
        }
    }

    pub(crate) fn select_candidate(&self, index: i32) {
        if self.state.borrow().dialog_open {
            self.ui()
                .set_candidate_index(self.state.borrow().candidate as i32);
            return;
        }
        if let Err(error) = self.capture_candidate() {
            self.ui()
                .set_candidate_index(self.state.borrow().candidate as i32);
            self.error(error);
            return;
        }
        let count = self
            .state
            .borrow()
            .editor
            .as_ref()
            .map_or(0, |editor| editor.launch.len());
        if index < 0 || index as usize >= count {
            return;
        }
        self.state.borrow_mut().candidate = index as usize;
        self.sync_candidate();
    }

    pub(crate) fn add_candidate(&self) {
        if let Err(error) = self.capture_candidate() {
            self.error(error);
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            let Some(editor) = &mut state.editor else {
                return;
            };
            if editor.launch.len() >= 8 {
                return;
            }
            editor.launch.push(LaunchCommand {
                executable: String::new(),
                args: vec![],
                cwd: None,
            });
            state.candidate = editor.launch.len() - 1;
        }
        self.ui().set_profile_dirty(true);
        self.sync_candidate();
    }

    pub(crate) fn remove_candidate(&self) {
        {
            let mut state = self.state.borrow_mut();
            let index = state.candidate;
            let Some(editor) = &mut state.editor else {
                return;
            };
            if editor.launch.len() <= 1 || index >= editor.launch.len() {
                return;
            }
            editor.launch.remove(index);
            state.candidate = index.min(editor.launch.len() - 1);
        }
        self.ui().set_profile_dirty(true);
        self.sync_candidate();
    }

    pub(crate) fn save_profile(&self) {
        self.suggest_program_fields();
        if !self.validate_profile(true) {
            return;
        }
        if let Err(error) = self.capture_candidate() {
            self.error(error);
            return;
        }
        let ui = self.ui();
        let (mut config, mut profile, index) = {
            let state = self.state.borrow();
            let Some(editor) = state.editor.clone() else {
                return;
            };
            (state.config.clone(), editor, state.editor_index)
        };
        profile.id = ui.get_form_id().trim().to_owned();
        profile.name = ui.get_form_name().trim().to_owned();
        profile.platform = platform_from_index(ui.get_form_platform());
        profile.matcher = ui.get_form_matcher().trim().to_owned();
        profile.hotkey = ui.get_form_hotkey().trim().to_owned();
        profile.enabled = ui.get_form_enabled();
        profile.maximize = ui.get_form_maximize();
        profile.cycle_continuous = ui.get_form_cycle();
        let width = ui.get_form_quake_width();
        let height = ui.get_form_quake_height();
        if !(10..=100).contains(&width) || !(10..=100).contains(&height) {
            self.error(messages::error_quake_dimensions_must_be_between_10_and_100());
            return;
        }
        profile.quake = QuakeConfig {
            enabled: ui.get_form_quake_enabled(),
            edge: quake_edge_from_index(ui.get_form_quake_edge()),
            alignment: quake_alignment_from_index(ui.get_form_quake_alignment()),
            width_percent: width as u8,
            height_percent: height as u8,
            monitor: quake_monitor_from_index(ui.get_form_quake_monitor()),
            always_on_top: ui.get_form_quake_topmost(),
            hide_on_focus_loss: ui.get_form_quake_auto_hide(),
        };
        if let Some(index) = index {
            let Some(existing) = config.windows.profiles.get_mut(index) else {
                self.error(messages::error_app_list_changed_reload_configuration());
                return;
            };
            *existing = profile;
        } else {
            config.windows.profiles.push(profile);
        }
        self.save(config, SaveKind::Profile);
    }

    pub(crate) fn cancel_editor(&self) {
        self.end_shortcut_capture();
        self.state.borrow_mut().editor = None;
        self.state.borrow_mut().editor_index = None;
        let ui = self.ui();
        ui.set_editing(false);
        ui.set_selected_profile(-1);
        ui.set_profile_dirty(false);
        ui.set_shortcut_recording(0);
        ui.set_profile_testable(false);
        ui.set_profile_error("".into());
        ui.invoke_focus_page();
    }

    pub(crate) fn retain_saved_editor(&self) {
        let ui = self.ui();
        let mut state = self.state.borrow_mut();
        let index = state
            .editor_index
            .unwrap_or_else(|| state.config.windows.profiles.len().saturating_sub(1));
        let Some(profile) = state.config.windows.profiles.get(index).cloned() else {
            return;
        };
        state.editor_index = Some(index);
        state.candidate = state.candidate.min(profile.launch.len().saturating_sub(1));
        state.editor = Some(profile.clone());
        ui.set_selected_profile(index as i32);
        ui.set_form_id(profile.id.into());
        ui.set_form_name(profile.name.into());
        ui.set_form_matcher(profile.matcher.into());
        ui.set_form_hotkey(profile.hotkey.into());
        ui.set_profile_testable(profile.enabled && profile.platform == Platform::current());
        ui.set_profile_dirty(false);
        ui.set_form_validate(false);
        ui.set_profile_error("".into());
        drop(state);
        self.sync_candidate();
        self.validate_profile(false);
        // Keep the mounted editor, focus, expanded sections and scroll position.
    }

    pub(crate) fn cancel_profile(&self) {
        if self.ui().get_profile_dirty() {
            self.ask(
                ConfirmAction::CancelEdit,
                messages::confirm_discard_app_changes(),
                messages::confirm_the_current_app_has_unsaved_changes(),
            );
        } else {
            self.cancel_editor();
        }
    }

    pub(crate) fn delete_profile(&self) {
        self.ask(
            ConfirmAction::Delete,
            messages::confirm_delete_this_app_profile(),
            messages::confirm_this_removes_the_profile_and_shortcut_the_application_remains(),
        );
    }

    pub(crate) fn toggle_profile(&self, index: i32) {
        let id = {
            let state = self.state.borrow();
            if state.toggling || !state.config.windows.enabled {
                return;
            }
            let Some(profile) = state.config.windows.profiles.get(index as usize) else {
                return;
            };
            if !profile.enabled || profile.platform != Platform::current() {
                return;
            }
            profile.id.clone()
        };
        // The action names the saved profile. Drafts remain mounted, and the
        // existing unload guard keeps them alive while the manager is hidden.
        #[cfg(windows)]
        {
            use windows_sys::Win32::{
                Foundation::GetLastError, UI::WindowsAndMessaging::AllowSetForegroundWindow,
            };
            let host_pid = self.state.borrow().host_pid;
            if host_pid != 0 && unsafe { AllowSetForegroundWindow(host_pid) } == 0 {
                self.state.borrow_mut().last_error =
                    format!("AllowSetForegroundWindow({host_pid}) failed: {}", unsafe {
                        GetLastError()
                    })
                    .into();
            }
        }
        self.state.borrow_mut().toggling = true;
        self.hide();
        self.send(Work::Toggle(id));
    }
}
