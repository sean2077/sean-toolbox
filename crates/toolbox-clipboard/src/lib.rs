//! Cross-machine clipboard bridge for Sean Toolbox (star-hub multi-peer).

pub mod backend;
pub mod cf_html;
#[cfg_attr(not(windows), allow(dead_code))]
mod image_codec;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod model;
pub mod notify;
pub mod platform;
pub mod protocol;
pub mod remote_session;
pub mod service;
pub mod sync;
pub mod transfer;
#[cfg(windows)]
pub mod windows;

pub use backend::{Backend, BackendEvent, FetchError, Fetcher, ReadContent};
pub use model::{BlobMeta, ClipboardContent, DEFAULT_MAX_TRANSFER_BYTES, FileEntry, Manifest};
pub use protocol::{BlobKind, Message, PROTO_VERSION};
pub use remote_session::SuspendSettings;
pub use service::{Handle, Role, Settings, Status, Suppressor, Transfer, default_cache_dir, start};
pub use toolbox_link_net::{crypto, frame};
