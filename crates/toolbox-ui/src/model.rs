//! UI-owned input handling. Parsing is deliberately separate from execution.
use crate::i18n::UiText;
use toolbox_core::{
    AccentPreference, AppProfile, Config, HotkeySpec, LaunchCommand, Platform, QuakeAlignment,
    QuakeEdge, QuakeMonitor, ThemePreference, UiDensity, UiPage,
};
use toolbox_i18n::{Locale, messages};

pub const MAX_IMPORT_BYTES: usize = 1024 * 1024;

/// Shorten only the presentation path. Identity and launch targets stay untouched.
pub fn project_display_path(location: &str) -> String {
    let chars = location.chars().collect::<Vec<_>>();
    if chars.len() <= 52 {
        return location.to_owned();
    }
    let prefix = chars[..18].iter().collect::<String>();
    let suffix = chars[chars.len() - 30..].iter().collect::<String>();
    format!("{prefix}…{suffix}")
}

pub fn text_matches(query: &str, text: &str) -> bool {
    let text = text.to_lowercase();
    query
        .split_whitespace()
        .all(|word| text.contains(&word.to_lowercase()))
}

/// Suggestions must never overwrite an existing name or matching rule.
/// Splitting both separators also supports editing another platform's profile.
pub fn program_suggestion(path: &str, platform: Platform) -> (String, Option<String>) {
    let file = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default();
    let stem = file
        .strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"))
        .or_else(|| file.strip_suffix(".app"))
        .unwrap_or(file);
    let name = match stem.to_ascii_lowercase().as_str() {
        "code" => "Visual Studio Code".to_owned(),
        "wezterm-gui" | "wezterm" => "WezTerm".to_owned(),
        "chrome" => "Google Chrome".to_owned(),
        _ => stem.to_owned(),
    };
    // A macOS bundle ID cannot be inferred safely from the bundle's filename.
    let matcher = match platform {
        Platform::Windows | Platform::Linux => Some(file.to_owned()),
        Platform::Macos => None,
    };
    (name, matcher)
}

/// Map US-layout shifted digit symbols back to their physical digit keys so
/// combinations like `Ctrl+Shift+1` can be recorded cleanly.
fn shifted_digit_key(character: char) -> Option<char> {
    match character {
        '!' => Some('1'),
        '@' => Some('2'),
        '#' => Some('3'),
        '$' => Some('4'),
        '%' => Some('5'),
        '^' => Some('6'),
        '&' => Some('7'),
        '*' => Some('8'),
        '(' => Some('9'),
        ')' => Some('0'),
        _ => None,
    }
}

/// Map standard macOS US-layout Option+letter/digit characters back to their
/// underlying ASCII key so `Alt+T`, `Alt+1`, etc. can be recorded.
fn macos_option_key(character: char) -> Option<char> {
    match character {
        'å' | 'Å' => Some('A'),
        '∫' => Some('B'),
        'ç' | 'Ç' => Some('C'),
        '∂' => Some('D'),
        '´' => Some('E'),
        'ƒ' => Some('F'),
        '©' => Some('G'),
        '˙' => Some('H'),
        'ˆ' => Some('I'),
        '∆' => Some('J'),
        '˚' => Some('K'),
        '¬' => Some('L'),
        'µ' => Some('M'),
        '˜' => Some('N'),
        'ø' | 'Ø' => Some('O'),
        'π' => Some('P'),
        'œ' | 'Œ' => Some('Q'),
        '®' => Some('R'),
        'ß' => Some('S'),
        '†' => Some('T'),
        '¨' => Some('U'),
        '√' => Some('V'),
        '∑' => Some('W'),
        '≈' => Some('X'),
        '¥' => Some('Y'),
        'Ω' => Some('Z'),
        '¡' => Some('1'),
        '™' => Some('2'),
        '£' => Some('3'),
        '¢' => Some('4'),
        '∞' => Some('5'),
        '§' => Some('6'),
        '¶' => Some('7'),
        '•' => Some('8'),
        'ª' => Some('9'),
        'º' => Some('0'),
        _ => None,
    }
}

