use crate::Config;
use crate::memos::{MemoCommand, MemoStatus};
use crate::skills::{SkillsCommand, SkillsSnapshot};
use serde::{Deserialize, Serialize};
pub const PROTOCOL_VERSION: u32 = 1;
pub const HOST_ENDPOINT: &str = "sean-toolbox-host-v1";
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiPage {
    #[default]
    Projects,
    Windows,
    Settings,
    Diagnostics,
    Skills,
    Clipboard,
    Screenshot,
    Emoji,
    Memos,
    MemosManager,
    DevTools,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum HostCommand {
    Ping,
    Show(UiPage),
    GetConfig,
    GetSkills,
    Skills(SkillsCommand),
    GetMemos,
    Memo(MemoCommand),
    Clipboard(ClipboardCommand),
    /// Temporarily route this toolbox's registered shortcuts to its recorder.
    /// A matching poll renews the short lease; no persistent setting changes.
    ShortcutCapture {
        token: u64,
        action: ShortcutCaptureAction,
    },
    SaveConfig {
        /// Boxed to keep IPC events small; serde's wire format is unchanged.
        config: Box<Config>,
        expected_revision: u64,
    },
    Toggle {
        id: String,
    },
    /// Start a profile without touching its windows. The Wayland KWin script
    /// uses this because the compositor, not the host, owns the toggle.
    Launch {
        id: String,
    },
    Status,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutCaptureAction {
    Begin,
    Poll,
    End,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardCommand {
    Status,
    /// Delete received files, except a transfer that is still running.
    ClearCache,
    /// Pause reading and writing the clipboard until resumed.
    Pause,
    /// Resume after a manual or automatic pause.
    Resume,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipboardStatus {
    pub enabled: bool,
    pub role: String,
    pub connected: bool,
    pub peer: String,
    pub last_sent: Option<String>,
    pub last_received: Option<String>,
    pub sent_count: u64,
    pub received_count: u64,
    /// A file transfer in progress.
    pub transfer: Option<ClipboardTransfer>,
    /// Bytes in the receive cache.
    pub cache_bytes: u64,
    pub last_error: Option<String>,
    /// The bridge is paused and neither reads nor writes the clipboard.
    pub suspended: bool,
    /// `manual` or the detected remote-control process name.
    pub suspended_by: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardTransfer {
    pub receiving: bool,
    pub done: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutCaptureState {
    pub active: bool,
    pub shortcut: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub version: u32,
    pub command: HostCommand,
}
impl Request {
    pub fn new(command: HostCommand) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            command,
        }
    }
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HostStatus {
    pub process_id: u32,
    pub backend: String,
    pub window_control: bool,
    pub hotkeys: bool,
    pub tray: bool,
    pub warnings: Vec<String>,
    pub last_action: String,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    pub message: String,
    pub config: Option<Config>,
    pub status: Option<HostStatus>,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<SkillsSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_capture: Option<ShortcutCaptureState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipboard: Option<ClipboardStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memos: Option<MemoStatus>,
}
impl Response {
    pub fn success(message: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: message.into(),
            ..Default::default()
        }
    }
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Default::default()
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiRequest {
    pub page: UiPage,
    /// A startup probe acknowledges the UI event loop without activating it again.
    #[serde(default)]
    pub readiness_only: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_ui_requests_remain_normal_activations() {
        let request: UiRequest = serde_json::from_str(r#"{"page":"projects"}"#).unwrap();
        assert_eq!(request.page, UiPage::Projects);
        assert!(!request.readiness_only);
    }

    #[test]
    fn readiness_probe_is_distinct_from_an_activation() {
        let request: UiRequest =
            serde_json::from_str(r#"{"page":"settings","readiness_only":true}"#).unwrap();
        assert_eq!(request.page, UiPage::Settings);
        assert!(request.readiness_only);
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            serde_json::json!({"page": "settings", "readiness_only": true})
        );
    }

    #[test]
    fn responses_without_skills_remain_compatible() {
        let response: Response = serde_json::from_str(
            r#"{"ok":true,"message":"pong","config":null,"status":null,"revision":42}"#,
        )
        .unwrap();
        assert_eq!(response.revision, 42);
        assert!(response.skills.is_none());
        assert!(response.shortcut_capture.is_none());
        assert!(
            serde_json::to_value(response)
                .unwrap()
                .get("skills")
                .is_none()
        );
    }

    #[test]
    fn shortcut_capture_has_an_explicit_additive_wire_contract() {
        let request = Request::new(HostCommand::ShortcutCapture {
            token: 42,
            action: ShortcutCaptureAction::Begin,
        });
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            serde_json::json!({
                "version": 1,
                "command": {"type": "shortcut_capture", "data": {
                    "token": 42, "action": "begin"
                }}
            })
        );
        let response = Response {
            shortcut_capture: Some(ShortcutCaptureState {
                active: true,
                shortcut: Some("Ctrl+Alt+Space".into()),
            }),
            ..Response::success("captured")
        };
        let round_trip: Response =
            serde_json::from_str(&serde_json::to_string(&response).unwrap()).unwrap();
        assert_eq!(round_trip.shortcut_capture, response.shortcut_capture);
    }

    #[test]
    fn skills_commands_have_an_explicit_wire_contract() {
        let request = Request::new(HostCommand::Skills(SkillsCommand::SetDailyUpdate {
            enabled: true,
        }));
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            serde_json::json!({
                "version": 1,
                "command": {"type": "skills", "data": {
                    "type": "set_daily_update", "data": {"enabled": true}
                }}
            })
        );
        let request = Request::new(HostCommand::Skills(SkillsCommand::SetDeployMode {
            mode: crate::skills::SkillDeployMode::Copy,
        }));
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            serde_json::json!({
                "version": 1,
                "command": {"type": "skills", "data": {
                    "type": "set_deploy_mode", "data": {"mode": "copy"}
                }}
            })
        );
        let page: UiRequest = serde_json::from_str(r#"{"page":"skills"}"#).unwrap();
        assert_eq!(page.page, UiPage::Skills);
    }
}
