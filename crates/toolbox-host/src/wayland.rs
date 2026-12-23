//! KWin-backed shortcuts and window switching for a Wayland session.
//!
//! A native Wayland client cannot register global shortcuts or enumerate and
//! activate other applications' windows; only the compositor can. This module
//! renders a KWin script from the current configuration, loads it through
//! KWin's scripting D-Bus interface, and asks KGlobalAccel to replay a toggle
//! for CLI and tray requests. The script starts applications through user
//! systemd template units, so it never needs a listening host service.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use toolbox_core::{Config, HotkeySpec, Platform};
use zbus::blocking::{Connection, Proxy, connection::Builder};

const SCRIPT_NAME: &str = "sean-toolbox-wayland";
const SCRIPT: &str = include_str!("wayland/script.js");
const LAUNCH_UNIT: &str = "sean-toolbox-launch@.service";
const SHOW_UNIT: &str = "sean-toolbox-show@.service";
const KWIN_COMPONENT: &str = "kwin";
const ACTION_PREFIX: &str = "Sean Toolbox: ";
const LAUNCHER_ACTION: &str = "Sean Toolbox: launcher";
const SCREENSHOT_ACTION: &str = "Sean Toolbox: screenshot";
const EMOJI_ACTION: &str = "Sean Toolbox: emoji";
const MEMOS_ACTION: &str = "Sean Toolbox: memos";
const DEVTOOLS_ACTION: &str = "Sean Toolbox: devtools";
const DEVTOOLS_TOOL_ACTION_PREFIX: &str = "Sean Toolbox: devtools:";
const PROFILE_ACTION_PREFIX: &str = "Sean Toolbox: profile:";
const LAUNCHER_RULE_GROUP: &str = "sean-toolbox-launcher-panel";
const LAUNCHER_RULE_TITLE: &str = "Sean Toolbox · ";
const SCREENSHOT_RULE_GROUP: &str = "sean-toolbox-screenshot-overlay";
const SCREENSHOT_RULE_TITLE: &str = "Sean Toolbox · Screenshot";
const PIN_RULE_GROUP: &str = "sean-toolbox-pin";
const PIN_RULE_TITLE: &str = "Sean Toolbox · Pin";
pub const DBUS_SCREENSHOT_BUS: &str = "io.github.sean2077.SeanToolbox";
pub const DBUS_SCREENSHOT_PATH: &str = "/Screenshot";
const DBUS_TIMEOUT: Duration = Duration::from_secs(3);

/// A shortcut the KWin script owns and the binding it expects in
/// KGlobalAccel. KWin keeps the first binding registered for an action name,
/// so a changed configuration has to update KGlobalAccel explicitly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutBinding {
    pub action: String,
    pub friendly: String,
    pub keys: Vec<i32>,
    /// When true, clear an existing binding if present without warning when absent.
    pub optional: bool,
}

/// An update the host prepares before committing a configuration change.
pub struct Update {
    pub script: String,
    pub bindings: Vec<ShortcutBinding>,
}

pub struct KWinHotkeys {
    script_path: PathBuf,
    unit_dir: PathBuf,
    executable: PathBuf,
    loaded: bool,
}

fn session_bus() -> Result<Connection, String> {
    Builder::session()
        .map_err(|error| format!("Cannot connect to the session bus: {error}"))?
        .method_timeout(DBUS_TIMEOUT)
        .build()
        .map_err(|error| format!("Cannot connect to the session bus: {error}"))
}

impl KWinHotkeys {
    /// Detect a KDE Wayland session whose compositor exposes the scripting
    /// interface. Other Wayland desktops keep the previous unsupported path.
    pub fn detect(executable: &Path) -> Result<Self, String> {
        if !is_wayland() {
            return Err("Not a Wayland session".into());
        }
        if !env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .split(':')
            .any(|part| part.eq_ignore_ascii_case("KDE"))
        {
            return Err(
                "Wayland 全局快捷键需要 KDE Plasma 的 KWin 脚本后端 / The KWin backend requires KDE Plasma"
                    .into(),
            );
        }
        let connection = session_bus()?;
        let peer = Proxy::new(
            &connection,
            "org.kde.KWin",
            "/Scripting",
            "org.freedesktop.DBus.Peer",
        )
        .map_err(|error| format!("KWin scripting is not reachable: {error}"))?;
        peer.call_method("Ping", &())
            .map_err(|error| format!("KWin scripting is not reachable: {error}"))?;
        let data_dir = data_dir()?.join("sean-toolbox").join("kwin");
        fs::create_dir_all(&data_dir)
            .map_err(|error| format!("Cannot create {}: {error}", data_dir.display()))?;
        let unit_dir = config_dir()?.join("systemd").join("user");
        fs::create_dir_all(&unit_dir)
            .map_err(|error| format!("Cannot create {}: {error}", unit_dir.display()))?;
        Ok(Self {
            script_path: data_dir.join("sean-toolbox-wayland.js"),
            unit_dir,
            executable: executable.to_owned(),
            loaded: false,
        })
    }

    pub fn available(&self) -> bool {
        self.loaded
    }

    /// Write the generated script and start units, then (re)load the KWin
    /// script. Configuration changes replace the script atomically and refresh
    /// the KGlobalAccel bindings, which KWin does not update on its own.
    pub fn sync(&mut self, config: &Config) -> Vec<String> {
        let mut warnings = Vec::new();
        if let Err(error) = self.sync_launcher_rule() {
            warnings.push(format!("Wayland: {error}"));
        }
        if let Err(error) = self.write_units() {
            warnings.push(format!("Wayland: {error}"));
        }
        let script = render(config);
        let unchanged = matches!(fs::read_to_string(&self.script_path), Ok(current) if current == script)
            && self.loaded;
        if !unchanged {
            if let Err(error) = self.write_script(&script) {
                warnings.push(format!("Wayland: {error}"));
                return warnings;
            }
            if let Err(error) = self.reload() {
                warnings.push(format!("Wayland: {error}"));
            }
        }
        warnings.extend(self.sync_bindings(&desired_bindings(config)));
        warnings
    }

    pub fn sync_script(&mut self, script: &str, bindings: &[ShortcutBinding]) -> Vec<String> {
        let mut warnings = Vec::new();
        if let Err(error) = self.write_script(script) {
            warnings.push(format!("Wayland: {error}"));
            return warnings;
        }
        if let Err(error) = self.reload() {
            warnings.push(format!("Wayland: {error}"));
        }
        warnings.extend(self.sync_bindings(bindings));
        warnings
    }

