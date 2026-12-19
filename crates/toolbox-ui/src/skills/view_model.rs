//! Pure view-model transformations for the Skills manager (no Slint window handles).
use crate::SkillListRow;
use slint::{Model, ModelRc, SharedString, VecModel};
use std::{
    collections::BTreeSet,
    time::{SystemTime, UNIX_EPOCH},
};
use toolbox_core::skills::{
    InstalledSkill, SkillApp, SkillCandidate, SkillsCommand, SkillsSnapshot,
};
use toolbox_i18n::{Locale, messages};

/// Source filter entries are `[All, Local, Linked, repositories…]`. Follow a
/// repository choice by id when the list changes, falling back to All when it
/// is gone, so a removal never silently filters by another repository.
pub(crate) fn remap_source_filter(filter: i32, previous: &[String], current: &[String]) -> i32 {
    let Some(index) = usize::try_from(filter)
        .ok()
        .and_then(|index| index.checked_sub(3))
    else {
        return filter;
    };
    if previous.is_empty() || previous == current {
        return filter;
    }
    previous
        .get(index)
        .and_then(|id| current.iter().position(|current| current == id))
        .map_or(0, |position| position as i32 + 3)
}

/// A batch always targets the explicit selection, including filtered-out rows.
/// Keep its visible scope separate from the per-application deployment state.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SelectionSummary {
    pub total: usize,
    pub visible: usize,
    pub deployed: [usize; SkillApp::ALL.len()],
}

pub(crate) fn selection_summary(
    snapshot: &SkillsSnapshot,
    selected: &BTreeSet<String>,
    rows: &[SkillListRow],
) -> SelectionSummary {
    let selected_skills = snapshot
        .installed
        .iter()
        .filter(|skill| selected.contains(&skill.id))
        .collect::<Vec<_>>();
    SelectionSummary {
        total: selected_skills.len(),
        visible: rows
            .iter()
            .filter(|row| selected.contains(row.id.as_str()))
            .count(),
        deployed: std::array::from_fn(|index| {
            selected_skills
                .iter()
                .filter(|skill| skill.apps.contains(&SkillApp::ALL[index]))
                .count()
        }),
    }
}

pub(crate) fn select_visible(selected: &mut BTreeSet<String>, visible: &[String], checked: bool) {
    if checked {
        selected.extend(visible.iter().cloned());
    } else {
        for id in visible {
            selected.remove(id);
        }
    }
}

pub(crate) fn repository_identity(url: &str) -> String {
    url.trim()
        .trim_start_matches("https://github.com/")
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .to_lowercase()
}

pub(crate) fn managed_path(snapshot: &SkillsSnapshot, skill: &InstalledSkill) -> String {
    if let Some(target) = skill.target.as_ref().filter(|_| skill.linked) {
        target.clone()
    } else {
        std::path::Path::new(&snapshot.storage_path)
            .join(&skill.directory)
            .display()
            .to_string()
    }
}

pub(crate) fn deployment_path(snapshot: &SkillsSnapshot, app: SkillApp, directory: &str) -> String {
    snapshot
        .app_paths
        .iter()
        .find(|item| item.app == app)
        .map(|item| {
            if directory.is_empty() {
                item.path.clone()
            } else {
                std::path::Path::new(&item.path)
                    .join(directory)
                    .display()
                    .to_string()
            }
        })
        .unwrap_or_default()
}

pub(crate) fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(crate) fn relative_time(timestamp: u64, now: u64, locale: Locale) -> String {
    let seconds = timestamp.abs_diff(now);
    match (seconds, timestamp > now) {
        (0..=59, _) => messages::skills_time_now(),
        (60..=3599, true) => messages::skills_time_minutes_future(seconds / 60),
        (60..=3599, false) => messages::skills_time_minutes_past(seconds / 60),
        (3600..=86399, true) => messages::skills_time_hours_future(seconds / 3600),
        (3600..=86399, false) => messages::skills_time_hours_past(seconds / 3600),
        (_, true) => messages::skills_time_days_future(seconds / 86400),
        (_, false) => messages::skills_time_days_past(seconds / 86400),
    }
    .render(locale)
}

