//! Render the production Slint components with explicit example data.
//!
//! Run through `python scripts/render_ui.py`. This does not start the host,
//! read user configuration, create an IPC endpoint, or launch an application.

use slint::platform::software_renderer::{RepaintBufferType, SoftwareRenderer};
use slint::platform::{
    LayoutConstraints, Platform, Renderer, WindowAdapter, WindowEvent, WindowProperties,
};
use slint::{ComponentHandle, ModelRc, PhysicalSize, Rgb8Pixel, SharedPixelBuffer, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use toolbox_core::skills::{SkillApp, SkillDeployMode};
use toolbox_i18n::{Locale, messages};

slint::include_modules!();

#[derive(Default)]
struct CapturePlatform {
    windows: Rc<RefCell<Vec<Rc<CaptureWindow>>>>,
}

struct CaptureWindow {
    window: slint::Window,
    renderer: SoftwareRenderer,
    size: Cell<PhysicalSize>,
    constraints: Cell<Option<LayoutConstraints>>,
}

impl WindowAdapter for CaptureWindow {
    fn window(&self) -> &slint::Window {
        &self.window
    }

    fn size(&self) -> PhysicalSize {
        self.size.get()
    }

    fn set_size(&self, size: slint::WindowSize) {
        let scale = self.window.scale_factor();
        self.size.set(size.to_physical(scale));
        self.window.dispatch_event(WindowEvent::Resized {
            size: size.to_logical(scale),
        });
    }

    fn renderer(&self) -> &dyn Renderer {
        &self.renderer
    }

    fn update_window_properties(&self, properties: WindowProperties<'_>) {
        self.constraints.set(Some(properties.layout_constraints()));
    }
}

impl Platform for CapturePlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let window = Rc::new_cyclic(|weak: &Weak<CaptureWindow>| CaptureWindow {
            window: slint::Window::new(weak.clone()),
            renderer: SoftwareRenderer::new_with_repaint_buffer_type(RepaintBufferType::NewBuffer),
            size: Cell::default(),
            constraints: Cell::default(),
        });
        self.windows.borrow_mut().push(window.clone());
        Ok(window)
    }
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    Rc::new(VecModel::from(rows)).into()
}

fn projects() -> ModelRc<ProjectRow> {
    let defaults = ProjectRow {
        source: "VS Code".into(),
        ..Default::default()
    };
    model(
        [
            ("toolbox", "sean-toolbox", r"C:\Work\personal\sean-toolbox"),
            ("skills", "skills", r"C:\Work\personal\skills"),
            ("robot", "robot-control", r"C:\Work\robotics\robot-control"),
            (
                "robot-lab",
                "robot-control",
                r"D:\Lab\prototype\robot-control",
            ),
            (
                "remote",
                "feishu-bot",
                "vscode-remote://ssh-remote+devbox/work/feishu-bot",
            ),
            (
                "chinese",
                "中文项目 · 数据采集",
                r"D:\研发\设备与数据采集\工作区",
            ),
        ]
        .into_iter()
        .map(|(id, name, location)| ProjectRow {
            id: id.into(),
            name: name.into(),
            location: location.into(),
            // These fixture paths are shorter than the production 52-character
            // elision threshold, so the display label remains the original path.
            display_location: location.into(),
            remote: location.starts_with("vscode-remote://"),
            ..defaults.clone()
        })
        .collect(),
    )
}

fn configure_manager(
    ui: &AppWindow,
    locale: Locale,
    theme: slint::language::ColorScheme,
    scene: &str,
) {
    ui.global::<Palette>().set_color_scheme(theme);
    ui.set_loaded(true);
    ui.set_status_message("Example data · Slint software renderer".into());
    ui.set_version_label("UI fixture".into());
    ui.set_setting_language(i32::from(locale == Locale::En));
    ui.set_setting_theme(if theme == slint::language::ColorScheme::Dark {
        2
    } else {
        1
    });
    ui.set_setting_hotkey("Ctrl+Alt+Space".into());
    ui.set_setting_idle("0".into());
    ui.set_setting_projects(true);
    ui.set_setting_windows(true);
    ui.set_setting_autostart(true);
    ui.set_projects(projects());
    ui.set_project_total(6);
    ui.set_selected_project(0);
    ui.set_project_message("VS Code · 6 example projects".into());
    let profile_defaults = ProfileRow {
        platform: "Windows".into(),
        available: true,
        ..Default::default()
    };
    ui.set_profiles(model(
        [
            ("WezTerm", "F3"),
            ("VS Code", "F4"),
            ("Chrome", "F5"),
            ("Obsidian", "Ctrl+Alt+O"),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (name, hotkey))| {
            let docked = index == 0 && scene == "quake";
            ProfileRow {
                source_index: index as i32,
                name: name.into(),
                hotkey: hotkey.into(),
                detail: format!(
                    "Windows · {} · {}",
                    if docked {
                        messages::profile_docked()
                    } else {
                        messages::profile_switching()
                    }
                    .render(locale),
                    if index < 3 {
                        messages::common_enabled()
                    } else {
                        messages::common_disabled()
                    }
                    .render(locale)
                )
                .into(),
                enabled: index < 3,
                docked,
                ..profile_defaults.clone()
            }
        })
        .collect(),
    ));
    ui.set_profile_total(4);
    ui.set_profile_testable(true);
    ui.set_selected_profile(0);
    ui.set_form_id("wezterm".into());
    ui.set_form_name("WezTerm".into());
    ui.set_form_matcher("wezterm-gui.exe".into());
    ui.set_form_hotkey("F3".into());
    ui.set_form_enabled(true);
    ui.set_candidate_labels(model(vec!["wezterm-gui.exe".into()]));
    ui.set_launch_executable(r"C:\Program Files\WezTerm\wezterm-gui.exe".into());
    ui.set_launch_args("[]".into());
    ui.set_profile_help(messages::match_windows().render(locale).into());
    ui.set_diagnostic_loaded(true);
    ui.set_diagnostic_window_control(true);
    ui.set_diagnostic_hotkeys(true);
    ui.set_diagnostic_tray(true);
    ui.set_diagnostic_platform("Windows".into());
    ui.set_diagnostic_backend("Example capabilities".into());
    ui.set_diagnostic_last_action("Example: WezTerm activated successfully".into());
    ui.set_setting_screenshot_hotkey("Ctrl+Alt+A".into());
    ui.set_setting_emoji_hotkey("Ctrl+Alt+E".into());
    ui.set_setting_memos_hotkey("Ctrl+Alt+M".into());
    ui.set_setting_devtools_hotkey("Ctrl+Alt+D".into());
    ui.set_setting_devtools_auto_paste(true);
    let zh = locale == Locale::ZhCn;
    let tool_rows: Vec<DevToolShortcutRow> = toolbox_devtools::ToolId::ALL
        .iter()
        .enumerate()
        .map(|(idx, &id)| {
            let spec = toolbox_devtools::tool_spec(id);
            let hotkey = match id {
                toolbox_devtools::ToolId::Json => "Ctrl+Alt+J",
                toolbox_devtools::ToolId::Jwt => "Ctrl+Alt+T",
                _ => "",
            };
            DevToolShortcutRow {
                id: id.as_str().into(),
                name: if zh { spec.name_zh } else { spec.name_en }.into(),
                subtitle: if zh {
                    spec.subtitle_zh
                } else {
                    spec.subtitle_en
                }
                .into(),
                hotkey: hotkey.into(),
                error: "".into(),
                target: 100 + idx as i32,
            }
        })
        .collect();
    ui.set_devtools_tool_shortcuts(model(tool_rows));
    ui.set_devtools_tool_hotkeys_count(2);
    ui.set_devtools_tool_hotkeys_summary(
        if zh {
            "JSON / TOML: Ctrl+Alt+J · JWT 解析: Ctrl+Alt+T"
        } else {
            "JSON / TOML: Ctrl+Alt+J · JWT Inspector: Ctrl+Alt+T"
        }
        .into(),
    );
    ui.set_link_enabled(true);
    ui.set_link_loaded(true);
    ui.set_link_connected(true);
    ui.set_link_role_label("Hub".into());
    ui.set_link_key_present(true);
    ui.set_link_kvm_backend("Wayland EI".into());
    ui.set_link_kvm_active_device("sean-win".into());
    ui.set_link_sent_count("42".into());
    ui.set_link_received_count("19".into());
    ui.set_link_cache_size("14.2 MB".into());
    ui.set_link_peers(model(vec![
        LinkPeerRow {
            device_id: "w11".into(),
            device_name: "sean-win".into(),
            status_text: if locale == Locale::ZhCn {
                "KVM + 剪贴板 在线".into()
            } else {
                "KVM + Clipboard online".into()
            },
            kvm_online: true,
            clipboard_online: true,
        },
        LinkPeerRow {
            device_id: "mbp".into(),
            device_name: "macbook-pro".into(),
            status_text: if locale == Locale::ZhCn {
                "离线".into()
            } else {
                "Offline".into()
            },
            kvm_online: false,
            clipboard_online: false,
        },
    ]));
    let mut cells = Vec::with_capacity(25);
    for row in 0..5 {
        for col in 0..5 {
            let (occupied, is_hub, device_id, label, online, active, selected) = match (col, row) {
                (2, 2) => (true, true, "u26", "sean-ubuntu", true, false, false),
                (3, 2) => (true, false, "w11", "sean-win", true, true, true),
                (1, 2) => (true, false, "mbp", "macbook-pro", false, false, false),
                _ => (false, false, "", "", false, false, false),
            };
            cells.push(LinkGridCell {
                x: col,
                y: row,
                occupied,
                is_hub,
                device_id: device_id.into(),
                label: label.into(),
                online,
                active,
                selected,
            });
        }
    }
    ui.set_link_grid_cells(model(cells));
    ui.set_link_has_selected_peer(true);
    ui.set_link_peer_device_id("w11".into());
    ui.set_link_peer_device_name("sean-win".into());
    ui.set_link_peer_switch_hotkey("Ctrl+Alt+2".into());
}

