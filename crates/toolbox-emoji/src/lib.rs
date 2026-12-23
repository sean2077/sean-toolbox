//! Offline two-tier smart emoji search, native color rasterization, personal state,
//! and cross-platform clipboard/auto-paste output.

pub mod catalog;
pub mod output;
pub mod render;
pub mod search;
pub mod semantic;
pub mod state;

pub use catalog::{Catalog, EmojiCategory, EmojiEntry, SkinTone, format_codepoints};
pub use output::{OutputOutcome, copy_text, emit_emoji};
pub use render::{ColorEmojiRasterizer, RasterizedEmoji};
pub use search::{
    BrowseTab, MatchSource, SearchHit, browse, lexical_search, rrf_fuse, should_run_semantic,
};
pub use semantic::{
    DownloadProgress, SemanticEngine, SemanticModelInfo, all_model_statuses, default_models_root,
    delete_model, download_and_index, expected_total_bytes, model_status, pack_dir,
    resolve_installed_model,
};
pub use state::{EmojiState, UsageEntry, default_state_path, now_epoch_secs};
