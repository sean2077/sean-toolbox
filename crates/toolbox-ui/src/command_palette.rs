//! In-window Ctrl+K Command Palette catalog, bilingual/pinyin fuzzy search, and dispatch.

use crate::{CommandPaletteRow, Controller};
use slint::{ModelRc, VecModel};
use std::rc::Rc;
use toolbox_core::UiPage;
use toolbox_devtools::{TOOL_CATALOG, ToolId, pinyin_keys};
use toolbox_i18n::Locale;

#[derive(Clone)]
struct CommandSpec {
    id: String,
    title_en: String,
    title_zh: String,
    subtitle_en: String,
    subtitle_zh: String,
    group_en: String,
    group_zh: String,
    shortcut: String,
    keywords: Vec<String>,
    icon_kind: i32,
}

fn build_catalog(cmd_key: &str) -> Vec<CommandSpec> {
    let mut list = vec![
        CommandSpec {
            id: "page:overview".into(),
            title_en: "Overview".into(),
            title_zh: "总览".into(),
            subtitle_en: "Quick launch, live status, and shortcuts".into(),
            subtitle_zh: "快捷启动、运行状态与快捷键总览".into(),
            group_en: "Page".into(),
            group_zh: "页面".into(),
            shortcut: format!("{cmd_key}1"),
            keywords: vec!["home", "dashboard", "overview", "首页", "总览", "主页"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 0,
        },
        CommandSpec {
            id: "page:projects".into(),
            title_en: "Recent projects".into(),
            title_zh: "最近项目".into(),
            subtitle_en: "Open recent VS Code folders and workspaces".into(),
            subtitle_zh: "打开最近的 VS Code 项目与工作区".into(),
            group_en: "Page".into(),
            group_zh: "页面".into(),
            shortcut: format!("{cmd_key}2"),
            keywords: vec!["vscode", "code", "project", "recent", "项目", "工作区"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 1,
        },
        CommandSpec {
            id: "page:windows".into(),
            title_en: "Window switcher".into(),
            title_zh: "窗口切换".into(),
            subtitle_en: "Manage app shortcuts and Quake docking".into(),
            subtitle_zh: "管理应用快捷键与 Quake 停靠".into(),
            group_en: "Page".into(),
            group_zh: "页面".into(),
            shortcut: format!("{cmd_key}3"),
            keywords: vec!["app", "quake", "window", "switcher", "窗口", "应用", "停靠"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 2,
        },
        CommandSpec {
            id: "page:memos".into(),
            title_en: "Memo quick-paste".into(),
            title_zh: "备忘快贴".into(),
            subtitle_en: "Manage snippets, images, tags, and Git sync".into(),
            subtitle_zh: "管理常用文本、代码片段、图片与同步".into(),
            group_en: "Page".into(),
            group_zh: "页面".into(),
            shortcut: format!("{cmd_key}4"),
            keywords: vec!["memo", "snippet", "paste", "备忘", "快贴", "片段"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 3,
        },
        CommandSpec {
            id: "page:emoji".into(),
            title_en: "Emoji".into(),
            title_zh: "Emoji 检索".into(),
            subtitle_en: "Smart emoji picker, semantic model & aliases".into(),
            subtitle_zh: "智能表情检索、语义模型与自定义别名".into(),
            group_en: "Page".into(),
            group_zh: "页面".into(),
            shortcut: format!("{cmd_key}5"),
            keywords: vec!["emoji", "sticker", "表情", "颜文字", "语义"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 4,
        },
        CommandSpec {
            id: "page:screenshot".into(),
            title_en: "Screenshot & OCR".into(),
            title_zh: "截图与 OCR".into(),
            subtitle_en: "Capture preferences and offline OCR models".into(),
            subtitle_zh: "截图偏好、保存格式与离线 OCR 模型".into(),
            group_en: "Page".into(),
            group_zh: "页面".into(),
            shortcut: format!("{cmd_key}6"),
            keywords: vec![
                "screenshot",
                "capture",
                "ocr",
                "pin",
                "截图",
                "贴图",
                "识别",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            icon_kind: 5,
        },
        CommandSpec {
            id: "page:devtools".into(),
            title_en: "DevTools".into(),
            title_zh: "开发工具箱".into(),
            subtitle_en: "13 offline developer utilities".into(),
            subtitle_zh: "13 项离线开发者高频工具".into(),
            group_en: "Page".into(),
            group_zh: "页面".into(),
            shortcut: format!("{cmd_key}7"),
            keywords: vec!["devtools", "developer", "tools", "开发", "工具箱"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 6,
        },
        CommandSpec {
            id: "page:skills".into(),
            title_en: "Skills".into(),
            title_zh: "技能管理".into(),
            subtitle_en: "Install and deploy skills across coding agents".into(),
            subtitle_zh: "跨 Agent 安装、更新与部署 Skills".into(),
            group_en: "Page".into(),
            group_zh: "页面".into(),
            shortcut: format!("{cmd_key}8"),
            keywords: vec!["skill", "agent", "claude", "codex", "gemini", "技能"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 7,
        },
        CommandSpec {
            id: "page:link".into(),
            title_en: "Cross-machine link".into(),
            title_zh: "跨机协同".into(),
            subtitle_en: "KVM input sharing, 2D topology & clipboard sync".into(),
            subtitle_zh: "跨机鼠键共享、5×5 拓扑与剪贴板同步".into(),
            group_en: "Page".into(),
            group_zh: "页面".into(),
            shortcut: format!("{cmd_key}9"),
            keywords: vec![
                "link",
                "kvm",
                "clipboard",
                "topology",
                "协同",
                "剪贴板",
                "鼠键",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            icon_kind: 8,
        },
        CommandSpec {
            id: "page:settings".into(),
            title_en: "Settings · Appearance".into(),
            title_zh: "设置 · 通用与外观".into(),
            subtitle_en: "Theme, accent color, density, language & startup".into(),
            subtitle_zh: "深浅主题、强调色、界面密度、语言与启动".into(),
            group_en: "Settings".into(),
            group_zh: "设置".into(),
            shortcut: format!("{cmd_key},"),
            keywords: vec![
                "settings", "theme", "accent", "density", "language", "设置", "外观", "主题",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            icon_kind: 9,
        },
        CommandSpec {
            id: "page:settings_shortcuts".into(),
            title_en: "Settings · Global Shortcuts".into(),
            title_zh: "设置 · 全局快捷键总表".into(),
            subtitle_en: "Edit all module hotkeys and resolve conflicts".into(),
            subtitle_zh: "统一管理全部模块热键与冲突校验".into(),
            group_en: "Settings".into(),
            group_zh: "设置".into(),
            shortcut: String::new(),
            keywords: vec!["shortcut", "hotkey", "keybind", "快捷键", "热键", "冲突"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 9,
        },
        CommandSpec {
            id: "page:settings_backup".into(),
            title_en: "Settings · Config & Backup".into(),
            title_zh: "设置 · 配置导入与导出".into(),
            subtitle_en: "Import INI/JSON, export backup, or reload config".into(),
            subtitle_zh: "导入配置、导出 JSON 备份或重新加载".into(),
            group_en: "Settings".into(),
            group_zh: "设置".into(),
            shortcut: String::new(),
            keywords: vec![
                "import", "export", "backup", "json", "ini", "导入", "导出", "备份",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            icon_kind: 9,
        },
        CommandSpec {
            id: "page:status".into(),
            title_en: "Status & about".into(),
            title_zh: "运行状态与关于".into(),
            subtitle_en: "Device capabilities, backend health & diagnostics".into(),
            subtitle_zh: "查看设备能力、后端状态与技术诊断".into(),
            group_en: "Page".into(),
            group_zh: "页面".into(),
            shortcut: format!("{cmd_key}0"),
            keywords: vec!["status", "diagnostics", "about", "状态", "诊断", "关于"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 10,
        },
        // Instant actions
        CommandSpec {
            id: "action:screenshot".into(),
            title_en: "Capture screenshot now".into(),
            title_zh: "立即截图".into(),
            subtitle_en: "Start live-desktop capture overlay".into(),
            subtitle_zh: "唤起实时透明截图与标注覆盖层".into(),
            group_en: "Action".into(),
            group_zh: "动作".into(),
            shortcut: String::new(),
            keywords: vec!["capture", "snip", "screenshot", "ocr", "截图", "抓图"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 5,
        },
        CommandSpec {
            id: "action:emoji".into(),
            title_en: "Open Emoji picker".into(),
            title_zh: "打开 Emoji 浮窗".into(),
            subtitle_en: "Launch floating smart emoji search".into(),
            subtitle_zh: "打开独立 Emoji 检索浮窗".into(),
            group_en: "Action".into(),
            group_zh: "动作".into(),
            shortcut: String::new(),
            keywords: vec!["emoji", "picker", "表情", "浮窗"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 4,
        },
        CommandSpec {
            id: "action:memo_panel".into(),
            title_en: "Open Memo quick-paste panel".into(),
            title_zh: "打开备忘快贴浮窗".into(),
            subtitle_en: "Launch floating memo search and quick-paste".into(),
            subtitle_zh: "打开独立置顶备忘快贴面板".into(),
            group_en: "Action".into(),
            group_zh: "动作".into(),
            shortcut: String::new(),
            keywords: vec!["memo", "paste", "snippet", "备忘", "快贴", "浮窗"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 3,
        },
        CommandSpec {
            id: "action:devtools".into(),
            title_en: "Open DevTools window".into(),
            title_zh: "打开开发工具箱窗口".into(),
            subtitle_en: "Open independent resizable DevTools window".into(),
            subtitle_zh: "启动可调整大小的独立 DevTools 窗口".into(),
            group_en: "Action".into(),
            group_zh: "动作".into(),
            shortcut: String::new(),
            keywords: vec!["devtools", "window", "开发工具箱", "窗口"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 6,
        },
        CommandSpec {
            id: "action:theme_dark".into(),
            title_en: "Switch to Dark theme".into(),
            title_zh: "切换为深色主题".into(),
            subtitle_en: "Apply Obsidian Dark across all windows".into(),
            subtitle_zh: "全局应用深炭暗色主题并自动保存".into(),
            group_en: "Appearance".into(),
            group_zh: "外观".into(),
            shortcut: String::new(),
            keywords: vec!["theme", "dark", "night", "深色", "暗色", "夜间", "主题"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 11,
        },
        CommandSpec {
            id: "action:theme_light".into(),
            title_en: "Switch to Light theme".into(),
            title_zh: "切换为浅色主题".into(),
            subtitle_en: "Apply Alabaster Light across all windows".into(),
            subtitle_zh: "全局应用霜白浅色主题并自动保存".into(),
            group_en: "Appearance".into(),
            group_zh: "外观".into(),
            shortcut: String::new(),
            keywords: vec!["theme", "light", "day", "浅色", "亮色", "白天", "主题"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 11,
        },
        CommandSpec {
            id: "action:toggle_density".into(),
            title_en: "Toggle interface density (Comfortable / Compact)".into(),
            title_zh: "切换界面密度（舒适 / 紧凑）".into(),
            subtitle_en: "Switch between Comfortable and Compact rhythm".into(),
            subtitle_zh: "在舒适与紧凑模式之间一键切换".into(),
            group_en: "Appearance".into(),
            group_zh: "外观".into(),
            shortcut: String::new(),
            keywords: vec!["density", "compact", "comfortable", "密度", "紧凑", "舒适"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 11,
        },
        CommandSpec {
            id: "action:toggle_link_suspend".into(),
            title_en: "Pause / Resume Cross-machine Link".into(),
            title_zh: "暂停 / 恢复跨机协同".into(),
            subtitle_en: "Toggle manual pause for KVM and clipboard sync".into(),
            subtitle_zh: "一键切换跨机鼠键与剪贴板协同暂停状态".into(),
            group_en: "Action".into(),
            group_zh: "动作".into(),
            shortcut: String::new(),
            keywords: vec!["link", "pause", "resume", "kvm", "暂停", "恢复", "协同"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 8,
        },
        CommandSpec {
            id: "action:refresh_projects".into(),
            title_en: "Refresh recent projects".into(),
            title_zh: "刷新最近项目".into(),
            subtitle_en: "Re-scan VS Code history immediately".into(),
            subtitle_zh: "立即重新扫描本地 VS Code 历史记录".into(),
            group_en: "Action".into(),
            group_zh: "动作".into(),
            shortcut: String::new(),
            keywords: vec!["refresh", "projects", "vscode", "刷新", "项目"]
                .into_iter()
                .map(String::from)
                .collect(),
            icon_kind: 1,
        },
    ];

    for spec in TOOL_CATALOG {
        list.push(CommandSpec {
            id: format!("devtools:{}", spec.id.as_str()),
            title_en: format!("DevTools · {}", spec.name_en),
            title_zh: format!("开发工具 · {}", spec.name_zh),
            subtitle_en: spec.subtitle_en.into(),
            subtitle_zh: spec.subtitle_zh.into(),
            group_en: "DevTools".into(),
            group_zh: "开发工具".into(),
            shortcut: String::new(),
            keywords: spec.keywords.iter().map(|k| (*k).to_owned()).collect(),
            icon_kind: 6,
        });
    }
    list
}

fn score_command(spec: &CommandSpec, query: &str) -> Option<u32> {
    let trimmed = query.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return Some(1);
    }
    let title_en = spec.title_en.to_ascii_lowercase();
    let title_zh = spec.title_zh.to_ascii_lowercase();
    let sub_en = spec.subtitle_en.to_ascii_lowercase();
    let sub_zh = spec.subtitle_zh.to_ascii_lowercase();
    let (py_full, py_init) = pinyin_keys(&spec.title_zh);
    let (sub_py_full, sub_py_init) = pinyin_keys(&spec.subtitle_zh);
    let mut total = 0u32;
    for term in trimmed.split_whitespace() {
        let mut s = 0u32;
        if title_en == term || title_zh == term {
            s = 120;
        } else if title_en.starts_with(term) || title_zh.starts_with(term) {
            s = 90;
        } else if title_en.contains(term) || title_zh.contains(term) {
            s = 70;
        } else if py_init.contains(term) || py_full.contains(term) {
            s = 60;
        } else if spec
            .keywords
            .iter()
            .any(|k| k.to_ascii_lowercase().contains(term))
        {
            s = 50;
        } else if sub_en.contains(term)
            || sub_zh.contains(term)
            || sub_py_init.contains(term)
            || sub_py_full.contains(term)
        {
            s = 30;
        }
        if s == 0 {
            return None;
        }
        total += s;
    }
    Some(total)
}

pub(crate) fn filter_commands(
    query: &str,
    locale: Locale,
    cmd_key: &str,
) -> Vec<CommandPaletteRow> {
    let zh = locale == Locale::ZhCn;
    let catalog = build_catalog(cmd_key);
    let mut scored: Vec<(u32, usize, CommandSpec)> = catalog
        .into_iter()
        .enumerate()
        .filter_map(|(idx, spec)| score_command(&spec, query).map(|score| (score, idx, spec)))
        .collect();
    if !query.trim().is_empty() {
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    }
    scored
        .into_iter()
        .map(|(_, _, spec)| CommandPaletteRow {
            id: spec.id.into(),
            title: if zh { spec.title_zh } else { spec.title_en }.into(),
            subtitle: if zh {
                spec.subtitle_zh
            } else {
                spec.subtitle_en
            }
            .into(),
            group: if zh { spec.group_zh } else { spec.group_en }.into(),
            shortcut: spec.shortcut.into(),
            icon_kind: spec.icon_kind,
        })
        .collect()
}

impl Controller {
    pub(crate) fn open_command_palette(&self) {
        let ui = self.ui();
        if ui.get_confirm_visible() || ui.get_import_visible() || ui.get_dialog_busy() {
            return;
        }
        self.end_shortcut_capture();
        ui.set_palette_query("".into());
        self.update_palette_results("");
        ui.set_palette_visible(true);
        ui.invoke_focus_palette();
    }

    pub(crate) fn close_command_palette(&self) {
        let ui = self.ui();
        if ui.get_palette_visible() {
            ui.set_palette_visible(false);
            ui.invoke_focus_page();
        }
    }

    pub(crate) fn update_palette_results(&self, query: &str) {
        let ui = self.ui();
        let cmd_key = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl+"
        };
        let rows = filter_commands(query, self.locale(), cmd_key);
        let selected = if rows.is_empty() { -1 } else { 0 };
        ui.set_palette_items(ModelRc::from(Rc::new(VecModel::from(rows))));
        ui.set_palette_selected(selected);
        ui.invoke_reveal_palette_selection();
    }

    pub(crate) fn move_palette_selection(&self, delta: i32) {
        let ui = self.ui();
        let count = slint::Model::row_count(&ui.get_palette_items()) as i32;
        if count <= 0 {
            ui.set_palette_selected(-1);
            return;
        }
        let current = ui.get_palette_selected().max(0);
        let next = (current + delta).rem_euclid(count);
        ui.set_palette_selected(next);
        ui.invoke_reveal_palette_selection();
    }

    pub(crate) fn run_palette_command(&self, id: &str) {
        let ui = self.ui();
        ui.set_palette_visible(false);
        if let Some(tool_id) = id.strip_prefix("devtools:") {
            if let Some(tool) = ToolId::parse(tool_id)
                && let Err(err) = self.show_devtools_tool(tool, false)
            {
                self.error(err);
            }
            return;
        }
        match id {
            "page:overview" => self.navigate(crate::model::page_index(UiPage::Overview)),
            "page:projects" => self.navigate(crate::model::page_index(UiPage::Projects)),
            "page:windows" => self.navigate(crate::model::page_index(UiPage::Windows)),
            "page:memos" => self.navigate(crate::model::page_index(UiPage::MemosManager)),
            "page:emoji" => self.navigate(crate::model::page_index(UiPage::Emoji)),
            "page:screenshot" => self.navigate(crate::model::page_index(UiPage::Screenshot)),
            "page:devtools" => self.navigate(crate::model::page_index(UiPage::DevTools)),
            "page:skills" => self.navigate(crate::model::page_index(UiPage::Skills)),
            "page:link" => self.navigate(crate::model::page_index(UiPage::Link)),
            "page:settings" => {
                ui.set_settings_category(0);
                self.navigate(crate::model::page_index(UiPage::Settings));
            }
            "page:settings_shortcuts" => {
                ui.set_settings_category(1);
                self.navigate(crate::model::page_index(UiPage::Settings));
            }
            "page:settings_backup" => {
                ui.set_settings_category(2);
                self.navigate(crate::model::page_index(UiPage::Settings));
            }
            "page:status" => self.navigate(crate::model::page_index(UiPage::Diagnostics)),
            "action:screenshot" => {
                if let Err(err) = self.start_screenshot(true) {
                    self.error(err);
                }
            }
            "action:emoji" => {
                if let Err(err) = self.show_emoji() {
                    self.error(err);
                }
            }
            "action:memo_panel" => {
                if let Err(err) = self.show_memo_panel() {
                    self.error(err);
                }
            }
            "action:devtools" => {
                if let Err(err) = self.show_devtools() {
                    self.error(err);
                }
            }
            "action:theme_dark" => {
                ui.set_setting_theme(2);
                self.instant_setting_changed();
            }
            "action:theme_light" => {
                ui.set_setting_theme(1);
                self.instant_setting_changed();
            }
            "action:toggle_density" => {
                let next = if ui.get_setting_density() == 0 { 1 } else { 0 };
                ui.set_setting_density(next);
                self.instant_setting_changed();
            }
            "action:toggle_link_suspend" => {
                let paused = ui.get_link_suspended();
                self.set_link_suspended(!paused);
            }
            "action:refresh_projects" => {
                self.navigate(crate::model::page_index(UiPage::Projects));
                self.refresh_projects();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_palette_matches_english_chinese_and_pinyin() {
        let all = filter_commands("", Locale::ZhCn, "Ctrl+");
        assert!(all.len() >= 30);

        let jwt = filter_commands("jwt", Locale::En, "Ctrl+");
        assert_eq!(jwt[0].id.as_str(), "devtools:jwt");

        let jt = filter_commands("jt", Locale::ZhCn, "Ctrl+");
        assert!(jt.iter().any(|row| row.id.as_str() == "page:screenshot"));

        let kjj = filter_commands("kuaijiejian", Locale::ZhCn, "Ctrl+");
        assert!(
            kjj.iter()
                .any(|row| row.id.as_str() == "page:settings_shortcuts")
        );

        let dark = filter_commands("深色", Locale::ZhCn, "Ctrl+");
        assert_eq!(dark[0].id.as_str(), "action:theme_dark");
    }
}