/// Convert Slint's logical key event to the existing configuration syntax.
/// Slint swaps Control/Meta on macOS for cross-platform UI shortcuts; global
/// registrations use the physical Control/Command meaning instead.
pub fn recorded_shortcut(
    text: &str,
    control: bool,
    alt: bool,
    shift: bool,
    meta: bool,
    platform: Platform,
) -> Result<Option<String>, UiText> {
    use slint::platform::Key;
    let mut chars = text.chars();
    let Some(character) = chars.next() else {
        return Ok(None);
    };
    if chars.next().is_some() {
        return Err(messages::shortcut_supported_keys().into());
    }
    if [
        Key::Control,
        Key::ControlR,
        Key::Shift,
        Key::ShiftR,
        Key::Alt,
        Key::AltGr,
        Key::Meta,
        Key::MetaR,
    ]
    .into_iter()
    .any(|key| character == char::from(key))
    {
        return Ok(None);
    }
    let key = if character.is_ascii_alphanumeric() {
        character.to_ascii_uppercase().to_string()
    } else if shift && let Some(digit) = shifted_digit_key(character) {
        digit.to_string()
    } else if platform == Platform::Macos
        && alt
        && let Some(base) = macos_option_key(character)
    {
        base.to_string()
    } else if character == char::from(Key::Space) {
        "SPACE".to_owned()
    } else if character == char::from(Key::Tab) || character == char::from(Key::Backtab) {
        "TAB".to_owned()
    } else if character == char::from(Key::Return) {
        "ENTER".to_owned()
    } else if character == char::from(Key::Escape) {
        "ESCAPE".to_owned()
    } else if (char::from(Key::F1)..=char::from(Key::F24)).contains(&character) {
        format!("F{}", character as u32 - char::from(Key::F1) as u32 + 1)
    } else {
        return Err(messages::shortcut_supported_keys().into());
    };
    let (ctrl, super_key) = if platform == Platform::Macos {
        (meta, control)
    } else {
        (control, meta)
    };
    let key = HotkeySpec {
        ctrl,
        alt,
        shift,
        super_key,
        key,
    }
    .canonical();
    HotkeySpec::parse(&key)
        .map(|_| Some(key))
        .map_err(|_| messages::shortcut_supported_keys().into())
}

/// Validate syntax for every profile; only active, current-platform bindings
/// can conflict with the host's registrations. Never probe other applications.
pub fn shortcut_problem(
    value: &str,
    config: &Config,
    editing: Option<usize>,
    active: bool,
    launcher: bool,
) -> Option<toolbox_i18n::Message> {
    if value.trim().is_empty() && (!launcher || !active) {
        return None;
    }
    let Ok(key) = HotkeySpec::parse(value) else {
        return Some(messages::shortcut_supported_keys());
    };
    if !active {
        return None;
    }
    let canonical = key.canonical();
    if !launcher
        && config.projects.enabled
        && HotkeySpec::parse(&config.projects.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_launcher());
    }
    if config.screenshot.enabled
        && !config.screenshot.hotkey.is_empty()
        && HotkeySpec::parse(&config.screenshot.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_screenshot());
    }
    if config.emoji.enabled
        && !config.emoji.hotkey.is_empty()
        && HotkeySpec::parse(&config.emoji.hotkey).is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_emoji());
    }
    if config.memos.enabled
        && !config.memos.hotkey.is_empty()
        && HotkeySpec::parse(&config.memos.hotkey).is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_app("Memo quick-paste"));
    }
    if config.devtools.enabled
        && !config.devtools.hotkey.is_empty()
        && HotkeySpec::parse(&config.devtools.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_app("DevTools"));
    }
    if let Some(conflict) = devtools_tool_conflict(&canonical, config, None) {
        return Some(conflict);
    }
    if config.windows.enabled {
        for (index, profile) in config.windows.profiles.iter().enumerate() {
            if Some(index) != editing
                && profile.enabled
                && profile.platform == Platform::current()
                && HotkeySpec::parse(&profile.hotkey)
                    .is_ok_and(|other| other.canonical() == canonical)
            {
                return Some(messages::shortcut_conflict_app(&profile.name));
            }
        }
    }
    None
}

/// Validate the screenshot global shortcut against active launcher and profile bindings.
pub fn screenshot_shortcut_problem(
    value: &str,
    config: &Config,
    active: bool,
) -> Option<toolbox_i18n::Message> {
    if value.trim().is_empty() {
        return None;
    }
    let Ok(key) = HotkeySpec::parse(value) else {
        return Some(messages::shortcut_supported_keys());
    };
    if !active {
        return None;
    }
    let canonical = key.canonical();
    if config.projects.enabled
        && HotkeySpec::parse(&config.projects.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_launcher());
    }
    if config.emoji.enabled
        && !config.emoji.hotkey.is_empty()
        && HotkeySpec::parse(&config.emoji.hotkey).is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_emoji());
    }
    if config.memos.enabled
        && !config.memos.hotkey.is_empty()
        && HotkeySpec::parse(&config.memos.hotkey).is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_app("Memo quick-paste"));
    }
    if config.devtools.enabled
        && !config.devtools.hotkey.is_empty()
        && HotkeySpec::parse(&config.devtools.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_app("DevTools"));
    }
    if let Some(conflict) = devtools_tool_conflict(&canonical, config, None) {
        return Some(conflict);
    }
    if config.windows.enabled {
        for profile in &config.windows.profiles {
            if profile.enabled
                && profile.platform == Platform::current()
                && HotkeySpec::parse(&profile.hotkey)
                    .is_ok_and(|other| other.canonical() == canonical)
            {
                return Some(messages::shortcut_conflict_app(&profile.name));
            }
        }
    }
    None
}