pub(crate) fn schedule_text(snapshot: &SkillsSnapshot, now: u64, locale: Locale) -> String {
    let attempt = snapshot
        .last_attempt_at
        .map(|time| relative_time(time, now, locale))
        .unwrap_or_else(|| messages::skills_schedule_never().render(locale));
    let success = snapshot
        .last_success_at
        .map(|time| relative_time(time, now, locale))
        .unwrap_or_else(|| messages::skills_schedule_never().render(locale));
    let next = if !snapshot.daily_update {
        messages::skills_schedule_off().render(locale)
    } else {
        snapshot
            .next_update_at
            .map(|time| {
                if time <= now {
                    messages::skills_schedule_due().render(locale)
                } else {
                    relative_time(time, now, locale)
                }
            })
            .unwrap_or_else(|| messages::skills_schedule_waiting().render(locale))
    };
    messages::skills_schedule(attempt, next, success).render(locale)
}

pub(crate) fn repository_label(snapshot: &SkillsSnapshot, id: &str) -> String {
    snapshot
        .repositories
        .iter()
        .find(|repository| repository.id == id)
        .map(|repository| {
            repository
                .url
                .strip_prefix("https://github.com/")
                .unwrap_or(&repository.url)
                .trim_end_matches('/')
                .trim_end_matches(".git")
                .to_owned()
        })
        .unwrap_or_else(|| id.into())
}

pub(crate) fn short_revision(revision: &str) -> &str {
    revision.get(..7).unwrap_or(revision)
}

/// Shared URL builder for both installed skills and discovered candidates.
/// Strips trailing `/` and `.git`, guards `https://`, and only appends
/// `/tree/{ref}/{path}` for GitHub repositories with a non-empty path.
pub(crate) fn repository_tree_url(
    repository_url: &str,
    reference: &str,
    source_path: &str,
) -> String {
    if !repository_url.starts_with("https://") {
        return String::new();
    }
    let base = repository_url
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .trim_end_matches('/');
    let path = source_path.trim_matches('/');
    if path.is_empty() || !base.starts_with("https://github.com/") {
        return base.into();
    }
    format!("{base}/tree/{reference}/{path}")
}

/// Where a source chip leads: the repository page for the skill's folder,
/// the live source of a link, or the managed copy of a local import.
pub(crate) fn source_target(snapshot: &SkillsSnapshot, skill: &InstalledSkill) -> String {
    if let Some(id) = skill.repository_id.as_deref() {
        let Some(repository) = snapshot.repositories.iter().find(|repo| repo.id == id) else {
            return String::new();
        };
        // Open the installed commit so the page matches the "@sha" label.
        let reference = skill
            .revision
            .as_deref()
            .filter(|revision| !revision.is_empty())
            .or(repository.branch.as_deref())
            .unwrap_or("HEAD");
        return repository_tree_url(
            &repository.url,
            reference,
            skill.source_path.as_deref().unwrap_or(""),
        );
    }
    if skill.linked
        && let Some(target) = skill.target.as_deref()
    {
        return target.into();
    }
    if snapshot.storage_path.is_empty() {
        return String::new();
    }
    std::path::Path::new(&snapshot.storage_path)
        .join(&skill.directory)
        .display()
        .to_string()
}

pub(crate) fn candidate_source_target(
    snapshot: &SkillsSnapshot,
    candidate: &SkillCandidate,
) -> String {
    let Some(repository) = snapshot
        .repositories
        .iter()
        .find(|repo| repo.id == candidate.repository_id)
    else {
        return String::new();
    };
    let reference = repository
        .revision
        .as_deref()
        .filter(|revision| !revision.is_empty())
        .or(repository.branch.as_deref())
        .unwrap_or("HEAD");
    repository_tree_url(&repository.url, reference, &candidate.path)
}

pub(crate) fn directory_is_managed(snapshot: &SkillsSnapshot, directory: &str) -> bool {
    managed_skill_for_directory(snapshot, directory).is_some()
}

pub(crate) fn managed_skill_for_directory<'a>(
    snapshot: &'a SkillsSnapshot,
    directory: &str,
) -> Option<&'a InstalledSkill> {
    let directory = directory.to_lowercase();
    snapshot
        .installed
        .iter()
        .find(|skill| skill.directory.to_lowercase() == directory)
}

