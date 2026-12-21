//! Preserve application message identity across language previews and worker replies.
//! External diagnostics and user-provided data are intentionally displayed verbatim.
use toolbox_core::{ClipboardConfigError, ConfigError, import::ImportWarning};
use toolbox_i18n::{Locale, Message, messages};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UiText {
    Localized(Box<Message>),
    Raw(String),
}

impl UiText {
    pub fn render(&self, locale: Locale) -> String {
        match self {
            Self::Localized(message) => message.render(locale),
            Self::Raw(text) => text.clone(),
        }
    }
}

impl Default for UiText {
    fn default() -> Self {
        Self::Raw(String::new())
    }
}

impl From<Message> for UiText {
    fn from(message: Message) -> Self {
        Self::Localized(Box::new(message))
    }
}

/// Local configuration checks know their reason, so present it in the UI
/// language. The host keeps the English `Display` text for IPC and logs.
impl From<ConfigError> for UiText {
    fn from(error: ConfigError) -> Self {
        match error {
            ConfigError::UnsupportedVersion => messages::config_error_unsupported_version(),
            ConfigError::InvalidLanguage => messages::config_error_language(),
            ConfigError::TooManyProfiles => messages::config_error_too_many_profiles(),
            ConfigError::IdleTimeout => messages::invalid_idle_timeout(),
            ConfigError::LauncherShortcut(_)
            | ConfigError::ScreenshotShortcut(_)
            | ConfigError::EmojiShortcut(_)
            | ConfigError::MemosShortcut(_)
            | ConfigError::DevToolsShortcut(_) => messages::shortcut_supported_keys(),
            ConfigError::ProfileShortcut(id, _) => messages::config_error_profile_shortcut(id),
            ConfigError::QuakeDimensions(id) => messages::config_error_quake_dimensions(id),
            ConfigError::InvalidProfileId(id) => messages::config_error_profile_id(id),
            ConfigError::InvalidNameOrMatcher(id) => messages::config_error_name_or_matcher(id),
            ConfigError::DuplicateShortcut(shortcut) => {
                messages::config_error_duplicate_shortcut(shortcut)
            }
            ConfigError::LaunchCandidates(id) => messages::config_error_launch_candidates(id),
            ConfigError::InvalidLaunchCommand(id) => messages::config_error_launch_command(id),
            ConfigError::InvalidVsCodePath => messages::config_error_vscode_path(),
            ConfigError::InvalidScreenshotSaveDir => messages::config_error_screenshot_save_dir(),
            ConfigError::InvalidOcrMirror => messages::config_error_ocr_mirror(),
            ConfigError::InvalidOcrSystemLanguage => messages::config_error_ocr_system_language(),
            ConfigError::InvalidEmojiSemanticMirror => {
                messages::config_error_emoji_semantic_mirror()
            }
            ConfigError::InvalidEmojiIdleMinutes => messages::config_error_emoji_idle_minutes(),
            ConfigError::InvalidMemosDataDir
            | ConfigError::InvalidMemosSyncRepo
            | ConfigError::InvalidMemosSyncBranch
            | ConfigError::InvalidMemosSyncInterval => return UiText::Raw(error.to_string()),
            ConfigError::Clipboard(error) => match error {
                ClipboardConfigError::InvalidMaxTransferBytes => {
                    messages::config_error_clipboard_max_transfer()
                }
                ClipboardConfigError::InvalidListenAddress(address) => {
                    if address.trim().is_empty() {
                        messages::config_error_clipboard_listen_empty()
                    } else {
                        messages::config_error_clipboard_listen(address)
                    }
                }
                ClipboardConfigError::InvalidPeerAddress(peer) => {
                    if peer.trim().is_empty() {
                        messages::config_error_clipboard_peer_empty()
                    } else {
                        messages::config_error_clipboard_peer(peer)
                    }
                }
                ClipboardConfigError::InvalidSuspendConfig(reason) => {
                    messages::config_error_clipboard_suspend(reason)
                }
            },
        }
        .into()
    }
}