/// Validate the emoji picker global shortcut against active launcher, screenshot, and profile bindings.
pub fn emoji_shortcut_problem(
    value: &str,
    config: &Config,
    active: bool,
) -> Option<toolbox_i18n::Message> {
    if value.trim().is_empty() {
        return None;
    }
    let Ok(key) = HotkeySpec::parse(value) else {
        return Some(messages::shortcut_supported_keys());
    };
    if !active {
        return None;
    }
    let canonical = key.canonical();
    if config.projects.enabled
        && HotkeySpec::parse(&config.projects.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_launcher());
    }
    if config.screenshot.enabled
        && !config.screenshot.hotkey.is_empty()
        && HotkeySpec::parse(&config.screenshot.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_screenshot());
    }
    if config.memos.enabled
        && !config.memos.hotkey.is_empty()
        && HotkeySpec::parse(&config.memos.hotkey).is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_app("Memo quick-paste"));
    }
    if config.devtools.enabled
        && !config.devtools.hotkey.is_empty()
        && HotkeySpec::parse(&config.devtools.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_app("DevTools"));
    }
    if let Some(conflict) = devtools_tool_conflict(&canonical, config, None) {
        return Some(conflict);
    }
    if config.windows.enabled {
        for profile in &config.windows.profiles {
            if profile.enabled
                && profile.platform == Platform::current()
                && HotkeySpec::parse(&profile.hotkey)
                    .is_ok_and(|other| other.canonical() == canonical)
            {
                return Some(messages::shortcut_conflict_app(&profile.name));
            }
        }
    }
    None
}

/// Validate the memo quick-paste global shortcut against active launcher, screenshot, and profile bindings.
pub fn memos_shortcut_problem(
    value: &str,
    config: &Config,
    active: bool,
) -> Option<toolbox_i18n::Message> {
    if value.trim().is_empty() {
        return None;
    }
    let Ok(key) = HotkeySpec::parse(value) else {
        return Some(messages::shortcut_supported_keys());
    };
    if !active {
        return None;
    }
    let canonical = key.canonical();
    if config.projects.enabled
        && HotkeySpec::parse(&config.projects.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_launcher());
    }
    if config.screenshot.enabled
        && !config.screenshot.hotkey.is_empty()
        && HotkeySpec::parse(&config.screenshot.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_screenshot());
    }
    if config.emoji.enabled
        && !config.emoji.hotkey.is_empty()
        && HotkeySpec::parse(&config.emoji.hotkey).is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_emoji());
    }
    if config.devtools.enabled
        && !config.devtools.hotkey.is_empty()
        && HotkeySpec::parse(&config.devtools.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_app("DevTools"));
    }
    if let Some(conflict) = devtools_tool_conflict(&canonical, config, None) {
        return Some(conflict);
    }
    if config.windows.enabled {
        for profile in &config.windows.profiles {
            if profile.enabled
                && profile.platform == Platform::current()
                && HotkeySpec::parse(&profile.hotkey)
                    .is_ok_and(|other| other.canonical() == canonical)
            {
                return Some(messages::shortcut_conflict_app(&profile.name));
            }
        }
    }
    None
}

/// Validate the DevTools global shortcut against active launcher, screenshot, emoji, memos, tool hotkeys, and profile bindings.
pub fn devtools_shortcut_problem(
    value: &str,
    config: &Config,
    active: bool,
) -> Option<toolbox_i18n::Message> {
    if value.trim().is_empty() {
        return None;
    }
    let Ok(key) = HotkeySpec::parse(value) else {
        return Some(messages::shortcut_supported_keys());
    };
    if !active {
        return None;
    }
    let canonical = key.canonical();
    if config.projects.enabled
        && HotkeySpec::parse(&config.projects.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_launcher());
    }
    if config.screenshot.enabled
        && !config.screenshot.hotkey.is_empty()
        && HotkeySpec::parse(&config.screenshot.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_screenshot());
    }
    if config.emoji.enabled
        && !config.emoji.hotkey.is_empty()
        && HotkeySpec::parse(&config.emoji.hotkey).is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_emoji());
    }
    if config.memos.enabled
        && !config.memos.hotkey.is_empty()
        && HotkeySpec::parse(&config.memos.hotkey).is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_app("Memo quick-paste"));
    }
    if let Some(conflict) = devtools_tool_conflict(&canonical, config, None) {
        return Some(conflict);
    }
    if config.windows.enabled {
        for profile in &config.windows.profiles {
            if profile.enabled
                && profile.platform == Platform::current()
                && HotkeySpec::parse(&profile.hotkey)
                    .is_ok_and(|other| other.canonical() == canonical)
            {
                return Some(messages::shortcut_conflict_app(&profile.name));
            }
        }
    }
    None
}