    /// Plasma's task manager does not withdraw a window whose skip-taskbar
    /// flag changes after it was added, so the script alone leaves the launcher
    /// in the taskbar. Install window rules that KWin applies while creating
    /// launcher, screenshot overlay, and pin windows.
    fn sync_launcher_rule(&self) -> Result<(), String> {
        let mut any_changed = false;
        let rules_to_sync: [(&str, &[(&str, &str)]); 3] = [
            (LAUNCHER_RULE_GROUP, &launcher_rule_entries()),
            (SCREENSHOT_RULE_GROUP, &screenshot_rule_entries()),
            (PIN_RULE_GROUP, &pin_rule_entries()),
        ];
        for (group, entries) in rules_to_sync {
            let rules = query(
                "kreadconfig6",
                &[
                    "--file",
                    "kwinrulesrc",
                    "--group",
                    "General",
                    "--key",
                    "rules",
                ],
            )?;
            let count_raw = query(
                "kreadconfig6",
                &[
                    "--file",
                    "kwinrulesrc",
                    "--group",
                    "General",
                    "--key",
                    "count",
                ],
            )?;
            let existing_count = count_raw.trim().parse::<usize>().ok();
            let (merged_rules, merged_count, list_changed) =
                merge_kwin_rules(&rules, existing_count, group);

            let mut entries_changed = false;
            for (key, expected) in entries {
                let current = query_raw(
                    "kreadconfig6",
                    &["--file", "kwinrulesrc", "--group", group, "--key", key],
                )?;
                if current != *expected {
                    entries_changed = true;
                    query(
                        "kwriteconfig6",
                        &[
                            "--file",
                            "kwinrulesrc",
                            "--group",
                            group,
                            "--key",
                            key,
                            expected,
                        ],
                    )?;
                }
            }
            if list_changed {
                query(
                    "kwriteconfig6",
                    &[
                        "--file",
                        "kwinrulesrc",
                        "--group",
                        "General",
                        "--key",
                        "rules",
                        &merged_rules,
                    ],
                )?;
                query(
                    "kwriteconfig6",
                    &[
                        "--file",
                        "kwinrulesrc",
                        "--group",
                        "General",
                        "--key",
                        "count",
                        &merged_count.to_string(),
                    ],
                )?;
            }
            any_changed |= list_changed || entries_changed;
        }
        if !any_changed {
            return Ok(());
        }
        let connection = session_bus()?;
        let kwin = Proxy::new(&connection, "org.kde.KWin", "/KWin", "org.kde.KWin")
            .map_err(|error| format!("Cannot reach KWin: {error}"))?;
        kwin.call_method("reconfigure", &())
            .map_err(|error| format!("KWin.reconfigure failed: {error}"))?;
        Ok(())
    }

    /// KWin keeps the binding an action had when it was first registered, so
    /// reloading the script never applies a changed shortcut. Update
    /// KGlobalAccel directly and report when an action is missing.
    fn sync_bindings(&self, bindings: &[ShortcutBinding]) -> Vec<String> {
        match update_bindings(bindings) {
            Ok(warnings) => warnings,
            Err(error) => vec![format!("Wayland: {error}")],
        }
    }

    /// Replay a profile shortcut through KGlobalAccel. The script owns the
    /// action, so the host must not need window-enumeration privileges.
    pub fn invoke(&self, profile_id: &str) -> Result<(), String> {
        self.invoke_action(&action_title(profile_id))
    }

    pub fn invoke_screenshot(&self) -> Result<(), String> {
        self.invoke_action(SCREENSHOT_ACTION)
    }

    fn invoke_action(&self, title: &str) -> Result<(), String> {
        let connection = session_bus()?;
        let component = Proxy::new(
            &connection,
            "org.kde.kglobalaccel",
            "/component/kwin",
            "org.kde.kglobalaccel.Component",
        )
        .map_err(|error| format!("Cannot reach KGlobalAccel: {error}"))?;
        let names: Vec<String> = component
            .call("shortcutNames", &())
            .map_err(|error| format!("Cannot read KGlobalAccel shortcuts: {error}"))?;
        if !names.iter().any(|line| line.trim() == title) {
            return Err(format!("Wayland shortcut {title} is not registered"));
        }
        component
            .call_method("invokeShortcut", &(title,))
            .map_err(|error| format!("Cannot invoke Wayland shortcut {title}: {error}"))?;
        Ok(())
    }

    pub fn shutdown(&mut self) {
        if !self.loaded {
            return;
        }
        if let Ok(connection) = session_bus()
            && let Ok(scripting) = Proxy::new(
                &connection,
                "org.kde.KWin",
                "/Scripting",
                "org.kde.kwin.Scripting",
            )
        {
            let _ = scripting.call_method("unloadScript", &(SCRIPT_NAME,));
        }
        self.loaded = false;
    }