impl From<&ImportWarning> for UiText {
    fn from(warning: &ImportWarning) -> Self {
        match warning {
            ImportWarning::DuplicateKey { section, key } => {
                messages::import_warning_duplicate_key(key, section)
            }
            ImportWarning::UnknownKey { name, key } => {
                messages::import_warning_unknown_key(key, name)
            }
            ImportWarning::LaunchCmdPriority { name } => {
                messages::import_warning_launch_cmd_priority(name)
            }
            ImportWarning::LaunchCandidatesTruncated { name, total } => {
                messages::import_warning_launch_candidates_truncated(name, total)
            }
            ImportWarning::UnsupportedShortcut { name, hotkey } => {
                messages::import_warning_unsupported_shortcut(hotkey, name)
            }
            ImportWarning::DuplicateShortcut { name, hotkey } => {
                messages::import_warning_duplicate_shortcut(hotkey, name)
            }
            ImportWarning::AhkExeConverted { name } => {
                messages::import_warning_ahk_exe_converted(name)
            }
            ImportWarning::UnsupportedMatcher { name, matcher } => {
                messages::import_warning_unsupported_matcher(matcher, name)
            }
            ImportWarning::ShellSyntax { name } => messages::import_warning_shell_syntax(name),
            ImportWarning::ScriptLauncher { name } => {
                messages::import_warning_script_launcher(name)
            }
            ImportWarning::AhkVariable { name } => messages::import_warning_ahk_variable(name),
        }
        .into()
    }
}

impl From<ImportWarning> for UiText {
    fn from(warning: ImportWarning) -> Self {
        Self::from(&warning)
    }
}

impl From<String> for UiText {
    fn from(text: String) -> Self {
        Self::Raw(text)
    }
}