pub(crate) fn operation_targets_selection(operation: &SkillsCommand, view: i32, id: &str) -> bool {
    match (view, operation) {
        (
            0,
            SkillsCommand::SetEnabled { skill_id, .. }
            | SkillsCommand::Uninstall { skill_id }
            | SkillsCommand::Update {
                skill_id: Some(skill_id),
            },
        ) => skill_id == id,
        (1, SkillsCommand::Install { candidate_id, .. }) => candidate_id == id,
        (2, SkillsCommand::ImportLocal { path, .. }) => path == id,
        _ => false,
    }
}

pub(crate) fn installed_matches(
    skill: &InstalledSkill,
    snapshot: &SkillsSnapshot,
    status_filter: i32,
    source_filter: i32,
) -> bool {
    let enabled = !skill.apps.is_empty();
    match status_filter {
        1 if !enabled => return false,
        2 if enabled => return false,
        3 if skill.last_error.is_none() => return false,
        _ => {}
    }
    match source_filter {
        0 => true,
        1 => skill.repository_id.is_none() && !skill.linked,
        2 => skill.linked,
        _ => {
            let repository = usize::try_from(source_filter)
                .ok()
                .and_then(|index| index.checked_sub(3))
                .and_then(|index| snapshot.repositories.get(index));
            repository.is_some_and(|repository| {
                skill.repository_id.as_deref() == Some(repository.id.as_str())
            })
        }
    }
}

pub(crate) fn source_options(snapshot: &SkillsSnapshot, locale: Locale) -> Vec<String> {
    let mut options = vec![
        messages::common_all().render(locale),
        messages::common_local().render(locale),
        messages::skills_source_linked().render(locale),
    ];
    options.extend(
        snapshot
            .repositories
            .iter()
            .map(|repository| repository_label(snapshot, &repository.id)),
    );
    options
}

pub(crate) fn app_label(app: SkillApp, locale: Locale) -> String {
    match app {
        SkillApp::SharedAgents => messages::skills_shared_agents().render(locale),
        _ => app.label().to_owned(),
    }
}

pub(crate) fn app_counts_text(snapshot: &SkillsSnapshot, locale: Locale) -> String {
    let counts = SkillApp::ALL
        .iter()
        .filter_map(|app| {
            let count = snapshot
                .installed
                .iter()
                .filter(|skill| skill.apps.contains(app))
                .count();
            (count > 0)
                .then(|| messages::skills_app_count(app_label(*app, locale), count).render(locale))
        })
        .collect::<Vec<_>>();
    if counts.is_empty() {
        messages::skills_no_deployments().render(locale)
    } else {
        counts.join(" · ")
    }
}

