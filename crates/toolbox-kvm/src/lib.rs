//! Clean-room Rust KVM (keyboard & mouse sharing) engine for Sean Toolbox.

pub mod backend;
pub mod hid;
pub mod protocol;
pub mod service;
pub mod state;
pub mod topology;
pub mod win_ipc;

pub use backend::{
    CaptureBackend, CaptureEvent, EmulateBackend, FakeCaptureBackend, FakeEmulateBackend,
    PlatformCapabilities,
};
pub use protocol::{DisplayRect, Edge, KVM_PROTO_VERSION, KvmMessage, MouseButton};
pub use service::{KvmHandle, KvmPeerRuntime, KvmSettings, KvmStatus, PeerResolver, start};
pub use state::{HubRouter, RouterAction};
pub use topology::{EdgeSegment, GridTopology, SwitchGuard};
