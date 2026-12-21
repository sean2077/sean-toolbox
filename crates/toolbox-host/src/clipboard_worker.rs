//! Host-side lifecycle for the clipboard bridge.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use toolbox_clipboard::{Handle, Role, Settings, Status, Suppressor};
use toolbox_core::{ClipboardStatus, ClipboardSyncConfig, ClipboardTransfer};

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

pub struct ClipboardWorker {
    config_path: PathBuf,
    current: Option<ClipboardSyncConfig>,
    handle: Option<Handle>,
    suppressor: ClipboardSuppressor,
    last_error: Option<String>,
    reported_error: bool,
}

impl ClipboardWorker {
    pub fn new(config_path: &Path, config: &ClipboardSyncConfig) -> Self {
        let mut worker = Self {
            config_path: config_path.to_owned(),
            current: None,
            handle: None,
            suppressor: ClipboardSuppressor::default(),
            last_error: None,
            reported_error: false,
        };
        worker.apply(config);
        worker
    }

    pub fn suppressor(&self) -> ClipboardSuppressor {
        self.suppressor.clone()
    }

    /// Start, stop or restart the bridge when the clipboard section changes.
    /// Failures are reported as warnings; the host keeps running.
    pub fn apply(&mut self, config: &ClipboardSyncConfig) {
        if self.current.as_ref() == Some(config) && self.handle.is_some() {
            return;
        }
        self.stop();
        self.current = Some(config.clone());
        self.last_error = None;
        self.reported_error = false;
        if !config.enabled {
            return;
        }
        let role = match config.role {
            toolbox_core::ClipboardRole::Listen => Role::Listen,
            toolbox_core::ClipboardRole::Connect => Role::Connect,
        };
        let settings = Settings {
            role,
            listen: config.listen.clone(),
            peer: config.peer.clone(),
            max_transfer_bytes: config.max_transfer_bytes,
            key_path: self.config_path.with_file_name("clipboard.key"),
            cache_dir: toolbox_clipboard::default_cache_dir(),
            host_name: host_name(),
            suspend: toolbox_clipboard::SuspendSettings {
                auto: config.suspend.auto,
                processes: config.suspend.processes.clone(),
                uu_child: config.suspend.uu_child.clone(),
                recover_delay: std::time::Duration::from_secs(
                    config.suspend.recover_delay_seconds.min(60),
                ),
            },
            silence_timeout: std::time::Duration::from_secs(45),
        };
        match toolbox_clipboard::start(settings) {
            Ok(handle) => {
                self.suppressor.set(Some(handle.suppressor()));
                self.handle = Some(handle);
            }
            Err(error) => self.last_error = Some(error),
        }
    }

    pub fn stop(&mut self) {
        self.suppressor.set(None);
        if let Some(mut handle) = self.handle.take() {
            handle.stop();
        }
    }

    pub fn status(&self) -> Option<ClipboardStatus> {
        let config = self.current.as_ref()?;
        if !config.enabled {
            return None;
        }
        let status = self
            .handle
            .as_ref()
            .map(Handle::status)
            .unwrap_or_else(|| Status {
                enabled: true,
                role: match config.role {
                    toolbox_core::ClipboardRole::Listen => "listen".into(),
                    toolbox_core::ClipboardRole::Connect => "connect".into(),
                },
                peer: if matches!(config.role, toolbox_core::ClipboardRole::Listen) {
                    config.listen.clone()
                } else {
                    config.peer.clone()
                },
                last_error: self.last_error.clone(),
                ..Default::default()
            });
        Some(ClipboardStatus {
            enabled: status.enabled,
            role: status.role,
            connected: status.connected,
            peer: status.peer,
            last_sent: status.last_sent,
            last_received: status.last_received,
            sent_count: status.sent_count,
            received_count: status.received_count,
            transfer: status.transfer.map(|transfer| ClipboardTransfer {
                receiving: transfer.receiving,
                done: transfer.done,
                total: transfer.total,
            }),
            cache_bytes: status.cache_bytes,
            last_error: status.last_error.or_else(|| self.last_error.clone()),
            suspended: status.suspended,
            suspended_by: status.suspended_by,
        })
    }

    /// Pause or resume the bridge. A disabled bridge ignores this because
    /// there is nothing to synchronize.
    pub fn set_manual_suspend(&self, paused: bool) {
        if let Some(handle) = &self.handle {
            handle.set_manual_suspend(paused);
        }
    }

    /// Delete received files. Without a running bridge the cache directory is
    /// cleared on a background thread so large caches never block the event loop.
    pub fn clear_cache(&self) {
        match &self.handle {
            Some(handle) => handle.clear_cache(),
            None => {
                let cache_dir = toolbox_clipboard::default_cache_dir();
                let _ = std::thread::Builder::new()
                    .name("clipboard-clear-cache".into())
                    .spawn(move || {
                        toolbox_clipboard::transfer::clear_cache(&cache_dir, None);
                    });
            }
        }
    }

    pub fn take_warnings(&mut self) -> Vec<String> {
        if self.reported_error {
            return Vec::new();
        }
        match &self.last_error {
            Some(error) => {
                self.reported_error = true;
                vec![format!("Clipboard: {error}")]
            }
            None => Vec::new(),
        }
    }
}

impl Drop for ClipboardWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

fn host_name() -> String {
    let from_env = |key: &str| {
        std::env::var(key)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    if let Some(name) = from_env("HOSTNAME").or_else(|| from_env("COMPUTERNAME")) {
        return name;
    }
    #[cfg(unix)]
    if let Some(name) = unix_hostname() {
        return name;
    }
    "sean-toolbox".into()
}

#[cfg(unix)]
fn unix_hostname() -> Option<String> {
    let mut buffer = [0u8; 256];
    let rc = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) };
    if rc != 0 {
        return None;
    }
    let end = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
    let name = std::str::from_utf8(&buffer[..end]).ok()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}
#[cfg(test)]
mod tests {
    use super::*;
    use toolbox_core::{ClipboardRole, ClipboardSyncConfig};

    #[test]
    fn disabled_clipboard_has_no_status_and_no_warning() {
        let dir = tempfile::tempdir().unwrap();
        let mut worker = ClipboardWorker::new(
            &dir.path().join("config.json"),
            &ClipboardSyncConfig::default(),
        );
        assert!(worker.status().is_none());
        assert!(worker.take_warnings().is_empty());
    }

    #[test]
    fn missing_key_is_reported_without_stopping_the_host() {
        let dir = tempfile::tempdir().unwrap();
        let config = ClipboardSyncConfig {
            enabled: true,
            role: ClipboardRole::Listen,
            listen: "127.0.0.1:24802".into(),
            peer: String::new(),
            max_transfer_bytes: 1024,
            ..Default::default()
        };
        let mut worker = ClipboardWorker::new(&dir.path().join("config.json"), &config);
        let warnings = worker.take_warnings();
        assert!(
            warnings
                .iter()
                .any(|warning| warning.starts_with("Clipboard:"))
        );
        let status = worker.status().unwrap();
        assert!(status.enabled);
        assert!(status.last_error.is_some());
    }

    #[test]
    fn host_name_resolves_non_empty_machine_identifier() {
        let name = host_name();
        assert!(!name.trim().is_empty());
        #[cfg(unix)]
        if let Some(sys) = unix_hostname() {
            assert!(!sys.is_empty());
        }
    }
}