/// Validate a per-tool DevTools shortcut against all active global shortcuts.
pub fn devtools_tool_shortcut_problem(
    tool_id: &str,
    value: &str,
    config: &Config,
    active: bool,
) -> Option<toolbox_i18n::Message> {
    if value.trim().is_empty() {
        return None;
    }
    let Ok(key) = HotkeySpec::parse(value) else {
        return Some(messages::shortcut_supported_keys());
    };
    if !active {
        return None;
    }
    let canonical = key.canonical();
    if config.projects.enabled
        && HotkeySpec::parse(&config.projects.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_launcher());
    }
    if config.screenshot.enabled
        && !config.screenshot.hotkey.is_empty()
        && HotkeySpec::parse(&config.screenshot.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_screenshot());
    }
    if config.emoji.enabled
        && !config.emoji.hotkey.is_empty()
        && HotkeySpec::parse(&config.emoji.hotkey).is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_emoji());
    }
    if config.memos.enabled
        && !config.memos.hotkey.is_empty()
        && HotkeySpec::parse(&config.memos.hotkey).is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_app("Memo quick-paste"));
    }
    if config.devtools.enabled
        && !config.devtools.hotkey.is_empty()
        && HotkeySpec::parse(&config.devtools.hotkey)
            .is_ok_and(|other| other.canonical() == canonical)
    {
        return Some(messages::shortcut_conflict_app("DevTools"));
    }
    if let Some(conflict) = devtools_tool_conflict(&canonical, config, Some(tool_id)) {
        return Some(conflict);
    }
    if config.windows.enabled {
        for profile in &config.windows.profiles {
            if profile.enabled
                && profile.platform == Platform::current()
                && HotkeySpec::parse(&profile.hotkey)
                    .is_ok_and(|other| other.canonical() == canonical)
            {
                return Some(messages::shortcut_conflict_app(&profile.name));
            }
        }
    }
    None
}

fn devtools_tool_conflict(
    canonical: &str,
    config: &Config,
    exclude_tool_id: Option<&str>,
) -> Option<toolbox_i18n::Message> {
    if !config.devtools.enabled {
        return None;
    }
    for (other_id, other_hotkey) in &config.devtools.tool_hotkeys {
        if exclude_tool_id.is_some_and(|id| id == other_id) || other_hotkey.trim().is_empty() {
            continue;
        }
        if HotkeySpec::parse(other_hotkey).is_ok_and(|other| other.canonical() == canonical) {
            let label = toolbox_devtools::ToolId::parse(other_id)
                .map(|id| toolbox_devtools::tool_spec(id).name_en)
                .unwrap_or(other_id.as_str());
            return Some(messages::shortcut_conflict_app(label));
        }
    }
    None
}

#[derive(Clone, Debug)]
pub struct ImportedConfig {
    pub profiles: Vec<AppProfile>,
    pub config: Config,
    pub filename: String,
}

impl ImportedConfig {
    pub fn parse(text: &str, filename: String) -> Result<Self, UiText> {
        if text.len() > MAX_IMPORT_BYTES {
            return Err(messages::config_too_large().into());
        }
        let text = text.trim_start_matches('\u{feff}');
        let config: Config = serde_json::from_str(text).map_err(messages::config_invalid_json)?;
        config.check()?;
        Ok(Self {
            profiles: config.windows.profiles.clone(),
            config,
            filename,
        })
    }

    pub fn apply(&self, current: &Config, replace: bool) -> Result<Config, UiText> {
        let next = if replace {
            self.config.clone()
        } else {
            let mut merged = current.clone();
            for imported in &self.profiles {
                if let Some(existing) = merged
                    .windows
                    .profiles
                    .iter_mut()
                    .find(|p| p.id.eq_ignore_ascii_case(&imported.id))
                {
                    *existing = imported.clone();
                } else {
                    merged.windows.profiles.push(imported.clone());
                }
            }
            merged
        };
        next.check()?;
        Ok(next)
    }

