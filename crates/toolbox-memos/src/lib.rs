//! Memo quick-paste storage, search, syntax highlighting, backup and Git sync.

pub mod archive;
pub mod git_sync;
pub mod highlight;
pub mod search;
pub mod storage;
pub mod template;

pub use archive::{ImportSummary, export_json, export_zip, import_file};
pub use git_sync::{SyncReport, SyncState, load_sync_state, save_sync_state, sync_repository};
pub use highlight::{CODE_LANGUAGES, HighlightLine, HighlightSpan, TokenKind, highlight_code};
pub use search::{MemoQuery, UsageEntry, UsageMap, collect_tag_counts, pinyin_keys, query_memos};
pub use storage::{
    CreateOutcome, MemoCatalog, MemoStore, normalize_png_bytes, normalize_tags, read_catalog,
    resolve_image_path, sha256_hex, text_content_hash, unix_now,
};
pub use template::{expand_now, expand_template};
