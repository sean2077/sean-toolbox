use crate::memos::MemosConfig;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Windows,
    Macos,
    Linux,
}
impl Platform {
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Macos
        } else {
            Self::Linux
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuakeEdge {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuakeAlignment {
    Start,
    #[default]
    Center,
    End,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuakeMonitor {
    #[default]
    Cursor,
    Foreground,
    Primary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct QuakeConfig {
    pub enabled: bool,
    pub edge: QuakeEdge,
    pub alignment: QuakeAlignment,
    pub width_percent: u8,
    pub height_percent: u8,
    pub monitor: QuakeMonitor,
    pub always_on_top: bool,
    pub hide_on_focus_loss: bool,
}

impl Default for QuakeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            edge: QuakeEdge::Top,
            alignment: QuakeAlignment::Center,
            width_percent: 100,
            height_percent: 50,
            monitor: QuakeMonitor::Cursor,
            always_on_top: false,
            hide_on_focus_loss: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchCommand {
    pub executable: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
}

impl LaunchCommand {
    pub fn is_wezterm(&self) -> bool {
        // Profiles can be edited on another platform, so accept both path separators.
        self.executable
            .rsplit(['/', '\\'])
            .next()
            .is_some_and(|name| {
                matches!(
                    name.to_ascii_lowercase().as_str(),
                    "wezterm" | "wezterm.exe" | "wezterm-gui" | "wezterm-gui.exe"
                )
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppProfile {
    pub id: String,
    pub name: String,
    pub platform: Platform,
    pub matcher: String,
    pub hotkey: String,
    pub enabled: bool,
    pub maximize: bool,
    pub cycle_continuous: bool,
    #[serde(default)]
    pub quake: QuakeConfig,
    pub launch: Vec<LaunchCommand>,
}

impl AppProfile {
    pub fn is_windows_wezterm(&self) -> bool {
        self.platform == Platform::Windows
            && !self.launch.is_empty()
            && self.launch.iter().all(LaunchCommand::is_wezterm)
    }

    pub fn wezterm(platform: Platform) -> Self {
        let (matcher, executable) = match platform {
            Platform::Windows => ("wezterm-gui.exe", "wezterm-gui.exe"),
            Platform::Macos => ("com.github.wez.wezterm", "/Applications/WezTerm.app"),
            Platform::Linux => ("org.wezfurlong.wezterm", "wezterm"),
        };
        Self {
            id: "terminal".into(),
            name: "WezTerm".into(),
            platform,
            matcher: matcher.into(),
            // F3 belongs to the native WezTerm quake dropdown (Windows fork,
            // KWin script on Wayland); the toolbox profile starts unbound.
            hotkey: String::new(),
            enabled: true,
            maximize: false,
            cycle_continuous: true,
            quake: QuakeConfig {
                enabled: platform == Platform::Windows,
                ..Default::default()
            },
            launch: vec![LaunchCommand {
                executable: executable.into(),
                args: vec![],
                cwd: None,
            }],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GeneralConfig {
    pub language: String,
    pub theme: ThemePreference,
    pub autostart: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            language: "zh-CN".into(),
            theme: ThemePreference::System,
            autostart: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectsConfig {
    pub enabled: bool,
    pub hotkey: String,
    pub vscode_path: Option<String>,
}

impl Default for ProjectsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hotkey: "Ctrl+Alt+Space".into(),
            vscode_path: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WindowsConfig {
    pub enabled: bool,
    pub profiles: Vec<AppProfile>,
}

impl Default for WindowsConfig {
    fn default() -> Self {
        let platform = Platform::current();
        let (code, chrome) = match platform {
            Platform::Windows => ("Code.exe", "chrome.exe"),
            Platform::Macos => (
                "/Applications/Visual Studio Code.app",
                "/Applications/Google Chrome.app",
            ),
            Platform::Linux => ("code", "google-chrome"),
        };
        let make = |id: &str, name: &str, matcher: &str, exe: &str, hotkey: &str| AppProfile {
            id: id.into(),
            name: name.into(),
            platform,
            matcher: matcher.into(),
            hotkey: hotkey.into(),
            enabled: true,
            maximize: false,
            cycle_continuous: true,
            quake: QuakeConfig::default(),
            launch: vec![LaunchCommand {
                executable: exe.into(),
                args: vec![],
                cwd: None,
            }],
        };
        Self {
            enabled: true,
            profiles: vec![
                AppProfile::wezterm(platform),
                make(
                    "vscode",
                    "VS Code",
                    if platform == Platform::Macos {
                        "com.microsoft.VSCode"
                    } else {
                        code
                    },
                    code,
                    "F4",
                ),
                make(
                    "chrome",
                    "Chrome",
                    if platform == Platform::Macos {
                        "com.google.Chrome"
                    } else {
                        chrome
                    },
                    chrome,
                    "F5",
                ),
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipboardRole {
    #[default]
    Listen,
    Connect,
}

/// Process names that keep the clipboard bridge paused while a remote-control
/// session owns the desktop clipboard. Host-side processes only; viewer
/// executables are excluded because a viewer still needs this bridge. Kept in
/// sync with `toolbox_clipboard::remote_session::DEFAULT_REMOTE_PROCESSES`.
pub const DEFAULT_REMOTE_PROCESSES: &[&str] = &[
    "uuremote-server",
    "todesk",
    "anydesk",
    "rustdesk",
    "sunshine",
    "teamviewer",
    "wayvnc",
    "krfb",
    "x11vnc",
    "parsecd.exe",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClipboardSuspendConfig {
    /// Pause automatically while a listed remote-control process is active.
    pub auto: bool,
    pub processes: Vec<String>,
    /// Child processes that make a long-lived host count as active. UU Remote
    /// starts `ffmpeg` only while a viewer is connected; set this to an empty
    /// list to pause whenever `uuremote-server` is running.
    pub uu_child: Vec<String>,
    /// Keep the bridge paused this long after the session disappears.
    pub recover_delay_seconds: u64,
}

impl Default for ClipboardSuspendConfig {
    fn default() -> Self {
        Self {
            auto: true,
            processes: DEFAULT_REMOTE_PROCESSES
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            uu_child: vec!["ffmpeg".into()],
            recover_delay_seconds: 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClipboardSyncConfig {
    pub enabled: bool,
    pub role: ClipboardRole,
    pub listen: String,
    pub peer: String,
    pub max_transfer_bytes: u64,
    /// Pause while another clipboard synchronizer is in control. The settings
    /// live here so the UI and the host see the same configuration.
    pub suspend: ClipboardSuspendConfig,
    /// `mode` from builds that offered a transfer-timing choice. It is read so
    /// existing files still load, ignored, and never written back.
    #[serde(rename = "mode", skip_serializing)]
    pub legacy_mode: Option<String>,
}

impl Default for ClipboardSyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            role: ClipboardRole::Listen,
            listen: "0.0.0.0:24802".into(),
            peer: String::new(),
            max_transfer_bytes: 1024 * 1024 * 1024,
            suspend: ClipboardSuspendConfig::default(),
            legacy_mode: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenshotFormat {
    #[default]
    Png,
    Jpeg,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OcrModel {
    #[default]
    #[serde(rename = "ppocrv6-medium")]
    PpOcrV6Medium,
    #[serde(rename = "ppocrv6-small")]
    PpOcrV6Small,
    #[serde(rename = "ppocrv6-tiny")]
    PpOcrV6Tiny,
    #[serde(rename = "ppocrv5-mobile")]
    PpOcrV5Mobile,
    #[serde(rename = "ppocrv5-server")]
    PpOcrV5Server,
    #[serde(rename = "system-native")]
    SystemNative,
}

impl OcrModel {
    pub const ALL: &'static [Self] = &[
        Self::PpOcrV6Medium,
        Self::PpOcrV6Small,
        Self::PpOcrV6Tiny,
        Self::PpOcrV5Mobile,
        Self::PpOcrV5Server,
        Self::SystemNative,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::PpOcrV6Medium => "ppocrv6-medium",
            Self::PpOcrV6Small => "ppocrv6-small",
            Self::PpOcrV6Tiny => "ppocrv6-tiny",
            Self::PpOcrV5Mobile => "ppocrv5-mobile",
            Self::PpOcrV5Server => "ppocrv5-server",
            Self::SystemNative => "system-native",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "ppocrv6-medium" => Some(Self::PpOcrV6Medium),
            "ppocrv6-small" => Some(Self::PpOcrV6Small),
            "ppocrv6-tiny" => Some(Self::PpOcrV6Tiny),
            "ppocrv5-mobile" => Some(Self::PpOcrV5Mobile),
            "ppocrv5-server" => Some(Self::PpOcrV5Server),
            "system-native" => Some(Self::SystemNative),
            _ => None,
        }
    }

    pub fn is_paddle(self) -> bool {
        !matches!(self, Self::SystemNative)
    }

    pub fn is_available_on(self, platform: Platform) -> bool {
        match self {
            Self::SystemNative => matches!(platform, Platform::Windows | Platform::Macos),
            _ => true,
        }
    }

    pub fn is_available_here(self) -> bool {
        self.is_available_on(Platform::current())
    }

    /// Resolve a configured model for `platform`. Returns `(effective_model, fell_back)`
    /// where `fell_back` is `true` when `SystemNative` is configured on Linux and
    /// transparently falls back to `PpOcrV6Medium`.
    pub fn resolve_for(self, platform: Platform) -> (Self, bool) {
        if self.is_available_on(platform) {
            (self, false)
        } else {
            (Self::PpOcrV6Medium, true)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScreenshotConfig {
    pub enabled: bool,
    pub hotkey: String,
    pub quick_save_dir: Option<String>,
    pub quick_save_format: ScreenshotFormat,
    /// Selected default OCR engine/model.
    pub ocr_model: OcrModel,
    /// Enable optional page-level orientation correction (0/90/180/270°) for PaddleOCR.
    pub ocr_doc_orientation: bool,
    /// Enable optional text-line orientation correction (0/180°) for PaddleOCR.
    pub ocr_textline_orientation: bool,
    /// Optional BCP-47 language override for system-native OCR (Windows).
    pub ocr_system_language: Option<String>,
    /// Optional Hugging Face mirror base URL for offline OCR model downloads.
    pub ocr_mirror: Option<String>,
}

impl Default for ScreenshotConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hotkey: "Ctrl+Alt+A".into(),
            quick_save_dir: None,
            quick_save_format: ScreenshotFormat::Png,
            ocr_model: OcrModel::default(),
            ocr_doc_orientation: false,
            ocr_textline_orientation: false,
            ocr_system_language: None,
            ocr_mirror: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmojiOutputMode {
    #[default]
    AutoPaste,
    CopyOnly,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmojiSkinTone {
    #[default]
    Default,
    Light,
    MediumLight,
    Medium,
    MediumDark,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EmojiConfig {
    pub enabled: bool,
    pub hotkey: String,
    pub output_mode: EmojiOutputMode,
    pub skin_tone: EmojiSkinTone,
    /// Optional Hugging Face mirror base URL for offline semantic model downloads.
    pub semantic_mirror: Option<String>,
    /// Minutes to keep the semantic embedding model warm in UI memory after last use (0..=120).
    pub semantic_idle_minutes: u32,
}

impl Default for EmojiConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hotkey: "Ctrl+Alt+E".into(),
            output_mode: EmojiOutputMode::AutoPaste,
            skin_tone: EmojiSkinTone::Default,
            semantic_mirror: None,
            semantic_idle_minutes: 5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DevToolsConfig {
    pub enabled: bool,
    pub hotkey: String,
    pub auto_detect_clipboard: bool,
}

impl Default for DevToolsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hotkey: String::new(),
            auto_detect_clipboard: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiConfig {
    pub idle_seconds: u64,
}

/// Configuration grouped by the component that owns each setting. Version 1
/// files stored these settings as top-level fields; they are migrated on load.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Config {
    pub schema_version: u32,
    pub general: GeneralConfig,
    pub projects: ProjectsConfig,
    pub windows: WindowsConfig,
    pub ui: UiConfig,
    pub clipboard: ClipboardSyncConfig,
    pub screenshot: ScreenshotConfig,
    pub emoji: EmojiConfig,
    pub memos: MemosConfig,
    pub devtools: DevToolsConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: 2,
            general: GeneralConfig::default(),
            projects: ProjectsConfig::default(),
            windows: WindowsConfig::default(),
            ui: UiConfig::default(),
            clipboard: ClipboardSyncConfig::default(),
            screenshot: ScreenshotConfig::default(),
            emoji: EmojiConfig::default(),
            memos: MemosConfig::default(),
            devtools: DevToolsConfig::default(),
        }
    }
}

impl<'de> Deserialize<'de> for Config {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let version = value
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let grouped = version >= 2
            || ["general", "projects", "windows", "ui"]
                .iter()
                .any(|key| value.get(*key).is_some());
        if grouped {
            let mut config: GroupedConfig =
                serde_json::from_value(value).map_err(serde::de::Error::custom)?;
            if config.schema_version == 0 {
                config.schema_version = 2;
            }
            Ok(config.into())
        } else {
            let legacy: LegacyConfig =
                serde_json::from_value(value).map_err(serde::de::Error::custom)?;
            Ok(legacy.into())
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupedConfig {
    #[serde(default)]
    schema_version: u32,
    #[serde(default)]
    general: GeneralConfig,
    #[serde(default)]
    projects: ProjectsConfig,
    #[serde(default)]
    windows: WindowsConfig,
    #[serde(default)]
    ui: UiConfig,
    #[serde(default)]
    clipboard: ClipboardSyncConfig,
    #[serde(default)]
    screenshot: ScreenshotConfig,
    #[serde(default)]
    emoji: EmojiConfig,
    #[serde(default)]
    memos: MemosConfig,
    #[serde(default)]
    devtools: DevToolsConfig,
}

impl From<GroupedConfig> for Config {
    fn from(config: GroupedConfig) -> Self {
        Self {
            schema_version: config.schema_version,
            general: config.general,
            projects: config.projects,
            windows: config.windows,
            ui: config.ui,
            clipboard: config.clipboard,
            screenshot: config.screenshot,
            emoji: config.emoji,
            memos: config.memos,
            devtools: config.devtools,
        }
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LegacyConfig {
    schema_version: u32,
    language: String,
    theme: ThemePreference,
    launcher_hotkey: String,
    autostart: bool,
    projects_enabled: bool,
    windows_enabled: bool,
    ui_idle_seconds: u64,
    vscode_path_override: Option<String>,
    profiles: Vec<AppProfile>,
    #[serde(default)]
    clipboard: ClipboardSyncConfig,
    #[serde(default)]
    screenshot: ScreenshotConfig,
    #[serde(default)]
    emoji: EmojiConfig,
    #[serde(default)]
    memos: MemosConfig,
    #[serde(default)]
    devtools: DevToolsConfig,
}

impl Default for LegacyConfig {
    fn default() -> Self {
        let config = Config::default();
        Self {
            schema_version: 0,
            language: config.general.language,
            theme: config.general.theme,
            launcher_hotkey: config.projects.hotkey,
            autostart: config.general.autostart,
            projects_enabled: config.projects.enabled,
            windows_enabled: config.windows.enabled,
            ui_idle_seconds: config.ui.idle_seconds,
            vscode_path_override: config.projects.vscode_path,
            profiles: config.windows.profiles,
            clipboard: config.clipboard,
            screenshot: config.screenshot,
            emoji: config.emoji,
            memos: config.memos,
            devtools: config.devtools,
        }
    }
}

impl From<LegacyConfig> for Config {
    fn from(config: LegacyConfig) -> Self {
        let mut next = Self {
            schema_version: config.schema_version,
            general: GeneralConfig {
                language: config.language,
                theme: config.theme,
                autostart: config.autostart,
            },
            projects: ProjectsConfig {
                enabled: config.projects_enabled,
                hotkey: config.launcher_hotkey,
                vscode_path: config.vscode_path_override,
            },
            windows: WindowsConfig {
                enabled: config.windows_enabled,
                profiles: config.profiles,
            },
            ui: UiConfig {
                idle_seconds: config.ui_idle_seconds,
            },
            clipboard: config.clipboard,
            screenshot: config.screenshot,
            emoji: config.emoji,
            memos: config.memos,
            devtools: config.devtools,
        };
        // Version 1 files are the last flat layout; a missing version stays
        // invalid instead of being silently adopted.
        if next.schema_version == 1 {
            next.schema_version = 2;
        }
        next
    }
}

/// Why a clipboard configuration is rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardConfigError {
    InvalidMaxTransferBytes,
    InvalidListenAddress(String),
    InvalidPeerAddress(String),
    InvalidSuspendConfig(String),
}

impl std::fmt::Display for ClipboardConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidMaxTransferBytes => {
                f.write_str("max transfer must be between 1 byte and 1 GiB")
            }
            Self::InvalidListenAddress(address) => {
                write!(f, "invalid listen address: {address}")
            }
            Self::InvalidPeerAddress(peer) => {
                if peer.trim().is_empty() {
                    f.write_str("peer must be host:port when connecting")
                } else {
                    write!(f, "peer must be host:port when connecting: {peer}")
                }
            }
            Self::InvalidSuspendConfig(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for ClipboardConfigError {}

/// Why a configuration is rejected. `Display` is the stable English
/// diagnostic shared by the host, IPC and logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    UnsupportedVersion,
    InvalidLanguage,
    TooManyProfiles,
    IdleTimeout,
    /// The recent-projects shortcut does not parse; carries the parser reason.
    LauncherShortcut(String),
    /// The screenshot shortcut does not parse; carries the parser reason.
    ScreenshotShortcut(String),
    /// The emoji picker shortcut does not parse; carries the parser reason.
    EmojiShortcut(String),
    /// The memos shortcut does not parse; carries the parser reason.
    MemosShortcut(String),
    /// The developer tools shortcut does not parse; carries the parser reason.
    DevToolsShortcut(String),
    /// A profile shortcut does not parse: profile id and parser reason.
    ProfileShortcut(String, String),
    QuakeDimensions(String),
    InvalidProfileId(String),
    InvalidNameOrMatcher(String),
    DuplicateShortcut(String),
    LaunchCandidates(String),
    InvalidLaunchCommand(String),
    InvalidVsCodePath,
    InvalidScreenshotSaveDir,
    InvalidOcrMirror,
    InvalidOcrSystemLanguage,
    InvalidEmojiSemanticMirror,
    InvalidEmojiIdleMinutes,
    InvalidMemosDataDir,
    InvalidMemosSyncRepo,
    InvalidMemosSyncBranch,
    InvalidMemosSyncInterval,
    Clipboard(ClipboardConfigError),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedVersion => {
                f.write_str("Unsupported configuration version / 不支持的配置版本")
            }
            Self::InvalidLanguage => f.write_str("Invalid language"),
            Self::TooManyProfiles => f.write_str("At most 100 application profiles are supported"),
            Self::IdleTimeout => f.write_str("UI idle timeout must be between 0 and 3600 seconds"),
            Self::LauncherShortcut(error)
            | Self::ScreenshotShortcut(error)
            | Self::EmojiShortcut(error)
            | Self::MemosShortcut(error)
            | Self::DevToolsShortcut(error)
            | Self::ProfileShortcut(_, error) => f.write_str(error),
            Self::QuakeDimensions(id) => write!(
                f,
                "{id}: Quake dimensions must be between 10 and 100 percent / 下拉窗口宽高须为 10–100%"
            ),
            Self::InvalidProfileId(id) => write!(f, "Invalid or duplicate profile id: {id}"),
            Self::InvalidNameOrMatcher(id) => write!(f, "Invalid name or matcher: {id}"),
            Self::DuplicateShortcut(hotkey) => write!(f, "Duplicate shortcut: {hotkey}"),
            Self::LaunchCandidates(_) => f.write_str("Each profile needs 1–8 launch candidates"),
            Self::InvalidLaunchCommand(id) => write!(f, "Invalid launch command: {id}"),
            Self::InvalidVsCodePath => f.write_str("Invalid VS Code override"),
            Self::InvalidScreenshotSaveDir => f.write_str("Invalid screenshot save directory"),
            Self::InvalidOcrMirror => f.write_str("Invalid OCR mirror URL"),
            Self::InvalidOcrSystemLanguage => f.write_str("Invalid system OCR language tag"),
            Self::InvalidEmojiSemanticMirror => f.write_str("Invalid Emoji semantic mirror URL"),
            Self::InvalidEmojiIdleMinutes => {
                f.write_str("Emoji semantic idle timeout must be between 0 and 120 minutes")
            }
            Self::InvalidMemosDataDir => f.write_str("Invalid memos data directory"),
            Self::InvalidMemosSyncRepo => f.write_str("Invalid memos sync repository URL"),
            Self::InvalidMemosSyncBranch => f.write_str("Invalid memos sync branch"),
            Self::InvalidMemosSyncInterval => {
                f.write_str("Memos sync interval must be between 0 and 1440 minutes")
            }
            Self::Clipboard(reason) => write!(f, "Clipboard: {reason}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Validates with the stable English diagnostic used by the host and IPC.
    pub fn validate(&self) -> Result<(), String> {
        self.check().map_err(|error| error.to_string())
    }

    /// Validates and keeps the reason, so a UI can present it in its own language.
    pub fn check(&self) -> Result<(), ConfigError> {
        if self.schema_version != 2 {
            return Err(ConfigError::UnsupportedVersion);
        }
        if !matches!(self.general.language.as_str(), "zh-CN" | "en") {
            return Err(ConfigError::InvalidLanguage);
        }
        if self.windows.profiles.len() > 100 {
            return Err(ConfigError::TooManyProfiles);
        }
        if self.ui.idle_seconds > 3600 {
            return Err(ConfigError::IdleTimeout);
        }
        let mut hotkeys = HashSet::new();
        if self.projects.enabled {
            let launcher =
                HotkeySpec::parse(&self.projects.hotkey).map_err(ConfigError::LauncherShortcut)?;
            hotkeys.insert(launcher.canonical());
        } else if !self.projects.hotkey.is_empty() {
            HotkeySpec::parse(&self.projects.hotkey).map_err(ConfigError::LauncherShortcut)?;
        }
        if !self.screenshot.hotkey.is_empty() {
            let shot_key = HotkeySpec::parse(&self.screenshot.hotkey)
                .map_err(ConfigError::ScreenshotShortcut)?;
            if self.screenshot.enabled && !hotkeys.insert(shot_key.canonical()) {
                return Err(ConfigError::DuplicateShortcut(
                    self.screenshot.hotkey.clone(),
                ));
            }
        }
        if !self.memos.hotkey.is_empty() {
            let memo_key =
                HotkeySpec::parse(&self.memos.hotkey).map_err(ConfigError::MemosShortcut)?;
            if self.memos.enabled && !hotkeys.insert(memo_key.canonical()) {
                return Err(ConfigError::DuplicateShortcut(self.memos.hotkey.clone()));
            }
        }
        if !self.devtools.hotkey.is_empty() {
            let devtools_key =
                HotkeySpec::parse(&self.devtools.hotkey).map_err(ConfigError::DevToolsShortcut)?;
            if self.devtools.enabled && !hotkeys.insert(devtools_key.canonical()) {
                return Err(ConfigError::DuplicateShortcut(self.devtools.hotkey.clone()));
            }
        }
        if self
            .memos
            .data_dir
            .as_ref()
            .is_some_and(|s| s.contains('\0') || s.len() > 4096)
        {
            return Err(ConfigError::InvalidMemosDataDir);
        }
        if self.memos.sync_repo_url.as_ref().is_some_and(|s| {
            let trimmed = s.trim();
            !trimmed.is_empty()
                && (trimmed.len() > 512
                    || trimmed.starts_with('-')
                    || trimmed.bytes().any(|b| b == 0 || b.is_ascii_control()))
        }) {
            return Err(ConfigError::InvalidMemosSyncRepo);
        }
        let branch = self.memos.sync_branch.trim();
        if branch.is_empty()
            || branch.len() > 128
            || branch.starts_with('-')
            || branch.contains("..")
            || branch.contains(' ')
            || branch.bytes().any(|b| b == 0 || b.is_ascii_control())
        {
            return Err(ConfigError::InvalidMemosSyncBranch);
        }
        if self.memos.sync_interval_minutes > 1440 {
            return Err(ConfigError::InvalidMemosSyncInterval);
        }
        if self
            .screenshot
            .quick_save_dir
            .as_ref()
            .is_some_and(|s| s.contains('\0') || s.len() > 4096)
        {
            return Err(ConfigError::InvalidScreenshotSaveDir);
        }
        if self.screenshot.ocr_mirror.as_ref().is_some_and(|s| {
            let trimmed = s.trim();
            !trimmed.is_empty()
                && ((!trimmed.starts_with("https://") && !trimmed.starts_with("http://"))
                    || trimmed.len() > 512
                    || trimmed.bytes().any(|b| b == 0 || b.is_ascii_control()))
        }) {
            return Err(ConfigError::InvalidOcrMirror);
        }
        if self
            .screenshot
            .ocr_system_language
            .as_ref()
            .is_some_and(|s| {
                let trimmed = s.trim();
                !trimmed.is_empty()
                    && (trimmed.len() > 35
                        || !trimmed
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
            })
        {
            return Err(ConfigError::InvalidOcrSystemLanguage);
        }
        if !self.emoji.hotkey.is_empty() {
            let emoji_key =
                HotkeySpec::parse(&self.emoji.hotkey).map_err(ConfigError::EmojiShortcut)?;
            if self.emoji.enabled && !hotkeys.insert(emoji_key.canonical()) {
                return Err(ConfigError::DuplicateShortcut(self.emoji.hotkey.clone()));
            }
        }
        if self.emoji.semantic_idle_minutes > 120 {
            return Err(ConfigError::InvalidEmojiIdleMinutes);
        }
        if self.emoji.semantic_mirror.as_ref().is_some_and(|s| {
            let trimmed = s.trim();
            !trimmed.is_empty()
                && ((!trimmed.starts_with("https://") && !trimmed.starts_with("http://"))
                    || trimmed.len() > 512
                    || trimmed.bytes().any(|b| b == 0 || b.is_ascii_control()))
        }) {
            return Err(ConfigError::InvalidEmojiSemanticMirror);
        }
        let mut ids = HashSet::new();
        for p in &self.windows.profiles {
            if !(10..=100).contains(&p.quake.width_percent)
                || !(10..=100).contains(&p.quake.height_percent)
            {
                return Err(ConfigError::QuakeDimensions(p.id.clone()));
            }
            if p.id.is_empty()
                || p.id.len() > 64
                || !p
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                || !ids.insert(p.id.to_ascii_lowercase())
            {
                return Err(ConfigError::InvalidProfileId(p.id.clone()));
            }
            if p.name.trim().is_empty()
                || p.name.len() > 160
                || p.matcher.trim().is_empty()
                || p.matcher.len() > 1024
                || p.matcher.contains('\0')
            {
                return Err(ConfigError::InvalidNameOrMatcher(p.id.clone()));
            }
            let key = if p.hotkey.is_empty() {
                None
            } else {
                Some(
                    HotkeySpec::parse(&p.hotkey)
                        .map_err(|error| ConfigError::ProfileShortcut(p.id.clone(), error))?
                        .canonical(),
                )
            };
            if self.windows.enabled
                && p.enabled
                && p.platform == Platform::current()
                && key.is_some_and(|k| !hotkeys.insert(k))
            {
                return Err(ConfigError::DuplicateShortcut(p.hotkey.clone()));
            }
            if p.launch.is_empty() || p.launch.len() > 8 {
                return Err(ConfigError::LaunchCandidates(p.id.clone()));
            }
            for command in &p.launch {
                if command.executable.trim().is_empty()
                    || command.executable.len() > 4096
                    || command.args.len() > 128
                    || command.executable.contains('\0')
                    || command
                        .args
                        .iter()
                        .any(|a| a.contains('\0') || a.len() > 32768)
                    || command
                        .cwd
                        .as_ref()
                        .is_some_and(|s| s.contains('\0') || s.len() > 4096)
                {
                    return Err(ConfigError::InvalidLaunchCommand(p.id.clone()));
                }
            }
        }
        if self
            .projects
            .vscode_path
            .as_ref()
            .is_some_and(|s| s.contains('\0') || s.len() > 4096)
        {
            return Err(ConfigError::InvalidVsCodePath);
        }
        if self.clipboard.max_transfer_bytes == 0
            || self.clipboard.max_transfer_bytes > 1024 * 1024 * 1024
        {
            return Err(ConfigError::Clipboard(
                ClipboardConfigError::InvalidMaxTransferBytes,
            ));
        }
        if !is_valid_clipboard_address_chars(&self.clipboard.listen) {
            return Err(ConfigError::Clipboard(
                ClipboardConfigError::InvalidListenAddress(self.clipboard.listen.clone()),
            ));
        }
        if !is_valid_clipboard_address_chars(&self.clipboard.peer) {
            return Err(ConfigError::Clipboard(
                ClipboardConfigError::InvalidPeerAddress(self.clipboard.peer.clone()),
            ));
        }
        if self.clipboard.suspend.processes.len() > 128 {
            return Err(ConfigError::Clipboard(
                ClipboardConfigError::InvalidSuspendConfig(
                    "at most 128 suspend processes are supported".into(),
                ),
            ));
        }
        if self.clipboard.suspend.uu_child.len() > 64 {
            return Err(ConfigError::Clipboard(
                ClipboardConfigError::InvalidSuspendConfig(
                    "at most 64 uu_child processes are supported".into(),
                ),
            ));
        }
        for name in self
            .clipboard
            .suspend
            .processes
            .iter()
            .chain(self.clipboard.suspend.uu_child.iter())
        {
            if name.trim().is_empty()
                || name.len() > 256
                || name.bytes().any(|b| b == 0 || b.is_ascii_control())
            {
                return Err(ConfigError::Clipboard(
                    ClipboardConfigError::InvalidSuspendConfig(format!(
                        "invalid suspend process name: {name}"
                    )),
                ));
            }
        }
        if self.clipboard.enabled {
            match self.clipboard.role {
                ClipboardRole::Listen
                    if self
                        .clipboard
                        .listen
                        .parse::<std::net::SocketAddr>()
                        .is_err() =>
                {
                    return Err(ConfigError::Clipboard(
                        ClipboardConfigError::InvalidListenAddress(self.clipboard.listen.clone()),
                    ));
                }
                ClipboardRole::Connect if !is_valid_peer_address(&self.clipboard.peer) => {
                    return Err(ConfigError::Clipboard(
                        ClipboardConfigError::InvalidPeerAddress(self.clipboard.peer.clone()),
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// True when a clipboard address stays within the 512-byte budget and contains
/// no NUL or ASCII control characters, matching [`Config::check`].
pub fn is_valid_clipboard_address_chars(value: &str) -> bool {
    value.len() <= 512 && !value.bytes().any(|b| b == 0 || b.is_ascii_control())
}

/// True when `peer` is a valid `host:port` (or `[ipv6]:port`) peer address
/// with a non-zero port, matching [`Config::check`].
pub fn is_valid_peer_address(peer: &str) -> bool {
    if peer.is_empty()
        || peer.len() > 512
        || peer
            .bytes()
            .any(|b| b == 0 || b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return false;
    }
    let (host, port_str) = if let Some(rest) = peer.strip_prefix('[') {
        let Some((ipv6, port)) = rest.split_once("]:") else {
            return false;
        };
        if ipv6.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        (ipv6, port)
    } else {
        let Some((host, port)) = peer.rsplit_once(':') else {
            return false;
        };
        if host.is_empty() || host.contains([':', '[', ']']) {
            return false;
        }
        (host, port)
    };
    if host.is_empty() || port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    matches!(port_str.parse::<u16>(), Ok(1..=65535))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeySpec {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_key: bool,
    pub key: String,
}
impl HotkeySpec {
    pub fn parse(value: &str) -> Result<Self, String> {
        let mut out = Self {
            ctrl: false,
            alt: false,
            shift: false,
            super_key: false,
            key: String::new(),
        };
        for token in value.split('+').map(str::trim) {
            if token.is_empty() {
                return Err("Shortcut contains an empty key or modifier".into());
            }
            match token.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => {
                    if out.ctrl {
                        return Err("Duplicate modifier".into());
                    }
                    out.ctrl = true;
                }
                "alt" | "option" => {
                    if out.alt {
                        return Err("Duplicate modifier".into());
                    }
                    out.alt = true;
                }
                "shift" => {
                    if out.shift {
                        return Err("Duplicate modifier".into());
                    }
                    out.shift = true;
                }
                "super" | "win" | "meta" | "cmd" | "command" => {
                    if out.super_key {
                        return Err("Duplicate modifier".into());
                    }
                    out.super_key = true;
                }
                _ => {
                    if !out.key.is_empty() {
                        return Err("Shortcut must contain exactly one key".into());
                    }
                    out.key = token.to_ascii_uppercase();
                }
            }
        }
        let function_number = out
            .key
            .strip_prefix('F')
            .and_then(|x| x.parse::<u8>().ok())
            .filter(|n| (1..=24).contains(n));
        if let Some(number) = function_number {
            out.key = format!("F{number}");
        }
        let function = function_number.is_some();
        let ordinary = out.key.len() == 1 && out.key.bytes().all(|b| b.is_ascii_alphanumeric())
            || matches!(out.key.as_str(), "SPACE" | "TAB" | "ENTER" | "ESCAPE");
        if !(function || ordinary)
            || (!function && !(out.ctrl || out.alt || out.shift || out.super_key))
        {
            return Err(format!(
                "Invalid shortcut: {value}. Use modifiers + A–Z/0–9/Space/Tab/Enter/Escape, or F1–F24."
            ));
        }
        Ok(out)
    }
    pub fn canonical(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.super_key {
            parts.push("Super");
        }
        parts.push(&self.key);
        parts.join("+")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wezterm_dropdown_recognition_uses_program_names_not_profile_labels() {
        let mut profile = AppProfile::wezterm(Platform::Windows);
        profile.name = "My terminal".into();
        profile.matcher = "a-user-supplied-match".into();
        for executable in [
            "wezterm",
            "wezterm.exe",
            "wezterm-gui",
            "WezTerm-GUI.EXE",
            r"%ProgramFiles%\WezTerm\wezterm-gui.exe",
            "C:/Apps/WezTerm/wezterm.exe",
        ] {
            profile.launch[0].executable = executable.into();
            assert!(profile.is_windows_wezterm(), "{executable}");
        }
        for executable in [
            "",
            "my-wezterm.exe",
            "wezterm.exe.bat",
            "cmd.exe",
            "WezTerm.app",
        ] {
            profile.launch[0].executable = executable.into();
            assert!(!profile.is_windows_wezterm(), "{executable}");
        }
        profile.launch[0].executable = "wezterm-gui.exe".into();
        profile.launch.push(LaunchCommand {
            executable: "pwsh.exe".into(),
            args: vec![],
            cwd: None,
        });
        assert!(!profile.is_windows_wezterm());
        profile.launch.clear();
        assert!(!profile.is_windows_wezterm());
        assert!(!AppProfile::wezterm(Platform::Linux).is_windows_wezterm());
        assert!(!AppProfile::wezterm(Platform::Macos).is_windows_wezterm());
    }

    #[test]
    fn wezterm_preset_enables_a_windows_dropdown_without_migrating_saved_profiles() {
        let mut profile = AppProfile::wezterm(Platform::Windows);
        assert!(profile.quake.enabled);
        assert!(profile.hotkey.is_empty());
        assert_eq!(profile.quake.edge, QuakeEdge::Top);
        assert_eq!(
            (profile.quake.width_percent, profile.quake.height_percent),
            (100, 50)
        );
        assert!(!AppProfile::wezterm(Platform::Linux).quake.enabled);
        assert!(!AppProfile::wezterm(Platform::Macos).quake.enabled);

        profile.quake.enabled = false;
        profile.hotkey = "Ctrl+Alt+T".into();
        profile.launch[0].args = vec!["start".into(), "--cwd".into(), "D:/Work/My Project".into()];
        let saved = serde_json::to_string(&profile).unwrap();
        assert_eq!(serde_json::from_str::<AppProfile>(&saved).unwrap(), profile);
    }

    #[test]
    fn shortcut_aliases_normalize_and_ambiguous_keys_are_rejected() {
        assert_eq!(
            HotkeySpec::parse("command + control + f01")
                .unwrap()
                .canonical(),
            "Ctrl+Super+F1"
        );
        for key in [
            "",
            "Ctrl++F3",
            "+F3",
            "F3+",
            "Ctrl+Control+K",
            "A",
            "F25",
            "Ctrl+A+B",
        ] {
            assert!(HotkeySpec::parse(key).is_err(), "{key}");
        }
    }
    #[test]
    fn active_shortcut_conflicts_and_duplicate_ids_are_rejected() {
        let mut config = Config::default();
        config.windows.profiles[0].hotkey = config.projects.hotkey.clone();
        assert!(config.validate().is_err());
        config.windows.profiles[0].enabled = false;
        assert!(config.validate().is_ok());
        config.windows.profiles[1].id = config.windows.profiles[0].id.to_uppercase();
        assert!(config.validate().is_err());
    }

    fn legacy_value() -> serde_json::Value {
        let mut value = serde_json::json!({
            "schema_version": 1,
            "language": "zh-CN",
            "theme": "system",
            "launcher_hotkey": "Ctrl+Alt+Space",
            "autostart": false,
            "projects_enabled": true,
            "windows_enabled": true,
            "ui_idle_seconds": 0,
            "vscode_path_override": null,
            "profiles": serde_json::to_value(Config::default().windows.profiles).unwrap(),
        });
        value.as_object_mut().unwrap().remove("theme");
        for profile in value["profiles"].as_array_mut().unwrap() {
            profile.as_object_mut().unwrap().remove("quake");
        }
        value
    }

    #[test]
    fn legacy_configuration_keeps_normal_windows_and_migrates_to_grouped_schema() {
        let config: Config = serde_json::from_value(legacy_value()).unwrap();
        config.validate().unwrap();
        assert_eq!(config.schema_version, 2);
        assert_eq!(config.general.theme, ThemePreference::System);
        assert!(
            config
                .windows
                .profiles
                .iter()
                .all(|p| p.quake == QuakeConfig::default())
        );
        let encoded = serde_json::to_value(&config).unwrap();
        assert_eq!(encoded["schema_version"], 2);
        assert!(encoded.get("language").is_none());
        assert_eq!(encoded["general"]["language"], "zh-CN");
        let partial: QuakeConfig = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert!(partial.enabled);
        assert_eq!(partial.edge, QuakeEdge::Top);
        assert_eq!(partial.alignment, QuakeAlignment::Center);
        assert_eq!(partial.monitor, QuakeMonitor::Cursor);
        assert_eq!((partial.width_percent, partial.height_percent), (100, 50));
        assert!(!partial.always_on_top);
        assert!(!partial.hide_on_focus_loss);
    }

    #[test]
    fn typed_validation_keeps_the_english_host_diagnostics() {
        let mut config = Config::default();
        config.ui.idle_seconds = 3601;
        assert_eq!(config.check(), Err(ConfigError::IdleTimeout));
        assert_eq!(
            config.validate().unwrap_err(),
            "UI idle timeout must be between 0 and 3600 seconds"
        );
        let mut config = Config::default();
        config.windows.profiles[0].id = "bad id".into();
        assert_eq!(
            config.check(),
            Err(ConfigError::InvalidProfileId("bad id".into()))
        );
        assert_eq!(
            config.validate().unwrap_err(),
            "Invalid or duplicate profile id: bad id"
        );
        config.windows.profiles[0].id = "app".into();
        config.projects.vscode_path = Some("bad\0path".into());
        assert_eq!(config.check(), Err(ConfigError::InvalidVsCodePath));
        assert_eq!(config.validate().unwrap_err(), "Invalid VS Code override");
    }

    #[test]
    fn grouped_configuration_fills_missing_components() {
        let config: Config =
            serde_json::from_str(r#"{"schema_version":2,"general":{"language":"en"}}"#).unwrap();
        config.validate().unwrap();
        assert_eq!(config.general.language, "en");
        assert_eq!(config.general.theme, ThemePreference::System);
        assert!(config.projects.enabled);
        assert_eq!(config.projects.hotkey, "Ctrl+Alt+Space");
        assert!(config.windows.enabled);
        assert!(!config.windows.profiles.is_empty());
        assert_eq!(config.ui.idle_seconds, 0);
    }

    #[test]
    fn missing_schema_version_and_unknown_fields_are_still_rejected() {
        let mut missing = legacy_value();
        missing.as_object_mut().unwrap().remove("schema_version");
        let missing: Config = serde_json::from_value(missing).unwrap();
        assert!(missing.validate().is_err());

        let mut unknown = serde_json::to_value(Config::default()).unwrap();
        unknown["general"]["langauge"] = "en".into();
        assert!(serde_json::from_value::<Config>(unknown).is_err());
    }

    #[test]
    fn theme_and_quake_preferences_round_trip_and_validate_strictly() {
        let mut config = Config {
            general: GeneralConfig {
                theme: ThemePreference::Dark,
                ..Default::default()
            },
            ..Default::default()
        };
        config.windows.profiles[0].quake = QuakeConfig {
            enabled: true,
            edge: QuakeEdge::Right,
            alignment: QuakeAlignment::End,
            width_percent: 35,
            height_percent: 80,
            monitor: QuakeMonitor::Foreground,
            always_on_top: true,
            hide_on_focus_loss: true,
        };
        config.validate().unwrap();
        let encoded = serde_json::to_string(&config).unwrap();
        assert!(encoded.contains(r#""theme":"dark""#));
        assert_eq!(serde_json::from_str::<Config>(&encoded).unwrap(), config);
        for value in [0, 9, 101, 255] {
            let mut bad = config.clone();
            bad.windows.profiles[0].quake.width_percent = value;
            assert!(bad.validate().is_err());
            bad.windows.profiles[0].quake.width_percent = 50;
            bad.windows.profiles[0].quake.height_percent = value;
            assert!(bad.validate().is_err());
        }
        assert!(serde_json::from_str::<QuakeConfig>(r#"{"edge":"diagonal"}"#).is_err());
        assert!(serde_json::from_str::<QuakeConfig>(r#"{"heigth_percent":50}"#).is_err());
        assert!(serde_json::from_str::<Config>(r#"{"theme":"auto"}"#).is_err());
    }

    #[test]
    fn clipboard_defaults_load_for_old_configs_and_round_trip() {
        let parsed: Config = serde_json::from_str(r#"{"schema_version":2}"#).unwrap();
        assert_eq!(parsed.clipboard, ClipboardSyncConfig::default());
        assert!(!parsed.clipboard.enabled);
        let encoded = serde_json::to_string(&parsed).unwrap();
        assert!(encoded.contains(r#""clipboard""#));
        assert_eq!(serde_json::from_str::<Config>(&encoded).unwrap(), parsed);
    }

    #[test]
    fn a_legacy_clipboard_mode_loads_and_is_dropped_on_save() {
        let parsed: Config = serde_json::from_str(
            r#"{"schema_version":2,"clipboard":{"enabled":true,"mode":"on_paste"}}"#,
        )
        .unwrap();
        assert!(parsed.clipboard.enabled);
        let encoded = serde_json::to_value(&parsed).unwrap();
        assert!(encoded["clipboard"].get("mode").is_none(), "{encoded}");
    }

    #[test]
    fn clipboard_validation_checks_limit_and_role_addresses() {
        let mut config = Config::default();
        config.clipboard.max_transfer_bytes = 0;
        assert_eq!(
            config.check(),
            Err(ConfigError::Clipboard(
                ClipboardConfigError::InvalidMaxTransferBytes
            ))
        );
        config.clipboard.max_transfer_bytes = 1024 * 1024 * 1024 + 1;
        assert_eq!(
            config.check(),
            Err(ConfigError::Clipboard(
                ClipboardConfigError::InvalidMaxTransferBytes
            ))
        );

        config.clipboard.max_transfer_bytes = 1024 * 1024 * 1024;
        config.clipboard.enabled = true;
        config.clipboard.role = ClipboardRole::Listen;
        config.clipboard.listen = "not-an-address".into();
        assert_eq!(
            config.check(),
            Err(ConfigError::Clipboard(
                ClipboardConfigError::InvalidListenAddress("not-an-address".into())
            ))
        );
        config.clipboard.listen = "127.0.0.1:24802".into();
        assert!(config.check().is_ok());

        config.clipboard.role = ClipboardRole::Connect;
        for invalid in [
            "",
            ":",
            "u26",
            "host:",
            ":24802",
            "host:abc",
            "host:0",
            "host:70000",
            "host:+24802",
            "[::1]",
            "[not-ipv6]:24802",
            "192.168.1.2:24802 ",
            "192.168.1.2:24802\0",
        ] {
            config.clipboard.peer = invalid.into();
            assert!(
                matches!(
                    config.check(),
                    Err(ConfigError::Clipboard(
                        ClipboardConfigError::InvalidPeerAddress(_)
                    ))
                ),
                "expected error for peer {invalid:?}"
            );
        }
        for valid in [
            "192.168.62.38:24802",
            "workstation.local:24802",
            "[::1]:24802",
        ] {
            config.clipboard.peer = valid.into();
            assert!(config.check().is_ok(), "expected ok for peer {valid:?}");
        }

        config.clipboard.suspend.processes.push("bad\0proc".into());
        assert!(matches!(
            config.check(),
            Err(ConfigError::Clipboard(
                ClipboardConfigError::InvalidSuspendConfig(_)
            ))
        ));
    }

    #[test]
    fn disabled_projects_module_releases_launcher_shortcut_and_allows_empty() {
        let mut config = Config::default();
        config.projects.enabled = false;
        config.windows.profiles[0].hotkey = config.projects.hotkey.clone();
        assert!(config.check().is_ok());
        config.projects.hotkey.clear();
        assert!(config.check().is_ok());
        config.projects.hotkey = "not-a-key".into();
        assert!(matches!(
            config.check(),
            Err(ConfigError::LauncherShortcut(_))
        ));
    }

    #[test]
    fn screenshot_config_defaults_and_validates_shortcuts_and_mirror() {
        let mut config = Config::default();
        assert!(config.screenshot.enabled);
        assert_eq!(config.screenshot.hotkey, "Ctrl+Alt+A");
        assert_eq!(config.screenshot.quick_save_format, ScreenshotFormat::Png);
        assert!(config.check().is_ok());

        // Colliding with launcher shortcut fails when enabled, succeeds when disabled.
        config.screenshot.hotkey = config.projects.hotkey.clone();
        assert!(matches!(
            config.check(),
            Err(ConfigError::DuplicateShortcut(_))
        ));
        config.screenshot.enabled = false;
        assert!(config.check().is_ok());

        // Invalid OCR mirror URL rejected.
        config.screenshot.ocr_mirror = Some("ftp://bad-mirror".into());
        assert_eq!(config.check(), Err(ConfigError::InvalidOcrMirror));
        config.screenshot.ocr_mirror = Some("https://hf-mirror.com".into());
        assert!(config.check().is_ok());

        // OCR model defaults and cross-platform resolution.
        assert_eq!(config.screenshot.ocr_model, OcrModel::PpOcrV6Medium);
        assert!(!config.screenshot.ocr_doc_orientation);
        assert!(!config.screenshot.ocr_textline_orientation);
        assert_eq!(
            OcrModel::SystemNative.resolve_for(Platform::Linux),
            (OcrModel::PpOcrV6Medium, true)
        );
        assert_eq!(
            OcrModel::SystemNative.resolve_for(Platform::Windows),
            (OcrModel::SystemNative, false)
        );
        assert_eq!(
            OcrModel::SystemNative.resolve_for(Platform::Macos),
            (OcrModel::SystemNative, false)
        );

        // System OCR language tag validation.
        config.screenshot.ocr_system_language = Some("zh-Hans-CN".into());
        assert!(config.check().is_ok());
        config.screenshot.ocr_system_language = Some("bad lang!".into());
        assert_eq!(config.check(), Err(ConfigError::InvalidOcrSystemLanguage));
        config.screenshot.ocr_system_language = None;
        assert!(config.check().is_ok());

        // Legacy screenshot section without ocr_model deserializes cleanly to defaults.
        let legacy_ss: Config = serde_json::from_str(
            r#"{"schema_version":2,"screenshot":{"enabled":true,"hotkey":"Ctrl+Alt+A","quick_save_format":"png"}}"#,
        )
        .unwrap();
        assert_eq!(legacy_ss.screenshot.ocr_model, OcrModel::PpOcrV6Medium);
        assert!(!legacy_ss.screenshot.ocr_doc_orientation);
        assert!(!legacy_ss.screenshot.ocr_textline_orientation);

        // Every OcrModel round-trips via id and serde.
        for model in OcrModel::ALL {
            assert_eq!(OcrModel::from_id(model.id()), Some(*model));
            let json = serde_json::to_string(model).unwrap();
            assert_eq!(json, format!("\"{}\"", model.id()));
            assert_eq!(serde_json::from_str::<OcrModel>(&json).unwrap(), *model);
        }
    }

    #[test]
    fn legacy_schema_one_with_clipboard_migrates_to_schema_two() {
        let parsed: Config = serde_json::from_str(
            r#"{"schema_version":1,"language":"en","clipboard":{"enabled":true,"role":"connect","peer":"192.168.62.38:24802"}}"#,
        )
        .unwrap();
        assert_eq!(parsed.schema_version, 2);
        assert!(parsed.clipboard.enabled);
        assert_eq!(parsed.clipboard.role, ClipboardRole::Connect);
        assert_eq!(serde_json::to_value(&parsed).unwrap()["schema_version"], 2);
    }

    #[test]
    fn memos_config_defaults_unbound_and_validates_fields() {
        let mut config = Config::default();
        assert!(config.memos.enabled);
        assert!(config.memos.hotkey.is_empty());
        assert_eq!(config.memos.sync_branch, "main");
        assert_eq!(config.memos.sync_interval_minutes, 10);
        assert!(config.check().is_ok());

        config.memos.hotkey = config.projects.hotkey.clone();
        assert!(matches!(
            config.check(),
            Err(ConfigError::DuplicateShortcut(_))
        ));
        config.memos.hotkey = "Ctrl+Alt+M".into();
        assert!(config.check().is_ok());

        config.memos.sync_branch = "bad..branch".into();
        assert_eq!(config.check(), Err(ConfigError::InvalidMemosSyncBranch));
        config.memos.sync_branch = "main".into();

        config.memos.sync_interval_minutes = 2000;
        assert_eq!(config.check(), Err(ConfigError::InvalidMemosSyncInterval));
    }

    #[test]
    fn emoji_config_defaults_and_validates_shortcuts_mirror_and_idle() {
        let mut config = Config::default();
        assert!(config.emoji.enabled);
        assert_eq!(config.emoji.hotkey, "Ctrl+Alt+E");
        assert_eq!(config.emoji.output_mode, EmojiOutputMode::AutoPaste);
        assert_eq!(config.emoji.skin_tone, EmojiSkinTone::Default);
        assert_eq!(config.emoji.semantic_idle_minutes, 5);
        assert!(config.check().is_ok());

        config.emoji.hotkey = config.projects.hotkey.clone();
        assert!(matches!(
            config.check(),
            Err(ConfigError::DuplicateShortcut(_))
        ));
        config.emoji.enabled = false;
        assert!(config.check().is_ok());

        config.emoji.semantic_mirror = Some("ftp://bad".into());
        assert_eq!(config.check(), Err(ConfigError::InvalidEmojiSemanticMirror));
        config.emoji.semantic_mirror = Some("https://hf-mirror.com".into());
        assert!(config.check().is_ok());

        config.emoji.semantic_idle_minutes = 121;
        assert_eq!(config.check(), Err(ConfigError::InvalidEmojiIdleMinutes));
    }
}