    pub fn summary(&self, locale: Locale) -> String {
        let boolean = |value| {
            if value {
                messages::yes()
            } else {
                messages::no()
            }
            .render(locale)
        };
        let mut out = messages::import_heading(self.profiles.len(), &self.filename).render(locale);
        for profile in &self.profiles {
            let enabled = if profile.enabled {
                messages::common_enabled()
            } else {
                messages::common_disabled()
            };
            out.push_str(
                &messages::import_profile(messages::ImportProfileArgs {
                    enabled: enabled.render(locale),
                    id: profile.id.clone(),
                    matcher: profile.matcher.clone(),
                    name: profile.name.clone(),
                    platform: platform_name(profile.platform).to_owned(),
                    shortcut: profile.hotkey.clone(),
                })
                .render(locale),
            );
            if profile.quake.enabled {
                let q = &profile.quake;
                let edge = match q.edge {
                    QuakeEdge::Top => messages::common_top(),
                    QuakeEdge::Bottom => messages::common_bottom(),
                    QuakeEdge::Left => messages::common_left(),
                    QuakeEdge::Right => messages::common_right(),
                };
                let monitor = match q.monitor {
                    QuakeMonitor::Cursor => messages::common_at_mouse_pointer(),
                    QuakeMonitor::Foreground => messages::common_with_foreground_window(),
                    QuakeMonitor::Primary => messages::common_primary_display(),
                };
                out.push_str(
                    &messages::import_quake(messages::ImportQuakeArgs {
                        auto_hide: boolean(q.hide_on_focus_loss),
                        edge: edge.render(locale),
                        height: q.height_percent.to_string(),
                        monitor: monitor.render(locale),
                        topmost: boolean(q.always_on_top),
                        width: q.width_percent.to_string(),
                    })
                    .render(locale),
                );
            }
            for (index, command) in profile.launch.iter().enumerate() {
                out.push_str(&format!(
                    "  {}. {} {}\n",
                    index + 1,
                    command.executable,
                    serde_json::to_string(&command.args).unwrap_or_default(),
                ));
                if let Some(cwd) = &command.cwd {
                    out.push_str(&messages::import_working_directory(cwd).render(locale));
                }
            }
        }
        let theme = match self.config.general.theme {
            ThemePreference::System => messages::common_system(),
            ThemePreference::Light => messages::common_light(),
            ThemePreference::Dark => messages::common_dark(),
        };
        out.push_str(
            &messages::import_settings(messages::ImportSettingsArgs {
                autostart: boolean(self.config.general.autostart),
                idle: self.config.ui.idle_seconds.to_string(),
                language: self.config.general.language.clone(),
                projects: boolean(self.config.projects.enabled),
                shortcut: self.config.projects.hotkey.clone(),
                theme: theme.render(locale),
                windows: boolean(self.config.windows.enabled),
            })
            .render(locale),
        );
        out
    }
}

pub fn launch_command(
    executable: &str,
    arguments: &str,
    cwd: &str,
) -> Result<LaunchCommand, UiText> {
    let args: Vec<String> = serde_json::from_str(arguments).map_err(messages::invalid_arguments)?;
    Ok(LaunchCommand {
        executable: executable.trim().to_owned(),
        args,
        cwd: (!cwd.trim().is_empty()).then(|| cwd.trim().to_owned()),
    })
}

pub fn next_profile_id(profiles: &[AppProfile]) -> String {
    // Config identity is case-insensitive, including IDs imported from JSON.
    let mut serial = 1;
    loop {
        let id = format!("app-{serial}");
        if !profiles
            .iter()
            .any(|profile| profile.id.eq_ignore_ascii_case(&id))
        {
            return id;
        }
        serial += 1;
    }
}

pub fn platform_name(platform: Platform) -> &'static str {
    match platform {
        Platform::Windows => "Windows",
        Platform::Macos => "macOS",
        Platform::Linux => "Linux",
    }
}
pub fn platform_index(platform: Platform) -> i32 {
    match platform {
        Platform::Windows => 0,
        Platform::Macos => 1,
        Platform::Linux => 2,
    }
}
pub fn platform_from_index(index: i32) -> Platform {
    match index {
        0 => Platform::Windows,
        1 => Platform::Macos,
        _ => Platform::Linux,
    }
}

pub fn theme_index(theme: ThemePreference) -> i32 {
    match theme {
        ThemePreference::System => 0,
        ThemePreference::Light => 1,
        ThemePreference::Dark => 2,
    }
}

pub fn theme_from_index(index: i32) -> ThemePreference {
    match index {
        1 => ThemePreference::Light,
        2 => ThemePreference::Dark,
        _ => ThemePreference::System,
    }
}

pub fn accent_index(accent: AccentPreference) -> i32 {
    match accent {
        AccentPreference::Indigo => 0,
        AccentPreference::Blue => 1,
        AccentPreference::Emerald => 2,
        AccentPreference::Amber => 3,
        AccentPreference::Rose => 4,
        AccentPreference::Monochrome => 5,
    }
}

pub fn accent_from_index(index: i32) -> AccentPreference {
    match index {
        1 => AccentPreference::Blue,
        2 => AccentPreference::Emerald,
        3 => AccentPreference::Amber,
        4 => AccentPreference::Rose,
        5 => AccentPreference::Monochrome,
        _ => AccentPreference::Indigo,
    }
}

pub fn density_index(density: UiDensity) -> i32 {
    match density {
        UiDensity::Comfortable => 0,
        UiDensity::Compact => 1,
    }
}

pub fn density_from_index(index: i32) -> UiDensity {
    match index {
        1 => UiDensity::Compact,
        _ => UiDensity::Comfortable,
    }
}

pub fn quake_edge_index(edge: QuakeEdge) -> i32 {
    match edge {
        QuakeEdge::Top => 0,
        QuakeEdge::Bottom => 1,
        QuakeEdge::Left => 2,
        QuakeEdge::Right => 3,
    }
}

pub fn quake_edge_from_index(index: i32) -> QuakeEdge {
    match index {
        1 => QuakeEdge::Bottom,
        2 => QuakeEdge::Left,
        3 => QuakeEdge::Right,
        _ => QuakeEdge::Top,
    }
}

pub fn quake_alignment_index(alignment: QuakeAlignment) -> i32 {
    match alignment {
        QuakeAlignment::Start => 0,
        QuakeAlignment::Center => 1,
        QuakeAlignment::End => 2,
    }
}