const SKILL_APPS: [(SkillApp, &str); SkillApp::ALL.len()] = [
    (SkillApp::Claude, r"C:\Users\Demo\.claude\skills"),
    (SkillApp::Codex, r"C:\Users\Demo\.codex\skills"),
    (SkillApp::Gemini, r"C:\Users\Demo\.gemini\skills"),
    (SkillApp::OpenCode, r"C:\Users\Demo\.config\opencode\skills"),
    (SkillApp::Grok, r"C:\Users\Demo\.grok\skills"),
    (SkillApp::SharedAgents, r"C:\Users\Demo\.agents\skills"),
];

fn skill_app_label(app: SkillApp, locale: Locale) -> String {
    match app {
        SkillApp::SharedAgents => messages::skills_shared_agents().render(locale),
        _ => app.label().to_owned(),
    }
}

fn skill_deployments(index: usize, view: i32) -> [bool; SkillApp::ALL.len()] {
    [
        index < 4 && view == 0,
        index < 3 && view == 0,
        index == 1 && view == 0,
        false,
        false,
        index < 2 && view == 0,
    ]
}

fn configure_skills(ui: &AppWindow, locale: Locale, view: i32, scene: &str) {
    let skills = ui.global::<SkillsState>();
    let selected_batch = scene == "skills-selected";
    let selected_problem = scene == "skills-problem";
    let selected_link = scene == "skills-linked";
    skills.set_loaded(true);
    skills.set_view(view);
    skills.set_daily_update(true);
    skills.set_deploy_mode(match SkillDeployMode::default() {
        SkillDeployMode::Symlink => 0,
        SkillDeployMode::Copy => 1,
    });
    skills.set_installed_count(5);
    skills.set_storage_path(r"C:\Users\Demo\AppData\Local\SeanToolbox\skills".into());
    skills.set_schedule_text("Example: last success 1 hour ago · next run in 23 hours".into());
    skills.set_activity_text("Example data · no repository or local directory was accessed".into());
    skills.set_problem_count(1);
    skills.set_affected_skill_count(1);
    skills.set_result_title(messages::skills_attention().render(locale).into());
    skills.set_result_summary(messages::skills_overview(5, 1).render(locale).into());
    skills.set_activity_detail("Example data · no repository or local directory was accessed.\n\ncode-review\nC:\\Users\\Demo\\.codex\\skills\\code-review\nExample: the destination contains a folder not managed by Toolbox. No files were overwritten.".into());
    skills.set_activity_visible(scene == "skills-activity");
    skills.set_details_visible(matches!(
        scene,
        "skills-details" | "skills-problem" | "skills-linked" | "skills-import"
    ));
    if selected_batch {
        skills.set_query("project".into());
        skills.set_filtered(true);
        skills.set_selected_count(3);
        skills.set_visible_selected_count(2);
        skills.set_hidden_selected_count(1);
        skills.set_all_selected(true);
        skills.set_selection_text(messages::skills_selection_scope(1, 3).render(locale).into());
        // Mixed deployments include a shared target on two of the three skills.
        let counts: [usize; SkillApp::ALL.len()] = std::array::from_fn(|app| {
            (0..3)
                .filter(|index| skill_deployments(*index, 0)[app])
                .count()
        });
        skills.set_batch_enabled(model(counts.map(|count| count == 3).to_vec()));
        skills.set_batch_partial(model(counts.map(|count| count > 0 && count < 3).to_vec()));
        skills.set_batch_hints(model(
            SKILL_APPS
                .iter()
                .enumerate()
                .map(|(index, (app, path))| {
                    let action = if counts[index] == 3 {
                        messages::skills_batch_click_disable()
                    } else {
                        messages::skills_batch_click_enable()
                    };
                    let mut hint = messages::skills_batch_deployment(
                        skill_app_label(*app, locale),
                        counts[index],
                        3,
                    )
                    .render(locale);
                    // Match the production hint: only the shared target shows
                    // its base directory.
                    if *app == SkillApp::SharedAgents {
                        hint.push('\n');
                        hint.push_str(path);
                    }
                    hint.push('\n');
                    hint.push_str(&action.render(locale));
                    hint.into()
                })
                .collect(),
        ));
    }
    skills.set_source_options(model(vec![
        messages::common_all().render(locale).into(),
        messages::common_local().render(locale).into(),
        messages::skills_source_linked().render(locale).into(),
        "sean2077/skills".into(),
    ]));
    skills.set_rows(model(
        [
            (
                "agent-scaffold",
                "Project instructions, conventions and worktree tools.",
                false,
                false,
            ),
            (
                "project-docs-organizer",
                "Keep project documentation concise and easy to find.",
                false,
                false,
            ),
            (
                "code-review",
                "Review changes and report actionable findings.",
                true,
                false,
            ),
            (
                "workspace-notes",
                "Team notes maintained in a local knowledge workspace.",
                false,
                true,
            ),
            (
                "release-checklist",
                "Verify release assets, version and published checksums.",
                false,
                false,
            ),
        ]
        .into_iter()
        .enumerate()
        .filter(|(index, _)| !selected_batch || *index < 2)
        .map(|(index, (name, description, problem, linked))| {
            let enabled = index < 4;
            let deployed = skill_deployments(index, view);
            let app_hints: [slint::SharedString; SkillApp::ALL.len()] =
                std::array::from_fn(|app| {
                    let (target, path) = SKILL_APPS[app];
                    let label = skill_app_label(target, locale);
                    let destination = format!(r"{path}\{name}");
                    if deployed[app] {
                        messages::skills_app_deployed(label, destination)
                    } else {
                        messages::skills_app_not_deployed(label, destination)
                    }
                    .render(locale)
                    .into()
                });
            SkillListRow {
                id: name.into(),
                name: name.into(),
                description: description.into(),
                detail: if view == 2 {
                    format!(r"C:\Users\Demo\.claude\skills\{name}").into()
                } else {
                    "sean2077/skills · example source".into()
                },
                installed: view == 0,
                problem: problem && view == 0,
                linked,
                selected: selected_batch,
                updatable: view == 0 && !linked,
                source: if linked {
                    messages::skills_source_linked().render(locale).into()
                } else {
                    "sean2077/skills · 7e42a19".into()
                },
                source_target: if linked {
                    r"C:\Work\knowledge\workspace-notes".into()
                } else if view == 2 {
                    format!(r"C:\Users\Demo\.claude\skills\{name}").into()
                } else {
                    "https://github.com/sean2077/skills".into()
                },
                status: if enabled {
                    messages::common_enabled()
                } else {
                    messages::common_disabled()
                }
                .render(locale)
                .into(),
                enabled,
                app_states: model(deployed.to_vec()),
                app_hints: model(app_hints.to_vec()),
                deployment_count: deployed.into_iter().filter(|enabled| *enabled).count() as i32,
            }
        })
        .collect(),
    ));
    let (selected_index, selected_name, description) = if selected_problem {
        (
            2,
            "code-review",
            "Review changes and report actionable findings.",
        )
    } else if selected_link {
        (
            3,
            "workspace-notes",
            "Team notes maintained in a local knowledge workspace.",
        )
    } else {
        (
            0,
            "agent-scaffold",
            "Project instructions, conventions and worktree tools.",
        )
    };
    let selected_path = if selected_link {
        r"C:\Work\knowledge\workspace-notes".to_owned()
    } else if view == 2 {
        format!(r"C:\Users\Demo\.claude\skills\{selected_name}")
    } else {
        format!(r"C:\Users\Demo\AppData\Local\SeanToolbox\skills\{selected_name}")
    };
    skills.set_selected_id(selected_name.into());
    skills.set_selected_managed_id(if view == 0 {
        selected_name.into()
    } else {
        "".into()
    });
    skills.set_selected_index(selected_index);
    skills.set_selected_name(selected_name.into());
    skills.set_selected_description(description.into());
    skills.set_selected_source(if selected_link {
        messages::skills_source_linked().render(locale).into()
    } else if view == 2 {
        selected_path.clone().into()
    } else {
        "sean2077/skills · 7e42a19".into()
    });
    let revision = if selected_link { "—" } else { "7e42a19" };
    skills.set_selected_detail(
        messages::skills_detail(selected_name, revision, "1h")
            .render(locale)
            .into(),
    );
    skills.set_selected_summary(if view == 0 {
        messages::skills_selected_summary(selected_name, revision, "1h")
            .render(locale)
            .into()
    } else {
        "Example data · review before importing".into()
    });
    skills.set_selected_master_path(selected_path.clone().into());
    skills.set_selected_source_target(if selected_link || view == 2 {
        selected_path.clone().into()
    } else {
        "https://github.com/sean2077/skills".into()
    });
    skills.set_selected_linked(selected_link);
    if selected_problem {
        skills.set_selected_error("Example: the destination contains a folder not managed by Toolbox. No files were overwritten.".into());
    }
    skills.set_selected_installed(view == 0);
    skills.set_selected_updatable(view == 0 && !selected_link);
    if scene == "skills-import" {
        skills.set_import_from_folder(true);
        skills.set_import_path(selected_path.into());
    }
    skills.set_apps(model(
        SKILL_APPS
            .into_iter()
            .enumerate()
            .map(|(index, (app, path))| SkillAppRow {
                index: index as i32,
                name: skill_app_label(app, locale).into(),
                path: if view == 0 {
                    format!(r"{path}\{selected_name}").into()
                } else {
                    path.into()
                },
                enabled: if view == 0 {
                    skill_deployments(selected_index as usize, view)[index]
                } else {
                    index < 2
                },
                badge: if app == SkillApp::SharedAgents {
                    ".as".into()
                } else {
                    "".into()
                },
            })
            .collect(),
    ));
    skills.set_repositories(model(vec![
        SkillRepositoryRow {
            id: "personal".into(),
            url: "https://github.com/sean2077/skills".into(),
            detail: "main · 5 example skills".into(),
            removable: true,
            ..Default::default()
        },
        SkillRepositoryRow {
            id: "official".into(),
            url: "https://github.com/anthropics/skills".into(),
            detail: "main · example source".into(),
            removable: true,
            ..Default::default()
        },
    ]));
}

