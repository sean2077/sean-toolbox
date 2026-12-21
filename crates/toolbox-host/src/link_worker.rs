//! Unified host-side lifecycle for cross-machine collaboration (`link`):
//! LAN discovery + star-hub clipboard + multi-device KVM + Windows service management.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use toolbox_clipboard::{
    Handle as ClipboardHandle, Role as ClipboardRole, Settings as ClipboardSettings,
    Status as RawClipboardStatus, Suppressor,
};
use toolbox_core::{
    DiscoveredHubInfo, LinkClipboardStatus, LinkConfig, LinkKvmStatus, LinkPeerStatus, LinkRole,
    LinkServiceAction, LinkStatus, LinkTarget, LinkTransfer,
};
use toolbox_kvm::{KvmHandle, KvmSettings, KvmStatus as RawKvmStatus};
use toolbox_link_net::{
    DiscoveryAnnouncer, DiscoveryScanner, default_device_id, local_host_name, read_key,
};

/// Shared slot letting other host workers suppress cross-machine clipboard
/// broadcasts for sensitive or local-only content without blocking the main loop.
#[derive(Clone, Default)]
pub struct ClipboardSuppressor {
    inner: Arc<Mutex<Option<Suppressor>>>,
}

impl ClipboardSuppressor {
    pub fn suppress_text(&self, text: &str) {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = guard.as_ref() {
            s.suppress_local_content(toolbox_clipboard::model::ClipboardContent {
                text: Some(text.to_owned()),
                ..Default::default()
            });
        }
    }

    pub fn suppress_image_png(&self, png: &[u8]) {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = guard.as_ref() {
            s.suppress_local_content(toolbox_clipboard::model::ClipboardContent {
                image: Some(png.to_vec()),
                ..Default::default()
            });
        }
    }

    fn set(&self, suppressor: Option<Suppressor>) {
        *self.inner.lock().unwrap_or_else(|e| e.into_inner()) = suppressor;
    }
}

pub struct LinkWorker {
    config_path: PathBuf,
    current: Option<LinkConfig>,
    clipboard: Option<ClipboardHandle>,
    kvm: Option<KvmHandle>,
    announcer: Option<DiscoveryAnnouncer>,
    scanner: Option<Arc<DiscoveryScanner>>,
    suppressor: ClipboardSuppressor,
    clipboard_error: Option<String>,
    kvm_error: Option<String>,
    discovery_error: Option<String>,
    reported_warnings: bool,
}

impl LinkWorker {
    pub fn new(config_path: &Path, config: &LinkConfig) -> Self {
        let mut worker = Self {
            config_path: config_path.to_owned(),
            current: None,
            clipboard: None,
            kvm: None,
            announcer: None,
            scanner: None,
            suppressor: ClipboardSuppressor::default(),
            clipboard_error: None,
            kvm_error: None,
            discovery_error: None,
            reported_warnings: false,
        };
        worker.apply(config);
        worker
    }

    pub fn suppressor(&self) -> ClipboardSuppressor {
        self.suppressor.clone()
    }

    fn key_path(&self) -> PathBuf {
        self.config_path.with_file_name("link.key")
    }

    fn resolved_identity(config: &LinkConfig) -> (String, String) {
        let device_id = if config.device_id.trim().is_empty() {
            default_device_id()
        } else {
            config.device_id.trim().to_owned()
        };
        let device_name = if config.device_name.trim().is_empty() {
            local_host_name()
        } else {
            config.device_name.trim().to_owned()
        };
        (device_id, device_name)
    }

