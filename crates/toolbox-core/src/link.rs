//! Unified cross-machine collaboration (`link`) configuration, commands, and
//! runtime status models covering both KVM input sharing and star-hub clipboard.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const DEFAULT_CLIPBOARD_PORT: u16 = 24802;
pub const DEFAULT_KVM_PORT: u16 = 24803;
pub const DEFAULT_DISCOVERY_PORT: u16 = 24804;
pub const DEFAULT_MAX_TRANSFER_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_PEERS: usize = 32;

/// Process names that keep Link paused while a remote-control session owns the
/// desktop. Host-side processes only; viewer executables are excluded.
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkRole {
    #[default]
    Hub,
    Client,
}

impl LinkRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hub => "hub",
            Self::Client => "client",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LinkDiscoveryConfig {
    pub enabled: bool,
    pub port: u16,
}

impl Default for LinkDiscoveryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            port: DEFAULT_DISCOVERY_PORT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LinkClipboardConfig {
    pub enabled: bool,
    pub max_transfer_bytes: u64,
}

impl Default for LinkClipboardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LinkKvmHotkeys {
    pub lock_to_screen: String,
    pub cycle_screen: String,
    pub emergency_release: String,
}

impl Default for LinkKvmHotkeys {
    fn default() -> Self {
        Self {
            lock_to_screen: "ScrollLock".into(),
            cycle_screen: String::new(),
            emergency_release: "Ctrl+Alt+Shift+Escape".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LinkKvmConfig {
    pub enabled: bool,
    pub prevent_sleep: bool,
    pub wake_on_enter: bool,
    pub switch_delay_ms: u32,
    pub double_tap_ms: u32,
    pub corner_dead_zone_px: u16,
    pub windows_elevated_service: bool,
    pub hotkeys: LinkKvmHotkeys,
}

impl Default for LinkKvmConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            prevent_sleep: true,
            wake_on_enter: true,
            switch_delay_ms: 0,
            double_tap_ms: 0,
            corner_dead_zone_px: 16,
            windows_elevated_service: false,
            hotkeys: LinkKvmHotkeys::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LinkSuspendConfig {
    pub auto: bool,
    pub processes: Vec<String>,
    pub uu_child: Vec<String>,
    pub recover_delay_seconds: u64,
}

impl Default for LinkSuspendConfig {
    fn default() -> Self {
        Self {
            auto: false,
            processes: DEFAULT_REMOTE_PROCESSES
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            uu_child: vec!["ffmpeg".into()],
            recover_delay_seconds: 3,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GridCell {
    pub x: i32,
    pub y: i32,
}

impl GridCell {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModifierKey {
    #[default]
    Ctrl,
    Alt,
    Super,
    Shift,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModifierMap {
    pub ctrl: ModifierKey,
    pub alt: ModifierKey,
    #[serde(rename = "super")]
    pub super_key: ModifierKey,
    pub shift: ModifierKey,
}

impl Default for ModifierMap {
    fn default() -> Self {
        Self::identity()
    }
}

impl ModifierMap {
    pub const fn identity() -> Self {
        Self {
            ctrl: ModifierKey::Ctrl,
            alt: ModifierKey::Alt,
            super_key: ModifierKey::Super,
            shift: ModifierKey::Shift,
        }
    }

    pub const fn swap_ctrl_super() -> Self {
        Self {
            ctrl: ModifierKey::Super,
            alt: ModifierKey::Alt,
            super_key: ModifierKey::Ctrl,
            shift: ModifierKey::Shift,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LinkPeerConfig {
    pub device_id: String,
    pub device_name: String,
    pub cell: GridCell,
    pub kvm_enabled: bool,
    pub clipboard_enabled: bool,
    pub edge_monitor: Option<String>,
    pub switch_hotkey: String,
    pub modifier_map: ModifierMap,
}

impl Default for LinkPeerConfig {
    fn default() -> Self {
        Self {
            device_id: String::new(),
            device_name: String::new(),
            cell: GridCell::new(2, 3),
            kvm_enabled: true,
            clipboard_enabled: true,
            edge_monitor: None,
            switch_hotkey: String::new(),
            modifier_map: ModifierMap::identity(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LinkTopologyConfig {
    pub hub_cell: GridCell,
    pub peers: Vec<LinkPeerConfig>,
}

impl Default for LinkTopologyConfig {
    fn default() -> Self {
        Self {
            hub_cell: GridCell::new(2, 2),
            peers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LinkConfig {
    pub enabled: bool,
    pub device_id: String,
    pub device_name: String,
    pub role: LinkRole,
    pub listen_host: String,
    pub clipboard_port: u16,
    pub kvm_port: u16,
    /// Hub hostname or IP (optional `:port` ignored for dual-port resolution;
    /// plain host/IP is preferred and combined with `clipboard_port`/`kvm_port`).
    pub hub_address: String,
    pub discovery: LinkDiscoveryConfig,
    pub clipboard: LinkClipboardConfig,
    pub kvm: LinkKvmConfig,
    pub suspend: LinkSuspendConfig,
    pub topology: LinkTopologyConfig,
}

impl Default for LinkConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            device_id: String::new(),
            device_name: String::new(),
            role: LinkRole::Hub,
            listen_host: "0.0.0.0".into(),
            clipboard_port: DEFAULT_CLIPBOARD_PORT,
            kvm_port: DEFAULT_KVM_PORT,
            hub_address: String::new(),
            discovery: LinkDiscoveryConfig::default(),
            clipboard: LinkClipboardConfig::default(),
            kvm: LinkKvmConfig::default(),
            suspend: LinkSuspendConfig::default(),
            topology: LinkTopologyConfig::default(),
        }
    }
}

impl LinkConfig {
    /// Format `listen_host:port` safely for IPv4 or IPv6 literals.
    pub fn listen_addr(&self, port: u16) -> String {
        format_host_port(&self.listen_host, port)
    }

    /// Format `hub_address:port` for Client mode, returning empty string when
    /// `hub_address` is blank (relying on LAN discovery).
    pub fn hub_endpoint(&self, port: u16) -> String {
        let host = strip_optional_port(self.hub_address.trim());
        if host.is_empty() {
            String::new()
        } else {
            format_host_port(host, port)
        }
    }

    pub fn validate(&self) -> Result<(), LinkConfigError> {
        if !self.device_id.is_empty() && !is_valid_device_id(&self.device_id) {
            return Err(LinkConfigError::InvalidDeviceId(self.device_id.clone()));
        }
        if self.device_name.len() > 160
            || self
                .device_name
                .bytes()
                .any(|b| b == 0 || b.is_ascii_control())
        {
            return Err(LinkConfigError::InvalidDeviceName);
        }
        if self.clipboard_port == 0 || self.kvm_port == 0 {
            return Err(LinkConfigError::InvalidPort(
                "clipboard_port and kvm_port must be 1..=65535".into(),
            ));
        }
        if self.clipboard_port == self.kvm_port {
            return Err(LinkConfigError::InvalidPort(
                "clipboard_port and kvm_port must be distinct".into(),
            ));
        }
        if self.discovery.enabled && self.discovery.port == 0 {
            return Err(LinkConfigError::InvalidPort(
                "discovery.port must be 1..=65535".into(),
            ));
        }
        if self.clipboard.max_transfer_bytes == 0
            || self.clipboard.max_transfer_bytes > DEFAULT_MAX_TRANSFER_BYTES
        {
            return Err(LinkConfigError::InvalidMaxTransferBytes);
        }
        if self.kvm.switch_delay_ms > 5000 || self.kvm.double_tap_ms > 2000 {
            return Err(LinkConfigError::InvalidKvmTiming);
        }
        if !is_valid_address_chars(&self.listen_host) {
            return Err(LinkConfigError::InvalidListenHost(self.listen_host.clone()));
        }
        if !is_valid_address_chars(&self.hub_address) {
            return Err(LinkConfigError::InvalidHubAddress(self.hub_address.clone()));
        }
        if self.suspend.processes.len() > 128 {
            return Err(LinkConfigError::InvalidSuspendConfig(
                "at most 128 suspend processes are supported".into(),
            ));
        }
        if self.suspend.uu_child.len() > 64 {
            return Err(LinkConfigError::InvalidSuspendConfig(
                "at most 64 uu_child processes are supported".into(),
            ));
        }
        for name in self
            .suspend
            .processes
            .iter()
            .chain(self.suspend.uu_child.iter())
        {
            if name.trim().is_empty()
                || name.len() > 256
                || name.bytes().any(|b| b == 0 || b.is_ascii_control())
            {
                return Err(LinkConfigError::InvalidSuspendConfig(format!(
                    "invalid suspend process name: {name}"
                )));
            }
        }
        if self.topology.peers.len() > MAX_PEERS {
            return Err(LinkConfigError::InvalidTopology(format!(
                "at most {MAX_PEERS} peers are supported"
            )));
        }
        let mut seen_ids = HashSet::new();
        let mut seen_cells = HashSet::new();
        seen_cells.insert(self.topology.hub_cell);
        for peer in &self.topology.peers {
            if !is_valid_device_id(&peer.device_id) {
                return Err(LinkConfigError::InvalidDeviceId(peer.device_id.clone()));
            }
            if !self.device_id.is_empty() && peer.device_id.eq_ignore_ascii_case(&self.device_id) {
                return Err(LinkConfigError::InvalidTopology(format!(
                    "peer '{}' matches local device_id",
                    peer.device_id
                )));
            }
            if !seen_ids.insert(peer.device_id.to_ascii_lowercase()) {
                return Err(LinkConfigError::InvalidTopology(format!(
                    "duplicate peer device_id: {}",
                    peer.device_id
                )));
            }
            if !seen_cells.insert(peer.cell) {
                return Err(LinkConfigError::InvalidTopology(format!(
                    "grid cell ({}, {}) is already occupied",
                    peer.cell.x, peer.cell.y
                )));
            }
            if peer
                .edge_monitor
                .as_ref()
                .is_some_and(|m| m.len() > 128 || m.bytes().any(|b| b == 0 || b.is_ascii_control()))
            {
                return Err(LinkConfigError::InvalidTopology(format!(
                    "invalid edge_monitor for peer {}",
                    peer.device_id
                )));
            }
        }
        if self.enabled {
            match self.role {
                LinkRole::Hub => {
                    if self.listen_host.trim().parse::<std::net::IpAddr>().is_err() {
                        return Err(LinkConfigError::InvalidListenHost(self.listen_host.clone()));
                    }
                }
                LinkRole::Client => {
                    let trimmed = self.hub_address.trim();
                    if trimmed.is_empty() {
                        if !self.discovery.enabled {
                            return Err(LinkConfigError::InvalidHubAddress(
                                "hub_address is required when discovery is disabled".into(),
                            ));
                        }
                    } else if !is_valid_hub_host(trimmed) {
                        return Err(LinkConfigError::InvalidHubAddress(self.hub_address.clone()));
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkConfigError {
    InvalidDeviceId(String),
    InvalidDeviceName,
    InvalidPort(String),
    InvalidMaxTransferBytes,
    InvalidKvmTiming,
    InvalidListenHost(String),
    InvalidHubAddress(String),
    InvalidSuspendConfig(String),
    InvalidTopology(String),
}

impl std::fmt::Display for LinkConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidDeviceId(id) => write!(f, "invalid device_id: {id}"),
            Self::InvalidDeviceName => f.write_str("invalid device_name"),
            Self::InvalidPort(reason) => f.write_str(reason),
            Self::InvalidMaxTransferBytes => {
                f.write_str("max transfer must be between 1 byte and 1 GiB")
            }
            Self::InvalidKvmTiming => {
                f.write_str("switch_delay_ms <= 5000 and double_tap_ms <= 2000")
            }
            Self::InvalidListenHost(host) => write!(f, "invalid listen_host IP: {host}"),
            Self::InvalidHubAddress(addr) => write!(f, "invalid hub_address: {addr}"),
            Self::InvalidSuspendConfig(reason) => f.write_str(reason),
            Self::InvalidTopology(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for LinkConfigError {}

// ---------------------------------------------------------------------------
// IPC Commands & Status

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkTarget {
    #[default]
    All,
    Kvm,
    Clipboard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkServiceAction {
    Status,
    Install,
    Uninstall,
    Restart,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum LinkCommand {
    Status,
    ClearCache,
    Pause(LinkTarget),
    Resume(LinkTarget),
    Switch { target: String },
    Service(LinkServiceAction),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkTransfer {
    pub receiving: bool,
    pub done: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkClipboardStatus {
    pub enabled: bool,
    pub connected_peers: Vec<String>,
    pub last_sent: Option<String>,
    pub last_received: Option<String>,
    pub sent_count: u64,
    pub received_count: u64,
    pub transfer: Option<LinkTransfer>,
    pub cache_bytes: u64,
    pub last_error: Option<String>,
    pub suspended: bool,
    pub suspended_by: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkKvmStatus {
    pub enabled: bool,
    pub backend: String,
    pub active_device: String,
    pub locked_to_screen: bool,
    pub elevated_service: bool,
    pub permission_ok: bool,
    pub permission_hint: Option<String>,
    pub connected_peers: Vec<String>,
    pub last_error: Option<String>,
    pub suspended: bool,
    pub suspended_by: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkPeerStatus {
    pub device_id: String,
    pub device_name: String,
    pub kvm_connected: bool,
    pub clipboard_connected: bool,
    pub kvm_enabled: bool,
    pub clipboard_enabled: bool,
    pub rtt_ms: Option<u32>,
    pub os: Option<String>,
    pub cell: Option<GridCell>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoveredHubInfo {
    pub device_id: String,
    pub device_name: String,
    pub ip: String,
    pub clipboard_port: u16,
    pub kvm_port: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkStatus {
    pub enabled: bool,
    pub role: String,
    pub device_id: String,
    pub device_name: String,
    pub key_present: bool,
    pub clipboard: LinkClipboardStatus,
    pub kvm: LinkKvmStatus,
    pub peers: Vec<LinkPeerStatus>,
    pub discovered_hubs: Vec<DiscoveredHubInfo>,
    pub last_error: Option<String>,
}

// ---------------------------------------------------------------------------
// Helpers

pub fn is_valid_device_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn is_valid_address_chars(value: &str) -> bool {
    value.len() <= 512 && !value.bytes().any(|b| b == 0 || b.is_ascii_control())
}

fn strip_optional_port(raw: &str) -> &str {
    if let Some(rest) = raw.strip_prefix('[') {
        if let Some((ipv6, _)) = rest.split_once("]:") {
            return ipv6;
        }
        return rest.strip_suffix(']').unwrap_or(raw);
    }
    if raw.parse::<std::net::Ipv6Addr>().is_ok() {
        return raw;
    }
    if let Some((host, port)) = raw.rsplit_once(':')
        && !host.contains(':')
        && !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
    {
        return host;
    }
    raw
}

pub fn is_valid_hub_host(raw: &str) -> bool {
    if raw.is_empty()
        || raw.len() > 512
        || raw
            .bytes()
            .any(|b| b == 0 || b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return false;
    }
    let host = strip_optional_port(raw);
    if host.is_empty() {
        return false;
    }
    if host.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    !host.contains([':', '[', ']', '/', '\\'])
}

pub fn format_host_port(host: &str, port: u16) -> String {
    let trimmed = host.trim();
    if trimmed.contains(':') && !trimmed.starts_with('[') {
        format!("[{trimmed}]:{port}")
    } else {
        format!("{trimmed}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_link_config_is_valid() {
        assert!(LinkConfig::default().validate().is_ok());
    }

    #[test]
    fn duplicate_ports_or_cells_are_rejected() {
        let mut cfg = LinkConfig {
            enabled: true,
            clipboard_port: 24802,
            kvm_port: 24802,
            ..Default::default()
        };
        assert!(matches!(
            cfg.validate(),
            Err(LinkConfigError::InvalidPort(_))
        ));

        cfg.kvm_port = 24803;
        cfg.topology.peers.push(LinkPeerConfig {
            device_id: "w11".into(),
            cell: cfg.topology.hub_cell,
            ..Default::default()
        });
        assert!(matches!(
            cfg.validate(),
            Err(LinkConfigError::InvalidTopology(_))
        ));
    }

    #[test]
    fn client_allows_empty_hub_address_only_when_discovery_enabled() {
        let mut cfg = LinkConfig {
            enabled: true,
            role: LinkRole::Client,
            hub_address: String::new(),
            discovery: LinkDiscoveryConfig {
                enabled: true,
                port: DEFAULT_DISCOVERY_PORT,
            },
            ..Default::default()
        };
        assert!(cfg.validate().is_ok());
        cfg.discovery.enabled = false;
        assert!(matches!(
            cfg.validate(),
            Err(LinkConfigError::InvalidHubAddress(_))
        ));
        cfg.hub_address = "192.168.1.10".into();
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.hub_endpoint(24803), "192.168.1.10:24803");
    }
}