    fn write_script(&self, script: &str) -> Result<(), String> {
        let parent = self
            .script_path
            .parent()
            .ok_or("The generated script needs a parent directory")?;
        let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
        use std::io::Write;
        file.write_all(script.as_bytes())
            .and_then(|()| file.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        file.persist(&self.script_path).map_err(|error| {
            format!(
                "Cannot replace {}: {}",
                self.script_path.display(),
                error.error
            )
        })?;
        Ok(())
    }

    fn write_units(&self) -> Result<(), String> {
        let escaped_exe = systemd_escape(&self.executable)?;
        let mut changed = false;
        for (name, description, arguments) in [
            (LAUNCH_UNIT, "Sean Toolbox launch %i", "launch %i"),
            (SHOW_UNIT, "Sean Toolbox show %i", "show %i"),
        ] {
            let content = format!(
                "[Unit]\nDescription={description}\n\n[Service]\nType=oneshot\nExecStart=\"{escaped_exe}\" {arguments}\n",
            );
            let path = self.unit_dir.join(name);
            let current = fs::read_to_string(&path).ok();
            if current.as_deref() == Some(content.as_str()) {
                continue;
            }
            let mut file =
                tempfile::NamedTempFile::new_in(&self.unit_dir).map_err(|e| e.to_string())?;
            use std::io::Write;
            file.write_all(content.as_bytes())
                .and_then(|()| file.as_file().sync_all())
                .map_err(|e| e.to_string())?;
            file.persist(&path)
                .map_err(|error| format!("Cannot replace {}: {}", path.display(), error.error))?;
            changed = true;
        }
        if changed {
            let status = Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .status()
                .map_err(|e| format!("Cannot run systemctl: {e}"))?;
            if !status.success() {
                return Err("systemctl --user daemon-reload failed".into());
            }
        }
        Ok(())
    }

    fn reload(&mut self) -> Result<(), String> {
        let path = self
            .script_path
            .to_str()
            .ok_or("The script path is not valid UTF-8")?;
        let connection = session_bus()?;
        let scripting = Proxy::new(
            &connection,
            "org.kde.KWin",
            "/Scripting",
            "org.kde.kwin.Scripting",
        )
        .map_err(|error| format!("Cannot reach KWin scripting: {error}"))?;
        let _ = scripting.call_method("unloadScript", &(SCRIPT_NAME,));
        scripting
            .call_method("loadScript", &(path, SCRIPT_NAME))
            .map_err(|error| format!("KWin loadScript failed: {error}"))?;
        scripting
            .call_method("start", &())
            .map_err(|error| format!("KWin Scripting.start failed: {error}"))?;
        let loaded: bool = scripting
            .call("isScriptLoaded", &(SCRIPT_NAME,))
            .map_err(|error| format!("KWin isScriptLoaded failed: {error}"))?;
        self.loaded = loaded;
        if self.loaded {
            Ok(())
        } else {
            Err("KWin did not report the generated script as loaded".into())
        }
    }
}

/// Merge `group` into `kwinrulesrc`'s `[General] rules` and `count`, preserving
/// legacy numeric rule groups `[1]..[count]` when `rules` is absent/empty.
/// Returns `(merged_rules, merged_count, changed)`.
fn merge_kwin_rules(
    existing_rules: &str,
    existing_count: Option<usize>,
    group: &str,
) -> (String, usize, bool) {
    let mut groups: Vec<String> = existing_rules
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect();
    if groups.is_empty()
        && let Some(count) = existing_count
        && count > 0
    {
        for index in 1..=count {
            groups.push(index.to_string());
        }
    }
    let already_present = groups.iter().any(|entry| entry == group);
    if !already_present {
        groups.push(group.to_owned());
    }
    let merged_rules = groups.join(",");
    let merged_count = groups.len();
    let changed = !already_present
        || existing_rules.trim() != merged_rules
        || existing_count != Some(merged_count);
    (merged_rules, merged_count, changed)
}

pub fn is_wayland() -> bool {
    env::var("XDG_SESSION_TYPE").is_ok_and(|value| value.eq_ignore_ascii_case("wayland"))
        || env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty())
}

/// Format a shortcut using Qt's `QKeySequence::fromString` syntax (`Meta`
/// instead of `Super`, `Return`/`Esc`/`Space`/`Tab`).
pub fn qt_shortcut_string(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let Ok(spec) = HotkeySpec::parse(text) else {
        return text.to_owned();
    };
    let mut parts = Vec::new();
    if spec.ctrl {
        parts.push("Ctrl");
    }
    if spec.alt {
        parts.push("Alt");
    }
    if spec.shift {
        parts.push("Shift");
    }
    if spec.super_key {
        parts.push("Meta");
    }
    let key = match spec.key.as_str() {
        "SPACE" => "Space",
        "TAB" => "Tab",
        "ENTER" => "Return",
        "ESCAPE" => "Esc",
        other => other,
    };
    parts.push(key);
    parts.join("+")
}