    /// Start, stop or restart Link subsystems when the `link` config changes.
    /// Failures are recorded as warnings; the host keeps running.
    pub fn apply(&mut self, config: &LinkConfig) {
        if self.current.as_ref() == Some(config)
            && (self.clipboard.is_some() || self.kvm.is_some() || !config.enabled)
        {
            return;
        }
        self.stop();
        self.current = Some(config.clone());
        self.clipboard_error = None;
        self.kvm_error = None;
        self.discovery_error = None;
        self.reported_warnings = false;

        if !config.enabled {
            return;
        }

        let key_path = self.key_path();
        let (device_id, device_name) = Self::resolved_identity(config);

        // 1. Optional LAN discovery (requires link.key for HMAC authentication).
        if config.discovery.enabled {
            match read_key(&key_path) {
                Ok(key) => match config.role {
                    LinkRole::Hub => {
                        match DiscoveryAnnouncer::start(
                            config.discovery.port,
                            device_id.clone(),
                            device_name.clone(),
                            config.clipboard_port,
                            config.kvm_port,
                            key,
                        ) {
                            Ok(a) => self.announcer = Some(a),
                            Err(e) => self.discovery_error = Some(e),
                        }
                    }
                    LinkRole::Client => match DiscoveryScanner::start(config.discovery.port, key) {
                        Ok(s) => self.scanner = Some(Arc::new(s)),
                        Err(e) => self.discovery_error = Some(e),
                    },
                },
                Err(e) => {
                    self.discovery_error = Some(format!("link key: {e}"));
                }
            }
        }

        // Build discovery fallback resolvers for Client mode.
        let clip_resolver = self.scanner.as_ref().map(|scanner| {
            let scanner = scanner.clone();
            Arc::new(move || {
                scanner
                    .discovered()
                    .first()
                    .map(|h| h.clipboard_addr().to_string())
            }) as toolbox_clipboard::service::PeerResolver
        });
        let kvm_resolver = self.scanner.as_ref().map(|scanner| {
            let scanner = scanner.clone();
            Arc::new(move || {
                scanner
                    .discovered()
                    .first()
                    .map(|h| h.kvm_addr().to_string())
            }) as toolbox_kvm::PeerResolver
        });

        // 2. Star-hub Clipboard bridge.
        if config.clipboard.enabled {
            let disabled_peers: HashSet<String> = config
                .topology
                .peers
                .iter()
                .filter(|p| !p.clipboard_enabled)
                .map(|p| p.device_id.clone())
                .collect();
            let role = match config.role {
                LinkRole::Hub => ClipboardRole::Hub,
                LinkRole::Client => ClipboardRole::Client,
            };
            let settings = ClipboardSettings {
                role,
                listen: config.listen_addr(config.clipboard_port),
                peer: config.hub_endpoint(config.clipboard_port),
                max_transfer_bytes: config.clipboard.max_transfer_bytes,
                key_path: key_path.clone(),
                cache_dir: toolbox_clipboard::default_cache_dir(),
                device_id: device_id.clone(),
                host_name: device_name.clone(),
                disabled_peers,
                peer_resolver: clip_resolver,
                suspend: toolbox_clipboard::SuspendSettings {
                    auto: config.suspend.auto,
                    processes: config.suspend.processes.clone(),
                    uu_child: config.suspend.uu_child.clone(),
                    recover_delay: Duration::from_secs(
                        config.suspend.recover_delay_seconds.min(60),
                    ),
                },
                silence_timeout: Duration::from_secs(45),
            };
            match toolbox_clipboard::start(settings) {
                Ok(handle) => {
                    self.suppressor.set(Some(handle.suppressor()));
                    self.clipboard = Some(handle);
                }
                Err(error) => self.clipboard_error = Some(error),
            }
        }

        // 3. Multi-device KVM engine.
        if config.kvm.enabled {
            let kvm_settings = KvmSettings {
                role: config.role,
                listen_addr: config.listen_addr(config.kvm_port),
                hub_addr: config.hub_endpoint(config.kvm_port),
                key_path,
                device_id,
                device_name,
                kvm: config.kvm.clone(),
                topology: config.topology.clone(),
                peer_resolver: kvm_resolver,
                silence_timeout: toolbox_kvm::service::KVM_SILENCE_TIMEOUT,
            };
            match toolbox_kvm::start(kvm_settings) {
                Ok(handle) => self.kvm = Some(handle),
                Err(error) => self.kvm_error = Some(error),
            }
        }
    }

    pub fn stop(&mut self) {
        self.suppressor.set(None);
        if let Some(mut handle) = self.kvm.take() {
            handle.stop();
        }
        if let Some(mut handle) = self.clipboard.take() {
            handle.stop();
        }
        if let Some(mut ann) = self.announcer.take() {
            ann.stop();
        }
        if let Some(scanner) = self.scanner.take() {
            drop(scanner);
        }
    }

    pub fn set_manual_suspend(&self, target: LinkTarget, paused: bool) {
        if matches!(target, LinkTarget::All | LinkTarget::Clipboard)
            && let Some(handle) = &self.clipboard
        {
            handle.set_manual_suspend(paused);
        }
        if matches!(target, LinkTarget::All | LinkTarget::Kvm)
            && let Some(handle) = &self.kvm
        {
            handle.set_manual_suspend(paused);
        }
    }

    pub fn switch_kvm(&self, target: String) -> Result<(), String> {
        let Some(kvm) = &self.kvm else {
            return Err("KVM is not running".into());
        };
        kvm.switch_to(target)
    }

    pub fn clear_cache(&self) {
        match &self.clipboard {
            Some(handle) => handle.clear_cache(),
            None => {
                let cache_dir = toolbox_clipboard::default_cache_dir();
                let _ = std::thread::Builder::new()
                    .name("link-clear-cache".into())
                    .spawn(move || {
                        toolbox_clipboard::transfer::clear_cache(&cache_dir, None);
                    });
            }
        }
    }