impl From<&str> for UiText {
    fn from(text: &str) -> Self {
        Self::Raw(text.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_clipboard_config_error_renders_localized_in_en_and_zh() {
        let cases = [
            (
                ClipboardConfigError::InvalidMaxTransferBytes,
                "Clipboard: maximum transfer size must be between 1 byte and 1 GiB.",
                "跨机剪贴板：最大传输大小必须在 1 字节到 1 GiB 之间。",
            ),
            (
                ClipboardConfigError::InvalidListenAddress(String::new()),
                "Clipboard: enter a valid IP:port listen address (for example 0.0.0.0:24802).",
                "跨机剪贴板：请输入有效的监听地址（IP:端口，例如 0.0.0.0:24802）。",
            ),
            (
                ClipboardConfigError::InvalidListenAddress("bad-addr".into()),
                "Clipboard: invalid listen address: bad-addr. Enter a valid IP:port (for example 0.0.0.0:24802).",
                "跨机剪贴板：监听地址「bad-addr」无效。请输入有效的监听地址（IP:端口，例如 0.0.0.0:24802）。",
            ),
            (
                ClipboardConfigError::InvalidPeerAddress("  ".into()),
                "Clipboard: enter a host:port peer address when connecting (for example 192.168.1.10:24802).",
                "跨机剪贴板：连接模式下请输入有效的对端地址（主机名或 IP:端口，例如 192.168.1.10:24802）。",
            ),
            (
                ClipboardConfigError::InvalidPeerAddress("no-port".into()),
                "Clipboard: invalid peer address: no-port. Enter host:port when connecting (for example 192.168.1.10:24802).",
                "跨机剪贴板：对端地址「no-port」无效。连接模式下请输入主机名或 IP:端口（例如 192.168.1.10:24802）。",
            ),
            (
                ClipboardConfigError::InvalidSuspendConfig(
                    "at most 128 suspend processes are supported".into(),
                ),
                "Clipboard: invalid auto-suspend settings: at most 128 suspend processes are supported",
                "跨机剪贴板：自动暂停配置无效：at most 128 suspend processes are supported",
            ),
        ];

        for (error, expected_en, expected_zh) in cases {
            let ui_text = UiText::from(ConfigError::Clipboard(error));
            assert!(matches!(ui_text, UiText::Localized(_)));
            assert_eq!(ui_text.render(Locale::En), expected_en);
            assert_eq!(ui_text.render(Locale::ZhCn), expected_zh);
        }
    }

    #[test]
    fn every_import_warning_renders_localized_in_en_and_zh() {
        let cases = [
            (
                ImportWarning::DuplicateKey {
                    section: "Code".into(),
                    key: "name".into(),
                },
                "Code: Duplicate key name; using the last value.",
                "Code：重复配置项 name，采用最后一个值。",
            ),
            (
                ImportWarning::UnknownKey {
                    name: "Code".into(),
                    key: "extra".into(),
                },
                "Code: Ignored unknown key extra.",
                "Code：未识别的配置项 extra 已忽略。",
            ),
            (
                ImportWarning::LaunchCmdPriority {
                    name: "Code".into(),
                },
                "Code: Added launchCmd as the first candidate; verify command and path priority.",
                "Code：已将 launchCmd 纳入候选；请确认命令与路径的优先级。",
            ),
            (
                ImportWarning::LaunchCandidatesTruncated {
                    name: "Code".into(),
                    total: 10,
                },
                "Code: 10 launch candidates exceeded the limit of 8; kept the first 8.",
                "Code：启动候选共 10 项，超过 8 项上限，已保留前 8 项。",
            ),
            (
                ImportWarning::UnsupportedShortcut {
                    name: "Code".into(),
                    hotkey: "~F3".into(),
                },
                "Code: Could not convert shortcut ~F3; left blank for manual setup.",
                "Code：无法转换原快捷键 ~F3，已留空，请手动设置。",
            ),
            (
                ImportWarning::DuplicateShortcut {
                    name: "Code".into(),
                    hotkey: "F4".into(),
                },
                "Code: Shortcut F4 conflicts with another imported item; change it before saving.",
                "Code：快捷键 F4 与其他导入项重复，保存前请修改。",
            ),
            (
                ImportWarning::AhkExeConverted {
                    name: "Code".into(),
                },
                "Code: Converted ahk_exe to an exact process name match.",
                "Code：已将 ahk_exe 转换为精确进程名匹配。",
            ),
            (
                ImportWarning::UnsupportedMatcher {
                    name: "Code".into(),
                    matcher: "ahk_class Chrome_WidgetWin_1".into(),
                },
                "Code: Window matcher ahk_class Chrome_WidgetWin_1 cannot be converted to an exact process name; disabled. Replace it with an executable name (for example Code.exe).",
                "Code：窗口规则 ahk_class Chrome_WidgetWin_1 无法转换为精确进程名；此项已禁用，请改为实际进程名（例如 Code.exe）。",
            ),
            (
                ImportWarning::ShellSyntax {
                    name: "Code".into(),
                },
                "Code: Review this command containing shell syntax; importing only saves configuration and never runs commands.",
                "Code：请核对包含 shell 语法的命令；导入只保存配置，不执行命令。",
            ),
            (
                ImportWarning::ScriptLauncher {
                    name: "Code".into(),
                },
                "Code: Replace this script launcher with an actual executable (for example Code.exe); the launcher does not invoke a script shell implicitly.",
                "Code：请将脚本启动项改成实际 EXE（例如 Code.exe）；启动器不会隐式调用脚本 shell。",
            ),
            (
                ImportWarning::AhkVariable {
                    name: "Code".into(),
                },
                "Code: Replace legacy A_ variables and expressions with actual paths or supported environment variables.",
                "Code：请将旧配置中的 A_ 变量和表达式替换成实际路径或受支持的环境变量。",
            ),
        ];

        for (warning, expected_en, expected_zh) in cases {
            let ui_text = UiText::from(warning);
            assert!(matches!(ui_text, UiText::Localized(_)));
            assert_eq!(ui_text.render(Locale::En), expected_en);
            assert_eq!(ui_text.render(Locale::ZhCn), expected_zh);
        }
    }
}
