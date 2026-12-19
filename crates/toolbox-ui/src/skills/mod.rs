//! Presentation and request ordering for the host-owned skills manager.
mod view_model;

use crate::{
    ConfirmAction, Controller, SkillAppRow, SkillRepositoryRow, SkillsState, UiPage,
    i18n::UiText,
    profiles::update_vec_model_in_place,
    with_controller,
    worker::{DialogKind, Work},
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, TimerMode, VecModel};
use std::{collections::BTreeSet, time::Duration};
use toolbox_core::{
    Response,
    skills::{SkillApp, SkillDeployMode, SkillsCommand, SkillsSnapshot},
};
use toolbox_i18n::messages;
use view_model::{
    app_counts_text, app_label, candidate_source_target, deployment_path, filtered_rows,
    managed_path, managed_skill_for_directory, now_seconds, operation_targets_selection,
    relative_time, remap_source_filter, repository_identity, repository_label, schedule_text,
    select_visible, selection_summary, source_options, source_target, sync_skill_rows_model,
};

#[derive(Default)]
pub(crate) struct SkillsUiState {
    pub snapshot: Option<SkillsSnapshot>,
    pub loading: bool,
    pub submitting: bool,
    pub selected_ids: BTreeSet<String>,
    error: Option<UiText>,
    install_apps: Vec<SkillApp>,
    pending_import: Option<String>,
    discover_after_add: Option<(String, Option<String>)>,
    reveal_after_install: Option<BTreeSet<String>>,
    operation: Option<SkillsCommand>,
    operation_pending: bool,
    operation_error: Option<UiText>,
    /// Repository ids behind source filter entries 3.. at the last render.
    source_repository_ids: Vec<String>,
}

impl SkillsUiState {
    pub(crate) fn has_pending_import(&self) -> bool {
        self.pending_import.is_some()
    }
}