pub(crate) fn filtered_rows(
    snapshot: &SkillsSnapshot,
    view: i32,
    query: &str,
    locale: Locale,
    status_filter: i32,
    source_filter: i32,
) -> Vec<SkillListRow> {
    let mut rows = match view {
        0 => snapshot
            .installed
            .iter()
            .filter(|skill| installed_matches(skill, snapshot, status_filter, source_filter))
            .map(|skill| {
                let source = if skill.linked {
                    messages::skills_source_linked().render(locale)
                } else {
                    skill
                        .repository_id
                        .as_deref()
                        .map(|id| {
                            // The installed commit makes drift from upstream visible.
                            let label = repository_label(snapshot, id);
                            match skill.revision.as_deref() {
                                Some(revision) if !revision.is_empty() => {
                                    messages::skills_repository_revision(
                                        label,
                                        short_revision(revision),
                                    )
                                    .render(locale)
                                }
                                _ => label,
                            }
                        })
                        .unwrap_or_else(|| messages::common_local().render(locale))
                };
                let apps = skill
                    .apps
                    .iter()
                    .map(|app| app_label(*app, locale))
                    .collect::<Vec<_>>()
                    .join(", ");
                let apps = if apps.is_empty() {
                    messages::skills_not_deployed().render(locale)
                } else {
                    apps
                };
                let enabled = !skill.apps.is_empty();
                let app_hint = |app: SkillApp| -> SharedString {
                    let path = deployment_path(snapshot, app, &skill.directory);
                    if skill.apps.contains(&app) {
                        messages::skills_app_deployed(app_label(app, locale), path)
                    } else {
                        messages::skills_app_not_deployed(app_label(app, locale), path)
                    }
                    .render(locale)
                    .into()
                };
                SkillListRow {
                    id: skill.id.clone().into(),
                    name: skill.name.clone().into(),
                    description: skill.description.clone().into(),
                    detail: messages::skills_source_apps(apps, &source)
                        .render(locale)
                        .into(),
                    installed: true,
                    problem: skill.last_error.is_some(),
                    linked: skill.linked,
                    selected: false,
                    updatable: skill.repository_id.is_some(),
                    source: source.into(),
                    source_target: source_target(snapshot, skill).into(),
                    status: if enabled {
                        messages::common_enabled()
                    } else {
                        messages::common_disabled()
                    }
                    .render(locale)
                    .into(),
                    enabled,
                    app_states: ModelRc::new(VecModel::from(
                        SkillApp::ALL
                            .iter()
                            .map(|app| skill.apps.contains(app))
                            .collect::<Vec<_>>(),
                    )),
                    app_hints: ModelRc::new(VecModel::from(
                        SkillApp::ALL
                            .iter()
                            .map(|app| app_hint(*app))
                            .collect::<Vec<_>>(),
                    )),
                    deployment_count: skill.apps.len() as i32,
                }
            })
            .collect::<Vec<_>>(),
        1 => snapshot
            .available
            .iter()
            .map(|skill| SkillListRow {
                id: skill.id.clone().into(),
                name: skill.name.clone().into(),
                description: skill.description.clone().into(),
                detail: messages::skills_repository_path(
                    &skill.path,
                    repository_label(snapshot, &skill.repository_id),
                )
                .render(locale)
                .into(),
                installed: skill.installed || directory_is_managed(snapshot, &skill.directory),
                problem: false,
                linked: false,
                selected: false,
                updatable: false,
                source: "".into(),
                source_target: "".into(),
                status: "".into(),
                enabled: false,
                ..SkillListRow::default()
            })
            .collect(),
        2 => snapshot
            .local
            .iter()
            .map(|skill| {
                let app = skill
                    .app
                    .map(|app| app_label(app, locale))
                    .unwrap_or_else(|| messages::skills_shared().render(locale));
                let detail = match (&skill.target, skill.linked) {
                    (Some(target), true) => messages::skills_local_link(app, &skill.path, target),
                    _ => messages::skills_local_path(app, &skill.path),
                }
                .render(locale);
                SkillListRow {
                    id: skill.path.clone().into(),
                    name: skill.name.clone().into(),
                    description: skill.description.clone().into(),
                    detail: detail.into(),
                    installed: directory_is_managed(snapshot, &skill.directory),
                    problem: false,
                    linked: skill.linked,
                    selected: false,
                    updatable: false,
                    source: "".into(),
                    source_target: "".into(),
                    status: "".into(),
                    enabled: false,
                    ..SkillListRow::default()
                }
            })
            .collect(),
        _ => Vec::new(),
    };
    let query = query.trim().to_lowercase();
    rows.retain(|row| {
        query.is_empty()
            || [&row.name, &row.description, &row.detail, &row.id]
                .iter()
                .any(|value| value.to_lowercase().contains(&query))
    });
    rows.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.id.cmp(&right.id))
    });
    rows
}

/// Compare rows without treating model identity as a content change. Slint's
/// `ModelRc` equality is pointer-based, while rows are rebuilt each render.
pub(crate) fn same_skill_row(left: &SkillListRow, right: &SkillListRow) -> bool {
    left.id == right.id
        && left.name == right.name
        && left.detail == right.detail
        && left.description == right.description
        && left.installed == right.installed
        && left.problem == right.problem
        && left.linked == right.linked
        && left.selected == right.selected
        && left.updatable == right.updatable
        && left.source == right.source
        && left.source_target == right.source_target
        && left.status == right.status
        && left.enabled == right.enabled
        && left.deployment_count == right.deployment_count
        && left.app_states.iter().eq(right.app_states.iter())
        && left.app_hints.iter().eq(right.app_hints.iter())
}

