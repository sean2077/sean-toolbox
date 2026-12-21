//! Shared encrypted transport, framing, device identity, and authenticated LAN
//! discovery for Sean Toolbox cross-machine collaboration (`link`).

pub mod crypto;
pub mod discovery;
pub mod frame;
pub mod identity;

pub use crypto::{
    CryptoError, KEY_BYTES, MAX_HANDSHAKE_MESSAGE, Session, generate_key, handshake,
    handshake_with_deadline, read_exact_deadline, read_key, read_packet, read_packet_buffered,
    read_packet_deadline, write_key, write_key_force, write_packet, write_packet_fast,
};
pub use discovery::{
    DEFAULT_DISCOVERY_PORT, DISCOVERY_PROTO_VERSION, DiscoveredHub, DiscoveryAnnouncer,
    DiscoveryScanner, HubBeacon, decode_beacon, encode_beacon,
};
pub use frame::{CHUNK_BYTES, Frame, FrameError, MAX_FRAME_BYTES};
pub use identity::{default_device_id, local_host_name, sanitize_device_id, validate_device_id};