fn render_frame(adapter: &CaptureWindow, pixels: &mut SharedPixelBuffer<Rgb8Pixel>) {
    slint::platform::update_timers_and_animations();
    adapter
        .renderer
        .render(pixels.make_mut_slice(), adapter.size().width as usize);
}

fn probe_controls(
    ui: &AppWindow,
    adapter: &CaptureWindow,
    pixels: &mut SharedPixelBuffer<Rgb8Pixel>,
    scene: &str,
    points: &BTreeMap<String, [f32; 2]>,
) -> Result<Vec<&'static str>, Box<dyn Error>> {
    let point = |name: &str| -> Result<slint::LogicalPosition, Box<dyn Error>> {
        let [x, y] = *points
            .get(name)
            .ok_or_else(|| format!("missing smoke point: {name}"))?;
        Ok(slint::LogicalPosition::new(x, y))
    };
    let click = |name| -> Result<(), Box<dyn Error>> {
        let position = point(name)?;
        adapter
            .window
            .dispatch_event(WindowEvent::PointerMoved { position });
        adapter.window.dispatch_event(WindowEvent::PointerPressed {
            position,
            button: slint::platform::PointerEventButton::Left,
        });
        adapter.window.dispatch_event(WindowEvent::PointerReleased {
            position,
            button: slint::platform::PointerEventButton::Left,
        });
        Ok(())
    };
    let mut verified = Vec::new();
    match scene {
        "settings" => {
            ui.set_settings_category(1);
            render_frame(adapter, pixels);
            click("settings-general")?;
            if ui.get_settings_category() != 0 {
                return Err("smoke point settings-general did not open General".into());
            }
            verified.push("settings-general");
            render_frame(adapter, pixels);
            let original_language = ui.get_setting_language();
            click("settings-language")?;
            render_frame(adapter, pixels);
            let up = char::from(slint::platform::Key::UpArrow).to_string();
            let ret = char::from(slint::platform::Key::Return).to_string();
            adapter.window.dispatch_event(WindowEvent::KeyPressed {
                text: up.clone().into(),
            });
            adapter
                .window
                .dispatch_event(WindowEvent::KeyReleased { text: up.into() });
            adapter.window.dispatch_event(WindowEvent::KeyPressed {
                text: ret.clone().into(),
            });
            adapter
                .window
                .dispatch_event(WindowEvent::KeyReleased { text: ret.into() });
            if ui.get_setting_language() != 0 {
                return Err(
                    "smoke point settings-language did not switch language via Up+Return".into(),
                );
            }
            verified.push("settings-language");
            ui.set_setting_language(original_language);
            render_frame(adapter, pixels);
            let original = ui.get_setting_theme();
            for (name, value) in [("theme-dark", 2), ("theme-light", 1), ("theme-system", 0)] {
                click(name)?;
                if ui.get_setting_theme() != value {
                    return Err(format!("smoke point {name} did not select its theme").into());
                }
                verified.push(name);
                render_frame(adapter, pixels);
            }
            let reset = Rc::new(Cell::new(false));
            let observed = reset.clone();
            ui.on_reset_settings(move || observed.set(true));
            ui.set_settings_dirty(true);
            render_frame(adapter, pixels);
            click("settings-discard")?;
            if !reset.get() {
                return Err("smoke point settings-discard did not request discard".into());
            }
            verified.push("settings-discard");
            ui.set_setting_theme(original);
            ui.set_settings_dirty(false);
        }
        "apps" => {
            let selected = Rc::new(Cell::new(-1));
            let observed = selected.clone();
            ui.on_edit_profile(move |index| observed.set(index));
            click("profile-first")?;
            if selected.get() != 0 {
                return Err("smoke point profile-first did not select source index 0".into());
            }
            verified.push("profile-first");
            let original_shortcut = ui.get_form_hotkey();
            click("profile-shortcut")?;
            let control = char::from(slint::platform::Key::Control).to_string();
            for text in [control.as_str(), "a"] {
                adapter
                    .window
                    .dispatch_event(WindowEvent::KeyPressed { text: text.into() });
            }
            for text in ["a", control.as_str()] {
                adapter
                    .window
                    .dispatch_event(WindowEvent::KeyReleased { text: text.into() });
            }
            adapter
                .window
                .dispatch_event(WindowEvent::KeyPressed { text: "F9".into() });
            adapter
                .window
                .dispatch_event(WindowEvent::KeyReleased { text: "F9".into() });
            if ui.get_form_hotkey() != "F9" {
                return Err("smoke point profile-shortcut did not edit the shortcut field".into());
            }
            verified.push("profile-shortcut");
            ui.set_form_hotkey(original_shortcut);
            let recording = Rc::new(Cell::new(0));
            let observed = recording.clone();
            ui.on_start_shortcut(move |field| observed.set(field));
            click("profile-record")?;
            if recording.get() != 1 {
                return Err("smoke point profile-record did not request the app recorder".into());
            }
            verified.push("profile-record");
            // Only the presentation of an acknowledged recorder is simulated.
            // Native smoke verifies the actual host lease and registered F8 route.
            ui.set_shortcut_recording(1);
            ui.invoke_focus_shortcut_recorder();
            render_frame(adapter, pixels);
            let position = point("profile-record-fill")?.to_physical(adapter.window.scale_factor());
            let color = pixels.as_slice()
                [position.y as usize * adapter.size().width as usize + position.x as usize];
            if color.b.saturating_sub(color.r) <= 60 {
                return Err(
                    "smoke point profile-record-fill does not sample an active recorder".into(),
                );
            }
            verified.push("profile-record-fill");
            ui.set_shortcut_recording(0);
            render_frame(adapter, pixels);
            click("quake-toggle")?;
            if !ui.get_form_quake_enabled() {
                return Err("smoke point quake-toggle did not enable docking".into());
            }
            verified.push("quake-toggle");
            render_frame(adapter, pixels);
            let position = point("quake-preview-fill")?.to_physical(adapter.window.scale_factor());
            let color = pixels.as_slice()
                [position.y as usize * adapter.size().width as usize + position.x as usize];
            if color.b.saturating_sub(color.r) <= 10 {
                return Err(
                    "smoke point quake-preview-fill does not sample the enabled preview".into(),
                );
            }
            verified.push("quake-preview-fill");
            click("quake-right-preset")?;
            if ui.get_form_quake_edge() != 3
                || ui.get_form_quake_width() != 40
                || ui.get_form_quake_height() != 100
            {
                return Err(
                    "smoke point quake-right-preset did not choose the right-side preset".into(),
                );
            }
            verified.push("quake-right-preset");
            ui.set_form_quake_enabled(false);
            ui.set_form_quake_edge(0);
            ui.set_form_quake_width(100);
            ui.set_form_quake_height(50);
            ui.invoke_focus_profile_program();
        }
        _ => return Err(format!("control verification is unsupported for {scene}").into()),
    }
    render_frame(adapter, pixels);
    Ok(verified)
}

