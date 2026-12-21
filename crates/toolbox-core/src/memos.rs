//! Shared configuration, data models and IPC commands for memo quick-paste.

use serde::{Deserialize, Serialize};

pub const MEMO_SCHEMA_VERSION: u32 = 1;
pub const MAX_MEMO_TEXT_BYTES: usize = 512 * 1024;
pub const MAX_MEMO_IMAGE_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_MEMO_TITLE_CHARS: usize = 200;
pub const MAX_MEMO_TAGS: usize = 32;
pub const MAX_MEMO_TAG_CHARS: usize = 40;
pub const CONFLICT_COPY_TAG: &str = "冲突副本";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemosConfig {
    pub enabled: bool,
    pub hotkey: String,
    pub data_dir: Option<String>,
    pub sync_repo_url: Option<String>,
    pub sync_branch: String,
    pub sync_interval_minutes: u32,
}

impl Default for MemosConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hotkey: String::new(),
            data_dir: None,
            sync_repo_url: None,
            sync_branch: "main".into(),
            sync_interval_minutes: 10,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoKind {
    #[default]
    Text,
    Code,
    Image,
}

impl MemoKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Code => "code",
            Self::Image => "image",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoSortMode {
    #[default]
    Frecency,
    Updated,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoPasteMode {
    #[default]
    AutoPaste,
    ShiftPaste,
    CopyOnly,
    /// Append this memo's text to the current clipboard separated by a newline.
    CopyAppend,
    /// Flatten multi-line text/code into a single space-joined line and copy.
    CopySingleLine,
    /// Wrap text/code in a fenced Markdown code block and copy.
    CopyMarkdown,
    /// Copy raw text without expanding `{{...}}` template variables.
    CopyRaw,
    /// Copy the on-disk PNG path of an image memo.
    CopyImagePath,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoItem {
    pub id: String,
    pub kind: MemoKind,
    pub title: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_height: Option<u32>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub sensitive: bool,
    #[serde(default)]
    pub local_only: bool,
    #[serde(default)]
    pub expand_template: bool,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<u64>,
    #[serde(default)]
    pub purged: bool,
    #[serde(default)]
    pub content_hash: String,
}

impl Default for MemoItem {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: MemoKind::Text,
            title: String::new(),
            content: String::new(),
            language: None,
            image_hash: None,
            image_width: None,
            image_height: None,
            tags: Vec::new(),
            pinned: false,
            sensitive: false,
            local_only: false,
            expand_template: false,
            created_at: 0,
            updated_at: 0,
            deleted_at: None,
            purged: false,
            content_hash: String::new(),
        }
    }
}

impl MemoItem {
    pub fn is_live(&self) -> bool {
        !self.purged && self.deleted_at.is_none()
    }

    pub fn is_trashed(&self) -> bool {
        !self.purged && self.deleted_at.is_some()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoDraft {
    pub kind: MemoKind,
    pub title: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub sensitive: bool,
    #[serde(default)]
    pub local_only: bool,
    #[serde(default)]
    pub expand_template: bool,
    #[serde(default)]
    pub dedup: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum MemoCommand {
    Status,
    Create { draft: Box<MemoDraft> },
    Update { id: String, draft: Box<MemoDraft> },
    Delete { id: String },
    Restore { id: String },
    Purge { id: String },
    EmptyTrash,
    TogglePin { id: String },
    Paste { id: String, mode: MemoPasteMode },
    CopySnippet { id: String, text: String },
    AuthorizeAutoPaste,
    SyncNow,
    Import { path: String },
    Export { path: String, zip: bool },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoStatus {
    pub enabled: bool,
    pub data_dir: String,
    pub generation: u64,
    pub item_count: usize,
    pub trash_count: usize,
    pub sync_configured: bool,
    pub syncing: bool,
    pub pending_push: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_action_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_of: Option<String>,
    pub message: String,
    pub auto_paste_supported: bool,
    pub wayland_portal_ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}