/// Render the KWin script for the current configuration. Every enabled
/// profile on this platform gets an action; a profile without a shortcut is
/// registered with `none` so the CLI can still invoke its toggle.
///
/// Constants are prepended directly instead of chained string replacement so
/// user-controlled profile text cannot collide with template placeholders.
pub fn render(config: &Config) -> String {
    let profiles: Vec<serde_json::Value> = if config.windows.enabled {
        config
            .windows
            .profiles
            .iter()
            .filter(|profile| profile.enabled && profile.platform == Platform::current())
            .map(|profile| {
                serde_json::json!({
                    "id": profile.id,
                    "name": profile.name,
                    "matcher": profile.matcher,
                    "hotkey": qt_shortcut_string(&profile.hotkey),
                    "maximize": profile.maximize,
                    "cycle_continuous": profile.cycle_continuous,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let launcher_key = if config.projects.enabled && !config.projects.hotkey.is_empty() {
        Some(qt_shortcut_string(&config.projects.hotkey))
    } else {
        None
    };
    let screenshot_key = if config.screenshot.enabled {
        Some(qt_shortcut_string(&config.screenshot.hotkey))
    } else {
        None
    };
    let emoji_key = if config.emoji.enabled && !config.emoji.hotkey.is_empty() {
        Some(qt_shortcut_string(&config.emoji.hotkey))
    } else {
        None
    };
    let memos_key = if config.memos.enabled && !config.memos.hotkey.is_empty() {
        Some(qt_shortcut_string(&config.memos.hotkey))
    } else {
        None
    };
    let devtools_key = if config.devtools.enabled && !config.devtools.hotkey.is_empty() {
        Some(qt_shortcut_string(&config.devtools.hotkey))
    } else {
        None
    };
    let devtools_tools: Vec<serde_json::Value> = if config.devtools.enabled {
        config
            .devtools
            .tool_hotkeys
            .iter()
            .filter(|(_, hotkey)| !hotkey.is_empty())
            .map(|(id, hotkey)| {
                serde_json::json!({
                    "id": id,
                    "hotkey": qt_shortcut_string(hotkey),
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let launcher = serde_json::to_string(&launcher_key).unwrap_or_else(|_| "null".into());
    let screenshot = serde_json::to_string(&screenshot_key).unwrap_or_else(|_| "null".into());
    let emoji = serde_json::to_string(&emoji_key).unwrap_or_else(|_| "null".into());
    let memos = serde_json::to_string(&memos_key).unwrap_or_else(|_| "null".into());
    let devtools = serde_json::to_string(&devtools_key).unwrap_or_else(|_| "null".into());
    let devtools_tools = serde_json::to_string(&devtools_tools).unwrap_or_else(|_| "[]".into());
    let profiles = serde_json::to_string(&profiles).unwrap_or_else(|_| "[]".into());
    format!(
        "const PROFILES = {profiles};\nconst LAUNCHER = {launcher};\nconst SCREENSHOT = {screenshot};\nconst EMOJI = {emoji};\nconst MEMOS = {memos};\nconst DEVTOOLS = {devtools};\nconst DEVTOOLS_TOOLS = {devtools_tools};\n{SCRIPT}"
    )
}

fn action_title(profile_id: &str) -> String {
    format!("{PROFILE_ACTION_PREFIX}{profile_id}")
}

fn devtools_tool_action_title(tool_id: &str) -> String {
    format!("{DEVTOOLS_TOOL_ACTION_PREFIX}{tool_id}")
}

/// The bindings the generated script owns. Mirrors `render`: when projects are
/// disabled, emits an optional empty binding so any previously persisted
/// launcher shortcut is cleared in KGlobalAccel without warning if absent.
pub fn desired_bindings(config: &Config) -> Vec<ShortcutBinding> {
    let mut bindings = Vec::new();
    if config.projects.enabled && !config.projects.hotkey.is_empty() {
        if let Some(keys) = qt_keys(&config.projects.hotkey) {
            bindings.push(ShortcutBinding {
                action: LAUNCHER_ACTION.into(),
                friendly: "Sean Toolbox: recent projects".into(),
                keys,
                optional: false,
            });
        }
    } else {
        bindings.push(ShortcutBinding {
            action: LAUNCHER_ACTION.into(),
            friendly: "Sean Toolbox: recent projects".into(),
            keys: Vec::new(),
            optional: true,
        });
    }
    if config.screenshot.enabled {
        bindings.push(ShortcutBinding {
            action: SCREENSHOT_ACTION.into(),
            friendly: "Sean Toolbox: screenshot".into(),
            keys: qt_keys(&config.screenshot.hotkey).unwrap_or_default(),
            optional: false,
        });
    } else {
        bindings.push(ShortcutBinding {
            action: SCREENSHOT_ACTION.into(),
            friendly: "Sean Toolbox: screenshot".into(),
            keys: Vec::new(),
            optional: true,
        });
    }
    if config.emoji.enabled && !config.emoji.hotkey.is_empty() {
        if let Some(keys) = qt_keys(&config.emoji.hotkey) {
            bindings.push(ShortcutBinding {
                action: EMOJI_ACTION.into(),
                friendly: "Sean Toolbox: emoji".into(),
                keys,
                optional: false,
            });
        }
    } else {
        bindings.push(ShortcutBinding {
            action: EMOJI_ACTION.into(),
            friendly: "Sean Toolbox: emoji".into(),
            keys: Vec::new(),
            optional: true,
        });
    }
    if config.memos.enabled && !config.memos.hotkey.is_empty() {
        if let Some(keys) = qt_keys(&config.memos.hotkey) {
            bindings.push(ShortcutBinding {
                action: MEMOS_ACTION.into(),
                friendly: "Sean Toolbox: memos".into(),
                keys,
                optional: false,
            });
        }
    } else {
        bindings.push(ShortcutBinding {
            action: MEMOS_ACTION.into(),
            friendly: "Sean Toolbox: memos".into(),
            keys: Vec::new(),
            optional: true,
        });
    }
    if config.devtools.enabled && !config.devtools.hotkey.is_empty() {
        if let Some(keys) = qt_keys(&config.devtools.hotkey) {
            bindings.push(ShortcutBinding {
                action: DEVTOOLS_ACTION.into(),
                friendly: "Sean Toolbox: devtools".into(),
                keys,
                optional: false,
            });
        }
    } else {
        bindings.push(ShortcutBinding {
            action: DEVTOOLS_ACTION.into(),
            friendly: "Sean Toolbox: devtools".into(),
            keys: Vec::new(),
            optional: true,
        });
    }
    if config.devtools.enabled {
        for (tool_id, hotkey) in &config.devtools.tool_hotkeys {
            if hotkey.is_empty() {
                continue;
            }
            if let Some(keys) = qt_keys(hotkey) {
                bindings.push(ShortcutBinding {
                    action: devtools_tool_action_title(tool_id),
                    friendly: format!("Sean Toolbox: DevTools ({tool_id})"),
                    keys,
                    optional: false,
                });
            }
        }
    }
    if config.windows.enabled {
        for profile in &config.windows.profiles {
            if !profile.enabled || profile.platform != Platform::current() {
                continue;
            }
            bindings.push(ShortcutBinding {
                action: action_title(&profile.id),
                friendly: format!("Sean Toolbox: {}", profile.name),
                keys: qt_keys(&profile.hotkey).unwrap_or_default(),
                optional: false,
            });
        }
    }
    bindings
}

/// Render a shortcut as a KGlobalAccel/Qt key sequence value. The KWin script
/// passes the same text to `registerShortcut`, but KWin only applies it when
/// the action is first created.
fn qt_keys(text: &str) -> Option<Vec<i32>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    let key = HotkeySpec::parse(text).ok()?;
    let code = match key.key.as_str() {
        "SPACE" => 0x20,
        "ESCAPE" => 0x0100_0000,
        "TAB" => 0x0100_0001,
        "ENTER" => 0x0100_0004,
        name if name.len() == 1 => i32::from(name.as_bytes()[0]),
        name => {
            let number: i32 = name.strip_prefix('F')?.parse().ok()?;
            if !(1..=24).contains(&number) {
                return None;
            }
            0x0100_0030 + number - 1
        }
    };
    let mut modifiers = 0;
    if key.shift {
        modifiers |= 0x0200_0000;
    }
    if key.ctrl {
        modifiers |= 0x0400_0000;
    }
    if key.alt {
        modifiers |= 0x0800_0000;
    }
    if key.super_key {
        modifiers |= 0x1000_0000;
    }
    Some(vec![code | modifiers])
}

type ShortcutInfo = (
    String,
    String,
    String,
    String,
    String,
    String,
    Vec<i32>,
    Vec<i32>,
);

fn shortcut_infos(connection: &Connection) -> Result<Vec<ShortcutInfo>, String> {
    let proxy = Proxy::new(
        connection,
        "org.kde.kglobalaccel",
        "/component/kwin",
        "org.kde.kglobalaccel.Component",
    )
    .map_err(|error| format!("Cannot reach KGlobalAccel: {error}"))?;
    proxy
        .call::<_, _, Vec<ShortcutInfo>>("allShortcutInfos", &())
        .map_err(|error| format!("Cannot read KGlobalAccel shortcuts: {error}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ShortcutUpdate {
    action: String,
    action_id: Vec<String>,
    keys: Vec<i32>,
}

fn has_bound_key(keys: &[i32]) -> bool {
    keys.iter().any(|&key| key != 0)
}

fn is_orphaned_action(info: &ShortcutInfo, bindings: &[ShortcutBinding]) -> bool {
    info.2 == KWIN_COMPONENT
        && info.0.starts_with(ACTION_PREFIX)
        && !bindings.iter().any(|binding| binding.action == info.0)
}

fn plan_orphaned_actions(bindings: &[ShortcutBinding], infos: &[ShortcutInfo]) -> Vec<String> {
    infos
        .iter()
        .filter(|info| is_orphaned_action(info, bindings))
        .map(|info| info.0.clone())
        .collect()
}

fn plan_shortcut_updates(
    bindings: &[ShortcutBinding],
    infos: &[ShortcutInfo],
) -> (Vec<ShortcutUpdate>, Vec<String>) {
    let mut updates = Vec::new();
    let mut warnings = Vec::new();
    for binding in bindings {
        let Some(info) = infos
            .iter()
            .find(|info| info.2 == KWIN_COMPONENT && info.0 == binding.action)
        else {
            if !binding.optional {
                warnings.push(format!(
                    "Wayland: shortcut {} is not registered",
                    binding.action
                ));
            }
            continue;
        };
        if info.6 == binding.keys {
            continue;
        }
        updates.push(ShortcutUpdate {
            action: binding.action.clone(),
            action_id: vec![
                info.2.clone(),
                info.0.clone(),
                info.3.clone(),
                info.1.clone(),
            ],
            keys: binding.keys.clone(),
        });
    }
    // KGlobalAccel persists shortcuts registered by earlier script loads,
    // including legacy pre-`profile:` action names (e.g. `Sean Toolbox: vscode`,
    // `Sean Toolbox: projects`). Clear any stale Sean Toolbox shortcut that is
    // no longer active so it releases its keys before active actions claim them.
    for info in infos {
        if is_orphaned_action(info, bindings) && has_bound_key(&info.6) {
            updates.push(ShortcutUpdate {
                action: info.0.clone(),
                action_id: vec![
                    info.2.clone(),
                    info.0.clone(),
                    info.3.clone(),
                    info.1.clone(),
                ],
                keys: Vec::new(),
            });
        }
    }
    // Clear released/orphaned shortcuts before assigning new keys so reassigning
    // a freed key in the same save never collides with the old KGlobalAccel holder.
    updates.sort_by_key(|update| !update.keys.is_empty());
    (updates, warnings)
}

fn update_bindings(bindings: &[ShortcutBinding]) -> Result<Vec<String>, String> {
    let connection = session_bus()?;
    let mut infos = shortcut_infos(&connection)?;
    let missing = |infos: &[ShortcutInfo], binding: &ShortcutBinding| {
        !binding.optional
            && !infos
                .iter()
                .any(|info| info.2 == KWIN_COMPONENT && info.0 == binding.action)
    };
    if bindings.iter().any(|binding| missing(&infos, binding)) {
        // KWin may still be executing the script; retry once before warning.
        std::thread::sleep(Duration::from_millis(100));
        infos = shortcut_infos(&connection)?;
    }
    let (updates, mut warnings) = plan_shortcut_updates(bindings, &infos);
    let orphaned = plan_orphaned_actions(bindings, &infos);
    if updates.is_empty() && orphaned.is_empty() {
        return Ok(warnings);
    }
    let global = Proxy::new(
        &connection,
        "org.kde.kglobalaccel",
        "/kglobalaccel",
        "org.kde.KGlobalAccel",
    )
    .map_err(|error| format!("Cannot reach KGlobalAccel: {error}"))?;
    let (clears, assigns): (Vec<_>, Vec<_>) = updates
        .into_iter()
        .partition(|update| update.keys.is_empty());
    for update in clears {
        if let Err(error) =
            global.call::<_, _, ()>("setForeignShortcut", &(update.action_id, update.keys))
        {
            warnings.push(format!(
                "Wayland: cannot set shortcut {}: {error}",
                update.action
            ));
        }
    }
    for action in &orphaned {
        // Best-effort cleanup of inactive legacy/removed Sean Toolbox actions
        // so they do not linger in kglobalshortcutsrc or KDE System Settings.
        let _ = global.call::<_, _, bool>("unregister", &(KWIN_COMPONENT, action.as_str()));
    }
    for update in assigns {
        if let Err(error) =
            global.call::<_, _, ()>("setForeignShortcut", &(update.action_id, update.keys))
        {
            warnings.push(format!(
                "Wayland: cannot set shortcut {}: {error}",
                update.action
            ));
        }
    }
    Ok(warnings)
}

/// The rule is installed at host start. KWin rule policies use 2 = Force; the
/// title match is a substring, while the window class matches exactly.
fn launcher_rule_entries() -> [(&'static str, &'static str); 10] {
    [
        (
            "Description",
            "Sean Toolbox: keep the recent-projects panel out of task switchers",
        ),
        ("skiptaskbar", "true"),
        ("skiptaskbarrule", "2"),
        ("skipswitcher", "true"),
        ("skipswitcherrule", "2"),
        ("title", LAUNCHER_RULE_TITLE),
        ("titlematch", "2"),
        ("wmclass", "sean-toolbox"),
        ("wmclasscomplete", "false"),
        ("wmclassmatch", "1"),
    ]
}

fn screenshot_rule_entries() -> [(&'static str, &'static str); 14] {
    [
        (
            "Description",
            "Sean Toolbox: keep screenshot overlay borderless and above all windows",
        ),
        ("above", "true"),
        ("aboverule", "2"),
        ("noborder", "true"),
        ("noborderrule", "2"),
        ("skiptaskbar", "true"),
        ("skiptaskbarrule", "2"),
        ("skipswitcher", "true"),
        ("skipswitcherrule", "2"),
        ("title", SCREENSHOT_RULE_TITLE),
        ("titlematch", "2"),
        ("wmclass", "sean-toolbox"),
        ("wmclasscomplete", "false"),
        ("wmclassmatch", "1"),
    ]
}

fn pin_rule_entries() -> [(&'static str, &'static str); 14] {
    [
        (
            "Description",
            "Sean Toolbox: keep pinned screenshots borderless and always on top",
        ),
        ("above", "true"),
        ("aboverule", "2"),
        ("noborder", "true"),
        ("noborderrule", "2"),
        ("skiptaskbar", "true"),
        ("skiptaskbarrule", "2"),
        ("skipswitcher", "true"),
        ("skipswitcherrule", "2"),
        ("title", PIN_RULE_TITLE),
        ("titlematch", "2"),
        ("wmclass", "sean-toolbox"),
        ("wmclasscomplete", "false"),
        ("wmclassmatch", "1"),
    ]
}

struct ScreenshotDbusHandler {
    on_trigger: Box<dyn Fn() + Send + Sync>,
}

#[zbus::interface(name = "io.github.sean2077.SeanToolbox.Screenshot")]
impl ScreenshotDbusHandler {
    fn trigger(&self, payload: &str) {
        let base = env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(env::temp_dir);
        let path = base.join("sean-toolbox-kwin-windows.json");
        if let Some(parent) = path.parent()
            && fs::create_dir_all(parent).is_ok()
            && let Ok(mut temp) = tempfile::NamedTempFile::new_in(parent)
        {
            use std::io::Write;
            if temp.write_all(payload.as_bytes()).is_ok() {
                let _ = temp.persist(&path);
            }
        }
        (self.on_trigger)();
    }
}

/// Expose the lightweight session D-Bus endpoint that KWin's screenshot script
/// calls with fresh top-level window geometries before opening the overlay.
pub fn start_screenshot_dbus_bridge(
    on_trigger: impl Fn() + Send + Sync + 'static,
) -> Option<zbus::blocking::Connection> {
    if !is_wayland() {
        return None;
    }
    let handler = ScreenshotDbusHandler {
        on_trigger: Box::new(on_trigger),
    };
    zbus::blocking::connection::Builder::session()
        .ok()?
        .name(DBUS_SCREENSHOT_BUS)
        .ok()?
        .serve_at(DBUS_SCREENSHOT_PATH, handler)
        .ok()?
        .build()
        .ok()
}

fn strip_line_endings(text: &str) -> &str {
    text.trim_end_matches(['\r', '\n'])
}

/// Run a command and preserve significant spaces (e.g. trailing space in KWin
/// rule titles) while stripping only trailing line endings.
fn query_raw(program: &str, arguments: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(arguments)
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if output.status.success() {
        Ok(strip_line_endings(&String::from_utf8_lossy(&output.stdout)).to_owned())
    } else {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if error.is_empty() {
            format!("{program} exited with {}", output.status)
        } else {
            error
        })
    }
}

fn query(program: &str, arguments: &[&str]) -> Result<String, String> {
    query_raw(program, arguments).map(|stdout| stdout.trim().to_owned())
}

fn systemd_escape(executable: &Path) -> Result<String, String> {
    let text = executable
        .to_str()
        .ok_or("Executable path is not valid UTF-8")?;
    if text.contains(['\n', '\r']) {
        return Err("Executable path contains a line break".into());
    }
    Ok(text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%"))
}

fn home_dir() -> Result<PathBuf, String> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("HOME is not set".into())
}

fn data_dir() -> Result<PathBuf, String> {
    env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(Ok)
        .unwrap_or_else(|| home_dir().map(|home| home.join(".local/share")))
}

fn config_dir() -> Result<PathBuf, String> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(Ok)
        .unwrap_or_else(|| home_dir().map(|home| home.join(".config")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_embeds_current_profiles_and_keeps_shortcutless_actions() {
        let mut config = Config::default();
        config.windows.profiles[0].hotkey = "F4".into();
        config.windows.profiles.push(toolbox_core::AppProfile {
            id: "code".into(),
            name: "VS Code".into(),
            platform: Platform::current(),
            matcher: "code".into(),
            hotkey: String::new(),
            enabled: true,
            maximize: false,
            cycle_continuous: true,
            quake: Default::default(),
            launch: vec![toolbox_core::LaunchCommand {
                executable: "code".into(),
                args: Vec::new(),
                cwd: None,
            }],
        });
        let script = render(&config);
        assert!(script.contains("\"id\":\"terminal\""));
        assert!(script.contains("\"hotkey\":\"F4\""));
        assert!(script.contains("\"id\":\"code\""));
        assert!(script.contains("\"hotkey\":\"\""));
        assert!(script.contains("\"Ctrl+Alt+Space\""));
    }

    #[test]
    fn profile_text_containing_placeholder_tokens_never_breaks_rendered_js() {
        let mut config = Config::default();
        config.windows.profiles[0].name = "My __LAUNCHER__ App".into();
        config.windows.profiles[0].matcher = "__PROFILES__".into();
        let script = render(&config);
        assert!(script.contains("\"name\":\"My __LAUNCHER__ App\""));
        assert!(script.contains("\"matcher\":\"__PROFILES__\""));
        let first_line = script.lines().next().unwrap();
        let json = first_line
            .strip_prefix("const PROFILES = ")
            .unwrap()
            .strip_suffix(';')
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(parsed[0]["name"], "My __LAUNCHER__ App");
    }

    #[test]
    fn script_keeps_the_launcher_panel_out_of_task_switchers() {
        let script = render(&Config::default());
        assert!(script.contains("const LAUNCHER_CAPTION = 'Sean Toolbox · ';"));
        assert!(script.contains("window.skipTaskbar = true;"));
        assert!(script.contains("window.skipSwitcher = true;"));
    }

    #[test]
    fn launcher_rule_uses_forced_skip_flags() {
        let entries = launcher_rule_entries();
        let value = |key: &str| {
            entries
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| *value)
        };
        assert_eq!(value("skiptaskbar"), Some("true"));
        assert_eq!(value("skiptaskbarrule"), Some("2"));
        assert_eq!(value("skipswitcher"), Some("true"));
        assert_eq!(value("skipswitcherrule"), Some("2"));
        assert_eq!(value("title"), Some(LAUNCHER_RULE_TITLE));
        assert_eq!(value("titlematch"), Some("2"));
        assert_eq!(value("wmclass"), Some("sean-toolbox"));
        assert_eq!(strip_line_endings("Sean Toolbox · \n"), LAUNCHER_RULE_TITLE);
        assert_eq!(
            strip_line_endings("Sean Toolbox · \r\n"),
            LAUNCHER_RULE_TITLE
        );
    }

    #[test]
    fn kwin_rule_merge_preserves_existing_named_and_legacy_numeric_rules() {
        assert_eq!(
            merge_kwin_rules("", None, LAUNCHER_RULE_GROUP),
            (LAUNCHER_RULE_GROUP.into(), 1, true)
        );
        assert_eq!(
            merge_kwin_rules("rule-a,rule-b", Some(2), LAUNCHER_RULE_GROUP),
            (format!("rule-a,rule-b,{LAUNCHER_RULE_GROUP}"), 3, true)
        );
        assert_eq!(
            merge_kwin_rules(
                &format!("rule-a,{LAUNCHER_RULE_GROUP}"),
                Some(2),
                LAUNCHER_RULE_GROUP
            ),
            (format!("rule-a,{LAUNCHER_RULE_GROUP}"), 2, false)
        );
        // Legacy Plasma numeric rules (count=2, [1], [2], no rules key) must be preserved.
        assert_eq!(
            merge_kwin_rules("", Some(2), LAUNCHER_RULE_GROUP),
            (format!("1,2,{LAUNCHER_RULE_GROUP}"), 3, true)
        );
    }

    #[test]
    fn action_titles_are_distinct_from_launcher_even_for_projects_profile_id() {
        assert_eq!(action_title("vscode"), "Sean Toolbox: profile:vscode");
        assert_ne!(action_title("projects"), LAUNCHER_ACTION);
        assert_ne!(action_title("launcher"), LAUNCHER_ACTION);
    }

    #[test]
    fn qt_key_values_and_strings_match_qt6_and_kglobalaccel() {
        assert_eq!(qt_keys("Alt+C"), Some(vec![0x0800_0000 | 0x43]));
        assert_eq!(qt_keys("F5"), Some(vec![0x0100_0034]));
        assert_eq!(
            qt_keys("Ctrl+Alt+Space"),
            Some(vec![0x0400_0000 | 0x0800_0000 | 0x20])
        );
        assert_eq!(qt_keys("Alt+Tab"), Some(vec![0x0800_0000 | 0x0100_0001]));
        assert_eq!(qt_keys("Ctrl+Enter"), Some(vec![0x0400_0000 | 0x0100_0004]));
        assert_eq!(
            qt_keys("Shift+Escape"),
            Some(vec![0x0200_0000 | 0x0100_0000])
        );
        assert_eq!(qt_keys("Super+F3"), Some(vec![0x1000_0000 | 0x0100_0032]));
        assert_eq!(qt_keys(""), Some(Vec::new()));
        assert_eq!(qt_keys("Ctrl+Alt+Unknown"), None);

        assert_eq!(qt_shortcut_string("Super+F3"), "Meta+F3");
        assert_eq!(qt_shortcut_string("Ctrl+Alt+Space"), "Ctrl+Alt+Space");
        assert_eq!(qt_shortcut_string("Alt+Tab"), "Alt+Tab");
        assert_eq!(qt_shortcut_string("Ctrl+Enter"), "Ctrl+Return");
        assert_eq!(qt_shortcut_string("Shift+Escape"), "Shift+Esc");
    }

    #[test]
    fn desired_bindings_mirror_the_generated_script_and_projects_enabled() {
        let mut config = Config::default();
        let bindings = desired_bindings(&config);
        assert_eq!(bindings.len(), 8);
        let emoji = bindings
            .iter()
            .find(|binding| binding.action == EMOJI_ACTION)
            .unwrap();
        assert_eq!(emoji.keys, qt_keys(&config.emoji.hotkey).unwrap());
        assert!(!emoji.optional);
        let memos = bindings
            .iter()
            .find(|binding| binding.action == MEMOS_ACTION)
            .unwrap();
        assert!(memos.keys.is_empty());
        assert!(memos.optional);
        let launcher = bindings
            .iter()
            .find(|binding| binding.action == LAUNCHER_ACTION)
            .unwrap();
        assert_eq!(launcher.keys, vec![201_326_624]);
        assert!(!launcher.optional);
        let terminal = bindings
            .iter()
            .find(|binding| binding.action == action_title("terminal"))
            .unwrap();
        assert!(terminal.keys.is_empty());
        let vscode = bindings
            .iter()
            .find(|binding| binding.action == action_title("vscode"))
            .unwrap();
        assert_eq!(vscode.friendly, "Sean Toolbox: VS Code");
        assert_eq!(vscode.keys, vec![16_777_267]);

        config.projects.enabled = false;
        let disabled_script = render(&config);
        assert!(disabled_script.contains("const LAUNCHER = null;"));
        let disabled_bindings = desired_bindings(&config);
        let launcher = disabled_bindings
            .iter()
            .find(|binding| binding.action == LAUNCHER_ACTION)
            .unwrap();
        assert!(launcher.keys.is_empty());
        assert!(launcher.optional);
    }

    #[test]
    fn systemd_executable_is_quoted_safely_and_rejects_newlines() {
        assert_eq!(
            systemd_escape(Path::new("/opt/Sean 100%/sean-toolbox")).unwrap(),
            "/opt/Sean 100%%/sean-toolbox"
        );
        assert!(systemd_escape(Path::new("/opt/bad\nExecStart=/bin/sh")).is_err());
    }

    #[test]
    fn plan_shortcut_updates_clears_orphaned_profile_actions_and_keeps_unrelated_kwin_actions() {
        let info =
            |action: &str, friendly: &str, component: &str, keys: Vec<i32>| -> ShortcutInfo {
                (
                    action.into(),
                    friendly.into(),
                    component.into(),
                    "KWin".into(),
                    String::new(),
                    String::new(),
                    keys,
                    Vec::new(),
                )
            };
        let mut config = Config::default();
        // Disable vscode (was F4), delete chrome (was F5), and reassign F4 to terminal.
        config.windows.profiles.retain(|p| p.id != "chrome");
        config
            .windows
            .profiles
            .iter_mut()
            .find(|p| p.id == "vscode")
            .unwrap()
            .enabled = false;
        config
            .windows
            .profiles
            .iter_mut()
            .find(|p| p.id == "terminal")
            .unwrap()
            .hotkey = "F4".into();
        let bindings = desired_bindings(&config);
        let infos = vec![
            info(
                LAUNCHER_ACTION,
                "Sean Toolbox: recent projects",
                KWIN_COMPONENT,
                vec![201_326_624],
            ),
            info(
                &action_title("terminal"),
                "Sean Toolbox: WezTerm",
                KWIN_COMPONENT,
                Vec::new(),
            ),
            info(
                &action_title("vscode"),
                "Sean Toolbox: VS Code",
                KWIN_COMPONENT,
                vec![16_777_267],
            ),
            info(
                &action_title("chrome"),
                "Sean Toolbox: Chrome",
                KWIN_COMPONENT,
                vec![16_777_268],
            ),
            info(
                &action_title("already-cleared"),
                "Sean Toolbox: Old",
                KWIN_COMPONENT,
                Vec::new(),
            ),
            info(
                "Window Close",
                "Close Window",
                KWIN_COMPONENT,
                vec![0x0800_0000 | 0x0100_0033],
            ),
        ];

        let (updates, warnings) = plan_shortcut_updates(&bindings, &infos);
        assert!(
            warnings
                .iter()
                .all(|w| w.contains(SCREENSHOT_ACTION) || w.contains(EMOJI_ACTION)),
            "unexpected warnings: {warnings:?}"
        );
        assert_eq!(updates.len(), 3);
        // All clearing updates must precede non-empty assignments (e.g. F4 moving from vscode to terminal).
        assert_eq!(updates[0].action, action_title("vscode"));
        assert!(updates[0].keys.is_empty());
        assert_eq!(updates[1].action, action_title("chrome"));
        assert!(updates[1].keys.is_empty());
        assert_eq!(updates[2].action, action_title("terminal"));
        assert_eq!(updates[2].keys, vec![16_777_267]);

        // When windows.enabled = false and bindings is completely empty,
        // stale profile bindings must still be cleared.
        let (empty_updates, empty_warnings) = plan_shortcut_updates(&[], &infos);
        assert!(empty_warnings.is_empty());
        assert_eq!(empty_updates.len(), 3);
        assert!(empty_updates.iter().all(|u| u.keys.is_empty()));
    }

    #[test]
    fn plan_shortcut_updates_clears_and_unregisters_legacy_renamed_actions() {
        let info =
            |action: &str, friendly: &str, component: &str, keys: Vec<i32>| -> ShortcutInfo {
                (
                    action.into(),
                    friendly.into(),
                    component.into(),
                    "KWin".into(),
                    String::new(),
                    String::new(),
                    keys,
                    Vec::new(),
                )
            };
        let mut config = Config::default();
        config.projects.hotkey = "Alt+C".into();
        config.windows.profiles.retain(|p| p.id != "terminal");
        let bindings = desired_bindings(&config);
        let infos = vec![
            // Legacy pre-`profile:` / pre-`launcher` actions still holding keys.
            info(
                "Sean Toolbox: projects",
                "Sean Toolbox: recent projects",
                KWIN_COMPONENT,
                vec![0x0800_0000 | 0x43],
            ),
            info(
                "Sean Toolbox: vscode",
                "Sean Toolbox: VS Code",
                KWIN_COMPONENT,
                vec![0x0100_0033],
            ),
            info(
                "Sean Toolbox: chrome",
                "Sean Toolbox: Chrome",
                KWIN_COMPONENT,
                vec![0x0100_0034],
            ),
            info(
                "Sean Toolbox: terminal",
                "Sean Toolbox: WezTerm",
                KWIN_COMPONENT,
                Vec::new(),
            ),
            // New actions left unbound ([0]) by KWin because the legacy actions held the keys.
            info(
                LAUNCHER_ACTION,
                "Sean Toolbox: recent projects",
                KWIN_COMPONENT,
                vec![0],
            ),
            info(
                &action_title("vscode"),
                "Sean Toolbox: VS Code",
                KWIN_COMPONENT,
                vec![0],
            ),
            info(
                &action_title("chrome"),
                "Sean Toolbox: Chrome",
                KWIN_COMPONENT,
                vec![0],
            ),
            info(
                SCREENSHOT_ACTION,
                "Sean Toolbox: screenshot",
                KWIN_COMPONENT,
                qt_keys(&config.screenshot.hotkey).unwrap(),
            ),
            info(
                EMOJI_ACTION,
                "Sean Toolbox: emoji",
                KWIN_COMPONENT,
                qt_keys(&config.emoji.hotkey).unwrap(),
            ),
            // Unrelated KWin action must never be touched.
            info(
                "WezTerm Quake",
                "Toggle the WezTerm quake dropdown",
                KWIN_COMPONENT,
                vec![0x0100_0032],
            ),
        ];

        let (updates, warnings) = plan_shortcut_updates(&bindings, &infos);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        // First 3 updates clear the legacy actions holding keys; next 3 assign keys to new actions.
        assert_eq!(updates.len(), 6);
        assert!(updates[..3].iter().all(|u| u.keys.is_empty()));
        let cleared: Vec<&str> = updates[..3].iter().map(|u| u.action.as_str()).collect();
        assert_eq!(
            cleared,
            vec![
                "Sean Toolbox: projects",
                "Sean Toolbox: vscode",
                "Sean Toolbox: chrome",
            ]
        );
        let assigned: Vec<(&str, &[i32])> = updates[3..]
            .iter()
            .map(|u| (u.action.as_str(), u.keys.as_slice()))
            .collect();
        assert_eq!(
            assigned,
            vec![
                (LAUNCHER_ACTION, &[0x0800_0000 | 0x43][..]),
                ("Sean Toolbox: profile:vscode", &[0x0100_0033][..]),
                ("Sean Toolbox: profile:chrome", &[0x0100_0034][..]),
            ]
        );

        // Orphaned list includes both key-holding and empty legacy actions, not active or unrelated ones.
        let orphaned = plan_orphaned_actions(&bindings, &infos);
        assert_eq!(
            orphaned,
            vec![
                "Sean Toolbox: projects",
                "Sean Toolbox: vscode",
                "Sean Toolbox: chrome",
                "Sean Toolbox: terminal",
            ]
        );
    }

    #[test]
    fn script_maximizes_only_newly_launched_windows_not_existing_toggled_windows() {
        let script = render(&Config::default());
        let activate_block = script
            .split("function activate(")
            .nth(1)
            .and_then(|rest| rest.split("\n}\n").next())
            .expect("activate function");
        assert!(
            !activate_block.contains("setMaximize"),
            "activate() must not maximize existing windows: {activate_block}"
        );
        assert!(script.contains("const pending_maximize = {};"));
        assert!(script.contains("function apply_pending_maximize(window)"));
        assert!(script.contains("workspace.windowAdded.connect(on_window_added);"));
    }

    #[test]
    fn screenshot_snapshot_script_filters_other_desktops_activities_and_hidden_windows() {
        let script = render(&Config::default());
        assert!(script.contains("function is_window_on_current_desktop(w)"));
        assert!(script.contains("function is_window_on_current_activity(w)"));
        assert!(script.contains("w.minimized || w.deleted || w.hidden || w.shade"));
        assert!(script.contains("w.opacity <= 0.01"));
        assert!(script.contains("caption.indexOf('Sean Toolbox · ') === 0"));
    }

    #[test]
    fn devtools_tool_hotkeys_render_in_kwin_script_and_desired_bindings() {
        let mut config = Config::default();
        config
            .devtools
            .tool_hotkeys
            .insert("json".into(), "Ctrl+Alt+J".into());
        let script = render(&config);
        assert!(
            script.contains(r#"const DEVTOOLS_TOOLS = [{"hotkey":"Ctrl+Alt+J","id":"json"}];"#)
        );
        let bindings = desired_bindings(&config);
        let json_binding = bindings
            .iter()
            .find(|b| b.action == devtools_tool_action_title("json"))
            .expect("json tool binding");
        assert_eq!(json_binding.keys, qt_keys("Ctrl+Alt+J").unwrap());
        assert!(!json_binding.optional);

        config.devtools.enabled = false;
        let disabled_script = render(&config);
        assert!(disabled_script.contains("const DEVTOOLS_TOOLS = [];"));
        assert!(
            !desired_bindings(&config)
                .iter()
                .any(|b| b.action == devtools_tool_action_title("json"))
        );
    }
}