impl Controller {
    pub(crate) fn skills_editable(&self) -> bool {
        let state = self.state.borrow();
        !state.skills.submitting
            && !state.dialog_open
            && state
                .skills
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| !snapshot.busy)
    }

    pub(crate) fn refresh_skills(&self) {
        {
            let mut state = self.state.borrow_mut();
            if state.skills.loading || state.skills.submitting || state.dialog_open {
                return;
            }
            state.skills.loading = true;
        }
        self.ui().global::<SkillsState>().set_loading(true);
        self.send(Work::GetSkills);
    }

    pub(crate) fn schedule_skills_poll(&self) {
        self.skills_timer.stop();
        let state = self.state.borrow();
        if !state.visible || self.ui().get_page() != crate::model::page_index(UiPage::Skills) {
            return;
        }
        let busy = state.skills.submitting
            || state
                .skills
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.busy);
        self.skills_timer.start(
            TimerMode::SingleShot,
            Duration::from_secs(if busy { 1 } else { 15 }),
            || {
                with_controller(|controller| {
                    controller.refresh_skills();
                    controller.schedule_skills_poll();
                });
            },
        );
    }

    pub(crate) fn submit_skills(&self, command: SkillsCommand) {
        if !self.skills_editable() {
            self.render_skills();
            self.say(messages::skills_wait_for_operation());
            return;
        }
        self.idle_timer.stop();
        {
            let mut state = self.state.borrow_mut();
            state.skills.submitting = true;
            state.skills.error = None;
            state.skills.operation = Some(command.clone());
            state.skills.operation_pending = true;
            state.skills.operation_error = None;
        }
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        skills.set_submitting(true);
        skills.set_error_text("".into());
        skills.set_result_title(
            messages::skills_request_sending()
                .render(self.locale())
                .into(),
        );
        // Do not call render_skills() here: re-applying the stale pre-command
        // snapshot would snap two-way controls (Switch/ComboBox/CheckBox) back
        // until the host's optimistic preview returns moments later.
        self.say(messages::skills_submitting());
        self.send(Work::Skills(command));
    }

    pub(crate) fn receive_skills(&self, result: Result<Response, String>, submitted: bool) {
        let stale_poll = {
            let mut state = self.state.borrow_mut();
            if submitted {
                state.skills.submitting = false;
                false
            } else {
                state.skills.loading = false;
                // A poll that raced a user submission carries pre-command state;
                // ignore it so it cannot overwrite the submission or wipe workflows.
                state.skills.submitting
            }
        };
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        skills.set_loading(self.state.borrow().skills.loading);
        skills.set_submitting(self.state.borrow().skills.submitting);
        if stale_poll {
            self.schedule_skills_poll();
            return;
        }
        match result.map_err(UiText::from).and_then(|response| {
            response
                .skills
                .ok_or_else(|| messages::skills_missing_state().into())
        }) {
            Ok(snapshot) => {
                let new_error = snapshot.last_error.clone().filter(|error| {
                    self.state
                        .borrow()
                        .skills
                        .snapshot
                        .as_ref()
                        .and_then(|previous| previous.last_error.as_ref())
                        != Some(error)
                });
                {
                    let mut state = self.state.borrow_mut();
                    state.skills.error = None;
                    if state.skills.operation_pending && !state.skills.submitting && !snapshot.busy
                    {
                        // Attribute a completed request's error once. A later
                        // background update must not attach its error to an old
                        // item merely because it was the last UI action.
                        state.skills.operation_error =
                            snapshot.last_error.clone().map(UiText::from);
                        state.skills.operation_pending = false;
                    }
                    state.skills.snapshot = Some(snapshot);
                    let installed = state
                        .skills
                        .snapshot
                        .as_ref()
                        .map(|snapshot| {
                            snapshot
                                .installed
                                .iter()
                                .map(|skill| skill.id.clone())
                                .collect::<BTreeSet<_>>()
                        })
                        .unwrap_or_default();
                    state
                        .skills
                        .selected_ids
                        .retain(|id| installed.contains(id));
                }
                self.render_skills();
                self.sync_diagnostics();
                if let Some(error) = new_error {
                    self.error(error);
                } else if submitted {
                    self.say(messages::skills_operation_accepted());
                }
                self.continue_skills_workflow();
            }
            Err(error) => {
                let mut state = self.state.borrow_mut();
                state.skills.error = Some(error.clone());
                if submitted {
                    state.skills.operation_error = Some(error.clone());
                    state.skills.operation_pending = false;
                    // Only a failed submission aborts its follow-up workflow;
                    // a transient GetSkills poll failure while the host job
                    // runs must preserve discover_after_add / reveal_after_install.
                    state.skills.discover_after_add = None;
                    state.skills.reveal_after_install = None;
                }
                drop(state);
                self.render_skills();
                self.error(error);
            }
        }
        self.schedule_skills_poll();
        // Accepted operations live in the host. They must not retain the UI.
        self.schedule_unload();
    }

    /// Follow up only after the host publishes completion, not its accepted/busy
    /// preview. Repository discovery remains an ordinary serialized host request.
    fn continue_skills_workflow(&self) {
        let mut state = self.state.borrow_mut();
        let Some(snapshot) = state.skills.snapshot.clone() else {
            return;
        };
        if snapshot.busy || state.skills.submitting {
            return;
        }
        if snapshot.last_error.is_some() {
            state.skills.discover_after_add = None;
            state.skills.reveal_after_install = None;
            return;
        }
        let added = state
            .skills
            .discover_after_add
            .take()
            .and_then(|(url, branch)| {
                snapshot
                    .repositories
                    .iter()
                    .find(|repo| {
                        repository_identity(&repo.url) == repository_identity(&url)
                            && repo.branch == branch
                    })
                    .map(|repo| repository_label(&snapshot, &repo.id))
            });
        let installed = state
            .skills
            .reveal_after_install
            .take()
            .and_then(|previous| {
                snapshot
                    .installed
                    .iter()
                    .find(|skill| !previous.contains(&skill.id))
                    .map(|skill| skill.id.clone())
            });
        if installed.is_some() {
            state.skills.pending_import = None;
        }
        drop(state);
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        if let Some(id) = installed {
            skills.set_view(0);
            skills.set_query("".into());
            skills.set_status_filter(0);
            skills.set_source_filter(0);
            skills.set_selected_id(id.into());
            skills.set_details_visible(true);
            self.render_skills();
        }
        if let Some(query) = added {
            // Do not pull the user away from a different view or close details
            // opened elsewhere while the request was running.
            if skills.get_view() == 3 {
                skills.set_view(1);
                skills.set_query(query.into());
                skills.set_details_visible(false);
            }
            skills.set_repository_url("".into());
            skills.set_repository_branch("".into());
            self.render_skills();
            self.submit_skills(SkillsCommand::Discover);
        }
    }

    pub(crate) fn render_skills(&self) {
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        let locale = self.locale();
        {
            let mut state = self.state.borrow_mut();
            let skills_state = &mut state.skills;
            if let Some(snapshot) = &skills_state.snapshot {
                let ids = snapshot
                    .repositories
                    .iter()
                    .map(|repository| repository.id.clone())
                    .collect::<Vec<_>>();
                skills.set_source_filter(remap_source_filter(
                    skills.get_source_filter(),
                    &skills_state.source_repository_ids,
                    &ids,
                ));
                skills_state.source_repository_ids = ids;
            }
        }
        let state = self.state.borrow();
        let error = if state.skills.submitting {
            String::new()
        } else if let Some(error) = &state.skills.error {
            error.render(locale)
        } else {
            state
                .skills
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.last_error.clone())
                .unwrap_or_default()
        };
        skills.set_error_text(error.clone().into());
        let Some(snapshot) = &state.skills.snapshot else {
            skills.set_empty_text(messages::skills_loading().render(locale).into());
            return;
        };
        skills.set_loaded(true);
        skills.set_busy(snapshot.busy);
        skills.set_daily_update(snapshot.daily_update);
        skills.set_deploy_mode(match snapshot.deploy_mode {
            SkillDeployMode::Symlink => 0,
            SkillDeployMode::Copy => 1,
        });
        skills.set_installed_count(snapshot.installed.len().min(i32::MAX as usize) as i32);
        skills.set_storage_path(snapshot.storage_path.clone().into());
        skills.set_schedule_text(schedule_text(snapshot, now_seconds(), locale).into());
        skills.set_activity_text(snapshot.message.clone().into());
        let mut notices = snapshot.warnings.clone();
        if snapshot.truncated {
            notices.insert(0, messages::skills_catalog_truncated().render(locale));
        }
        skills.set_notice_detail(notices.join("\n").into());
        skills.set_notice_text(
            if notices.is_empty() {
                String::new()
            } else {
                messages::skills_notice_count(notices.len()).render(locale)
            }
            .into(),
        );
        let affected_skill_count = snapshot
            .installed
            .iter()
            .filter(|skill| skill.last_error.is_some())
            .count();
        let problem_count = affected_skill_count
            + snapshot
                .repositories
                .iter()
                .filter(|repo| repo.last_error.is_some())
                .count();
        skills.set_problem_count(problem_count as i32);
        skills.set_affected_skill_count(affected_skill_count as i32);
        skills.set_result_summary(
            messages::skills_overview(snapshot.installed.len(), problem_count)
                .render(locale)
                .into(),
        );
        let result_title = if state.skills.submitting {
            messages::skills_request_sending()
        } else if snapshot.busy {
            match state.skills.operation.as_ref() {
                Some(SkillsCommand::Update { .. }) => messages::skills_updating(),
                Some(SkillsCommand::Discover) => messages::skills_discovering(),
                Some(SkillsCommand::Install { .. } | SkillsCommand::ImportLocal { .. }) => {
                    messages::skills_installing()
                }
                _ => messages::skills_background_work(),
            }
        } else if !error.is_empty() || problem_count > 0 {
            messages::skills_attention()
        } else if state.skills.operation.is_some() {
            messages::skills_operation_finished()
        } else {
            messages::skills_ready()
        };
        skills.set_result_title(result_title.render(locale).into());
        let mut activity_detail = vec![snapshot.message.clone()];
        if !error.is_empty() {
            activity_detail.push(error);
        }
        for skill in &snapshot.installed {
            if let Some(error) = &skill.last_error {
                activity_detail.push(format!(
                    "{}\n{}\n{}",
                    skill.name,
                    managed_path(snapshot, skill),
                    error
                ));
            }
        }
        for repository in &snapshot.repositories {
            if let Some(error) = &repository.last_error {
                activity_detail.push(format!("{}\n{}", repository.url, error));
            }
        }
        activity_detail.extend(notices);
        skills.set_activity_detail(
            activity_detail
                .into_iter()
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n")
                .into(),
        );
        let repositories = snapshot
            .repositories
            .iter()
            .map(|repository| {
                let count = snapshot
                    .installed
                    .iter()
                    .filter(|skill| skill.repository_id.as_deref() == Some(&repository.id))
                    .count();
                let branch = repository
                    .branch
                    .clone()
                    .unwrap_or_else(|| messages::skills_default_branch().render(locale));
                SkillRepositoryRow {
                    id: repository.id.clone().into(),
                    url: repository.url.clone().into(),
                    detail: messages::skills_repository_installed(count, branch)
                        .render(locale)
                        .into(),
                    error: repository.last_error.clone().unwrap_or_default().into(),
                    removable: count == 0,
                }
            })
            .collect::<Vec<_>>();
        if !skills
            .get_repositories()
            .iter()
            .eq(repositories.iter().cloned())
        {
            skills.set_repositories(ModelRc::new(VecModel::from(repositories)));
        }
        let view = skills.get_view();
        let options = source_options(snapshot, locale)
            .into_iter()
            .map(SharedString::from)
            .collect::<Vec<_>>();
        let status_filter = skills.get_status_filter().clamp(0, 3);
        let source_filter = skills
            .get_source_filter()
            .clamp(0, options.len().saturating_sub(1) as i32);
        skills.set_status_filter(status_filter);
        skills.set_source_filter(source_filter);
        if !skills
            .get_source_options()
            .iter()
            .eq(options.iter().cloned())
        {
            skills.set_source_options(ModelRc::new(VecModel::from(options)));
        }
        skills.set_app_counts_text(app_counts_text(snapshot, locale).into());
        let mut rows = filtered_rows(
            snapshot,
            view,
            &skills.get_query(),
            locale,
            status_filter,
            source_filter,
        );
        for row in &mut rows {
            row.selected = state.skills.selected_ids.contains(row.id.as_str());
        }
        let selection = selection_summary(snapshot, &state.skills.selected_ids, &rows);
        skills.set_all_selected(!rows.is_empty() && selection.visible == rows.len());
        skills.set_selected_count(selection.total as i32);
        skills.set_visible_selected_count(selection.visible as i32);
        skills.set_hidden_selected_count(selection.total.saturating_sub(selection.visible) as i32);
        skills.set_selection_text(
            messages::skills_selection_scope(
                selection.total.saturating_sub(selection.visible),
                selection.total,
            )
            .render(locale)
            .into(),
        );
        // Each batch icon is checked when every selected skill uses the app and
        // marked partial when only some do; a click enables all unless all are on.
        let fully_deployed =
            |index| selection.total > 0 && selection.deployed[index] == selection.total;
        let partial = (0..SkillApp::ALL.len())
            .map(|index| selection.deployed[index] > 0 && !fully_deployed(index))
            .collect::<Vec<_>>();
        let hints = SkillApp::ALL
            .iter()
            .enumerate()
            .map(|(index, app)| {
                let action = if fully_deployed(index) {
                    messages::skills_batch_click_disable()
                } else {
                    messages::skills_batch_click_enable()
                };
                let mut hint = messages::skills_batch_deployment(
                    app_label(*app, locale),
                    selection.deployed[index],
                    selection.total,
                )
                .render(locale);
                if matches!(app, SkillApp::SharedAgents) {
                    hint.push('\n');
                    hint.push_str(&deployment_path(snapshot, *app, ""));
                }
                hint.push('\n');
                hint.push_str(&action.render(locale));
                SharedString::from(hint)
            })
            .collect::<Vec<_>>();
        let enabled = (0..SkillApp::ALL.len())
            .map(fully_deployed)
            .collect::<Vec<_>>();
        if !skills
            .get_batch_partial()
            .iter()
            .eq(partial.iter().copied())
        {
            skills.set_batch_partial(ModelRc::new(VecModel::from(partial)));
        }
        if !skills.get_batch_hints().iter().eq(hints.iter().cloned()) {
            skills.set_batch_hints(ModelRc::new(VecModel::from(hints)));
        }
        if !skills
            .get_batch_enabled()
            .iter()
            .eq(enabled.iter().copied())
        {
            skills.set_batch_enabled(ModelRc::new(VecModel::from(enabled)));
        }
        let previous_id = skills.get_selected_id();
        // An open detail page keeps its skill when an edit made there moves it
        // out of the current filter; it closes only once the skill is gone.
        let pinned = (view == 0
            && skills.get_details_visible()
            && !rows.iter().any(|row| row.id == previous_id))
        .then(|| {
            filtered_rows(snapshot, view, "", locale, 0, 0)
                .into_iter()
                .find(|row| row.id == previous_id)
        })
        .flatten();
        let selected = rows
            .iter()
            .find(|row| row.id == previous_id)
            .or(pinned.as_ref())
            .or_else(|| rows.first());
        let pending_import = state.skills.pending_import.as_deref();
        let selected_id = pending_import
            .map(SharedString::from)
            .unwrap_or_else(|| selected.map(|row| row.id.clone()).unwrap_or_default());
        skills.set_selected_index(
            rows.iter()
                .position(|row| row.id == selected_id)
                .map(|index| index as i32)
                .unwrap_or(-1),
        );
        if skills.get_details_visible() && pending_import.is_none() && previous_id != selected_id {
            skills.set_details_visible(false);
        }
        skills.set_selected_id(selected_id.clone());
        skills.set_selected_name(selected.map(|row| row.name.clone()).unwrap_or_default());
        skills.set_selected_description(
            selected
                .map(|row| row.description.clone())
                .unwrap_or_default(),
        );
        skills.set_selected_source(selected.map(|row| row.detail.clone()).unwrap_or_default());
        skills.set_selected_installed(selected.is_some_and(|row| row.installed));
        skills.set_selected_linked(selected.is_some_and(|row| row.linked));
        skills.set_selected_detail("".into());
        skills.set_selected_error("".into());
        skills.set_selected_summary("".into());
        skills.set_selected_master_path("".into());
        skills.set_selected_source_target("".into());
        skills.set_selected_managed_id("".into());
        skills.set_selected_updatable(false);
        skills.set_import_from_folder(pending_import.is_some());
        skills.set_import_path(pending_import.unwrap_or_default().into());
        let installed = (view == 0 && pending_import.is_none())
            .then(|| {
                snapshot
                    .installed
                    .iter()
                    .find(|skill| skill.id == selected_id.as_str())
            })
            .flatten();
        let mut directory = String::new();
        if let Some(installed) = installed {
            directory = installed.directory.clone();
            let revision = installed.revision.as_deref().unwrap_or("—");
            let updated = relative_time(installed.updated_at, now_seconds(), locale);
            let path = managed_path(snapshot, installed);
            skills.set_selected_detail(
                messages::skills_detail(&directory, revision, &updated)
                    .render(locale)
                    .into(),
            );
            skills.set_selected_summary(
                messages::skills_selected_summary(&directory, revision, &updated)
                    .render(locale)
                    .into(),
            );
            skills.set_selected_master_path(path.into());
            skills.set_selected_source_target(source_target(snapshot, installed).into());
            skills.set_selected_updatable(installed.repository_id.is_some());
            skills.set_selected_error(installed.last_error.clone().unwrap_or_default().into());
        } else if let Some(path) = pending_import {
            // The host names an imported skill after its folder, so a picked
            // folder gets the same "already managed" review as a scanned one.
            let managed = std::path::Path::new(path)
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| managed_skill_for_directory(snapshot, name));
            if let Some(managed) = managed {
                skills.set_selected_managed_id(managed.id.clone().into());
            }
            skills.set_selected_name(messages::skills_review_local_import().render(locale).into());
            skills.set_selected_description("".into());
            skills.set_selected_source(path.into());
            skills.set_selected_installed(managed.is_some());
            skills.set_selected_linked(false);
            skills.set_selected_master_path(path.into());
            skills.set_selected_source_target(path.into());
        } else if view == 1 {
            if let Some(candidate) = snapshot
                .available
                .iter()
                .find(|skill| skill.id == selected_id.as_str())
            {
                directory = candidate.directory.clone();
                if let Some(managed) = managed_skill_for_directory(snapshot, &directory) {
                    skills.set_selected_managed_id(managed.id.clone().into());
                }
                skills.set_selected_source_target(
                    candidate_source_target(snapshot, candidate).into(),
                );
            }
        } else if view == 2
            && let Some(local) = snapshot
                .local
                .iter()
                .find(|skill| skill.path == selected_id.as_str())
        {
            if let Some(managed) = managed_skill_for_directory(snapshot, &local.directory) {
                skills.set_selected_managed_id(managed.id.clone().into());
            }
            // App paths are base directories until the host resolves the local
            // source, including junction targets, at import time.
            skills.set_selected_master_path(
                local.target.as_ref().unwrap_or(&local.path).clone().into(),
            );
            skills.set_selected_source_target(local.path.clone().into());
        }
        if skills.get_selected_error().is_empty()
            && state
                .skills
                .operation
                .as_ref()
                .is_some_and(|operation| operation_targets_selection(operation, view, &selected_id))
            && let Some(error) = &state.skills.operation_error
        {
            skills.set_selected_error(error.render(locale).into());
        }
        let enabled_apps = installed
            .map(|skill| skill.apps.as_slice())
            .unwrap_or(&state.skills.install_apps);
        let apps = SkillApp::ALL
            .iter()
            .enumerate()
            .map(|(index, app)| SkillAppRow {
                index: index as i32,
                name: app_label(*app, locale).into(),
                path: deployment_path(snapshot, *app, &directory).into(),
                enabled: enabled_apps.contains(app),
                badge: if *app == SkillApp::SharedAgents {
                    ".as".into()
                } else {
                    "".into()
                },
            })
            .collect::<Vec<_>>();
        let filtered = !skills.get_query().trim().is_empty()
            || (view == 0 && (status_filter != 0 || source_filter != 0));
        let empty = match (filtered, view) {
            (true, _) => messages::skills_empty_matches(),
            (false, 0) => messages::skills_empty_managed(),
            (false, 1) if snapshot.repositories.is_empty() => messages::skills_empty_sources(),
            (false, 1) => messages::skills_empty_discovery(),
            (false, _) => messages::skills_empty_local(),
        };
        drop(state);
        update_vec_model_in_place(&self.skills_apps_model, apps);
        sync_skill_rows_model(&self.skills_rows_model, rows);
        skills.set_filtered(filtered);
        skills.set_empty_text(empty.render(locale).into());
    }

    pub(crate) fn skills_view(&self, view: i32) {
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        if !(0..=3).contains(&view) || skills.get_view() == view {
            return;
        }
        skills.set_view(view);
        skills.set_selected_id("".into());
        skills.set_details_visible(false);
        skills.set_activity_visible(false);
        {
            let mut state = self.state.borrow_mut();
            state.skills.pending_import = None;
            state.skills.reveal_after_install = None;
        }
        self.render_skills();
    }

    pub(crate) fn set_skill_deploy_mode(&self, index: i32) {
        let mode = match index {
            0 => SkillDeployMode::Symlink,
            1 => SkillDeployMode::Copy,
            _ => {
                self.render_skills();
                return;
            }
        };
        if !self.skills_editable() {
            self.render_skills();
            return;
        }
        if self
            .state
            .borrow()
            .skills
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.deploy_mode == mode)
        {
            return;
        }
        // The host changes the default only. Never synthesize disable/enable
        // operations or rewrite the user's local source-import choice here.
        self.submit_skills(SkillsCommand::SetDeployMode { mode });
    }

    pub(crate) fn select_skill(&self, id: String) {
        self.ui().global::<SkillsState>().set_selected_id(id.into());
        self.render_skills();
    }

    pub(crate) fn open_skill_details(&self, id: String) {
        if !self
            .ui()
            .global::<SkillsState>()
            .get_rows()
            .iter()
            .any(|row| row.id.as_str() == id)
        {
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            state.skills.pending_import = None;
            state.skills.reveal_after_install = None;
        }
        self.select_skill(id);
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        skills.set_details_visible(true);
        skills.set_activity_visible(false);
    }

    pub(crate) fn show_managed_skill(&self) {
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        let id = skills.get_selected_managed_id().to_string();
        if id.is_empty()
            || !self
                .state
                .borrow()
                .skills
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.installed.iter().any(|skill| skill.id == id))
        {
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            state.skills.pending_import = None;
            state.skills.reveal_after_install = None;
        }
        skills.set_view(0);
        skills.set_query("".into());
        skills.set_status_filter(0);
        skills.set_source_filter(0);
        skills.set_selected_id(id.into());
        skills.set_details_visible(true);
        skills.set_activity_visible(false);
        self.render_skills();
    }

    pub(crate) fn close_skill_details(&self) {
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        skills.set_details_visible(false);
        {
            let mut state = self.state.borrow_mut();
            state.skills.pending_import = None;
            state.skills.reveal_after_install = None;
        }
        self.render_skills();
    }

    pub(crate) fn move_skill_selection(&self, delta: i32) {
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        let rows = skills.get_rows();
        if rows.row_count() == 0 {
            return;
        }
        let current = rows
            .iter()
            .position(|row| row.id == skills.get_selected_id())
            .unwrap_or(0) as i32;
        let index = current
            .saturating_add(delta)
            .clamp(0, rows.row_count() as i32 - 1) as usize;
        if let Some(row) = rows.row_data(index) {
            self.select_skill(row.id.into());
        }
    }

    pub(crate) fn clear_skill_selection(&self) {
        self.state.borrow_mut().skills.selected_ids.clear();
        self.render_skills();
    }

    fn clear_skill_filters(&self) {
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        skills.set_query("".into());
        skills.set_status_filter(0);
        skills.set_source_filter(0);
        self.render_skills();
    }

    fn show_skill_problems(&self) {
        self.skills_view(0);
        self.clear_skill_filters();
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        skills.set_activity_visible(false);
        skills.set_details_visible(false);
        skills.set_status_filter(3);
        self.render_skills();
    }

    fn browse_skill_repository(&self, id: String) {
        let snapshot = self.state.borrow().skills.snapshot.clone();
        let Some(snapshot) = snapshot else {
            return;
        };
        if !snapshot.repositories.iter().any(|repo| repo.id == id) {
            return;
        }
        self.skills_view(1);
        self.ui()
            .global::<SkillsState>()
            .set_query(repository_label(&snapshot, &id).into());
        self.render_skills();
        if !snapshot
            .available
            .iter()
            .any(|skill| skill.repository_id == id)
        {
            self.submit_skills(SkillsCommand::Discover);
        }
    }

    pub(crate) fn refresh_skill_view(&self) {
        match self.ui().global::<SkillsState>().get_view() {
            1 | 3 => self.submit_skills(SkillsCommand::Discover),
            2 => self.submit_skills(SkillsCommand::ScanLocal),
            _ => self.refresh_skills(),
        }
    }

    pub(crate) fn add_skill_repository(&self) {
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        let url = skills.get_repository_url().trim().to_owned();
        if url.is_empty() {
            self.error(messages::skills_enter_repository());
            return;
        }
        let branch = skills.get_repository_branch().trim().to_owned();
        if !self.skills_editable() {
            return;
        }
        let branch = (!branch.is_empty()).then_some(branch);
        self.state.borrow_mut().skills.discover_after_add = Some((url.clone(), branch.clone()));
        self.submit_skills(SkillsCommand::AddRepository { url, branch });
    }

    pub(crate) fn toggle_skill_app(&self, index: i32, enabled: bool) {
        let Some(app) = usize::try_from(index)
            .ok()
            .and_then(|index| SkillApp::ALL.get(index))
            .copied()
        else {
            return;
        };
        if !self.skills_editable() {
            self.render_skills();
            return;
        }
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        if skills.get_view() == 0 {
            let id = skills.get_selected_id().to_string();
            if !id.is_empty() {
                self.submit_skills(SkillsCommand::SetEnabled {
                    skill_id: id,
                    app,
                    enabled,
                });
            }
        } else {
            let mut state = self.state.borrow_mut();
            state.skills.install_apps.retain(|value| *value != app);
            if enabled {
                state.skills.install_apps.push(app);
            }
            drop(state);
            self.render_skills();
        }
    }

    pub(crate) fn toggle_skill_row_app(&self, id: String, index: i32, enabled: bool) {
        let Some(app) = usize::try_from(index)
            .ok()
            .and_then(|index| SkillApp::ALL.get(index))
            .copied()
        else {
            return;
        };
        if !self.skills_editable() {
            self.render_skills();
            return;
        }
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        if skills.get_view() != 0
            || !skills
                .get_rows()
                .iter()
                .any(|row| row.id.as_str() == id.as_str())
        {
            return;
        }
        skills.set_selected_id(id.clone().into());
        self.render_skills();
        self.submit_skills(SkillsCommand::SetEnabled {
            skill_id: id,
            app,
            enabled,
        });
    }

    pub(crate) fn toggle_skill_selection(&self, id: String, selected: bool) {
        let mut state = self.state.borrow_mut();
        if selected {
            state.skills.selected_ids.insert(id);
        } else {
            state.skills.selected_ids.remove(&id);
        }
        drop(state);
        self.render_skills();
    }

    pub(crate) fn toggle_skill_selection_all(&self, selected: bool) {
        let ids = self
            .ui()
            .global::<SkillsState>()
            .get_rows()
            .iter()
            .map(|row| row.id.to_string())
            .collect::<Vec<_>>();
        let mut state = self.state.borrow_mut();
        select_visible(&mut state.skills.selected_ids, &ids, selected);
        drop(state);
        self.render_skills();
    }

    pub(crate) fn batch_set_skill_app(&self, index: i32, enabled: bool) {
        let Some(app) = usize::try_from(index)
            .ok()
            .and_then(|index| SkillApp::ALL.get(index))
            .copied()
        else {
            return;
        };
        let ids = self
            .state
            .borrow()
            .skills
            .selected_ids
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return;
        }
        if !self.skills_editable() {
            self.render_skills();
            return;
        }
        self.submit_skills(SkillsCommand::SetEnabledBatch {
            skill_ids: ids,
            app,
            enabled,
        });
    }

    pub(crate) fn install_selected_skill(&self) {
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        let id = skills.get_selected_id().to_string();
        if id.is_empty()
            || skills.get_selected_installed()
            || !self.skills_editable()
            || skills.get_view() != 1
            || self.state.borrow().skills.pending_import.is_some()
        {
            return;
        }
        let apps = self.state.borrow().skills.install_apps.clone();
        self.record_installed_for_reveal();
        self.submit_skills(SkillsCommand::Install {
            candidate_id: id,
            apps,
        });
    }

    pub(crate) fn import_selected_skill(&self, link: bool) {
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        if skills.get_selected_installed() || !self.skills_editable() {
            return;
        }
        let apps = self.state.borrow().skills.install_apps.clone();
        let pending_import = self.state.borrow().skills.pending_import.clone();
        let path = match (pending_import, skills.get_view()) {
            (Some(path), _) if !path.is_empty() => path,
            (None, 2) => {
                let id = skills.get_selected_id().to_string();
                if id.is_empty() {
                    return;
                }
                id
            }
            _ => return,
        };
        self.record_installed_for_reveal();
        self.submit_skills(SkillsCommand::ImportLocal { path, apps, link });
    }

    fn record_installed_for_reveal(&self) {
        let installed = self
            .state
            .borrow()
            .skills
            .snapshot
            .as_ref()
            .map(|snapshot| {
                snapshot
                    .installed
                    .iter()
                    .map(|skill| skill.id.clone())
                    .collect()
            });
        self.state.borrow_mut().skills.reveal_after_install = installed;
    }

    pub(crate) fn update_selected_skill(&self) {
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        if skills.get_view() == 0 && skills.get_selected_updatable() {
            self.submit_skills(SkillsCommand::Update {
                skill_id: Some(skills.get_selected_id().to_string()),
            });
        }
    }

    pub(crate) fn uninstall_selected_skill(&self) {
        let ui = self.ui();
        let skills = ui.global::<SkillsState>();
        if !self.skills_editable() || skills.get_view() != 0 || skills.get_selected_id().is_empty()
        {
            return;
        }
        self.ask(
            ConfirmAction::UninstallSkill(skills.get_selected_id().to_string()),
            messages::skills_uninstall_title(skills.get_selected_name().to_string()),
            messages::skills_uninstall_body(),
        );
    }

    pub(crate) fn import_skill_folder(&self, path: Result<Option<String>, UiText>) {
        self.state.borrow_mut().dialog_open = false;
        self.ui().set_dialog_busy(false);
        match path {
            Ok(Some(path)) => {
                self.state.borrow_mut().skills.pending_import = Some(path);
                let ui = self.ui();
                let skills = ui.global::<SkillsState>();
                skills.set_view(2);
                skills.set_details_visible(true);
                skills.set_activity_visible(false);
                self.render_skills();
                self.ui().invoke_focus_page();
            }
            Ok(None) => {}
            Err(error) => self.error(error),
        }
        self.schedule_skills_poll();
        self.schedule_unload();
    }
}