/// Update persistent skills rows in place when the sequence of row IDs matches
/// so toggling checkboxes or app switches never tears down row widgets or drops
/// keyboard focus.
pub(crate) fn sync_skill_rows_model(model: &VecModel<SkillListRow>, next: Vec<SkillListRow>) {
    let same_ids = model.row_count() == next.len()
        && next
            .iter()
            .enumerate()
            .all(|(index, row)| model.row_data(index).is_some_and(|cur| cur.id == row.id));
    if same_ids {
        for (index, row) in next.into_iter().enumerate() {
            if model
                .row_data(index)
                .is_none_or(|current| !same_skill_row(&current, &row))
            {
                model.set_row_data(index, row);
            }
        }
    } else {
        model.set_vec(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toolbox_core::skills::{LocalSkill, SkillRepository};

    fn row_app(row: &SkillListRow, index: usize) -> bool {
        row.app_states.row_data(index).unwrap_or(false)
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

    fn filter_ids(snapshot: &SkillsSnapshot, status: i32, source: i32) -> Vec<String> {
        filtered_rows(snapshot, 0, "", Locale::from_tag("zh-CN"), status, source)
            .into_iter()
            .map(|row| row.id.to_string())
            .collect()
    }

    #[test]
    fn source_chips_lead_to_the_repository_folder_link_or_managed_copy() {
        let repository = |id: &str, url: &str, branch: Option<&str>| SkillRepository {
            id: id.into(),
            url: url.into(),
            branch: branch.map(Into::into),
            revision: None,
            last_error: None,
        };
        let snapshot = SkillsSnapshot {
            storage_path: "C:\\Users\\me\\skills\\managed".into(),
            repositories: vec![
                repository("main", "https://github.com/owner/skills.git", None),
                repository("pinned", "https://github.com/owner/other", Some("dev")),
                repository("trailing", "https://github.com/owner/slash.git/", None),
                repository("gitlab", "https://gitlab.com/owner/skills.git", None),
            ],
            ..SkillsSnapshot::default()
        };
        let skill = |repository: Option<&str>, path: Option<&str>, linked: bool| InstalledSkill {
            id: "id".into(),
            directory: "review".into(),
            name: "review".into(),
            description: String::new(),
            repository_id: repository.map(Into::into),
            source_path: path.map(Into::into),
            revision: None,
            apps: vec![],
            updated_at: 0,
            last_error: None,
            linked,
            target: linked.then(|| "D:\\vault\\review".into()),
        };
        assert_eq!(
            source_target(
                &snapshot,
                &skill(Some("main"), Some("skills/review"), false)
            ),
            "https://github.com/owner/skills/tree/HEAD/skills/review"
        );
        assert_eq!(
            source_target(&snapshot, &skill(Some("pinned"), Some("review"), false)),
            "https://github.com/owner/other/tree/dev/review"
        );
        assert_eq!(
            source_target(&snapshot, &skill(Some("main"), Some(""), false)),
            "https://github.com/owner/skills"
        );
        let mut installed = skill(Some("pinned"), Some("review"), false);
        installed.revision = Some("0123456789abcdef".into());
        assert_eq!(
            source_target(&snapshot, &installed),
            "https://github.com/owner/other/tree/0123456789abcdef/review",
            "the page matches the installed commit shown as @sha"
        );
        assert_eq!(
            source_target(&snapshot, &skill(Some("gone"), None, false)),
            ""
        );
        assert_eq!(
            source_target(&snapshot, &skill(None, None, true)),
            "D:\\vault\\review"
        );
        assert!(
            source_target(&snapshot, &skill(None, None, false)).ends_with("review"),
            "a local copy opens its managed folder"
        );

        // Candidate URLs use the exact same sanitizer (trailing slash + non-GitHub safe).
        assert_eq!(
            candidate_source_target(
                &snapshot,
                &SkillCandidate {
                    id: "c1".into(),
                    repository_id: "trailing".into(),
                    path: "/skills/review/".into(),
                    directory: "review".into(),
                    name: "review".into(),
                    description: String::new(),
                    installed: false,
                }
            ),
            "https://github.com/owner/slash/tree/HEAD/skills/review"
        );
        assert_eq!(
            candidate_source_target(
                &snapshot,
                &SkillCandidate {
                    id: "c2".into(),
                    repository_id: "gitlab".into(),
                    path: "skills/review".into(),
                    directory: "review".into(),
                    name: "review".into(),
                    description: String::new(),
                    installed: false,
                }
            ),
            "https://gitlab.com/owner/skills"
        );
    }

    #[test]
    fn schedule_distinguishes_failure_attempt_success_and_next_due() {
        let snapshot = SkillsSnapshot {
            daily_update: true,
            last_attempt_at: Some(7_200),
            last_success_at: Some(3_600),
            next_update_at: Some(10_800),
            ..SkillsSnapshot::default()
        };
        assert_eq!(
            schedule_text(&snapshot, 7_260, Locale::from_tag("en")),
            "Last attempt: 1 min ago · Last success: 1 h ago · Next: in 59 min"
        );
        assert!(
            schedule_text(&snapshot, 10_800, Locale::from_tag("zh-CN"))
                .ends_with("下次更新：已到期")
        );
        assert_eq!(
            relative_time(u64::MAX, 0, Locale::from_tag("en")),
            "in 213503982334601 d"
        );
    }

    #[test]
    fn relative_times_localize_complete_phrases_in_both_directions() {
        for (timestamp, english, chinese) in [
            (172_800, "now", "现在"),
            (172_859, "now", "现在"),
            (172_740, "1 min ago", "1 分钟前"),
            (172_860, "in 1 min", "1 分钟后"),
            (169_200, "1 h ago", "1 小时前"),
            (176_400, "in 1 h", "1 小时后"),
            (86_400, "1 d ago", "1 天前"),
            (259_200, "in 1 d", "1 天后"),
        ] {
            assert_eq!(
                relative_time(timestamp, 172_800, Locale::from_tag("en")),
                english
            );
            assert_eq!(
                relative_time(timestamp, 172_800, Locale::from_tag("zh-CN")),
                chinese
            );
        }
    }

    #[test]
    fn repository_labels_hide_the_canonical_git_suffix() {
        let snapshot = SkillsSnapshot {
            repositories: vec![SkillRepository {
                id: "source".into(),
                url: "https://github.com/sean2077/skills.git".into(),
                branch: None,
                revision: None,
                last_error: None,
            }],
            ..SkillsSnapshot::default()
        };
        assert_eq!(repository_label(&snapshot, "source"), "sean2077/skills");
        assert_eq!(repository_label(&snapshot, "missing"), "missing");
    }

    #[test]
    fn linked_local_folders_show_their_target_in_the_list() {
        let snapshot = SkillsSnapshot {
            local: vec![LocalSkill {
                path: "/home/.claude/skills/ob".into(),
                directory: "ob".into(),
                name: "ob".into(),
                description: String::new(),
                app: Some(SkillApp::Claude),
                linked: true,
                target: Some("/vault/ob".into()),
            }],
            ..SkillsSnapshot::default()
        };
        let rows = filtered_rows(&snapshot, 2, "", Locale::from_tag("en"), 0, 0);
        assert!(rows[0].linked);
        assert!(rows[0].detail.contains("→ /vault/ob"));
        assert!(!rows[0].installed);
    }

    #[test]
    fn shadowed_directory_names_are_not_offered_for_import_or_install() {
        let snapshot = SkillsSnapshot {
            installed: vec![InstalledSkill {
                id: "alpha".into(),
                directory: "alpha".into(),
                name: "Alpha".into(),
                description: String::new(),
                repository_id: Some("source".into()),
                source_path: Some("alpha".into()),
                revision: Some("a".repeat(40)),
                apps: Vec::new(),
                updated_at: 0,
                last_error: None,
                linked: false,
                target: None,
            }],
            available: vec![SkillCandidate {
                id: "other:alpha".into(),
                repository_id: "other".into(),
                path: "alpha".into(),
                directory: "alpha".into(),
                name: "Alpha".into(),
                description: String::new(),
                installed: false,
            }],
            local: vec![LocalSkill {
                path: "/tmp/alpha".into(),
                directory: "ALPHA".into(),
                name: "Alpha".into(),
                description: String::new(),
                app: None,
                linked: false,
                target: None,
            }],
            ..SkillsSnapshot::default()
        };
        assert!(filtered_rows(&snapshot, 1, "", Locale::from_tag("zh-CN"), 0, 0)[0].installed);
        assert!(filtered_rows(&snapshot, 2, "", Locale::from_tag("zh-CN"), 0, 0)[0].installed);
    }

    #[test]
    fn installed_rows_filter_by_status_and_source() {
        let snapshot = SkillsSnapshot {
            repositories: vec![SkillRepository {
                id: "repo".into(),
                url: "https://github.com/sean2077/skills.git".into(),
                branch: None,
                revision: None,
                last_error: None,
            }],
            installed: vec![
                installed_skill("alpha", Some("repo"), &[SkillApp::Claude], false),
                installed_skill("beta", Some("repo"), &[], false),
                installed_skill("gamma", None, &[SkillApp::Codex], true),
                installed_skill("delta", None, &[], false),
            ],
            ..SkillsSnapshot::default()
        };
        assert_eq!(
            filter_ids(&snapshot, 0, 0),
            ["alpha", "beta", "delta", "gamma"]
        );
        assert_eq!(filter_ids(&snapshot, 1, 0), ["alpha", "gamma"]);
        assert_eq!(filter_ids(&snapshot, 2, 0), ["beta", "delta"]);
        assert_eq!(filter_ids(&snapshot, 0, 1), ["delta"]);
        assert_eq!(filter_ids(&snapshot, 0, 2), ["gamma"]);
        assert_eq!(filter_ids(&snapshot, 0, 3), ["alpha", "beta"]);
        assert_eq!(filter_ids(&snapshot, 1, 3), ["alpha"]);
        assert_eq!(
            source_options(&snapshot, Locale::from_tag("zh-CN")),
            ["全部", "本地", "链接", "sean2077/skills"]
        );
        assert_eq!(
            app_counts_text(&snapshot, Locale::from_tag("zh-CN")),
            "Claude Code 1 · Codex 1"
        );
    }

    #[test]
    fn installed_rows_expose_source_status_and_app_flags() {
        let snapshot = SkillsSnapshot {
            repositories: vec![SkillRepository {
                id: "repo".into(),
                url: "https://github.com/sean2077/skills.git".into(),
                branch: None,
                revision: None,
                last_error: None,
            }],
            installed: vec![installed_skill(
                "alpha",
                Some("repo"),
                &[SkillApp::Claude],
                false,
            )],
            ..SkillsSnapshot::default()
        };
        let rows = filtered_rows(&snapshot, 0, "", Locale::from_tag("en"), 0, 0);
        assert_eq!(rows[0].source, "sean2077/skills");
        assert_eq!(rows[0].status, "Enabled");
        assert!(rows[0].enabled);
        assert!(row_app(&rows[0], 0));
        assert!(!row_app(&rows[0], 4));
    }

    #[test]
    fn localization_preserves_external_skill_metadata() {
        let mut skill = installed_skill("review", None, &[], false);
        skill.name = "用户名称 / custom name".into();
        skill.description = "External description / 原文 {path}".into();
        let snapshot = SkillsSnapshot {
            installed: vec![skill],
            ..SkillsSnapshot::default()
        };
        for (language, source, status) in [("en", "Local", "Disabled"), ("zh-CN", "本地", "未启用")]
        {
            let rows = filtered_rows(&snapshot, 0, "", Locale::from_tag(language), 0, 0);
            assert_eq!(rows[0].id, "review");
            assert_eq!(rows[0].name, "用户名称 / custom name");
            assert_eq!(rows[0].description, "External description / 原文 {path}");
            assert_eq!(rows[0].source, source);
            assert_eq!(rows[0].status, status);
        }
    }

    #[test]
    fn batch_summary_keeps_hidden_scope_and_mixed_deployments_distinct() {
        let snapshot = SkillsSnapshot {
            installed: vec![
                installed_skill("alpha", Some("source"), &[SkillApp::Claude], false),
                installed_skill("beta", Some("source"), &[], false),
            ],
            ..SkillsSnapshot::default()
        };
        let rows = filtered_rows(&snapshot, 0, "beta", Locale::En, 0, 0);
        let selected = ["alpha".into(), "beta".into()].into_iter().collect();
        assert_eq!(
            selection_summary(&snapshot, &selected, &rows),
            SelectionSummary {
                total: 2,
                visible: 1,
                deployed: [1, 0, 0, 0, 0, 0],
            }
        );
    }
}