pub fn quake_alignment_from_index(index: i32) -> QuakeAlignment {
    match index {
        0 => QuakeAlignment::Start,
        2 => QuakeAlignment::End,
        _ => QuakeAlignment::Center,
    }
}

pub fn quake_monitor_index(monitor: QuakeMonitor) -> i32 {
    match monitor {
        QuakeMonitor::Cursor => 0,
        QuakeMonitor::Foreground => 1,
        QuakeMonitor::Primary => 2,
    }
}

pub fn quake_monitor_from_index(index: i32) -> QuakeMonitor {
    match index {
        1 => QuakeMonitor::Foreground,
        2 => QuakeMonitor::Primary,
        _ => QuakeMonitor::Cursor,
    }
}
pub fn page_index(page: UiPage) -> i32 {
    match page {
        UiPage::Projects => 0,
        UiPage::Windows => 1,
        UiPage::Settings => 2,
        UiPage::Diagnostics => 3,
        UiPage::Skills => 4,
        UiPage::Link => 5,
        UiPage::Screenshot => 6,
        UiPage::Emoji => 7,
        UiPage::Memos | UiPage::MemosManager => 8,
        UiPage::DevTools => 9,
        UiPage::Overview => 10,
    }
}
pub fn page_from_index(index: i32) -> UiPage {
    match index {
        1 => UiPage::Windows,
        2 => UiPage::Settings,
        3 => UiPage::Diagnostics,
        4 => UiPage::Skills,
        5 => UiPage::Link,
        6 => UiPage::Screenshot,
        7 => UiPage::Emoji,
        8 => UiPage::MemosManager,
        9 => UiPage::DevTools,
        10 => UiPage::Overview,
        _ => UiPage::Projects,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toolbox_core::{GeneralConfig, ProjectsConfig, UiConfig, WindowsConfig};

    #[test]
    fn display_paths_keep_identity_and_unicode_suffixes_readable() {
        for short in [
            r"C:\work\sean-toolbox",
            "/home/sean/项目",
            "vscode-remote://ssh-remote+dev/repo",
        ] {
            assert_eq!(project_display_path(short), short);
        }
        let long = format!("C:\\项目\\{}\\src\\main.rs", "汉".repeat(70));
        let shown = project_display_path(&long);
        assert_eq!(shown.chars().count(), 49);
        assert!(shown.starts_with("C:\\项目\\"));
        assert!(shown.ends_with("\\src\\main.rs"));
        assert!(shown.contains('…'));
        assert!(long.chars().count() > 52);
        let remote =
            "vscode-remote://ssh-remote+production/home/sean/work/very-long-project-location/src";
        assert!(project_display_path(remote).ends_with("-project-location/src"));
    }

    #[test]
    fn application_search_matches_all_words_without_case_or_whitespace_surprises() {
        assert!(text_matches(
            "  CODE  f4 ",
            "Visual Studio Code Code.exe F4"
        ));
        assert!(text_matches("工具 中文", "中文工具箱"));
        assert!(text_matches("", "WezTerm"));
        assert!(!text_matches("Code F3", "Visual Studio Code F4"));
    }

    #[test]
    fn program_suggestions_use_filenames_but_do_not_invent_bundle_ids() {
        assert_eq!(
            program_suggestion(
                r"C:\Program Files\WezTerm\wezterm-gui.exe",
                Platform::Windows
            ),
            ("WezTerm".into(), Some("wezterm-gui.exe".into()))
        );
        assert_eq!(
            program_suggestion("/usr/bin/code", Platform::Linux),
            ("Visual Studio Code".into(), Some("code".into()))
        );
        assert_eq!(
            program_suggestion("/Applications/Visual Studio Code.app", Platform::Macos),
            ("Visual Studio Code".into(), None)
        );
    }

    #[test]
    fn shortcut_recording_preserves_native_modifier_meaning() {
        use slint::platform::Key;
        assert_eq!(
            recorded_shortcut("t", true, true, false, false, Platform::Windows).unwrap(),
            Some("Ctrl+Alt+T".into())
        );
        assert_eq!(
            recorded_shortcut("k", true, false, false, false, Platform::Macos).unwrap(),
            Some("Super+K".into())
        );
        assert_eq!(
            recorded_shortcut("k", false, false, false, true, Platform::Macos).unwrap(),
            Some("Ctrl+K".into())
        );
        assert_eq!(
            recorded_shortcut(
                &char::from(Key::F24).to_string(),
                false,
                false,
                false,
                false,
                Platform::Windows
            )
            .unwrap(),
            Some("F24".into())
        );
        assert_eq!(
            recorded_shortcut(
                &char::from(Key::Control).to_string(),
                true,
                false,
                false,
                false,
                Platform::Windows
            )
            .unwrap(),
            None
        );
        assert!(recorded_shortcut("a", false, false, false, false, Platform::Windows).is_err());
        assert!(recorded_shortcut("中", true, false, false, false, Platform::Windows).is_err());
        assert_eq!(
            recorded_shortcut("!", true, false, true, false, Platform::Windows).unwrap(),
            Some("Ctrl+Shift+1".into())
        );
        assert_eq!(
            recorded_shortcut(")", true, false, true, false, Platform::Linux).unwrap(),
            Some("Ctrl+Shift+0".into())
        );
        assert_eq!(
            recorded_shortcut("†", false, true, false, false, Platform::Macos).unwrap(),
            Some("Alt+T".into())
        );
        assert!(recorded_shortcut("†", false, true, false, false, Platform::Windows).is_err());
    }

    #[test]
    fn shortcut_feedback_checks_only_bindings_that_will_be_registered() {
        let config = Config::default();
        assert!(shortcut_problem("control+alt+space", &config, None, true, false).is_some());
        assert!(
            shortcut_problem(
                &config.windows.profiles[0].hotkey,
                &config,
                Some(0),
                true,
                false
            )
            .is_none()
        );
        let conflict = shortcut_problem(
            &config.windows.profiles[1].hotkey,
            &config,
            Some(0),
            true,
            false,
        )
        .unwrap();
        assert!(
            conflict
                .render(Locale::En)
                .contains(&config.windows.profiles[1].name)
        );
        assert!(
            shortcut_problem(
                &config.windows.profiles[1].hotkey,
                &config,
                Some(0),
                false,
                false
            )
            .is_none()
        );
        assert!(shortcut_problem("", &config, Some(0), true, false).is_none());
        assert!(shortcut_problem("", &config, None, true, true).is_some());
    }

    #[test]
    fn new_profile_ids_respect_case_insensitive_imported_ids() {
        let mut profiles = Config::default().windows.profiles;
        profiles[0].id = "APP-1".into();
        profiles[1].id = "app-3".into();
        assert_eq!(next_profile_id(&profiles), "app-2");
        profiles[2].id = "App-2".into();
        assert_eq!(next_profile_id(&profiles), "app-4");
        assert_eq!(next_profile_id(&[]), "app-1");
    }

    #[test]
    fn arguments_preserve_boundaries_and_literal_shell_characters() {
        let command = launch_command(
            "code",
            r#"["a path/with spaces", "$(touch nope)", "--flag=\"literal\""]"#,
            "",
        )
        .unwrap();
        assert_eq!(
            command.args,
            ["a path/with spaces", "$(touch nope)", "--flag=\"literal\""]
        );
        assert_eq!(command.cwd, None);
        assert!(launch_command("code", "--new-window", "").is_err());
        assert!(launch_command("code", "[42]", "").is_err());
    }

    #[test]
    fn merge_replaces_ids_case_insensitively_and_preserves_settings() {
        let current = Config::default();
        let mut profile = current.windows.profiles[0].clone();
        profile.id = profile.id.to_ascii_uppercase();
        profile.name = "Changed terminal".into();
        let mut incoming = current.clone();
        incoming.windows.profiles = vec![profile.clone()];
        let imported = ImportedConfig {
            profiles: vec![profile],
            config: incoming,
            filename: "test.json".into(),
        };
        let merged = imported.apply(&current, false).unwrap();
        assert_eq!(
            merged.windows.profiles.len(),
            current.windows.profiles.len()
        );
        assert_eq!(merged.windows.profiles[0].name, "Changed terminal");
        assert_eq!(merged.projects.hotkey, current.projects.hotkey);
        let replaced = imported.apply(&current, true).unwrap();
        assert_eq!(replaced.windows.profiles.len(), 1);
        assert_eq!(replaced.ui.idle_seconds, current.ui.idle_seconds);
    }

    #[test]
    fn a_merge_cannot_activate_a_duplicate_shortcut() {
        let current = Config::default();
        let mut profile = current.windows.profiles[0].clone();
        profile.id = "another-app".into();
        profile.hotkey = current.projects.hotkey.clone();
        let imported = ImportedConfig {
            profiles: vec![profile],
            config: current.clone(),
            filename: "test.json".into(),
        };
        let error = imported.apply(&current, false).unwrap_err();
        assert!(matches!(error, UiText::Localized(_)));
        let shortcut = &current.projects.hotkey;
        assert_eq!(
            error.render(Locale::ZhCn),
            format!("快捷键 {shortcut} 已被其他应用使用，请选择其他组合。")
        );
        assert_eq!(
            error.render(Locale::En),
            format!("{shortcut} is already used by another application. Choose another shortcut.")
        );
    }

    #[test]
    fn json_replacement_restores_settings_but_merge_only_changes_apps() {
        let current = Config::default();
        let mut incoming = Config {
            general: GeneralConfig {
                language: "en".into(),
                autostart: true,
                ..Default::default()
            },
            ui: UiConfig { idle_seconds: 0 },
            ..Config::default()
        };
        incoming.windows.profiles.truncate(1);
        incoming.windows.profiles[0].enabled = false;
        let imported = ImportedConfig::parse(
            &serde_json::to_string(&incoming).unwrap(),
            "backup.json".into(),
        )
        .unwrap();
        let merged = imported.apply(&current, false).unwrap();
        assert_eq!(merged.general.language, current.general.language);
        assert_eq!(merged.general.autostart, current.general.autostart);
        assert_eq!(
            merged.windows.profiles.len(),
            current.windows.profiles.len()
        );
        assert!(!merged.windows.profiles[0].enabled);
        assert_eq!(imported.apply(&current, true).unwrap(), incoming);
        assert!(imported.summary(Locale::En).contains("Disabled"));
    }

    #[test]
    fn import_summary_keeps_named_fields_in_their_translated_positions() {
        let mut profile = Config::default().windows.profiles.remove(0);
        profile.name = "Distinct {name}".into();
        profile.id = "unique-id".into();
        profile.matcher = "Matcher.exe".into();
        profile.hotkey = "Ctrl+Alt+D".into();
        profile.platform = Platform::Windows;
        profile.enabled = false;
        profile.quake.enabled = true;
        profile.quake.edge = QuakeEdge::Right;
        profile.quake.width_percent = 40;
        profile.quake.height_percent = 75;
        profile.quake.monitor = QuakeMonitor::Foreground;
        profile.quake.always_on_top = true;
        profile.quake.hide_on_focus_loss = false;
        let imported = ImportedConfig {
            profiles: vec![profile],
            config: Config {
                general: GeneralConfig {
                    language: "en".into(),
                    theme: ThemePreference::Dark,
                    autostart: true,
                    ..Default::default()
                },
                projects: ProjectsConfig {
                    enabled: false,
                    hotkey: "Ctrl+Alt+S".into(),
                    ..Default::default()
                },
                windows: WindowsConfig {
                    enabled: true,
                    ..Default::default()
                },
                ui: UiConfig { idle_seconds: 120 },
                ..Config::default()
            },
            filename: "backup.json".into(),
        };
        let english = imported.summary(Locale::En);
        assert!(english.contains("1 application profile\n"));
        assert!(english.contains(
            "• Distinct {name}  [Windows]  Ctrl+Alt+D · Disabled\n  ID: unique-id\n  Matcher.exe\n"
        ));
        assert!(english.contains(
            "Quake: Right, 40% × 75%, display=With foreground window, topmost=Yes, auto-hide=No"
        ));
        assert!(english.contains("language=en, theme=Dark, shortcut=Ctrl+Alt+S, autostart=Yes, projects=No, windows=Yes, UI idle=120 s"));
        let chinese = imported.summary(Locale::ZhCn);
        assert!(chinese.contains(
            "• Distinct {name}  [Windows]  Ctrl+Alt+D · 未启用\n  标识：unique-id\n  Matcher.exe\n"
        ));
        assert!(chinese.contains(
            "Quake 停靠：右侧，宽 40% × 高 75%，显示器=当前前台窗口所在显示器，置顶=是，失焦收起=否"
        ));
        assert!(chinese.contains("语言=en，主题=深色，唤出快捷键=Ctrl+Alt+S，自启=是，项目模块=否，窗口模块=是，界面释放=120 秒"));
    }

    #[test]
    fn import_rejects_oversize_invalid_and_unknown_configuration_fields() {
        assert!(ImportedConfig::parse(&"x".repeat(MAX_IMPORT_BYTES + 1), "a.json".into()).is_err());
        assert!(ImportedConfig::parse("[Code]\nexe=Code.exe\n", "legacy.ini".into()).is_err());
        assert!(
            ImportedConfig::parse(r#"{"schema_version":2,"unexpected":"no"}"#, "a.json".into())
                .is_err()
        );
    }

    #[test]
    fn disabled_projects_allows_empty_launcher_shortcut_and_releases_it_for_profiles() {
        let mut config = Config::default();
        config.projects.enabled = false;
        let launcher_key = config.projects.hotkey.clone();

        // Empty launcher shortcut is valid when Recent Projects is disabled.
        assert_eq!(shortcut_problem("", &config, None, false, true), None);
        // Non-empty invalid syntax is still rejected even when disabled.
        assert_eq!(
            shortcut_problem("not-a-key", &config, None, false, true),
            Some(messages::shortcut_supported_keys())
        );
        // Empty launcher shortcut is rejected when Recent Projects is enabled.
        assert_eq!(
            shortcut_problem("", &config, None, true, true),
            Some(messages::shortcut_supported_keys())
        );
        // An active app profile can reuse the launcher shortcut while projects is disabled.
        assert_eq!(
            shortcut_problem(&launcher_key, &config, None, true, false),
            None
        );
        // Re-enabling projects restores conflict detection for app profiles.
        config.projects.enabled = true;
        assert_eq!(
            shortcut_problem(&launcher_key, &config, None, true, false),
            Some(messages::shortcut_conflict_launcher())
        );
    }
}