fn main() -> Result<(), Box<dyn Error>> {
    // The Python entry point validates these values and documents the interface.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !(7..=11).contains(&args.len()) {
        return Err("Use scripts/render_ui.py (output scene locale theme width height scale [font-family] [font-file] [allow-unsupported-size] [control-points-json])".into());
    }
    let output = PathBuf::from(&args[0]);
    let scene = args[1].as_str();
    let locale = Locale::from_tag(&args[2]);
    let theme = match args[3].as_str() {
        "light" => slint::language::ColorScheme::Light,
        "dark" => slint::language::ColorScheme::Dark,
        _ => return Err("theme must be light or dark".into()),
    };
    let width: u32 = args[4].parse()?;
    let height: u32 = args[5].parse()?;
    let scale: f32 = args[6].parse()?;
    if !(240..=4096).contains(&width)
        || !(200..=4096).contains(&height)
        || !(0.5..=3.0).contains(&scale)
    {
        return Err("unsupported capture size or scale".into());
    }
    let platform = CapturePlatform::default();
    let windows = platform.windows.clone();
    slint::platform::set_platform(Box::new(platform))?;
    let manager = AppWindow::new()?;
    slint::select_bundled_translation(locale.tag())?;
    configure_manager(&manager, locale, theme, scene);
    let launcher = if matches!(scene, "launcher" | "launcher-details") {
        Some(LauncherWindow::new()?)
    } else {
        None
    };
    let emoji_win = if matches!(scene, "emoji" | "emoji-popover") {
        Some(EmojiWindow::new()?)
    } else {
        None
    };
    let memo_panel_win = if scene == "memo-panel" {
        Some(MemoPanelWindow::new()?)
    } else {
        None
    };
    let ocr_popup_win = if scene == "ocr-popup" {
        Some(OcrResultWindow::new()?)
    } else {
        None
    };
    let screenshot_win = if scene == "screenshot-overlay" {
        Some(ScreenshotOverlayWindow::new()?)
    } else {
        None
    };
    let pin_win = if scene == "pin-menu" {
        Some(PinWindow::new()?)
    } else {
        None
    };
    let devtools_win = if scene == "devtools" {
        Some(DevToolsWindow::new()?)
    } else {
        None
    };
    let showcase_win = if matches!(scene, "design-showcase" | "design-showcase-compact") {
        Some(DesignShowcaseWindow::new()?)
    } else {
        None
    };
    let adapter = windows
        .borrow()
        .last()
        .cloned()
        .ok_or("missing software window")?;
    if let Some(path) = args.get(8).filter(|path| !path.is_empty()) {
        adapter
            .renderer()
            .register_font_from_path(&PathBuf::from(path))?;
    }
    if let Some(font) = args.get(7).filter(|font| !font.is_empty()) {
        manager.set_platform_font_family(font.into());
        if let Some(launcher) = &launcher {
            launcher.set_platform_font_family(font.into());
        }
        if let Some(emoji_win) = &emoji_win {
            emoji_win.set_platform_font_family(font.into());
        }
        if let Some(memo_panel_win) = &memo_panel_win {
            memo_panel_win.set_platform_font_family(font.into());
        }
        if let Some(ocr_popup_win) = &ocr_popup_win {
            ocr_popup_win.set_platform_font_family(font.into());
        }
        if let Some(screenshot_win) = &screenshot_win {
            screenshot_win.set_platform_font_family(font.into());
        }
        if let Some(pin_win) = &pin_win {
            pin_win.set_platform_font_family(font.into());
        }
        if let Some(devtools_win) = &devtools_win {
            devtools_win.set_platform_font_family(font.into());
        }
        if let Some(showcase_win) = &showcase_win {
            showcase_win.set_platform_font_family(font.into());
        }
    }
    if let Some(showcase_win) = &showcase_win {
        showcase_win.global::<Palette>().set_color_scheme(theme);
        showcase_win
            .global::<Theme>()
            .set_compact(scene == "design-showcase-compact");
        showcase_win.show()?;
    } else if let Some(emoji_win) = &emoji_win {
        emoji_win.global::<Palette>().set_color_scheme(theme);
        emoji_win.set_panel_width(width as f32);
        emoji_win.set_panel_height(height as f32);
        let catalog = toolbox_emoji::Catalog::global();
        let state = toolbox_emoji::EmojiState::default();
        let hits = toolbox_emoji::browse(
            catalog,
            &state,
            toolbox_emoji::BrowseTab::Recent,
            toolbox_emoji::now_epoch_secs(),
        );
        let mut rasterizer = toolbox_emoji::ColorEmojiRasterizer::new();
        let mut grid_rows = Vec::new();
        for (row_idx, chunk) in hits.chunks(9).enumerate() {
            let mut cells = Vec::new();
            for (col_idx, hit) in chunk.iter().enumerate() {
                let entry = catalog.get(hit.index).unwrap();
                let icon_opt = rasterizer.rasterize(&entry.glyph, 48).map(|img| {
                    let mut buf =
                        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(img.width, img.height);
                    buf.make_mut_bytes().copy_from_slice(&img.rgba);
                    slint::Image::from_rgba8(buf)
                });
                let (has_image, icon) = match icon_opt {
                    Some(i) => (true, i),
                    None => (false, slint::Image::default()),
                };
                cells.push(EmojiTile {
                    index: (row_idx * 9 + col_idx) as i32,
                    id: entry.id.clone().into(),
                    glyph: entry.glyph.clone().into(),
                    has_image,
                    icon,
                    is_favorite: row_idx == 0 && col_idx < 2,
                    is_extra: entry.is_extra,
                });
            }
            grid_rows.push(EmojiGridRow {
                cells: ModelRc::new(VecModel::from(cells)),
            });
        }
        let tabs: Vec<EmojiCategoryTab> = [
            ("★", false),
            ("😀", true),
            ("👋", true),
            ("🐱", true),
            ("☕", true),
            ("🚀", true),
            ("🎉", true),
            ("💻", true),
            ("✅", true),
            ("🏁", true),
            ("⌘", false),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (s, color))| {
            let icon_opt = if color {
                rasterizer.rasterize(s, 48).map(|img| {
                    let mut buf =
                        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(img.width, img.height);
                    buf.make_mut_bytes().copy_from_slice(&img.rgba);
                    slint::Image::from_rgba8(buf)
                })
            } else {
                None
            };
            let (has_image, icon) = match icon_opt {
                Some(img) => (true, img),
                None => (false, slint::Image::default()),
            };
            EmojiCategoryTab {
                index: i as i32,
                label: s.into(),
                short_label: s.into(),
                has_image,
                icon,
            }
        })
        .collect();
        emoji_win.set_tabs(ModelRc::new(VecModel::from(tabs)));
        emoji_win.set_rows(ModelRc::new(VecModel::from(grid_rows)));
        emoji_win.set_total_count(hits.len() as i32);
        emoji_win.set_selected_index(4);
        emoji_win.set_semantic_installed(true);
        emoji_win.set_semantic_label(
            if locale == Locale::ZhCn {
                "语义就绪"
            } else {
                "AI Ready"
            }
            .into(),
        );
        if let Some(entry) = hits.get(4).and_then(|h| catalog.get(h.index)) {
            emoji_win.set_preview_glyph(entry.glyph.clone().into());
            if let Some(img) = rasterizer.rasterize(&entry.glyph, 48) {
                let mut buf =
                    slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(img.width, img.height);
                buf.make_mut_bytes().copy_from_slice(&img.rgba);
                emoji_win.set_preview_has_image(true);
                emoji_win.set_preview_image(slint::Image::from_rgba8(buf));
            }
            emoji_win.set_preview_name(
                if locale == Locale::ZhCn {
                    entry.zh_name.clone()
                } else {
                    entry.en_name.clone()
                }
                .into(),
            );
            emoji_win.set_preview_secondary(
                if locale == Locale::ZhCn {
                    entry.en_name.clone()
                } else {
                    entry.zh_name.clone()
                }
                .into(),
            );
            emoji_win.set_preview_shortcode(entry.primary_shortcode().unwrap_or_default().into());
            emoji_win.set_preview_codepoints("U+1F44B".into());
            emoji_win.set_preview_badge(
                if locale == Locale::ZhCn {
                    "智能"
                } else {
                    "Smart"
                }
                .into(),
            );
        }
        emoji_win.show()?;
        emoji_win.invoke_focus_search();
        if scene == "emoji-popover" {
            emoji_win.set_context_open(true);
            emoji_win.set_context_index(4);
            emoji_win.set_context_anchor_x(276.0);
            emoji_win.set_context_anchor_y(152.0);
            emoji_win.set_preview_has_skins(true);
            emoji_win.set_preview_skin_tone(2);
            emoji_win.set_preview_is_favorite(true);
        }
    } else if let Some(memo_panel_win) = &memo_panel_win {
        memo_panel_win.global::<Palette>().set_color_scheme(theme);
        let zh = locale == Locale::ZhCn;
        let ms = memo_panel_win.global::<MemoState>();
        ms.set_total_count(12);
        ms.set_panel_list_width(350.0);
        ms.set_selected_index(0);
        ms.set_selected_id("m1".into());
        ms.set_preview_title(
            if zh {
                "Rust 发布构建命令"
            } else {
                "Rust release build command"
            }
            .into(),
        );
        ms.set_preview_kind(1);
        ms.set_preview_language("bash".into());
        ms.set_preview_pinned(true);
        ms.set_preview_tags("#rust #build".into());
        ms.set_preview_usage(
            if zh {
                "已使用 18 次 · 更新于 5 分钟前"
            } else {
                "Used 18 times · Updated 5m ago"
            }
            .into(),
        );
        ms.set_sync_configured(true);
        ms.set_sync_status_text(if zh { "已同步" } else { "Up to date" }.into());
        ms.set_tags(model(vec![
            MemoTagChip {
                key: "rust".into(),
                label: "#rust".into(),
                selected: true,
            },
            MemoTagChip {
                key: "sql".into(),
                label: "#sql".into(),
                selected: false,
            },
            MemoTagChip {
                key: "ssh".into(),
                label: "#ssh".into(),
                selected: false,
            },
        ]));
        ms.set_rows(model(vec![
            MemoListRow {
                id: "m1".into(),
                title: if zh {
                    "Rust 发布构建命令"
                } else {
                    "Rust release build command"
                }
                .into(),
                snippet: "cargo build --locked --release -p toolbox-host -p toolbox-ui".into(),
                tags_text: "#rust #build".into(),
                kind: 1,
                language: "bash".into(),
                pinned: true,
                sensitive: false,
                trashed: false,
                shortcut_hint: "Alt+1".into(),
                has_thumbnail: false,
                thumbnail: slint::Image::default(),
                ..Default::default()
            },
            MemoListRow {
                id: "m2".into(),
                title: if zh {
                    "生产只读 SSH 隧道"
                } else {
                    "Read-only prod SSH tunnel"
                }
                .into(),
                snippet: "ssh -N -L 5433:127.0.0.1:5432 ops@bastion.internal".into(),
                tags_text: "#ssh".into(),
                kind: 1,
                language: "bash".into(),
                pinned: false,
                sensitive: false,
                trashed: false,
                shortcut_hint: "Alt+2".into(),
                has_thumbnail: false,
                thumbnail: slint::Image::default(),
                ..Default::default()
            },
            MemoListRow {
                id: "m3".into(),
                title: if zh {
                    "周报模板"
                } else {
                    "Weekly status note"
                }
                .into(),
                snippet: "Completed M3 floating shell unification and screenshot tooltips.".into(),
                tags_text: "#work".into(),
                kind: 0,
                language: "".into(),
                pinned: false,
                sensitive: false,
                trashed: false,
                shortcut_hint: "Alt+3".into(),
                has_thumbnail: false,
                thumbnail: slint::Image::default(),
                ..Default::default()
            },
        ]));
        ms.set_preview_code_lines(model(vec![
            CodeLine {
                index: 0,
                empty: false,
                tokens: model(vec![CodeToken {
                    text: "# Build optimized host + UI binaries".into(),
                    kind: 5,
                }]),
            },
            CodeLine {
                index: 1,
                empty: false,
                tokens: model(vec![
                    CodeToken {
                        text: "cargo ".into(),
                        kind: 1,
                    },
                    CodeToken {
                        text: "build ".into(),
                        kind: 0,
                    },
                    CodeToken {
                        text: "--locked --release ".into(),
                        kind: 6,
                    },
                    CodeToken {
                        text: "-p toolbox-host -p toolbox-ui".into(),
                        kind: 3,
                    },
                ]),
            },
        ]));
        memo_panel_win.show()?;
    } else if let Some(ocr_popup_win) = &ocr_popup_win {
        ocr_popup_win.global::<Palette>().set_color_scheme(theme);
        let zh = locale == Locale::ZhCn;
        ocr_popup_win.set_ocr_state(4);
        ocr_popup_win.set_model_labels(model(vec![
            if zh {
                "PaddleOCR v5 (已安装)".into()
            } else {
                "PaddleOCR v5 (Installed)".into()
            },
            if zh {
                "RapidOCR 轻量".into()
            } else {
                "RapidOCR Lite".into()
            },
        ]));
        ocr_popup_win.set_selected_model_index(0);
        ocr_popup_win.set_qr_result_text("https://github.com/sean2077/sean-toolbox".into());
        ocr_popup_win.set_qr_is_url(true);
        ocr_popup_win.set_ocr_result_text(
            if zh {
                "Sean Toolbox M3 浮窗系统\n支持 Windows 11 与 KDE Wayland 透明圆角阴影。\n快捷键：Ctrl+Alt+A 截图 · Ctrl+K 命令面板"
            } else {
                "Sean Toolbox M3 Floating Shell\nUnified rounded shadows on Windows 11 & KDE Wayland.\nShortcuts: Ctrl+Alt+A Capture · Ctrl+K Palette"
            }
            .into(),
        );
        ocr_popup_win.set_ocr_status_text(
            if zh {
                "已识别 3 行 · 耗时 142 ms"
            } else {
                "3 lines recognized · 142 ms"
            }
            .into(),
        );
        ocr_popup_win.show()?;
    } else if let Some(screenshot_win) = &screenshot_win {
        screenshot_win.global::<Palette>().set_color_scheme(theme);
        screenshot_win.set_target_width(width as f32);
        screenshot_win.set_target_height(height as f32);
        screenshot_win.set_cutout_visible(true);
        screenshot_win.set_has_selection(true);
        screenshot_win.set_cutout_x(130.0);
        screenshot_win.set_cutout_y(96.0);
        screenshot_win.set_cutout_w(680.0);
        screenshot_win.set_cutout_h(330.0);
        screenshot_win.set_dim_badge_visible(true);
        screenshot_win.set_dim_badge_x(130.0);
        screenshot_win.set_dim_badge_y(62.0);
        screenshot_win.set_dim_badge_text("680 × 330".into());
        screenshot_win.set_toolbar_visible(true);
        screenshot_win.set_toolbar_y(436.0);
        screenshot_win.set_stylebar_visible(true);
        screenshot_win.set_stylebar_above(false);
        screenshot_win.set_active_tool(3);
        screenshot_win.set_active_color(0);
        screenshot_win.set_active_size(1);
        screenshot_win.set_can_undo(true);
        screenshot_win.show()?;
    } else if let Some(pin_win) = &pin_win {
        pin_win.global::<Palette>().set_color_scheme(theme);
        pin_win.set_target_width(width as f32);
        pin_win.set_target_height(height as f32);
        let mut pin_buf = SharedPixelBuffer::<slint::Rgba8Pixel>::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let idx = (y * width + x) as usize;
                let r = (30 + (x * 45 / width.max(1))) as u8;
                let g = (42 + (y * 55 / height.max(1))) as u8;
                let b = (68 + ((x + y) * 35 / (width + height).max(1))) as u8;
                pin_buf.make_mut_slice()[idx] = slint::Rgba8Pixel::new(r, g, b, 255);
            }
        }
        pin_win.set_pin_image(slint::Image::from_rgba8(pin_buf));
        pin_win.set_pin_opacity(1.0);
        pin_win.set_hud_text("100%".into());
        pin_win.set_menu_visible(true);
        pin_win.set_menu_x(138.0);
        pin_win.set_menu_y(44.0);
        pin_win.show()?;
    } else if let Some(devtools_win) = &devtools_win {
        devtools_win.global::<Palette>().set_color_scheme(theme);
        let zh = locale == Locale::ZhCn;
        use toolbox_devtools::ToolId;
        let groups: [(&str, &str, &[ToolId]); 4] = [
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
        let mut items = Vec::with_capacity(toolbox_devtools::TOOL_CATALOG.len());
        for (en_g, zh_g, ids) in groups {
            for (idx, &id) in ids.iter().enumerate() {
                let spec = toolbox_devtools::tool_spec(id);
                let icon_kind = match id {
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
                };
                items.push(DevToolRow {
                    id: spec.id.as_str().into(),
                    name: if zh { spec.name_zh } else { spec.name_en }.into(),
                    subtitle: if zh {
                        spec.subtitle_zh
                    } else {
                        spec.subtitle_en
                    }
                    .into(),
                    group_header: if idx == 0 {
                        if zh { zh_g } else { en_g }.into()
                    } else {
                        "".into()
                    },
                    icon_kind,
                });
            }
        }
        devtools_win.set_tools(model(items));
        let spec = toolbox_devtools::tool_spec(toolbox_devtools::ToolId::Json);
        devtools_win.set_active_tool("json".into());
        devtools_win.set_active_title(if zh { spec.name_zh } else { spec.name_en }.into());
        devtools_win.set_active_subtitle(
            if zh {
                spec.subtitle_zh
            } else {
                spec.subtitle_en
            }
            .into(),
        );
        devtools_win.set_active_hotkey("Ctrl+Alt+J".into());
        devtools_win.set_detect_visible(true);
        devtools_win.set_detect_reason(if zh { "JWT 令牌" } else { "JWT token" }.into());
        devtools_win.set_detect_preview(
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0…".into(),
        );
        devtools_win.set_detect_target_name(if zh { "JWT 解析" } else { "JWT Inspector" }.into());
        let sample = r#"{"service":"sean-toolbox","version":"0.6.0","count":13,"offline":true,"proxy":null,"meta":{"author":"sean","license":"MIT"},"tools":["json","jwt","diff","qrcode"]}"#;
        devtools_win.set_json_input(sample.into());
        if let Ok(res) = toolbox_devtools::json_tool::run(
            sample,
            toolbox_devtools::json_tool::JsonAction::Format2,
        ) {
            let raw_lines: Vec<&str> = res.output.lines().collect();
            let regions = toolbox_devtools::fold::find_fold_regions(&res.output, Some("json"));
            // Demonstrate one expanded nested object ("meta") and one collapsed nested array ("tools").
            let collapsed: std::collections::HashSet<usize> = regions
                .iter()
                .filter(|r| r.kind == toolbox_devtools::fold::FoldKind::Array)
                .map(|r| r.start_line)
                .collect();
            let (visible, _) = toolbox_devtools::fold::compute_visible_lines(
                raw_lines.len(),
                &regions,
                &collapsed,
                200,
                zh,
            );
            let lines: Vec<DevCodeLine> = visible
                .into_iter()
                .map(|entry| {
                    let line_text = raw_lines.get(entry.line_index).copied().unwrap_or_default();
                    let spans = toolbox_memos::highlight_code(line_text, Some("json"), 1)
                        .into_iter()
                        .next()
                        .map(|l| l.spans)
                        .unwrap_or_default();
                    let empty = spans.iter().all(|s| s.text.trim().is_empty());
                    let tokens: Vec<CodeToken> = spans
                        .into_iter()
                        .map(|s| CodeToken {
                            text: s.text.into(),
                            kind: match s.kind {
                                toolbox_memos::TokenKind::Plain => 0,
                                toolbox_memos::TokenKind::Keyword => 1,
                                toolbox_memos::TokenKind::Type => 2,
                                toolbox_memos::TokenKind::String => 3,
                                toolbox_memos::TokenKind::Number => 4,
                                toolbox_memos::TokenKind::Comment => 5,
                                toolbox_memos::TokenKind::Property => 6,
                                toolbox_memos::TokenKind::Operator => 7,
                            },
                        })
                        .collect();
                    DevCodeLine {
                        index: entry.line_index as i32,
                        empty,
                        foldable: entry.foldable,
                        folded: entry.folded,
                        fold_summary: entry.fold_summary.into(),
                        tokens: model(tokens),
                    }
                })
                .collect();
            devtools_win.set_json_output(res.output.into());
            devtools_win.set_json_output_lines(model(lines));
            devtools_win.set_json_output_lang("JSON".into());
            devtools_win.set_json_output_has_folds(!regions.is_empty());
            devtools_win.set_json_output_any_folded(!collapsed.is_empty());
            devtools_win.set_json_stats(
                format!(
                    "{} lines · {} chars · {} bytes",
                    res.lines, res.chars, res.bytes
                )
                .into(),
            );
        }
        devtools_win.show()?;
    } else if let Some(launcher) = &launcher {
        launcher.global::<Palette>().set_color_scheme(theme);
        launcher.set_loaded(true);
        launcher.set_projects(projects());
        launcher.set_project_total(6);
        launcher.set_selected_project(0);
        launcher.set_panel_width(width as f32);
        launcher.set_panel_height(height as f32);
        launcher.show()?;
        launcher.invoke_focus_search();
        launcher.set_details_expanded(scene == "launcher-details");
    } else {
        match scene {
            "overview" => {
                manager.set_page(10);
                configure_skills(&manager, locale, 0, "skills");
            }
            "palette" => {
                manager.set_page(10);
                configure_skills(&manager, locale, 0, "skills");
                manager.set_palette_visible(true);
                manager.set_palette_selected(0);
                let zh = locale == Locale::ZhCn;
                manager.set_palette_items(model(vec![
                    CommandPaletteRow {
                        id: "action:screenshot".into(),
                        title: if zh {
                            "立即截图"
                        } else {
                            "Capture screenshot now"
                        }
                        .into(),
                        subtitle: if zh {
                            "唤起实时透明截图与标注覆盖层"
                        } else {
                            "Start live-desktop capture overlay"
                        }
                        .into(),
                        group: if zh { "动作" } else { "Action" }.into(),
                        shortcut: "Ctrl+Alt+A".into(),
                        icon_kind: 5,
                    },
                    CommandPaletteRow {
                        id: "devtools:jwt".into(),
                        title: if zh {
                            "开发工具 · JWT 解析"
                        } else {
                            "DevTools · JWT Inspector"
                        }
                        .into(),
                        subtitle: if zh {
                            "解析 Header、Payload 与过期状态"
                        } else {
                            "Decode Header, Payload & expiry claims"
                        }
                        .into(),
                        group: if zh { "开发工具" } else { "DevTools" }.into(),
                        shortcut: "".into(),
                        icon_kind: 6,
                    },
                    CommandPaletteRow {
                        id: "page:settings_shortcuts".into(),
                        title: if zh {
                            "设置 · 全局快捷键总表"
                        } else {
                            "Settings · Global Shortcuts"
                        }
                        .into(),
                        subtitle: if zh {
                            "统一管理全部模块热键与冲突校验"
                        } else {
                            "Edit all module hotkeys and resolve conflicts"
                        }
                        .into(),
                        group: if zh { "设置" } else { "Settings" }.into(),
                        shortcut: "Ctrl+,".into(),
                        icon_kind: 9,
                    },
                    CommandPaletteRow {
                        id: "page:link".into(),
                        title: if zh {
                            "跨机协同"
                        } else {
                            "Cross-machine link"
                        }
                        .into(),
                        subtitle: if zh {
                            "跨机鼠键共享、5×5 拓扑与剪贴板同步"
                        } else {
                            "KVM input sharing, 2D topology & clipboard sync"
                        }
                        .into(),
                        group: if zh { "页面" } else { "Page" }.into(),
                        shortcut: "Ctrl+9".into(),
                        icon_kind: 8,
                    },
                ]));
            }
            "projects" => manager.set_page(0),
            "apps" | "apps-advanced" | "quake" => {
                manager.set_page(1);
                manager.set_editing(true);
                manager.set_form_quake_enabled(scene == "quake");
                manager.set_form_wezterm_dropdown(scene == "quake");
                manager.set_form_quake_topmost(true);
                manager.set_form_quake_auto_hide(true);
                manager.set_form_advanced(scene == "apps-advanced");
            }
            "settings" => {
                manager.set_page(2);
                manager.set_settings_category(0);
            }
            "settings-projects" | "settings-shortcuts" => {
                manager.set_page(2);
                manager.set_settings_category(1);
                manager.set_settings_dirty(true);
            }
            "settings-toast" => {
                manager.set_page(2);
                manager.set_settings_category(1);
                manager.set_settings_dirty(true);
                manager.set_shortcut_recording(3);
                manager.set_toast_visible(true);
                manager.set_toast_tone(3);
                manager.set_toast_message(
                    if locale == Locale::ZhCn {
                        "快捷键 Ctrl+Alt+A 已被其他模块占用，请重新录入。"
                    } else {
                        "Shortcut Ctrl+Alt+A conflicts with another module. Press a different key."
                    }
                    .into(),
                );
            }
            "link" => manager.set_page(5),
            "memos-page" => {
                manager.set_page(8);
                let zh = locale == Locale::ZhCn;
                let ms = manager.global::<MemoState>();
                ms.set_total_count(12);
                ms.set_trash_count(2);
                ms.set_panel_list_width(280.0);
                ms.set_selected_index(0);
                ms.set_selected_id("m1".into());
                ms.set_preview_title(
                    if zh {
                        "Rust 发布构建命令"
                    } else {
                        "Rust release build command"
                    }
                    .into(),
                );
                ms.set_preview_kind(1);
                ms.set_preview_language("bash".into());
                ms.set_preview_pinned(true);
                ms.set_preview_tags("#rust #build".into());
                ms.set_sync_configured(true);
                ms.set_sync_status_text(if zh { "已同步" } else { "Up to date" }.into());
                ms.set_rows(model(vec![MemoListRow {
                    id: "m1".into(),
                    title: if zh {
                        "Rust 发布构建命令"
                    } else {
                        "Rust release build command"
                    }
                    .into(),
                    snippet: "cargo build --locked --release".into(),
                    tags_text: "#rust".into(),
                    kind: 1,
                    language: "bash".into(),
                    pinned: true,
                    sensitive: false,
                    trashed: false,
                    shortcut_hint: "Alt+1".into(),
                    has_thumbnail: false,
                    thumbnail: slint::Image::default(),
                    ..Default::default()
                }]));
                ms.set_preview_code_lines(model(vec![
                    CodeLine {
                        index: 0,
                        empty: false,
                        tokens: model(vec![CodeToken {
                            text: "# Build optimized release binaries".into(),
                            kind: 5,
                        }]),
                    },
                    CodeLine {
                        index: 1,
                        empty: false,
                        tokens: model(vec![
                            CodeToken {
                                text: "cargo ".into(),
                                kind: 1,
                            },
                            CodeToken {
                                text: "build ".into(),
                                kind: 0,
                            },
                            CodeToken {
                                text: "--locked --release".into(),
                                kind: 6,
                            },
                        ]),
                    },
                ]));
            }
            "devtools-page" => manager.set_page(9),
            "devtools-shortcuts" => {
                manager.set_page(9);
                manager.invoke_focus_settings_problem(13);
            }
            "settings-emoji" | "emoji-page" => {
                manager.set_page(7);
                if scene == "settings-emoji" {
                    manager.invoke_focus_settings_problem(9);
                }
                manager.set_emoji_semantic_models(ModelRc::new(VecModel::from(vec![
                    EmojiSemanticModelRow {
                        id: "arctic-embed-m-v2".into(),
                        name: if locale == Locale::ZhCn {
                            "Arctic Embed M v2.0（推荐）"
                        } else {
                            "Arctic Embed M v2.0 (Recommended)"
                        }
                        .into(),
                        summary: if locale == Locale::ZhCn {
                            "中英文精度与响应速度均衡（约 87 ms/次，Apache-2.0）。"
                        } else {
                            "Balanced Chinese/English accuracy and speed (~87 ms/query, Apache-2.0)."
                        }
                        .into(),
                        status: if locale == Locale::ZhCn {
                            "已安装并完成本地索引（318.7 MB），自然语言搜索完全离线运行。"
                        } else {
                            "Installed and indexed locally (318.7 MB). Natural-language search runs completely offline."
                        }
                        .into(),
                        action_label: if locale == Locale::ZhCn {
                            "下载（312.8 MB）"
                        } else {
                            "Download (312.8 MB)"
                        }
                        .into(),
                        selected: true,
                        installed: true,
                        downloading: false,
                        percent: 0,
                    },
                    EmojiSemanticModelRow {
                        id: "bge-m3".into(),
                        name: if locale == Locale::ZhCn {
                            "BGE-M3（最高精度）"
                        } else {
                            "BGE-M3 (Highest precision)"
                        }
                        .into(),
                        summary: if locale == Locale::ZhCn {
                            "中文口语、成语与隐晦意图理解最强（约 156 ms/次，MIT）。"
                        } else {
                            "Best understanding of Chinese idioms, slang, and subtle intent (~156 ms/query, MIT)."
                        }
                        .into(),
                        status: if locale == Locale::ZhCn {
                            "尚未下载（约 558.4 MB），下载一次即可离线按情绪或自然语言搜索。"
                        } else {
                            "Not downloaded (~558.4 MB). Download once to search by mood or natural language offline."
                        }
                        .into(),
                        action_label: if locale == Locale::ZhCn {
                            "下载（558.4 MB）"
                        } else {
                            "Download (558.4 MB)"
                        }
                        .into(),
                        selected: false,
                        installed: false,
                        downloading: false,
                        percent: 0,
                    },
                    EmojiSemanticModelRow {
                        id: "multilingual-e5-small".into(),
                        name: if locale == Locale::ZhCn {
                            "Multilingual E5 Small（轻量极速）"
                        } else {
                            "Multilingual E5 Small (Lightweight)"
                        }
                        .into(),
                        summary: if locale == Locale::ZhCn {
                            "体积最小、低配 CPU 推理最快（约 25 ms/次，MIT）。"
                        } else {
                            "Smallest footprint and fastest CPU inference (~25 ms/query, MIT)."
                        }
                        .into(),
                        status: if locale == Locale::ZhCn {
                            "尚未下载（约 128.9 MB），下载一次即可离线按情绪或自然语言搜索。"
                        } else {
                            "Not downloaded (~128.9 MB). Download once to search by mood or natural language offline."
                        }
                        .into(),
                        action_label: if locale == Locale::ZhCn {
                            "下载（128.9 MB）"
                        } else {
                            "Download (128.9 MB)"
                        }
                        .into(),
                        selected: false,
                        installed: false,
                        downloading: false,
                        percent: 0,
                    },
                ])));
                manager.set_emoji_history_summary(
                    if locale == Locale::ZhCn {
                        "历史记录 12 项 · 收藏置顶 3 项（保存于 emoji/state.json）"
                    } else {
                        "12 used in history · 3 pinned favorites (stored in emoji/state.json)"
                    }
                    .into(),
                );
                manager.set_emoji_custom_aliases(ModelRc::new(VecModel::from(vec![
                    EmojiCustomAliasRow {
                        id: "1f680".into(),
                        glyph: "🚀".into(),
                        name: if locale == Locale::ZhCn {
                            "火箭"
                        } else {
                            "rocket"
                        }
                        .into(),
                        aliases: "上线, ship it".into(),
                    },
                ])));
            }
            "status" => manager.set_page(3),
            "skills"
            | "skills-discover"
            | "skills-local"
            | "skills-repositories"
            | "skills-details"
            | "skills-problem"
            | "skills-linked"
            | "skills-import"
            | "skills-selected"
            | "skills-activity" => {
                manager.set_page(4);
                let view = match scene {
                    "skills-discover" => 1,
                    "skills-local" | "skills-import" => 2,
                    "skills-repositories" => 3,
                    _ => 0,
                };
                configure_skills(&manager, locale, view, scene);
            }
            "import" => {
                manager.set_page(2);
                manager.set_import_visible(true);
                manager.set_import_summary(
                    "Example configuration\n\nWezTerm · F3 · top half\nVS Code · F4\nChrome · F5"
                        .into(),
                );
            }
            "confirm" => {
                manager.set_page(1);
                manager.set_confirm_visible(true);
                manager.set_confirm_title("Example: delete this application configuration?".into());
                manager.set_confirm_message(
                    "WezTerm remains installed. Only its toolbox configuration is removed.".into(),
                );
                manager.set_confirm_accept_label(
                    messages::action_delete_profile().render(locale).into(),
                );
                manager.set_confirm_cancel_label(messages::action_cancel().render(locale).into());
                manager.set_confirm_destructive(true);
            }
            _ => return Err(format!("unknown scene: {scene}").into()),
        }
        manager.show()?;
    }
    adapter
        .window
        .dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
    let physical = PhysicalSize::new(
        (width as f32 * scale).round() as u32,
        (height as f32 * scale).round() as u32,
    );
    adapter.window.set_size(physical);
    let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(physical.width, physical.height);
    if matches!(
        scene,
        "launcher"
            | "launcher-details"
            | "emoji"
            | "emoji-popover"
            | "memo-panel"
            | "ocr-popup"
            | "screenshot-overlay"
            | "pin-menu"
    ) {
        // Fill a subtle desktop wallpaper backdrop behind transparent floating windows so
        // rounded corners, drop shadows, and overlay veils render clearly in preview PNGs.
        let bg = if scene == "screenshot-overlay" {
            Rgb8Pixel::new(42, 52, 72)
        } else if theme == slint::language::ColorScheme::Dark {
            Rgb8Pixel::new(28, 34, 48)
        } else {
            Rgb8Pixel::new(212, 220, 232)
        };
        pixels.make_mut_slice().fill(bg);
    }
    render_frame(&adapter, &mut pixels);
    if scene == "quake" {
        adapter.window.dispatch_event(WindowEvent::PointerScrolled {
            position: slint::LogicalPosition::new(width as f32 - 43.0, height as f32 / 2.0),
            delta_x: 0.0,
            delta_y: -260.0,
        });
        render_frame(&adapter, &mut pixels);
    } else if scene == "apps-advanced" {
        manager.invoke_focus_profile_problem(4);
        render_frame(&adapter, &mut pixels);
    } else if scene == "screenshot-overlay" {
        // Dispatch a real PointerMoved event over the OCR toolbar icon to prove the
        // zero-latency in-canvas tooltip triggers and centers automatically at runtime!
        adapter.window.dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(595.0, 456.0),
        });
        render_frame(&adapter, &mut pixels);
        if let Some(sw) = &screenshot_win
            && sw.get_hover_tip().is_empty()
        {
            return Err("screenshot toolbar hover tooltip did not activate on PointerMoved".into());
        }
    }
    let verified = if let Some(points) = args.get(10).filter(|points| !points.is_empty()) {
        probe_controls(
            &manager,
            &adapter,
            &mut pixels,
            scene,
            &serde_json::from_str(points)?,
        )?
    } else {
        Vec::new()
    };
    let actual = adapter.window.size();
    if actual != physical {
        return Err(
            format!("window size {actual:?} does not match requested buffer {physical:?}").into(),
        );
    }
    let constraints = adapter
        .constraints
        .get()
        .ok_or("window did not report layout constraints")?;
    let logical = actual.to_logical(adapter.window.scale_factor());
    let within_bounds = constraints
        .min
        .is_none_or(|min| logical.width >= min.width && logical.height >= min.height)
        && constraints
            .max
            .is_none_or(|max| logical.width <= max.width && logical.height <= max.height);
    if !within_bounds && args.get(9).is_none_or(|allow| allow != "true") {
        return Err(format!("requested {logical:?} is outside Slint layout constraints {constraints:?}; use --allow-unsupported-size only for an explicit comparison").into());
    }
    let mut file = BufWriter::new(File::create(output)?);
    writeln!(file, "P6\n{} {}\n255", physical.width, physical.height)?;
    file.write_all(pixels.as_bytes())?;
    file.flush()?;
    println!(
        "{}",
        serde_json::json!({
            "window_logical_size": [logical.width, logical.height],
            "window_physical_size": [actual.width, actual.height],
            "layout_minimum": constraints.min.map(|size| [size.width, size.height]),
            "layout_maximum": constraints.max.map(|size| [size.width, size.height]),
            "layout_preferred": [constraints.preferred.width, constraints.preferred.height],
            "within_layout_bounds": within_bounds,
            "controls_verified": verified,
        })
    );
    Ok(())
}