pub(crate) fn connect_callbacks(ui: &crate::AppWindow) {
    let skills = ui.global::<SkillsState>();
    skills.on_change_view(|view| with_controller(|controller| controller.skills_view(view)));
    skills.on_search(|query| {
        with_controller(|controller| {
            controller.ui().global::<SkillsState>().set_query(query);
            controller.render_skills();
        });
    });
    skills.on_select(|id| with_controller(|controller| controller.select_skill(id.into())));
    skills.on_open_details(|id| {
        with_controller(|controller| controller.open_skill_details(id.into()))
    });
    skills.on_close_details(|| with_controller(Controller::close_skill_details));
    skills.on_show_managed(|| with_controller(Controller::show_managed_skill));
    skills.on_move_selection(|delta| {
        with_controller(|controller| controller.move_skill_selection(delta))
    });
    skills.on_clear_selection(|| with_controller(Controller::clear_skill_selection));
    skills.on_clear_filters(|| with_controller(Controller::clear_skill_filters));
    skills.on_show_problems(|| with_controller(Controller::show_skill_problems));
    skills.on_browse_repository(|id| {
        with_controller(|controller| controller.browse_skill_repository(id.into()))
    });
    skills.on_refresh(|| with_controller(Controller::refresh_skill_view));
    skills.on_update_all(|| {
        with_controller(|controller| {
            controller.submit_skills(SkillsCommand::Update { skill_id: None })
        });
    });
    skills.on_set_daily(|enabled| {
        with_controller(|controller| {
            controller.submit_skills(SkillsCommand::SetDailyUpdate { enabled })
        });
    });
    skills.on_set_deploy_mode(|mode| {
        with_controller(|controller| controller.set_skill_deploy_mode(mode));
    });
    skills.on_add_repository(|| with_controller(Controller::add_skill_repository));
    skills.on_remove_repository(|id| {
        with_controller(|controller| {
            controller.submit_skills(SkillsCommand::RemoveRepository { id: id.into() })
        });
    });
    skills.on_import_folder(|| {
        with_controller(|controller| {
            if controller.skills_editable() {
                controller.start_dialog(DialogKind::SkillImport);
            }
        });
    });
    skills.on_toggle_app(|index, enabled| {
        with_controller(|controller| controller.toggle_skill_app(index, enabled));
    });
    skills.on_toggle_row_app(|id, index, enabled| {
        with_controller(|controller| controller.toggle_skill_row_app(id.into(), index, enabled));
    });
    skills.on_filter_changed(|| with_controller(Controller::render_skills));
    skills.on_toggle_select(|id, selected| {
        with_controller(|controller| controller.toggle_skill_selection(id.into(), selected));
    });
    skills.on_toggle_select_all(|selected| {
        with_controller(|controller| controller.toggle_skill_selection_all(selected));
    });
    skills.on_batch_app(|index, enabled| {
        with_controller(|controller| controller.batch_set_skill_app(index, enabled));
    });
    skills.on_install(|| with_controller(Controller::install_selected_skill));
    skills.on_import_local(|link| {
        with_controller(|controller| controller.import_selected_skill(link));
    });
    skills.on_update_selected(|| with_controller(Controller::update_selected_skill));
    skills.on_uninstall(|| with_controller(Controller::uninstall_selected_skill));
    skills.on_open_source(|target| {
        with_controller(|controller| controller.send(Work::OpenTarget(target.to_string())));
    });
    skills.on_show_details(|| {
        with_controller(|controller| {
            controller
                .ui()
                .global::<SkillsState>()
                .set_activity_visible(true);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SkillListRow;
    use toolbox_core::skills::{
        InstalledSkill, LocalSkill, SkillAppPath, SkillCandidate, SkillRepository,
    };

    fn row_app(row: &SkillListRow, index: usize) -> bool {
        row.app_states.row_data(index).unwrap_or(false)
    }

    fn row_app_hint(row: &SkillListRow, index: usize) -> SharedString {
        row.app_hints.row_data(index).unwrap_or_default()
    }

    fn batch_app(skills: &SkillsState, index: usize) -> bool {
        skills.get_batch_enabled().row_data(index).unwrap_or(false)
    }

    fn installed_skill(
        id: &str,
        repository_id: Option<&str>,
        apps: &[SkillApp],
        linked: bool,
    ) -> InstalledSkill {
        InstalledSkill {
            id: id.into(),
            directory: id.into(),
            name: id.into(),
            description: String::new(),
            repository_id: repository_id.map(Into::into),
            source_path: None,
            revision: None,
            apps: apps.to_vec(),
            updated_at: 0,
            last_error: None,
            linked,
            target: linked.then(|| format!("/vault/{id}")),
        }
    }

    fn ux_snapshot() -> SkillsSnapshot {
        SkillsSnapshot {
            storage_path: "/toolbox/managed".into(),
            app_paths: SkillApp::ALL
                .iter()
                .map(|app| SkillAppPath {
                    app: *app,
                    path: format!("/apps/{}", app.label()),
                })
                .collect(),
            repositories: vec![SkillRepository {
                id: "source".into(),
                url: "https://github.com/sean2077/skills.git".into(),
                branch: None,
                revision: Some("0123456789abcdef".into()),
                last_error: None,
            }],
            installed: vec![
                installed_skill("alpha", Some("source"), &[SkillApp::Claude], false),
                installed_skill("beta", Some("source"), &[], false),
            ],
            ..SkillsSnapshot::default()
        }
    }

    fn assert_path_eq(actual: &str, expected: &str) {
        assert_eq!(std::path::Path::new(actual), std::path::Path::new(expected));
    }

    fn shared_target_snapshot() -> SkillsSnapshot {
        let mut snapshot = ux_snapshot();
        for target in &mut snapshot.app_paths {
            if target.app == SkillApp::SharedAgents {
                target.path = "/home/sean/.agents/skills".into();
            }
        }
        snapshot.installed[0].apps.push(SkillApp::SharedAgents);
        snapshot
    }

    fn receive_snapshot(controller: &Controller, snapshot: SkillsSnapshot, submitted: bool) {
        controller.receive_skills(
            Ok(Response {
                ok: true,
                skills: Some(snapshot),
                ..Response::default()
            }),
            submitted,
        );
    }

    fn prepare_keyboard_fixture(ui: &crate::AppWindow, controller: &Controller) {
        receive_snapshot(controller, ux_snapshot(), false);
        ui.set_page(4);
        ui.window().set_size(slint::LogicalSize::new(1120.0, 780.0));
        ui.show().unwrap();
        ui.invoke_focus_page();
    }

    fn press_key(ui: &crate::AppWindow, text: impl Into<SharedString>) {
        use slint::platform::WindowEvent;
        let text = text.into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text });
    }

    fn open_keyboard_menu(ui: &crate::AppWindow) {
        use slint::platform::{Key, WindowEvent};
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Shift.into(),
        });
        press_key(ui, Key::F10);
        ui.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::Shift.into(),
        });
    }

    #[test]
    fn escape_closes_skill_details_and_activity_before_dismissing_the_window() {
        use slint::platform::Key;
        use std::{cell::Cell, rc::Rc};
        crate::tests::with_test_ui(|ui, controller, _| {
            prepare_keyboard_fixture(ui, controller);
            let dismissed = Rc::new(Cell::new(0));
            let dismissals = dismissed.clone();
            ui.on_dismiss(move || dismissals.set(dismissals.get() + 1));
            let closed = Rc::new(Cell::new(0));
            let closures = closed.clone();
            let weak = ui.as_weak();
            let skills = ui.global::<SkillsState>();
            skills.on_close_details(move || {
                closures.set(closures.get() + 1);
                weak.unwrap()
                    .global::<SkillsState>()
                    .set_details_visible(false);
            });
            controller.open_skill_details("alpha".into());
            ui.invoke_focus_page();
            press_key(ui, Key::Escape);
            assert_eq!(closed.get(), 1);
            assert!(!skills.get_details_visible());
            assert_eq!(dismissed.get(), 0);

            skills.set_activity_visible(true);
            ui.invoke_focus_page();
            press_key(ui, Key::Escape);
            assert!(!skills.get_activity_visible());
            assert_eq!(dismissed.get(), 0);
            press_key(ui, Key::Escape);
            assert_eq!(dismissed.get(), 1);
        });
    }

    #[test]
    fn keyboard_menu_routes_actions_skips_disabled_items_and_ignores_repeat() {
        use slint::platform::{Key, WindowEvent};
        use std::{cell::Cell, rc::Rc};
        crate::tests::with_test_ui(|ui, controller, _| {
            prepare_keyboard_fixture(ui, controller);
            let skills = ui.global::<SkillsState>();
            let updated = Rc::new(Cell::new(0));
            let updates = updated.clone();
            skills.on_update_selected(move || updates.set(updates.get() + 1));
            let uninstalled = Rc::new(Cell::new(0));
            let uninstalls = uninstalled.clone();
            skills.on_uninstall(move || uninstalls.set(uninstalls.get() + 1));
            let dismissed = Rc::new(Cell::new(0));
            let dismissals = dismissed.clone();
            ui.on_dismiss(move || dismissals.set(dismissals.get() + 1));

            press_key(ui, Key::DownArrow);
            open_keyboard_menu(ui);
            press_key(ui, Key::DownArrow);
            ui.window().dispatch_event(WindowEvent::KeyPressRepeated {
                text: Key::Return.into(),
            });
            assert_eq!(updated.get(), 0);
            press_key(ui, Key::Return);
            assert_eq!(updated.get(), 1);
            assert_eq!(uninstalled.get(), 0);

            skills.set_selected_updatable(false);
            open_keyboard_menu(ui);
            press_key(ui, Key::DownArrow);
            press_key(ui, Key::Return);
            assert_eq!(updated.get(), 1);
            assert_eq!(uninstalled.get(), 1);

            open_keyboard_menu(ui);
            press_key(ui, Key::Escape);
            assert_eq!(dismissed.get(), 0, "Escape dismisses only the popup");
            press_key(ui, Key::Escape);
            assert_eq!(dismissed.get(), 1);
        });
    }

    #[test]
    fn list_keyboard_routes_navigation_and_never_selects_an_empty_result() {
        use slint::platform::{Key, WindowEvent};
        use std::{cell::RefCell, rc::Rc};
        crate::tests::with_test_ui(|ui, controller, _| {
            prepare_keyboard_fixture(ui, controller);
            let skills = ui.global::<SkillsState>();
            let movement = Rc::new(RefCell::new(Vec::new()));
            let moved = movement.clone();
            skills.on_move_selection(move |delta| moved.borrow_mut().push(delta));
            let details = Rc::new(RefCell::new(Vec::new()));
            let opened = details.clone();
            skills.on_open_details(move |id| opened.borrow_mut().push(id.to_string()));
            let selection = Rc::new(RefCell::new(Vec::new()));
            let selected = selection.clone();
            skills.on_toggle_select(move |id, checked| {
                selected.borrow_mut().push((id.to_string(), checked));
            });

            press_key(ui, Key::DownArrow);
            assert_eq!(*movement.borrow(), [1]);
            press_key(ui, Key::Return);
            assert_eq!(*details.borrow(), ["alpha"]);
            ui.window()
                .dispatch_event(WindowEvent::KeyPressed { text: " ".into() });
            ui.window()
                .dispatch_event(WindowEvent::KeyPressRepeated { text: " ".into() });
            ui.window()
                .dispatch_event(WindowEvent::KeyReleased { text: " ".into() });
            assert_eq!(*selection.borrow(), [("alpha".to_owned(), true)]);

            skills.set_query("no matching skill exists".into());
            controller.render_skills();
            assert_eq!(skills.get_rows().row_count(), 0);
            assert_eq!(skills.get_selected_index(), -1);
            press_key(ui, " ");
            assert_eq!(*selection.borrow(), [("alpha".to_owned(), true)]);
        });
    }

    #[test]
    fn shared_target_routes_row_detail_and_batch_commands() {
        let (index, app, path) = (5, SkillApp::SharedAgents, "/home/sean/.agents/skills");
        crate::tests::with_test_ui(move |ui, controller, receive| {
            let snapshot = shared_target_snapshot();
            receive_snapshot(controller, snapshot.clone(), false);
            let skills = ui.global::<SkillsState>();
            let alpha = skills.get_rows().row_data(0).unwrap();
            let beta = skills.get_rows().row_data(1).unwrap();
            assert!(row_app(&alpha, 5));
            assert!(!row_app(&beta, 5));
            assert_eq!(skills.get_apps().row_count(), 6);
            assert_eq!(
                skills.get_apps().row_data(5).unwrap().name,
                "通用 (.agents)"
            );
            assert_eq!(
                skills.get_app_counts_text(),
                "Claude Code 1 · 通用 (.agents) 1"
            );
            let hint = row_app_hint(&alpha, 5);
            assert_path_eq(hint.split_once('\n').unwrap().1, &format!("{path}/alpha"));

            controller.toggle_skill_selection_all(true);
            skills.set_query("alpha".into());
            controller.render_skills();
            assert_eq!(skills.get_hidden_selected_count(), 1);
            assert!(skills.get_batch_partial().row_data(index as usize).unwrap());
            assert!(!batch_app(&skills, 5));
            assert!(
                skills
                    .get_batch_hints()
                    .row_data(index as usize)
                    .unwrap()
                    .contains(path)
            );
            controller.batch_set_skill_app(index, true);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::SetEnabledBatch { skill_ids, app: target, enabled: true })
                    if target == app && skill_ids == ["alpha", "beta"]
            ));

            receive_snapshot(controller, snapshot.clone(), true);
            controller.toggle_skill_row_app("alpha".into(), index, true);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::SetEnabled { skill_id, app: target, enabled: true })
                    if target == app && skill_id == "alpha"
            ));
            receive_snapshot(controller, snapshot, true);
            controller.open_skill_details("alpha".into());
            assert_path_eq(
                skills
                    .get_apps()
                    .row_data(index as usize)
                    .unwrap()
                    .path
                    .as_str(),
                &format!("{path}/alpha"),
            );
            ui.set_setting_language(1);
            controller.apply_language();
            assert_eq!(
                skills.get_apps().row_data(5).unwrap().name,
                "Shared (.agents)"
            );
            controller.toggle_skill_app(index, false);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::SetEnabled { skill_id, app: target, enabled: false })
                    if target == app && skill_id == "alpha"
            ));
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn shared_target_is_an_explicit_install_and_local_import_choice() {
        let (index, app) = (5, SkillApp::SharedAgents);
        crate::tests::with_test_ui(move |ui, controller, receive| {
            let mut snapshot = shared_target_snapshot();
            snapshot.available.push(SkillCandidate {
                id: "source:gamma".into(),
                repository_id: "source".into(),
                path: "gamma".into(),
                directory: "gamma".into(),
                name: "Gamma".into(),
                description: String::new(),
                installed: false,
            });
            receive_snapshot(controller, snapshot.clone(), false);
            controller.skills_view(1);
            let skills = ui.global::<SkillsState>();
            assert!(skills.get_apps().iter().all(|target| !target.enabled));
            controller.toggle_skill_app(index, true);
            assert!(receive.try_recv().is_err());
            controller.install_selected_skill();
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::Install { candidate_id, apps })
                    if candidate_id == "source:gamma" && apps == [app]
            ));

            receive_snapshot(controller, snapshot, true);
            controller.toggle_skill_app(index, false);
            controller.import_skill_folder(Ok(Some("/tmp/shared-review".into())));
            assert!(skills.get_apps().iter().all(|target| !target.enabled));
            controller.toggle_skill_app(index, true);
            assert!(receive.try_recv().is_err());
            controller.import_selected_skill(true);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::ImportLocal { path, apps, link: true })
                    if path == "/tmp/shared-review" && apps == [app]
            ));
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn deselect_visible_preserves_hidden_selection_and_explicit_clear_removes_it() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            receive_snapshot(controller, ux_snapshot(), false);
            let skills = ui.global::<SkillsState>();
            controller.toggle_skill_selection("alpha".into(), true);
            skills.set_query("beta".into());
            controller.render_skills();
            controller.toggle_skill_selection_all(true);
            assert_eq!(skills.get_selected_count(), 2);
            assert_eq!(skills.get_hidden_selected_count(), 1);
            assert_eq!(skills.get_visible_selected_count(), 1);
            assert!(!batch_app(&skills, 0));
            assert!(skills.get_batch_partial().row_data(0).unwrap());
            assert!(!skills.get_batch_partial().row_data(1).unwrap());
            assert_eq!(
                skills.get_batch_hints().row_data(0).unwrap(),
                "Claude Code：所选 2 项中已有 1 项部署\n点击为所选技能全部启用。"
            );
            controller.toggle_skill_selection("beta".into(), false);
            assert!(batch_app(&skills, 0));
            assert!(!skills.get_batch_partial().row_data(0).unwrap());
            assert!(
                skills
                    .get_batch_hints()
                    .row_data(0)
                    .unwrap()
                    .ends_with("点击为所选技能全部停用。")
            );
            controller.toggle_skill_selection("beta".into(), true);
            controller.toggle_skill_selection_all(false);
            assert_eq!(skills.get_selected_count(), 1);
            assert_eq!(skills.get_hidden_selected_count(), 1);
            assert!(!skills.get_all_selected());
            controller.batch_set_skill_app(1, true);
            assert!(
                matches!(receive.try_recv().unwrap(), Work::Skills(SkillsCommand::SetEnabledBatch { skill_ids, app: SkillApp::Codex, enabled: true }) if skill_ids == ["alpha"])
            );
            controller.clear_skill_selection();
            assert_eq!(skills.get_selected_count(), 0);
        });
    }

    #[test]
    fn installed_detail_exposes_the_specific_error_source_and_real_deployment_paths() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            let mut snapshot = ux_snapshot();
            snapshot.installed[0].last_error =
                Some("Preserve edits in /apps/Claude Code/alpha".into());
            snapshot.installed[0].revision = Some("0123456789abcdef".into());
            snapshot.installed[0].source_path = Some("skills/alpha".into());
            receive_snapshot(controller, snapshot, false);
            controller.open_skill_details("alpha".into());
            let skills = ui.global::<SkillsState>();
            assert!(skills.get_details_visible());
            assert_eq!(
                skills.get_selected_error(),
                "Preserve edits in /apps/Claude Code/alpha"
            );
            assert_path_eq(
                skills.get_selected_master_path().as_str(),
                "/toolbox/managed/alpha",
            );
            assert_eq!(
                skills.get_selected_source_target(),
                "https://github.com/sean2077/skills/tree/0123456789abcdef/skills/alpha"
            );
            assert!(skills.get_selected_summary().contains("0123456789abcdef"));
            assert_path_eq(
                skills.get_apps().row_data(1).unwrap().path.as_str(),
                "/apps/Codex/alpha",
            );
            let hint = row_app_hint(&skills.get_rows().row_data(0).unwrap(), 0);
            let (_, deployment_path) = hint
                .split_once('\n')
                .expect("application tooltip includes its deployment path");
            assert_path_eq(deployment_path, "/apps/Claude Code/alpha");
            assert!(
                receive.try_recv().is_err(),
                "opening details never changes deployments"
            );
            controller.close_skill_details();
            assert_eq!(skills.get_selected_id(), "alpha");
            assert!(!skills.get_details_visible());
        });
    }

    #[test]
    fn request_errors_stay_with_the_item_that_failed_and_background_errors_stay_global() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            receive_snapshot(controller, ux_snapshot(), false);
            controller.open_skill_details("alpha".into());
            controller.toggle_skill_app(1, true);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::SetEnabled { .. })
            ));
            let mut failed = ux_snapshot();
            failed.last_error = Some("Codex folder already exists".into());
            receive_snapshot(controller, failed.clone(), true);
            let skills = ui.global::<SkillsState>();
            assert_eq!(skills.get_selected_error(), "Codex folder already exists");

            controller.open_skill_details("beta".into());
            assert_eq!(skills.get_selected_error(), "");
            failed.last_error = Some("A later background update could not fetch GitHub".into());
            receive_snapshot(controller, failed, false);
            assert_eq!(skills.get_selected_error(), "");
            assert!(
                skills
                    .get_activity_detail()
                    .contains("later background update")
            );
            controller.open_skill_details("alpha".into());
            assert_eq!(skills.get_selected_error(), "Codex folder already exists");
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn already_managed_candidates_open_the_actual_installed_source_and_deployments() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            let mut snapshot = ux_snapshot();
            snapshot.available.push(SkillCandidate {
                id: "another-candidate".into(),
                repository_id: "another-source".into(),
                path: "other/alpha".into(),
                directory: "Alpha".into(),
                name: "Another skill using alpha".into(),
                description: "Different content with the same directory name".into(),
                installed: false,
            });
            receive_snapshot(controller, snapshot, false);
            controller.skills_view(1);
            controller.open_skill_details("another-candidate".into());
            let skills = ui.global::<SkillsState>();
            assert!(skills.get_selected_installed());
            assert_eq!(skills.get_selected_managed_id(), "alpha");
            controller.install_selected_skill();
            assert!(receive.try_recv().is_err());
            controller.show_managed_skill();
            assert_eq!(skills.get_view(), 0);
            assert_eq!(skills.get_selected_id(), "alpha");
            assert!(skills.get_details_visible());
            assert!(skills.get_selected_source().contains("sean2077/skills"));
            assert!(skills.get_apps().row_data(0).unwrap().enabled);
            assert!(!skills.get_apps().row_data(1).unwrap().enabled);
            assert_path_eq(
                skills.get_selected_master_path().as_str(),
                "/toolbox/managed/alpha",
            );
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn navigating_to_another_detail_during_import_preserves_the_new_selection() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            let mut snapshot = ux_snapshot();
            snapshot.local.push(LocalSkill {
                path: "/tmp/other-skill".into(),
                directory: "other-skill".into(),
                name: "Other skill".into(),
                description: String::new(),
                app: None,
                linked: false,
                target: None,
            });
            receive_snapshot(controller, snapshot.clone(), false);
            controller.import_skill_folder(Ok(Some("/tmp/local-skill".into())));
            controller.import_selected_skill(false);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::ImportLocal { .. })
            ));
            let mut running = snapshot.clone();
            running.busy = true;
            receive_snapshot(controller, running, true);
            controller.open_skill_details("/tmp/other-skill".into());
            snapshot
                .installed
                .push(installed_skill("local-skill", None, &[], false));
            receive_snapshot(controller, snapshot, false);
            let skills = ui.global::<SkillsState>();
            assert_eq!(skills.get_view(), 2);
            assert_eq!(skills.get_selected_id(), "/tmp/other-skill");
            assert!(skills.get_details_visible());
            assert!(!skills.get_import_from_folder());
        });
    }

    #[test]
    fn attention_filter_reports_failed_items_without_hiding_their_error_details() {
        let mut snapshot = ux_snapshot();
        snapshot.installed[1].last_error = Some("Local copy modified".into());
        crate::tests::with_test_ui(move |ui, controller, _| {
            receive_snapshot(controller, snapshot, false);
            let skills = ui.global::<SkillsState>();
            assert_eq!(skills.get_problem_count(), 1);
            assert_eq!(skills.get_affected_skill_count(), 1);
            let activity = skills.get_activity_detail();
            let detail = activity
                .split("\n\n")
                .find(|detail| detail.starts_with("beta\n"))
                .expect("the failed skill remains in the activity details");
            let mut fields = detail.splitn(3, '\n');
            assert_eq!(fields.next(), Some("beta"));
            assert_path_eq(fields.next().unwrap(), "/toolbox/managed/beta");
            assert_eq!(fields.next(), Some("Local copy modified"));
            controller.show_skill_problems();
            assert_eq!(skills.get_rows().row_count(), 1);
            assert_eq!(skills.get_rows().row_data(0).unwrap().id, "beta");
        });
    }

    #[test]
    fn source_filter_follows_its_repository_when_the_list_changes() {
        let repository = |id: &str| SkillRepository {
            id: id.into(),
            url: format!("https://github.com/example/{id}.git"),
            branch: None,
            revision: None,
            last_error: None,
        };
        let mut snapshot = ux_snapshot();
        snapshot.repositories = vec![repository("a"), repository("b"), repository("c")];
        snapshot.installed = vec![
            installed_skill("from-a", Some("a"), &[], false),
            installed_skill("from-b", Some("b"), &[], false),
            installed_skill("from-c", Some("c"), &[], false),
        ];
        crate::tests::with_test_ui(move |ui, controller, _| {
            receive_snapshot(controller, snapshot.clone(), false);
            let skills = ui.global::<SkillsState>();
            skills.set_source_filter(5);
            controller.render_skills();
            assert_eq!(skills.get_rows().row_data(0).unwrap().id, "from-c");

            let mut without_b = snapshot.clone();
            without_b
                .repositories
                .retain(|repository| repository.id != "b");
            without_b.installed.retain(|skill| skill.id != "from-b");
            receive_snapshot(controller, without_b.clone(), true);
            assert_eq!(skills.get_source_filter(), 4);
            assert_eq!(skills.get_rows().row_count(), 1);
            assert_eq!(skills.get_rows().row_data(0).unwrap().id, "from-c");

            let mut without_c = without_b;
            without_c
                .repositories
                .retain(|repository| repository.id != "c");
            without_c.installed.retain(|skill| skill.id != "from-c");
            receive_snapshot(controller, without_c, true);
            assert_eq!(skills.get_source_filter(), 0);
            assert_eq!(skills.get_rows().row_count(), 1);
        });
    }

    #[test]
    fn picked_folder_matching_a_managed_skill_offers_the_installed_item() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            receive_snapshot(controller, ux_snapshot(), false);
            controller.import_skill_folder(Ok(Some("/elsewhere/Alpha".into())));
            let skills = ui.global::<SkillsState>();
            assert!(skills.get_import_from_folder());
            assert!(skills.get_selected_installed());
            assert_eq!(skills.get_selected_managed_id(), "alpha");
            controller.import_selected_skill(false);
            controller.import_selected_skill(true);
            assert!(
                receive.try_recv().is_err(),
                "a folder that is already managed is not submitted"
            );

            controller.import_skill_folder(Ok(Some("/elsewhere/gamma".into())));
            assert!(!skills.get_selected_installed());
            assert_eq!(skills.get_selected_managed_id(), "");
        });
    }

    #[test]
    fn open_details_keep_a_skill_that_an_edit_moves_out_of_the_filter() {
        let mut failing = ux_snapshot();
        failing.installed[1].last_error = Some("Local copy modified".into());
        crate::tests::with_test_ui(move |ui, controller, _| {
            receive_snapshot(controller, failing.clone(), false);
            controller.show_skill_problems();
            controller.open_skill_details("beta".into());
            let skills = ui.global::<SkillsState>();
            assert!(skills.get_details_visible());

            receive_snapshot(controller, ux_snapshot(), true);
            assert_eq!(skills.get_rows().row_count(), 0);
            assert!(skills.get_details_visible());
            assert_eq!(skills.get_selected_id(), "beta");
            assert_eq!(skills.get_selected_name(), "beta");
            assert_eq!(skills.get_selected_error(), "");

            let mut removed = ux_snapshot();
            removed.installed.retain(|skill| skill.id != "beta");
            receive_snapshot(controller, removed, true);
            assert!(!skills.get_details_visible());
        });
    }

    #[test]
    fn repository_only_errors_do_not_offer_an_empty_skill_attention_filter() {
        crate::tests::with_test_ui(|ui, controller, _| {
            let mut snapshot = ux_snapshot();
            snapshot.repositories[0].last_error = Some("Git executable not found".into());
            receive_snapshot(controller, snapshot, false);
            let skills = ui.global::<SkillsState>();
            assert_eq!(skills.get_problem_count(), 1);
            assert_eq!(skills.get_affected_skill_count(), 0);
            assert!(
                skills
                    .get_activity_detail()
                    .contains("https://github.com/sean2077/skills.git\nGit executable not found")
            );
        });
    }

    #[test]
    fn folder_import_is_reviewed_and_uses_the_same_explicit_app_choices_as_scanned_import() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            receive_snapshot(controller, ux_snapshot(), false);
            controller.import_skill_folder(Ok(Some("/tmp/local skill".into())));
            let skills = ui.global::<SkillsState>();
            assert!(skills.get_details_visible());
            assert!(skills.get_import_from_folder());
            assert_eq!(skills.get_import_path(), "/tmp/local skill");
            assert!(
                receive.try_recv().is_err(),
                "choosing a folder only prepares a review"
            );
            controller.toggle_skill_app(1, true);
            assert!(
                receive.try_recv().is_err(),
                "target selection is a draft until import"
            );
            controller.import_selected_skill(true);
            assert!(
                matches!(receive.try_recv().unwrap(), Work::Skills(SkillsCommand::ImportLocal { path, apps, link: true }) if path == "/tmp/local skill" && apps == [SkillApp::Codex])
            );
            let mut running = ux_snapshot();
            running.busy = true;
            receive_snapshot(controller, running, true);
            assert!(
                skills.get_import_from_folder(),
                "accepted does not mean installed"
            );
            assert!(skills.get_busy());
            let mut finished = ux_snapshot();
            finished.installed.push(installed_skill(
                "local skill",
                None,
                &[SkillApp::Codex],
                true,
            ));
            receive_snapshot(controller, finished, false);
            assert_eq!(skills.get_view(), 0);
            assert_eq!(skills.get_selected_id(), "local skill");
            assert!(skills.get_selected_installed());
            assert!(!skills.get_import_from_folder());
            assert!(skills.get_details_visible());
        });
    }

    #[test]
    fn deployment_mode_changes_only_the_default_and_keeps_existing_deployments() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            let original = ux_snapshot();
            receive_snapshot(controller, original.clone(), false);
            let skills = ui.global::<SkillsState>();
            assert_eq!(skills.get_deploy_mode(), 0);
            controller.set_skill_deploy_mode(0);
            controller.set_skill_deploy_mode(9);
            assert!(receive.try_recv().is_err());

            controller.set_skill_deploy_mode(1);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::SetDeployMode {
                    mode: SkillDeployMode::Copy
                })
            ));
            controller.set_skill_deploy_mode(1);
            assert!(
                receive.try_recv().is_err(),
                "mode changes remain serialized"
            );
            let mut completed = original.clone();
            completed.deploy_mode = SkillDeployMode::Copy;
            receive_snapshot(controller, completed, true);
            assert_eq!(skills.get_deploy_mode(), 1);
            assert!(row_app(&skills.get_rows().row_data(0).unwrap(), 0));
            assert!(!row_app(&skills.get_rows().row_data(1).unwrap(), 0));
            assert_eq!(
                controller
                    .state
                    .borrow()
                    .skills
                    .snapshot
                    .as_ref()
                    .unwrap()
                    .installed,
                original.installed
            );
            assert!(
                receive.try_recv().is_err(),
                "changing the default never redeploys existing app folders"
            );
        });
    }

    #[test]
    fn global_deployment_mode_preserves_import_review() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            receive_snapshot(controller, ux_snapshot(), false);
            controller.import_skill_folder(Ok(Some("/tmp/live-source".into())));
            controller.toggle_skill_app(1, true);
            let skills = ui.global::<SkillsState>();
            controller.set_skill_deploy_mode(1);
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::SetDeployMode {
                    mode: SkillDeployMode::Copy
                })
            ));
            let mut completed = ux_snapshot();
            completed.deploy_mode = SkillDeployMode::Copy;
            receive_snapshot(controller, completed, true);
            assert!(skills.get_details_visible());
            assert!(skills.get_import_from_folder());
            assert_eq!(skills.get_import_path(), "/tmp/live-source");
            assert!(skills.get_apps().row_data(1).unwrap().enabled);
            controller.import_selected_skill(true);
            assert!(
                matches!(receive.try_recv().unwrap(), Work::Skills(SkillsCommand::ImportLocal { path, apps, link: true }) if path == "/tmp/live-source" && apps == [SkillApp::Codex])
            );
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn cancelled_import_does_not_send_a_mutation_or_change_other_drafts() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            receive_snapshot(controller, ux_snapshot(), false);
            ui.set_setting_hotkey("Ctrl+Alt+P".into());
            controller.settings_changed();
            controller.import_skill_folder(Ok(Some("/tmp/to review".into())));
            controller.close_skill_details();
            assert!(ui.get_settings_dirty());
            assert!(!ui.global::<SkillsState>().get_import_from_folder());
            assert!(receive.try_recv().is_err());
        });
    }

    #[test]
    fn repository_add_starts_discovery_only_after_successful_host_completion() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            receive_snapshot(controller, ux_snapshot(), false);
            let skills = ui.global::<SkillsState>();
            controller.skills_view(3);
            skills.set_repository_url("owner/new-skills".into());
            skills.set_repository_branch("dev".into());
            controller.add_skill_repository();
            assert!(
                matches!(receive.try_recv().unwrap(), Work::Skills(SkillsCommand::AddRepository { url, branch: Some(branch) }) if url == "owner/new-skills" && branch == "dev")
            );
            let mut running = ux_snapshot();
            running.busy = true;
            receive_snapshot(controller, running, true);
            assert_eq!(skills.get_view(), 3);
            assert!(receive.try_recv().is_err());
            let mut finished = ux_snapshot();
            finished.repositories.push(SkillRepository {
                id: "new".into(),
                url: "https://github.com/owner/new-skills.git".into(),
                branch: Some("dev".into()),
                revision: None,
                last_error: None,
            });
            receive_snapshot(controller, finished.clone(), false);
            assert_eq!(skills.get_view(), 1);
            assert_eq!(skills.get_query(), "owner/new-skills");
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::Discover)
            ));
            finished.busy = true;
            receive_snapshot(controller, finished, true);
            assert!(
                receive.try_recv().is_err(),
                "follow-up discovery is enqueued exactly once"
            );
        });
    }

    #[test]
    fn transient_poll_error_and_stale_poll_do_not_abort_pending_skills_workflow() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            receive_snapshot(controller, ux_snapshot(), false);
            let skills = ui.global::<SkillsState>();
            controller.skills_view(3);
            skills.set_repository_url("owner/new-skills".into());

            // Simulate a 15s poll in flight when the user submits AddRepository.
            controller.refresh_skills();
            assert!(matches!(receive.try_recv().unwrap(), Work::GetSkills));
            controller.add_skill_repository();
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::AddRepository { .. })
            ));

            // Stale GetSkills fails while submission is still in flight: must be ignored.
            controller.receive_skills(Err("transient timeout".into()), false);
            assert!(controller.state.borrow().skills.submitting);
            assert!(
                controller
                    .state
                    .borrow()
                    .skills
                    .discover_after_add
                    .is_some()
            );

            // Host accepts submission (busy = true), then a subsequent poll fails transiently.
            let mut running = ux_snapshot();
            running.busy = true;
            receive_snapshot(controller, running, true);
            controller.receive_skills(Err("temporary IPC hiccup".into()), false);
            assert!(
                controller
                    .state
                    .borrow()
                    .skills
                    .discover_after_add
                    .is_some(),
                "transient poll failure must not abort discover_after_add"
            );

            // User opens an unrelated skill's details on view 0 before completion.
            controller.skills_view(0);
            controller.open_skill_details("alpha".into());
            assert!(skills.get_details_visible());

            // Host completes AddRepository: follow-up Discover runs, and view 0 details stay open.
            let mut finished = ux_snapshot();
            finished.repositories.push(SkillRepository {
                id: "new".into(),
                url: "https://github.com/owner/new-skills.git".into(),
                branch: None,
                revision: None,
                last_error: None,
            });
            receive_snapshot(controller, finished, false);
            assert_eq!(skills.get_view(), 0);
            assert!(skills.get_details_visible());
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::Discover)
            ));
        });
    }

    #[test]
    fn failed_repository_add_keeps_the_form_and_does_not_start_discovery() {
        crate::tests::with_test_ui(|ui, controller, receive| {
            receive_snapshot(controller, ux_snapshot(), false);
            controller.skills_view(3);
            let skills = ui.global::<SkillsState>();
            skills.set_repository_url("invalid input".into());
            controller.add_skill_repository();
            assert!(matches!(
                receive.try_recv().unwrap(),
                Work::Skills(SkillsCommand::AddRepository { .. })
            ));
            let mut failed = ux_snapshot();
            failed.last_error = Some("Invalid repository".into());
            receive_snapshot(controller, failed, true);
            assert_eq!(skills.get_view(), 3);
            assert_eq!(skills.get_repository_url(), "invalid input");
            assert_eq!(skills.get_error_text(), "Invalid repository");
            assert!(receive.try_recv().is_err());
        });
    }
}