    pub fn manage_windows_service(&self, action: LinkServiceAction) -> Result<String, String> {
        #[cfg(windows)]
        {
            manage_windows_kvm_service(action)
        }
        #[cfg(not(windows))]
        {
            let _ = action;
            Err("Windows elevated KVM service is only applicable on Windows".into())
        }
    }

    pub fn status(&self) -> LinkStatus {
        let cfg = self.current.clone().unwrap_or_default();
        let (device_id, device_name) = Self::resolved_identity(&cfg);
        let key_present = read_key(&self.key_path()).is_ok();

        let raw_clip = self
            .clipboard
            .as_ref()
            .map(ClipboardHandle::status)
            .unwrap_or_else(|| RawClipboardStatus {
                enabled: cfg.enabled && cfg.clipboard.enabled,
                role: cfg.role.as_str().into(),
                last_error: self.clipboard_error.clone(),
                ..Default::default()
            });
        let clipboard = LinkClipboardStatus {
            enabled: cfg.enabled && cfg.clipboard.enabled,
            connected_peers: raw_clip.connected_peers.clone(),
            last_sent: raw_clip.last_sent,
            last_received: raw_clip.last_received,
            sent_count: raw_clip.sent_count,
            received_count: raw_clip.received_count,
            transfer: raw_clip.transfer.map(|t| LinkTransfer {
                receiving: t.receiving,
                done: t.done,
                total: t.total,
            }),
            cache_bytes: raw_clip.cache_bytes,
            last_error: raw_clip.last_error.or_else(|| self.clipboard_error.clone()),
            suspended: raw_clip.suspended,
            suspended_by: raw_clip.suspended_by,
        };

        let raw_kvm = self
            .kvm
            .as_ref()
            .map(KvmHandle::status)
            .unwrap_or_else(|| RawKvmStatus {
                enabled: cfg.enabled && cfg.kvm.enabled,
                active_device: device_id.clone(),
                last_error: self.kvm_error.clone(),
                ..Default::default()
            });
        let kvm_connected_ids: Vec<String> =
            raw_kvm.peers.iter().map(|p| p.device_id.clone()).collect();
        let kvm = LinkKvmStatus {
            enabled: cfg.enabled && cfg.kvm.enabled,
            backend: raw_kvm.backend,
            active_device: if raw_kvm.active_device.is_empty() {
                device_id.clone()
            } else {
                raw_kvm.active_device
            },
            locked_to_screen: raw_kvm.locked_to_screen,
            elevated_service: raw_kvm.elevated_service,
            permission_ok: raw_kvm.permission_ok,
            permission_hint: raw_kvm.permission_hint,
            connected_peers: kvm_connected_ids,
            last_error: raw_kvm.last_error.or_else(|| self.kvm_error.clone()),
            suspended: raw_kvm.suspended,
            suspended_by: raw_kvm.suspended_by,
        };

        // Merge configured topology peers with live KVM + Clipboard peer status.
        let clip_set: HashSet<&str> = clipboard
            .connected_peers
            .iter()
            .map(String::as_str)
            .collect();
        let kvm_map: HashMap<&str, &toolbox_kvm::KvmPeerRuntime> = raw_kvm
            .peers
            .iter()
            .map(|p| (p.device_id.as_str(), p))
            .collect();

        let mut merged: HashMap<String, LinkPeerStatus> = HashMap::new();
        for peer in &cfg.topology.peers {
            let live_kvm = kvm_map.get(peer.device_id.as_str()).copied();
            merged.insert(
                peer.device_id.clone(),
                LinkPeerStatus {
                    device_id: peer.device_id.clone(),
                    device_name: if peer.device_name.is_empty() {
                        live_kvm
                            .map(|k| k.device_name.clone())
                            .unwrap_or_else(|| peer.device_id.clone())
                    } else {
                        peer.device_name.clone()
                    },
                    kvm_connected: live_kvm.is_some(),
                    clipboard_connected: clip_set.contains(peer.device_id.as_str()),
                    kvm_enabled: peer.kvm_enabled,
                    clipboard_enabled: peer.clipboard_enabled,
                    rtt_ms: live_kvm.and_then(|k| k.rtt_ms),
                    os: live_kvm.map(|k| k.os.clone()),
                    cell: Some(peer.cell),
                },
            );
        }
        for live in &raw_kvm.peers {
            merged
                .entry(live.device_id.clone())
                .or_insert_with(|| LinkPeerStatus {
                    device_id: live.device_id.clone(),
                    device_name: live.device_name.clone(),
                    kvm_connected: true,
                    clipboard_connected: clip_set.contains(live.device_id.as_str()),
                    kvm_enabled: true,
                    clipboard_enabled: true,
                    rtt_ms: live.rtt_ms,
                    os: Some(live.os.clone()),
                    cell: None,
                });
        }
        for cid in &clipboard.connected_peers {
            merged.entry(cid.clone()).or_insert_with(|| LinkPeerStatus {
                device_id: cid.clone(),
                device_name: cid.clone(),
                kvm_connected: false,
                clipboard_connected: true,
                kvm_enabled: true,
                clipboard_enabled: true,
                rtt_ms: None,
                os: None,
                cell: None,
            });
        }
        let mut peers: Vec<LinkPeerStatus> = merged.into_values().collect();
        peers.sort_by(|a, b| a.device_id.cmp(&b.device_id));

        let discovered_hubs = self
            .scanner
            .as_ref()
            .map(|s| {
                s.discovered()
                    .into_iter()
                    .map(|h| DiscoveredHubInfo {
                        device_id: h.device_id,
                        device_name: h.device_name,
                        ip: h.ip.to_string(),
                        clipboard_port: h.clipboard_port,
                        kvm_port: h.kvm_port,
                    })
                    .collect()
            })
            .unwrap_or_default();

        let last_error = self
            .discovery_error
            .clone()
            .or_else(|| kvm.last_error.clone())
            .or_else(|| clipboard.last_error.clone());

        LinkStatus {
            enabled: cfg.enabled,
            role: cfg.role.as_str().into(),
            device_id,
            device_name,
            key_present,
            clipboard,
            kvm,
            peers,
            discovered_hubs,
            last_error,
        }
    }

    pub fn take_warnings(&mut self) -> Vec<String> {
        if self.reported_warnings {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some(e) = &self.discovery_error {
            out.push(format!("Link discovery: {e}"));
        }
        if let Some(e) = &self.clipboard_error {
            out.push(format!("Link clipboard: {e}"));
        }
        if let Some(e) = &self.kvm_error {
            out.push(format!("Link KVM: {e}"));
        }
        if !out.is_empty() {
            self.reported_warnings = true;
        }
        out
    }
}

impl Drop for LinkWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
fn manage_windows_kvm_service(action: LinkServiceAction) -> Result<String, String> {
    use std::process::Command;

    const SERVICE_NAME: &str = "SeanToolboxKvm";
    let service_exe = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name("sean-toolbox-kvm-service.exe");

    let run_sc = |args: &[&str]| -> Result<String, String> {
        let out = Command::new("sc.exe")
            .args(args)
            .output()
            .map_err(|e| format!("failed to invoke sc.exe: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        if out.status.success() {
            Ok(if text.is_empty() { "OK".into() } else { text })
        } else {
            Err(if err.is_empty() { text } else { err })
        }
    };

    match action {
        LinkServiceAction::Status => run_sc(&["query", SERVICE_NAME]),
        LinkServiceAction::Install => {
            if !service_exe.exists() {
                return Err(format!(
                    "service executable not found: {}",
                    service_exe.display()
                ));
            }
            let bin_path = {
                let raw = service_exe.to_string_lossy();
                if raw.contains(' ') {
                    format!("\"{raw}\"")
                } else {
                    raw.into_owned()
                }
            };
            let _ = run_sc(&[
                "create",
                SERVICE_NAME,
                "binPath=",
                &bin_path,
                "start=",
                "auto",
                "DisplayName=",
                "Sean Toolbox KVM Elevated Service",
            ])?;
            run_sc(&["start", SERVICE_NAME])
        }
        LinkServiceAction::Uninstall => {
            let _ = run_sc(&["stop", SERVICE_NAME]);
            run_sc(&["delete", SERVICE_NAME])
        }
        LinkServiceAction::Restart => {
            let _ = run_sc(&["stop", SERVICE_NAME]);
            std::thread::sleep(Duration::from_millis(500));
            run_sc(&["start", SERVICE_NAME])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_link_has_no_warnings_and_reports_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let mut worker = LinkWorker::new(&dir.path().join("config.json"), &LinkConfig::default());
        assert!(!worker.status().enabled);
        assert!(worker.take_warnings().is_empty());
    }

    #[test]
    fn missing_link_key_reports_warnings_without_stopping_host() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = LinkConfig {
            enabled: true,
            role: LinkRole::Hub,
            listen_host: "127.0.0.1".into(),
            ..Default::default()
        };
        config.kvm.enabled = false; // keep test headless without portal/X11
        let mut worker = LinkWorker::new(&dir.path().join("config.json"), &config);
        let warnings = worker.take_warnings();
        assert!(warnings.iter().any(|w| w.starts_with("Link")));
        let status = worker.status();
        assert!(status.enabled);
        assert!(!status.key_present);
        assert!(status.last_error.is_some());
    }
}
